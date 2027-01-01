//! Interactive terminal event loop for the Replen TUI.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use serde_json::{Value, json};

use crate::custom::UiCatalogs;
use crate::fault;
use crate::input::SemanticAction;
use crate::options::{CellDefault, CopyOnSelect, CursorClamp, Transparency};
use crate::tabs::{Tab, TabTarget, plugin_tab_by_id, strip_targets};
use crate::{
    BackendClient, BackendError, CellBuffer, HitMap, Keymap, ViewState, buffer_token_positions,
    filtered_palette_for_view, render_snapshot_view_frame,
};

/// Blocks requested per lazy transcript page.
const TRANSCRIPT_PAGE_BLOCKS: usize = 40;
/// Maximum prompt history entries retained in memory.
const HISTORY_CAP: usize = 256;
/// Keep at most this many loaded blocks when following the live edge.
const MAX_LIVE_TRANSCRIPT_BLOCKS: usize = 160;
/// Cap the scrollback loaded while detached so a long session stays bounded
/// in memory and render cost; older pages stop loading past this many blocks.
const MAX_LOADED_TRANSCRIPT_BLOCKS: usize = 400;
/// Fetch an older page when the detached viewport is within this many lines
/// of the top of the loaded window.
const TRANSCRIPT_PAGE_MARGIN: usize = 4;

/// Restarts the shared daemon from the TUI's R action. Shared with the
/// supervisor thread that watches health and surfaces crash-loop failures.
pub type DaemonRestart = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

/// Whether this iteration may request a refreshed snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchRequest {
    Requested,
    Skipped,
}

impl FetchRequest {
    const fn is_requested(self) -> bool {
        matches!(self, Self::Requested)
    }
}

impl From<bool> for FetchRequest {
    fn from(requested: bool) -> Self {
        if requested {
            Self::Requested
        } else {
            Self::Skipped
        }
    }
}

/// Whether painting starts from a cleared screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClearScreen {
    Clear,
    Reuse,
}

impl ClearScreen {
    const fn is_clear(self) -> bool {
        matches!(self, Self::Clear)
    }
}

impl From<bool> for ClearScreen {
    fn from(clear: bool) -> Self {
        if clear { Self::Clear } else { Self::Reuse }
    }
}

/// Direction of a wheel or modal scroll step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollDirection {
    Up,
    Down,
}

impl ScrollDirection {
    const fn is_up(self) -> bool {
        matches!(self, Self::Up)
    }
}

/// Whether an input event was handled during this loop iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputHandled {
    Handled,
    Idle,
}

impl InputHandled {
    const fn is_handled(self) -> bool {
        matches!(self, Self::Handled)
    }
}

impl From<bool> for InputHandled {
    fn from(handled: bool) -> Self {
        if handled { Self::Handled } else { Self::Idle }
    }
}

/// Whether a rewind forks the session or moves it in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RewindOutcome {
    Fork,
    Rewind,
}

impl RewindOutcome {
    const fn is_fork(self) -> bool {
        matches!(self, Self::Fork)
    }
}

impl From<bool> for RewindOutcome {
    fn from(forked: bool) -> Self {
        if forked { Self::Fork } else { Self::Rewind }
    }
}

/// Whether a rewind also restores the workspace checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceRestore {
    Restore,
    Keep,
}

impl WorkspaceRestore {
    const fn is_restore(self) -> bool {
        matches!(self, Self::Restore)
    }
}

impl From<bool> for WorkspaceRestore {
    fn from(restore: bool) -> Self {
        if restore { Self::Restore } else { Self::Keep }
    }
}

/// Delivery target for a submitted prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubmitMode {
    NextRound,
    Queue,
}

impl SubmitMode {
    const fn is_next_round(self) -> bool {
        matches!(self, Self::NextRound)
    }
}

impl From<bool> for SubmitMode {
    fn from(next_round: bool) -> Self {
        if next_round {
            Self::NextRound
        } else {
            Self::Queue
        }
    }
}

/// Whether closing a picker restores the pre-preview theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerRevert {
    Revert,
}

impl PickerRevert {
    const fn is_revert(self) -> bool {
        matches!(self, Self::Revert)
    }
}

/// Navigation direction inside the picker list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerDirection {
    Forward,
    Backward,
}

impl PickerDirection {
    const fn is_forward(self) -> bool {
        matches!(self, Self::Forward)
    }
}

/// Step direction when cycling search matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchStep {
    Previous,
    Next,
}

impl SearchStep {
    const fn is_previous(self) -> bool {
        matches!(self, Self::Previous)
    }
}

impl From<bool> for SearchStep {
    fn from(previous: bool) -> Self {
        if previous { Self::Previous } else { Self::Next }
    }
}

/// Whether the provider list offers the custom endpoint row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IncludeCustom {
    Include,
    Exclude,
}

impl IncludeCustom {
    const fn is_included(self) -> bool {
        matches!(self, Self::Include)
    }
}

impl From<bool> for IncludeCustom {
    fn from(custom: bool) -> Self {
        if custom { Self::Include } else { Self::Exclude }
    }
}

struct StateFetchOutcome {
    result: Result<(Value, Duration, Duration), BackendError>,
    elapsed: Duration,
}

/// Minimum spacing between background snapshot fetches.
///
/// The revision feed signals every committed event; fetching on each signal
/// made a streaming run poll the daemon dozens of times a second while the TUI
/// repaints at most every 110 ms. Coalescing to this cadence keeps the daemon
/// quiet without a visible change.
const MIN_STATE_FETCH_INTERVAL: Duration = Duration::from_millis(80);

/// Fetch the TUI snapshot on a worker thread.
///
/// The interactive loop used to call the blocking HTTP request and JSON parse
/// on the UI thread whenever the state feed reported a revision, so every
/// streamed token could stall input and painting for the length of a round
/// trip. The worker coalesces rapid revision signals: one request is in
/// flight at a time and the loop asks again only after applying the result.
struct BackgroundStateFetcher {
    requests: std::sync::mpsc::SyncSender<()>,
    results: std::sync::mpsc::Receiver<StateFetchOutcome>,
}

impl BackgroundStateFetcher {
    fn start(client: BackendClient) -> Option<Self> {
        let (requests, request_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let (result_tx, results) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name(String::from("replen-tui-state-fetch"))
            .spawn(move || {
                let mut last_fetch: Option<Instant> = None;
                while request_rx.recv().is_ok() {
                    while request_rx.try_recv().is_ok() {}
                    if let Some(last) = last_fetch {
                        let wait = MIN_STATE_FETCH_INTERVAL.saturating_sub(last.elapsed());
                        if !wait.is_zero() {
                            std::thread::sleep(wait);
                        }
                        // Signals that arrived during the wait coalesce into
                        // one fetch of the newest revision.
                        while request_rx.try_recv().is_ok() {}
                    }
                    last_fetch = Some(Instant::now());
                    let started = Instant::now();
                    let result = client.state_tui_timed();
                    let elapsed = started.elapsed();
                    if result_tx
                        .send(StateFetchOutcome { result, elapsed })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { requests, results })
    }

    /// Ask for a fetch; returns false when one is already queued.
    fn request(&self) -> bool {
        self.requests.try_send(()).is_ok()
    }

    fn try_recv(&self) -> Option<StateFetchOutcome> {
        self.results.try_recv().ok()
    }
}

/// Mutable loop targets updated by one fetched TUI snapshot.
struct StateFetchTargets<'a> {
    last_state: &'a mut Value,
    last_revision: &'a mut Option<(u64, u64)>,
    view: &'a mut ViewState,
    kernel_popup_seen: &'a mut Option<u64>,
    last_plugin_control: &'a mut Option<Value>,
    catalogs: &'a mut UiCatalogs,
    style: &'a mut String,
    theme: &'a mut String,
    apply_default_style: bool,
    apply_default_theme: bool,
    generation: &'a mut u64,
    dirty: &'a mut bool,
    fetch_time: &'a mut Duration,
    parse_time: &'a mut Duration,
}

/// Arguments for applying plugin control from the daemon snapshot.
struct PluginControlArgs<'a> {
    snapshot: &'a Value,
    catalogs: &'a mut UiCatalogs,
    last_control: &'a mut Option<Value>,
    view: &'a mut ViewState,
    style: &'a mut String,
    theme: &'a mut String,
    apply_default_style: bool,
    apply_default_theme: bool,
}

/// Apply one fetched TUI snapshot to the loop state.
///
/// Returns whether a new render generation is due. Shared by the top-of-loop
/// poll path and the input path (which drains a ready background fetch before
/// a key is handled against a stale session).
fn apply_state_fetch_outcome(
    result: Result<(Value, Duration, Duration), BackendError>,
    fetch_elapsed: Duration,
    targets: StateFetchTargets<'_>,
) {
    let StateFetchTargets {
        last_state,
        last_revision,
        view,
        kernel_popup_seen,
        last_plugin_control,
        catalogs,
        style,
        theme,
        apply_default_style,
        apply_default_theme,
        generation,
        dirty,
        fetch_time,
        parse_time,
    } = targets;
    match result {
        Ok((mut state, request_time, json_parse_time)) => {
            *fetch_time += request_time;
            *parse_time += json_parse_time;
            let mut carried = take_context_messages(last_state);
            merge_context_messages(&mut state, &mut carried);
            crate::transcript_window::merge_state_transcript(last_state, &mut state);
            let next_revision = state_revision(&state);
            let changed = match (next_revision, *last_revision) {
                (Some(next), Some(previous)) => next != previous,
                _ => state != *last_state,
            };
            *last_state = state;
            *last_revision = next_revision;
            let trimmed = view.follow_live
                && crate::transcript_window::trim_transcript_head(
                    last_state,
                    MAX_LIVE_TRANSCRIPT_BLOCKS,
                );
            let mut frame_changed = changed || trimmed;
            if changed {
                sync_kernel_popup(last_state, view, kernel_popup_seen);
            }
            let old_control = last_plugin_control.clone();
            sync_plugin_control(PluginControlArgs {
                snapshot: &*last_state,
                catalogs,
                last_control: last_plugin_control,
                view,
                style,
                theme,
                apply_default_style,
                apply_default_theme,
            });
            if *last_plugin_control != old_control {
                view.plugin_hints = catalogs.plugin_hints.clone();
                view.plugin_label = catalogs.plugin_label.clone();
                view.control_styles = catalogs.control_styles.clone();
                view.control_themes = catalogs.control_themes.clone();
                view.session_tabs = catalogs.session_tabs.clone();
                view.region_overlay = catalogs.region_overlay.clone();
                frame_changed = true;
            }
            if frame_changed {
                *generation = generation.wrapping_add(1);
                view.render_generation = Some(*generation);
                *dirty = true;
            }
        }
        Err(error) => {
            *fetch_time += fetch_elapsed;
            if view.error.is_none() {
                view.error = Some(error.to_string());
                *dirty = true;
            }
        }
    }
}

/// Per-frame timing counters used by the optional stall profiler.
#[derive(Default)]
struct FrameTimings {
    wait: Duration,
    fetch: Duration,
    parse: Duration,
    render: Duration,
    input_to_paint: Option<Duration>,
}

type ClipboardReceiver =
    std::sync::mpsc::Receiver<Result<crate::clipboard::ClipboardPaste, String>>;

/// Startup booleans controlling default style/theme overrides and animation.
#[derive(Debug, Clone, Copy, Default)]
struct RunConfigFlags {
    apply_default_style: bool,
    apply_default_theme: bool,
    reduced_motion: bool,
}

/// Loop booleans that are not part of render state.
#[derive(Debug, Clone, Copy, Default)]
struct LoopFlags {
    quit: bool,
    fault_dropped: bool,
    fetch_in_flight: bool,
}

/// Loop booleans that affect frame rendering.
#[derive(Debug, Clone, Copy, Default)]
struct RenderFlags {
    dirty: bool,
    force_clear: bool,
    graphics_active: bool,
}

/// Whether lazy context-round fetching was attempted for the current revision.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ContextFetchAttempt {
    Never,
    Tried(Option<(u64, u64)>),
}

/// Immutable loop configuration and background workers.
struct RunConfig<'a> {
    client: &'a BackendClient,
    keymap: &'a Keymap,
    profile: replen_ui::ColourProfile,
    flags: RunConfigFlags,
    profile_log: Option<PathBuf>,
    profile_all: bool,
    profile_stall_ms: u128,
    daemon_status: Option<Arc<Mutex<Option<String>>>>,
    daemon_restart: Option<DaemonRestart>,
    daemon_log: Option<PathBuf>,
    state_feed: replen_ui::net::StateFeed,
    state_fetcher: Option<BackgroundStateFetcher>,
}

/// Startup values handed to the interactive loop.
struct RunStart<'a> {
    style: &'a mut String,
    theme: &'a mut String,
    cols: &'a mut u16,
    rows: &'a mut u16,
    catalogs: &'a mut UiCatalogs,
    transparent_background: bool,
    copy_on_select: bool,
    currency: Option<String>,
    startup_warning: Option<String>,
    repl_style: Option<crate::style::ReplStyle>,
    instance: &'a str,
}

/// Mutable state owned by the interactive event loop.
struct RunState<'a> {
    style: &'a mut String,
    theme: &'a mut String,
    cols: &'a mut u16,
    rows: &'a mut u16,
    catalogs: &'a mut UiCatalogs,
    view: ViewState,
    history: Vec<String>,
    history_index: Option<usize>,
    flags: LoopFlags,
    last_state: Value,
    last_revision: Option<(u64, u64)>,
    last_saved_view: Option<(String, String)>,
    context_fetch_attempt: ContextFetchAttempt,
    last_plugin_control: Option<Value>,
    kernel_popup_seen: Option<u64>,
    started: Instant,
    caret_reset: Instant,
    last_click: Option<(usize, usize, Instant)>,
    pointer: Option<(usize, usize)>,
    last_health_poll: Instant,
    clipboard_rx: Option<ClipboardReceiver>,
    click_count: u8,
    last_status: String,
    status_since: Instant,
    render: RenderFlags,
    generation: u64,
    pending_prepend: Option<(usize, usize)>,
    page_fetch_backoff: Option<(usize, Instant)>,
    graphics_key: String,
    graphics_cache: std::collections::HashMap<String, Vec<u8>>,
    marquee_anim: Option<(String, usize, Instant)>,
    card_active: BTreeSet<String>,
    card_settled_at: BTreeMap<String, u64>,
    editing_theme: bool,
    input_started: Option<Instant>,
    last_daemon_message: Option<String>,
}

/// Whether the bundled default style and theme may be applied at startup.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunDefaults {
    /// Apply the bundled style when no style was chosen explicitly.
    pub style: bool,
    /// Apply the bundled theme when no theme was chosen explicitly.
    pub theme: bool,
}

/// Per-run preferences and presentation choices.
#[derive(Clone)]
pub struct RunPreferences {
    /// Draw the terminal background through to the cell grid.
    pub transparent_background: bool,
    /// Copy the selection when the mouse is released.
    pub copy_on_select: bool,
    /// Currency used for cost labels.
    pub currency: Option<String>,
    /// Warning collected before the terminal was handed over.
    pub startup_warning: Option<String>,
    /// REPL/terminal cell presentation recipe.
    pub repl_style: Option<crate::style::ReplStyle>,
    /// Session instance key.
    pub instance: String,
}

/// Options that shape one interactive run.
pub struct InteractiveOptions<'a> {
    /// Terminal colour profile.
    pub profile: replen_ui::ColourProfile,
    /// Key bindings for this run.
    pub keymap: &'a Keymap,
    /// Default style/theme policy.
    pub defaults: RunDefaults,
    /// Presentation preferences.
    pub preferences: RunPreferences,
    /// Shared daemon status line.
    pub daemon_status: Option<Arc<Mutex<Option<String>>>>,
    /// Pending daemon restart request.
    pub daemon_restart: Option<DaemonRestart>,
    /// Daemon log path.
    pub daemon_log: Option<PathBuf>,
}

/// Run the interactive TUI until quit.
///
/// # Errors
/// Returns an error when terminal event polling or rendering fails.
pub fn run_interactive(
    client: &BackendClient,
    style: &mut String,
    theme: &mut String,
    cols: &mut u16,
    rows: &mut u16,
    catalogs: &mut UiCatalogs,
    options: InteractiveOptions<'_>,
) -> Result<(), String> {
    let InteractiveOptions {
        profile,
        keymap,
        defaults,
        preferences,
        daemon_status,
        daemon_restart,
        daemon_log,
    } = options;
    let config = RunConfig {
        client,
        keymap,
        profile,
        flags: RunConfigFlags {
            apply_default_style: defaults.style,
            apply_default_theme: defaults.theme,
            reduced_motion: std::env::var("REPLEN_REDUCED_MOTION")
                .is_ok_and(|value| !value.is_empty() && value != "0"),
        },
        profile_log: std::env::var_os("REPLEN_TUI_PROFILE_LOG").map(PathBuf::from),
        profile_all: std::env::var_os("REPLEN_TUI_PROFILE_ALL").is_some(),
        profile_stall_ms: std::env::var("REPLEN_TUI_STALL_MS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(50),
        daemon_status,
        daemon_restart,
        daemon_log,
        state_feed: replen_ui::net::StateFeed::start(client.clone()),
        state_fetcher: BackgroundStateFetcher::start(client.clone()),
    };
    let start = RunStart {
        style,
        theme,
        cols,
        rows,
        catalogs,
        transparent_background: preferences.transparent_background,
        copy_on_select: preferences.copy_on_select,
        currency: preferences.currency,
        startup_warning: preferences.startup_warning,
        repl_style: preferences.repl_style,
        instance: &preferences.instance,
    };
    let mut state = new_run_state(&config, start)?;
    run_event_loop(&mut state, &config)
}

/// Load the initial snapshot and restore the focused workspace's last session.
fn initial_snapshot(client: &BackendClient, view: &ViewState) -> Result<Value, String> {
    let mut last_state = client.state_tui().map_err(|error| error.to_string())?;
    if let Some(focus) = client.focus_workspace() {
        let store = crate::session_store::SessionStore::open(
            std::path::Path::new(&focus),
            &view.tui_instance,
        );
        if let Some(session) = store
            .load()
            .filter(|session| state_has_session(&last_state, session))
            && client
                .action(&json!({"type": "select_session", "session": session}))
                .is_ok()
        {
            last_state = client.state_tui().map_err(|error| error.to_string())?;
        }
    }
    Ok(last_state)
}

/// Copy catalog-provided defaults onto the view.
fn apply_catalog_view_defaults(
    view: &mut ViewState,
    catalogs: &UiCatalogs,
    style: &str,
    theme: &str,
) {
    view.style_spec = catalogs.resolve_style(style);
    if view.theme_editor.is_none() && view.picker.as_deref() != Some("theme") {
        view.theme_override = catalogs.themes.get(theme).ok().cloned();
    }
    view.plugin_hints.clone_from(&catalogs.plugin_hints);
    view.plugin_label.clone_from(&catalogs.plugin_label);
    view.control_styles.clone_from(&catalogs.control_styles);
    view.control_themes.clone_from(&catalogs.control_themes);
    view.session_tabs.clone_from(&catalogs.session_tabs);
    view.region_overlay.clone_from(&catalogs.region_overlay);
}

/// Build the mutable loop state and apply initial snapshot/plugin defaults.
fn new_run_state<'a>(config: &RunConfig<'_>, start: RunStart<'a>) -> Result<RunState<'a>, String> {
    let RunStart {
        style,
        theme,
        cols,
        rows,
        catalogs,
        transparent_background,
        copy_on_select,
        currency,
        startup_warning,
        repl_style,
        instance,
    } = start;
    let started = Instant::now();
    let mut view = ViewState::default();
    instance.clone_into(&mut view.tui_instance);
    view.repl_style_override = repl_style.or_else(|| {
        std::env::var("REPLEN_TUI_REPL_STYLE")
            .ok()
            .and_then(|name| crate::style::ReplStyle::parse(&name))
    });
    view.render_generation = Some(1);
    view.display.transparent_background = transparent_background;
    view.input.copy_on_select = copy_on_select;
    view.currency = currency;
    view.error = startup_warning;
    let last_state = initial_snapshot(config.client, &view)?;
    let last_revision = state_revision(&last_state);
    let mut kernel_popup_seen = None;
    sync_kernel_popup(&last_state, &mut view, &mut kernel_popup_seen);
    let mut last_plugin_control = None;
    sync_plugin_control(PluginControlArgs {
        snapshot: &last_state,
        catalogs,
        last_control: &mut last_plugin_control,
        view: &mut view,
        style,
        theme,
        apply_default_style: config.flags.apply_default_style,
        apply_default_theme: config.flags.apply_default_theme,
    });
    apply_catalog_view_defaults(&mut view, catalogs, style, theme);
    let editing_theme = view.theme_editor.is_some() || view.picker.as_deref() == Some("theme");
    Ok(RunState {
        style,
        theme,
        cols,
        rows,
        catalogs,
        view,
        history: Vec::new(),
        history_index: None,
        flags: LoopFlags {
            quit: false,
            fault_dropped: false,
            fetch_in_flight: false,
        },
        last_state,
        last_revision,
        last_saved_view: None,
        context_fetch_attempt: ContextFetchAttempt::Never,
        last_plugin_control,
        kernel_popup_seen,
        started,
        caret_reset: started,
        last_click: None,
        pointer: None,
        last_health_poll: Instant::now(),
        clipboard_rx: None,
        click_count: 0,
        last_status: String::new(),
        status_since: started,
        render: RenderFlags {
            dirty: true,
            force_clear: true,
            graphics_active: false,
        },
        generation: 1,
        pending_prepend: None,
        page_fetch_backoff: None,
        graphics_key: String::new(),
        graphics_cache: std::collections::HashMap::new(),
        marquee_anim: None,
        card_active: BTreeSet::new(),
        card_settled_at: BTreeMap::new(),
        editing_theme,
        input_started: None,
        last_daemon_message: None,
    })
}

/// Apply one background outcome to the loop state and timing counters.
fn apply_outcome_to_state(
    state: &mut RunState<'_>,
    config: &RunConfig<'_>,
    outcome: StateFetchOutcome,
    timings: &mut FrameTimings,
) {
    let RunState {
        last_state,
        last_revision,
        view,
        kernel_popup_seen,
        last_plugin_control,
        catalogs,
        style,
        theme,
        generation,
        render,
        ..
    } = state;
    let catalogs = &mut **catalogs;
    let style = &mut **style;
    let theme = &mut **theme;
    let dirty = &mut render.dirty;
    let StateFetchOutcome { result, elapsed } = outcome;
    apply_state_fetch_outcome(
        result,
        elapsed,
        StateFetchTargets {
            last_state,
            last_revision,
            view,
            kernel_popup_seen,
            last_plugin_control,
            catalogs,
            style,
            theme,
            apply_default_style: config.flags.apply_default_style,
            apply_default_theme: config.flags.apply_default_theme,
            generation,
            dirty,
            fetch_time: &mut timings.fetch,
            parse_time: &mut timings.parse,
        },
    );
}

/// Run the main interactive loop until quit.
fn run_event_loop(state: &mut RunState<'_>, config: &RunConfig<'_>) -> Result<(), String> {
    let mut frame: Option<(CellBuffer, HitMap)> = None;
    while !state.flags.quit {
        let loop_started = Instant::now();
        let mut timings = FrameTimings::default();
        poll_daemon_status(state, config);
        sync_iteration_state(state, config);
        let should_fetch = probe_state_revision(state, config, &mut timings);
        drain_or_request_fetch(
            state,
            config,
            &mut timings,
            FetchRequest::from(should_fetch),
        );
        if state.render.dirty || frame.is_none() {
            render_if_dirty(state, config, &mut frame, &mut timings);
        }
        if frame.is_none() {
            break;
        }
        let poll_ms = prepare_input_poll(state, config);
        let handled = handle_pending_events(state, config, frame.as_ref(), &mut timings, poll_ms)?;
        if handled {
            state.render.dirty = true;
        }
        refresh_hover(state, frame.as_ref());
        update_animation(state, config, InputHandled::from(handled));
        apply_switched_state(state);
        apply_clipboard_result(state, config);
        drain_background_fetch(state, config, &mut timings);
        load_older_transcript(state, config);
        finish_send_now(state, config);
        write_profile_log(state, config, loop_started, &timings);
    }
    Ok(())
}

/// Surface daemon supervisor messages on the TUI error line.
fn poll_daemon_status(state: &mut RunState<'_>, config: &RunConfig<'_>) {
    let RunState {
        view,
        render,
        last_daemon_message,
        ..
    } = state;
    let dirty = &mut render.dirty;
    if let Some(status) = &config.daemon_status {
        let message = status.lock().ok().and_then(|guard| guard.clone());
        if message != *last_daemon_message {
            if let Some(text) = &message {
                view.error = Some(text.clone());
                *dirty = true;
            } else if view
                .error
                .as_deref()
                .is_some_and(|error| error.starts_with("Daemon "))
            {
                view.error = None;
                *dirty = true;
            }
            *last_daemon_message = message;
        }
    }
}

/// Apply per-frame style, theme, context, session persistence and overlay sync.
fn sync_iteration_state(state: &mut RunState<'_>, config: &RunConfig<'_>) {
    let RunState {
        style,
        theme,
        catalogs,
        view,
        last_state,
        editing_theme,
        generation,
        context_fetch_attempt,
        last_saved_view,
        render,
        ..
    } = state;
    let catalogs = &mut **catalogs;
    let style = &mut **style;
    let theme = &mut **theme;
    let dirty = &mut render.dirty;
    if view.style_spec.name != style.as_str() {
        view.style_spec = catalogs.resolve_style(style);
    }
    let next_editing_theme = view.theme_editor.is_some() || view.picker.as_deref() == Some("theme");
    if next_editing_theme != *editing_theme {
        *editing_theme = next_editing_theme;
        *generation = generation.wrapping_add(1);
        view.render_generation = Some(*generation);
    }
    let current_theme_name = theme.as_str();
    if !next_editing_theme
        && view
            .theme_override
            .as_ref()
            .map(|current| current.name.as_str())
            != Some(current_theme_name)
    {
        view.theme_override = catalogs.themes.get(theme).ok().cloned();
    }
    // Context messages are fetched lazily only once the Context tab asks
    // for them; the lean polled state carries metadata only.
    if view.plugin_tab.is_none() && view.tab == Tab::System {
        let current = state_revision(last_state);
        if *context_fetch_attempt != ContextFetchAttempt::Tried(current)
            && context_rounds_missing(last_state)
        {
            if let Ok(changed) = fill_context_rounds(config.client, last_state)
                && changed
            {
                *generation = generation.wrapping_add(1);
                view.render_generation = Some(*generation);
                *dirty = true;
            }
            *context_fetch_attempt = ContextFetchAttempt::Tried(current);
        }
    } else if *context_fetch_attempt != ContextFetchAttempt::Never {
        *context_fetch_attempt = ContextFetchAttempt::Never;
    }
    if view.sync_active_session(active_session_id(last_state).as_deref()) {
        *dirty = true;
    }
    if let Some(focus) = config.client.focus_workspace()
        && let Some(active) = view.active_session.clone()
    {
        let key = (focus, active.clone());
        if last_saved_view.as_ref() != Some(&key) {
            let _ = crate::session_store::SessionStore::open(
                std::path::Path::new(&key.0),
                &view.tui_instance,
            )
            .save(&active);
            *last_saved_view = Some(key);
        }
    }
    if sync_question_overlay(last_state, view) {
        *dirty = true;
    }
}

/// Check the revision feed and cheap health probe to decide on a state fetch.
fn probe_state_revision(
    state: &mut RunState<'_>,
    config: &RunConfig<'_>,
    timings: &mut FrameTimings,
) -> bool {
    let RunState {
        last_state,
        last_revision,
        last_health_poll,
        ..
    } = state;
    let feed_changed = config
        .state_feed
        .latest()
        .is_some_and(|revision| Some(revision) != *last_revision);
    // The event feed already reports every committed revision. Probe the
    // cheap health endpoint only as a fallback and at a bounded cadence:
    // a synchronous HTTP request on every animation frame made scrolling
    // stutter while a long REPL cell kept the spinner live.
    let streaming_status = matches!(status_of(last_state), "streaming" | "permission");
    let health_interval = if streaming_status {
        Duration::from_millis(750)
    } else {
        Duration::from_millis(1500)
    };
    let observed = if !feed_changed && last_health_poll.elapsed() >= health_interval {
        *last_health_poll = Instant::now();
        let started = Instant::now();
        let health = config.client.health().ok();
        timings.fetch += started.elapsed();
        health.as_ref().and_then(health_revision)
    } else {
        None
    };
    feed_changed
        || match (observed, *last_revision) {
            (Some(observed), Some(known)) => observed != known,
            _ => false,
        }
}

/// Drain a completed background fetch and request another when needed.
fn drain_or_request_fetch(
    state: &mut RunState<'_>,
    config: &RunConfig<'_>,
    timings: &mut FrameTimings,
    should_fetch: FetchRequest,
) {
    if let Some(fetcher) = config.state_fetcher.as_ref() {
        if let Some(outcome) = fetcher.try_recv() {
            state.flags.fetch_in_flight = false;
            apply_outcome_to_state(state, config, outcome, timings);
        }
        if should_fetch.is_requested() && !state.flags.fetch_in_flight && fetcher.request() {
            state.flags.fetch_in_flight = true;
        }
    } else if should_fetch.is_requested() && !state.flags.fetch_in_flight {
        let started = Instant::now();
        let result = config.client.state_tui_timed();
        let elapsed = started.elapsed();
        apply_outcome_to_state(
            state,
            config,
            StateFetchOutcome { result, elapsed },
            timings,
        );
    }
}

/// Render and paint the frame when dirty or when no frame exists yet.
fn render_if_dirty(
    state: &mut RunState<'_>,
    config: &RunConfig<'_>,
    frame: &mut Option<(CellBuffer, HitMap)>,
    timings: &mut FrameTimings,
) {
    let RunState {
        last_state,
        view,
        style,
        theme,
        cols,
        rows,
        render,
        pending_prepend,
        graphics_cache,
        graphics_key,
        pointer,
        input_started,
        ..
    } = state;
    let dirty = &mut render.dirty;
    let force_clear = &mut render.force_clear;
    let graphics_active = &mut render.graphics_active;
    let style_str = style.as_str();
    let theme_str = theme.as_str();
    let width = usize::from(**cols);
    let height = usize::from(**rows);
    if let Some((old_total, old_top)) = pending_prepend.take() {
        // Measure the prepended document once so the viewport can be
        // anchored by line count before the real frame is painted.
        let _ = render_snapshot_view_frame(last_state, width, height, style_str, theme_str, view);
        let metrics = view.conversation_metrics.get();
        if metrics.total_lines >= old_total {
            let delta = metrics.total_lines.saturating_sub(old_total);
            let new_top = old_top.saturating_add(delta);
            let max_top = metrics.total_lines.saturating_sub(metrics.content_height);
            view.detached_top = Some(new_top.min(max_top));
            view.scroll = max_top.saturating_sub(new_top.min(max_top));
            view.detached_baseline = view.detached_baseline.saturating_add(delta);
        }
    }
    let render_started = Instant::now();
    let (buffer, regions) =
        render_snapshot_view_frame(last_state, width, height, style_str, theme_str, view);
    paint_rendered_frame(
        &buffer,
        frame.as_ref(),
        view,
        ClearScreen::from(*force_clear),
        config.profile,
        width,
        height,
    );
    *force_clear = false;
    sync_graphics_overlay(GraphicsOverlay {
        client: config.client,
        snapshot: last_state,
        view,
        width: buffer.width(),
        height: buffer.height(),
        cache: graphics_cache,
        last_key: graphics_key,
        active: graphics_active,
    });
    *frame = Some((buffer, regions));
    *dirty = false;
    timings.render += render_started.elapsed();
    if let Some(started) = input_started.take() {
        timings.input_to_paint = Some(started.elapsed());
    }
    // The regions under a stationary pointer can change because of a
    // click (closing a tab, opening a modal), not just pointer motion.
    // Re-hit-test the freshly rendered frame so the hovered region is
    // never left stuck on the old frame.
    if let Some((x, y)) = *pointer {
        let hovered = frame
            .as_ref()
            .and_then(|(_, regions)| regions.hit(x, y).map(str::to_owned));
        if hovered != view.hovered {
            view.hovered = hovered;
            *dirty = true;
        }
    }
}

/// Write the ANSI diff for a freshly rendered frame to stdout.
fn paint_rendered_frame(
    buffer: &CellBuffer,
    frame: Option<&(CellBuffer, HitMap)>,
    view: &ViewState,
    force_clear: ClearScreen,
    profile: replen_ui::ColourProfile,
    width: usize,
    height: usize,
) {
    let mut stdout = std::io::stdout();
    if force_clear.is_clear() && !fault::active("skip-clear") {
        let _ = stdout.write_all(b"\x1b[2J\x1b[H");
    }
    let freeze_frame = !force_clear.is_clear() && frame.is_some() && fault::active("stale-frame");
    if !freeze_frame {
        let blank;
        let previous_buffer = match frame {
            Some((previous_frame, _)) if !force_clear.is_clear() => previous_frame,
            _ => {
                blank = CellBuffer::new(width, height);
                &blank
            }
        };
        let base_bg = if view.display.transparent_background {
            None
        } else {
            view.theme_override
                .as_ref()
                .map(|theme| crate::buffer::Colour::hex(&theme.tokens.bg))
        };
        let paint = buffer.ansi_diff_profile(previous_buffer, profile, base_bg);
        if !paint.is_empty() {
            let sync = !fault::active("no-sync-output");
            if sync {
                let _ = stdout.write_all(b"\x1b[?2026h");
            }
            let _ = stdout.write_all(paint.as_bytes());
            if sync {
                let _ = stdout.write_all(b"\x1b[?2026l");
            }
            if fault::active("newline-frame") {
                let _ = stdout.write_all(b"\n");
            }
            let _ = stdout.flush();
        }
    }
}

/// Update status-derived fields and return the next input poll interval in ms.
fn prepare_input_poll(state: &mut RunState<'_>, config: &RunConfig<'_>) -> u64 {
    let RunState {
        last_state,
        view,
        last_status,
        status_since,
        ..
    } = state;
    let status_now = last_state
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("idle")
        .to_owned();
    if status_now != *last_status {
        last_status.clone_from(&status_now);
        *status_since = Instant::now();
    }
    let streaming = status_now == "streaming" || status_now == "permission";
    view.stream_elapsed = status_since.elapsed().as_secs();
    let blink_active = !config.flags.reduced_motion && !view.draft.is_empty();
    let reveal_active = !config.flags.reduced_motion && !view.card_reveal_elapsed_ms.is_empty();
    if reveal_active {
        30
    } else if !config.flags.reduced_motion && streaming {
        110
    } else if blink_active {
        520
    } else {
        120
    }
}

/// Poll pending terminal events for one frame and dispatch them.
fn handle_pending_events(
    state: &mut RunState<'_>,
    config: &RunConfig<'_>,
    frame: Option<&(CellBuffer, HitMap)>,
    timings: &mut FrameTimings,
    poll_ms: u64,
) -> Result<bool, String> {
    let mut reset_caret = false;
    let mut handled = false;
    let mut burst = 0usize;
    loop {
        let timeout = if burst == 0 && !state.render.dirty {
            if state.flags.fetch_in_flight {
                Duration::from_millis(poll_ms.min(16))
            } else {
                Duration::from_millis(poll_ms)
            }
        } else {
            Duration::ZERO
        };
        let wait_started = Instant::now();
        let polled = event::poll(timeout).map_err(|error| error.to_string())?;
        timings.wait += wait_started.elapsed();
        if !polled {
            break;
        }
        handled = true;
        burst += 1;
        if let Some(fetcher) = config.state_fetcher.as_ref()
            && let Some(outcome) = fetcher.try_recv()
        {
            state.flags.fetch_in_flight = false;
            apply_outcome_to_state(state, config, outcome, timings);
        }
        let event = event::read().map_err(|error| error.to_string())?;
        if matches!(event, Event::Key(_) | Event::Mouse(_) | Event::Paste(_)) {
            if state.input_started.is_none() {
                state.input_started = Some(Instant::now());
            }
            // Notices are transient feedback; any new input supersedes the
            // previous one so a copy error or pause hint never hides footer
            // hints and the scroll indicator forever.
            state.view.notice = None;
        }
        let Some((buffer, regions)) = frame else {
            break;
        };
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                reset_caret = true;
                handle_key_event(state, config, key, buffer);
            }
            Event::Paste(text) => {
                reset_caret = true;
                handle_paste_event(state, &text);
            }
            Event::Mouse(mouse) => {
                handle_mouse_event(state, config, mouse, buffer, regions);
            }
            Event::Resize(cols_now, rows_now) => {
                if !fault::active("stale-resize") {
                    *state.cols = cols_now;
                    *state.rows = rows_now;
                    state.render.force_clear = true;
                    state.render.dirty = true;
                }
                break;
            }
            _ => {}
        }
        if burst >= 1024 {
            break;
        }
    }
    if reset_caret {
        state.caret_reset = Instant::now();
    }
    Ok(handled)
}

/// Handle a key event, including daemon restart shortcuts.
fn handle_key_event(
    state: &mut RunState<'_>,
    config: &RunConfig<'_>,
    key: KeyEvent,
    buffer: &CellBuffer,
) {
    let width = usize::from(*state.cols);
    let height = usize::from(*state.rows);
    let RunState {
        view,
        flags,
        last_daemon_message,
        last_state,
        style,
        theme,
        history,
        history_index,
        catalogs,
        clipboard_rx,
        render,
        ..
    } = state;
    let style = &mut **style;
    let theme = &mut **theme;
    let catalogs = &mut **catalogs;
    let fault_dropped = &mut flags.fault_dropped;
    let quit = &mut flags.quit;
    let dirty = &mut render.dirty;
    view.display.hover_suppressed = true;
    let dropped = fault::active("drop-key") && !*fault_dropped;
    *fault_dropped = true;
    let daemon_failed = last_daemon_message
        .as_deref()
        .is_some_and(|message| message.contains("restart failed"));
    let mut daemon_handled = false;
    if !dropped && key.code == KeyCode::F(5) {
        daemon_handled = true;
        view.error = Some(
            match config.daemon_restart.as_ref().map(|restart| restart()) {
                Some(Ok(())) => String::from("Daemon restart requested..."),
                Some(Err(error)) => format!("Daemon restart failed: {error}"),
                None => String::from("Daemon restart is not available"),
            },
        );
        *dirty = true;
    }
    if daemon_failed && !dropped && !daemon_handled {
        match key.code {
            KeyCode::Char('r' | 'R') => {
                daemon_handled = true;
                view.error = Some(
                    match config.daemon_restart.as_ref().map(|restart| restart()) {
                        Some(Ok(())) => String::from("Daemon restart requested..."),
                        Some(Err(error)) => format!("Daemon restart failed: {error}"),
                        None => String::from("Daemon restart is not available"),
                    },
                );
                *dirty = true;
            }
            KeyCode::Char('l' | 'L') => {
                daemon_handled = true;
                view.error = Some(format!(
                    "Daemon log: {}",
                    config.daemon_log.as_ref().map_or_else(
                        || String::from("unknown"),
                        |path| path.display().to_string()
                    )
                ));
                *dirty = true;
            }
            KeyCode::Char('q' | 'Q') => {
                daemon_handled = true;
                *quit = true;
            }
            _ => {}
        }
    }
    if !dropped && !daemon_handled {
        handle_key(
            KeyArgs {
                client: config.client,
                snapshot: last_state,
                buffer,
                style,
                theme,
                keymap: config.keymap,
                view,
                history,
                history_index,
                quit,
                catalogs,
                clipboard_rx,
                width,
                height,
            },
            key,
        );
    }
}

/// Route pasted text into the active picker or modal input.
fn handle_paste_event(state: &mut RunState<'_>, text: &str) {
    let RunState {
        view,
        last_state,
        style,
        theme,
        catalogs,
        ..
    } = state;
    let style = &mut **style;
    let theme = &mut **theme;
    let catalogs = &mut **catalogs;
    if let Some(picker) = view.picker.clone() {
        if picker == "model" {
            view.picker_query.push_str(text);
            view.picker_selected = 0;
            refresh_picker_items(
                &picker,
                last_state,
                style.as_str(),
                theme.as_str(),
                view,
                catalogs,
            );
        }
    } else {
        match view.modal.as_deref() {
            None => {
                let was_empty = view.draft.is_empty();
                let clean = crate::clipboard::sanitize_pasted(text);
                if let Some(mention) = crate::clipboard::file_mention(&clean) {
                    insert_into_draft_replacing_selection(view, &mention);
                    view.notice = Some(format!("Attached file mention {}", mention.trim()));
                } else {
                    insert_into_draft_replacing_selection(view, &clean);
                }
                if was_empty {
                    view.input.slash_dismissed = false;
                }
                view.slash_selected = 0;
            }
            Some("search") => view.search_query.push_str(text),
            Some("rename") => view.rename_draft.push_str(text),
            Some("palette") => {
                view.palette_query.push_str(text);
                view.palette_selected = 0;
            }
            Some("permission") => {
                if let Some(block) = crate::render::pending_operator_ask(last_state)
                    && question_options(block).is_empty()
                {
                    let clean = crate::clipboard::sanitize_pasted(text);
                    view.ask_answer.push_str(&clean);
                }
            }
            Some(_) => {}
        }
    }
}

/// Dispatch a mouse event to its button/kind handler.
fn handle_mouse_event(
    state: &mut RunState<'_>,
    config: &RunConfig<'_>,
    mouse: crossterm::event::MouseEvent,
    buffer: &CellBuffer,
    regions: &HitMap,
) {
    state.pointer = Some((usize::from(mouse.column), usize::from(mouse.row)));
    let width = usize::from(*state.cols);
    let height = usize::from(*state.rows);
    match mouse.kind {
        MouseEventKind::Moved | MouseEventKind::Drag(_) => {
            handle_mouse_move(state, mouse, width, height, regions);
        }
        MouseEventKind::ScrollUp => {
            handle_mouse_scroll(state, mouse, ScrollDirection::Up, width, height);
        }
        MouseEventKind::ScrollDown => {
            handle_mouse_scroll(state, mouse, ScrollDirection::Down, width, height);
        }
        MouseEventKind::Down(MouseButton::Middle) => {
            handle_mouse_middle(state, config, mouse, regions);
        }
        MouseEventKind::Down(MouseButton::Left) => {
            handle_mouse_left_down(state, config, mouse, buffer, regions);
        }
        MouseEventKind::Up(MouseButton::Left) => {
            handle_mouse_left_up(state, buffer);
        }
        _ => {}
    }
}

/// Handle pointer motion and drag selection.
fn handle_mouse_move(
    state: &mut RunState<'_>,
    mouse: crossterm::event::MouseEvent,
    width: usize,
    height: usize,
    regions: &HitMap,
) {
    let RunState { view, .. } = state;
    view.display.hover_suppressed = false;
    if matches!(mouse.kind, MouseEventKind::Drag(MouseButton::Left))
        && let Some(selection) = view.selection.as_mut()
    {
        let point = crate::render::TextPoint {
            x: usize::from(mouse.column),
            y: usize::from(mouse.row),
        };
        selection.focus = view
            .selection_clip
            .get()
            .map_or(point, |clip| clip.clamp(point));
    }
    if matches!(mouse.kind, MouseEventKind::Drag(MouseButton::Left))
        && let Some((anchor, _)) = view.draft_selection
        && let Some(cursor) = crate::render::composer_cursor_at(
            view,
            usize::from(mouse.column),
            usize::from(mouse.row),
            width,
            height,
            CursorClamp::Clamped,
        )
    {
        view.cursor = cursor;
        view.draft_selection = Some((anchor, cursor));
    }
    let hovered = regions
        .hit(usize::from(mouse.column), usize::from(mouse.row))
        .map(str::to_owned);
    if hovered != view.hovered {
        view.hovered = hovered;
    }
}

/// Handle mouse wheel scrolling over the conversation or modal.
fn handle_mouse_scroll(
    state: &mut RunState<'_>,
    mouse: crossterm::event::MouseEvent,
    direction: ScrollDirection,
    width: usize,
    height: usize,
) {
    let RunState {
        view,
        last_state,
        theme,
        catalogs,
        ..
    } = state;
    if view.modal.is_none() && view.picker.is_none() && view.theme_editor.is_none() {
        if let Some(resolved) = resolved_theme(view, theme.as_str(), catalogs) {
            handle_wheel(
                last_state,
                view,
                direction,
                mouse.modifiers,
                width,
                height,
                &resolved,
            );
        }
    } else if view.modal.as_deref() == Some("permission") {
        scroll_question_modal(last_state, view, width, height, direction);
    } else if view.modal.as_deref() == Some("cell") {
        match direction {
            ScrollDirection::Up => {
                view.cell_overlay_scroll = view.cell_overlay_scroll.saturating_sub(3);
            }
            ScrollDirection::Down => {
                view.cell_overlay_scroll = view.cell_overlay_scroll.saturating_add(3);
            }
        }
    }
}

const fn handle_modal_cell_overlay(key: KeyEvent, view: &mut ViewState) {
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => {
            view.cell_overlay_scroll = view.cell_overlay_scroll.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            view.cell_overlay_scroll = view.cell_overlay_scroll.saturating_add(1);
        }
        KeyCode::PageUp => {
            view.cell_overlay_scroll = view.cell_overlay_scroll.saturating_sub(10);
        }
        KeyCode::PageDown => {
            view.cell_overlay_scroll = view.cell_overlay_scroll.saturating_add(10);
        }
        KeyCode::Home => view.cell_overlay_scroll = 0,
        KeyCode::End => view.cell_overlay_scroll = usize::MAX / 2,
        _ => {}
    }
}

/// Handle middle-click closing of session tabs.
fn handle_mouse_middle(
    state: &mut RunState<'_>,
    config: &RunConfig<'_>,
    mouse: crossterm::event::MouseEvent,
    regions: &HitMap,
) {
    let RunState {
        view, last_state, ..
    } = state;
    view.display.hover_suppressed = true;
    if view.modal.is_none()
        && view.picker.is_none()
        && view.theme_editor.is_none()
        && let Some(region) = regions.hit(usize::from(mouse.column), usize::from(mouse.row))
    {
        if let Some(id) = region.strip_prefix("session-close:") {
            close_session_tab(config.client, last_state, view, id.to_owned());
        } else if let Some(id) = region.strip_prefix("session:")
            && id != "new"
        {
            close_session_tab(config.client, last_state, view, id.to_owned());
        }
    }
}

/// Handle left-button press: selection gestures and click dispatch.
fn handle_mouse_left_down(
    state: &mut RunState<'_>,
    config: &RunConfig<'_>,
    mouse: crossterm::event::MouseEvent,
    buffer: &CellBuffer,
    regions: &HitMap,
) {
    let width = usize::from(*state.cols);
    let height = usize::from(*state.rows);
    let RunState {
        view,
        last_state,
        last_click,
        click_count,
        style,
        theme,
        history,
        catalogs,
        ..
    } = state;
    let style = &mut **style;
    let theme = &mut **theme;
    let catalogs = &mut **catalogs;
    view.display.hover_suppressed = true;
    let hit_id = regions
        .hit(usize::from(mouse.column), usize::from(mouse.row))
        .map(str::to_owned);
    let message_region = hit_id
        .as_deref()
        .is_some_and(|id| id.starts_with("message:"));
    if hit_id.as_deref() != Some("composer.input") {
        view.draft_selection = None;
    }
    if view.modal.is_none()
        && view.picker.is_none()
        && view.theme_editor.is_none()
        && (hit_id.is_none() || message_region)
    {
        let column = usize::from(mouse.column);
        let row = usize::from(mouse.row);
        let now = Instant::now();
        let repeated = (*last_click).is_some_and(|(last_x, last_y, at)| {
            last_x == column
                && last_y == row
                && now.duration_since(at) <= Duration::from_millis(450)
        });
        *click_count = if repeated { (*click_count % 3) + 1 } else { 1 };
        *last_click = Some((column, row, now));
        let raw_point = crate::render::TextPoint { x: column, y: row };
        let clip = view.selection_clip.get();
        let inside = clip.is_none_or(|clip| clip.contains(raw_point));
        if inside {
            let point = clip.map_or(raw_point, |clip| clip.clamp(raw_point));
            if mouse.modifiers.contains(KeyModifiers::SHIFT)
                && let Some(selection) = view.selection.as_mut()
            {
                selection.focus = point;
            } else if *click_count == 2 {
                let (anchor, focus) = select_word_at(buffer, point);
                view.selection = Some(crate::render::TextSelection {
                    anchor: clip.map_or(anchor, |clip| clip.clamp(anchor)),
                    focus: clip.map_or(focus, |clip| clip.clamp(focus)),
                });
            } else if *click_count == 3 {
                let (anchor, focus) = select_block_at(buffer, point);
                view.selection = Some(crate::render::TextSelection {
                    anchor: clip.map_or(anchor, |clip| clip.clamp(anchor)),
                    focus: clip.map_or(focus, |clip| clip.clamp(focus)),
                });
            } else {
                view.selection = Some(crate::render::TextSelection {
                    anchor: point,
                    focus: point,
                });
            }
            view.suspend_auto_follow_for_selection();
        } else {
            view.selection = None;
        }
    }
    view.pressed = if message_region { hit_id } else { None };
    if !message_region {
        handle_click(ClickArgs {
            client: config.client,
            x: usize::from(mouse.column),
            y: usize::from(mouse.row),
            snapshot: last_state,
            width,
            height,
            buffer,
            regions,
            style,
            theme,
            keymap: config.keymap,
            view,
            history,
            catalogs,
        });
        view.pressed = None;
    }
}

/// Handle left-button release: copy selection or open message actions.
fn handle_mouse_left_up(state: &mut RunState<'_>, buffer: &CellBuffer) {
    let RunState { view, .. } = state;
    view.display.hover_suppressed = true;
    let pressed = view.pressed.take();
    if let Some((anchor, focus)) = view.draft_selection {
        if anchor == focus {
            view.draft_selection = None;
        } else if view.input.copy_on_select {
            let _ = copy_draft_selection(view);
        }
    }
    if let Some(selection) = view.selection {
        if selection.anchor == selection.focus {
            // A plain click is not a selection. A plain click on a message
            // opens its action modal; dragging over the same rows still
            // selects and copies Markdown text instead.
            view.selection = None;
            if let Some(id) = pressed
                && let Some(index) = id.strip_prefix("message:")
                && let Ok(index) = index.parse::<usize>()
            {
                view.message_actions_index = Some(index);
                view.message_actions_selected = 0;
                view.modal = Some(String::from("message_actions"));
            }
        } else if view.input.copy_on_select {
            copy_selection(buffer, selection, view);
        }
    }
}

/// Re-hit-test the stationary pointer against the freshly rendered frame.
fn refresh_hover(state: &mut RunState<'_>, frame: Option<&(CellBuffer, HitMap)>) {
    let Some((x, y)) = state.pointer else {
        return;
    };
    let Some((_, regions)) = frame else {
        return;
    };
    let hovered = regions.hit(x, y).map(str::to_owned);
    if hovered != state.view.hovered {
        state.view.hovered = hovered;
        state.render.dirty = true;
    }
}

/// Advance caret blink, spinner and marquee animation ticks.
fn update_animation(state: &mut RunState<'_>, config: &RunConfig<'_>, handled: InputHandled) {
    let width = usize::from(*state.cols);
    let RunState {
        view,
        last_state,
        started,
        caret_reset,
        marquee_anim,
        render,
        card_active,
        card_settled_at,
        ..
    } = state;
    let dirty = &mut render.dirty;
    let blink_active_now = !config.flags.reduced_motion && !view.draft.is_empty();
    let streaming_now = streaming_animation_active(last_state);
    let cards_now = tool_cards_animation_active(last_state);
    let animate_now = streaming_now || cards_now;
    let card_states = tool_card_states(last_state);
    let now_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let motion = if config.flags.reduced_motion {
        CardMotion::Reduced
    } else {
        CardMotion::Animate
    };
    if update_card_reveals(
        &card_states,
        card_active,
        card_settled_at,
        &mut view.card_reveal_elapsed_ms,
        motion,
        now_ms,
    ) {
        *dirty = true;
    }
    if !config.flags.reduced_motion && !handled.is_handled() && (animate_now || blink_active_now) {
        *dirty = true;
    }
    let old_caret = view.caret_on;
    let old_spinner = view.spinner_frame;
    if config.flags.reduced_motion {
        view.caret_on = true;
        view.spinner_frame = 0;
    } else {
        view.caret_on = if blink_active_now {
            (caret_reset.elapsed().as_millis() / 530).is_multiple_of(2)
        } else {
            true
        };
        view.spinner_frame = if animate_now {
            ((Instant::now().duration_since(*started).as_millis() / 110) as usize) % 10
        } else {
            0
        };
    }
    if view.caret_on != old_caret || view.spinner_frame != old_spinner {
        *dirty = true;
    }
    if let Some((target, cycle)) =
        crate::render::session_tab_marquee_target(last_state, view, width)
    {
        let tick = if config.flags.reduced_motion {
            0
        } else {
            match &*marquee_anim {
                Some((previous, previous_cycle, since))
                    if previous == &target && *previous_cycle == cycle =>
                {
                    ((since.elapsed().as_millis() / 80) as usize) % cycle.max(1)
                }
                _ => {
                    *marquee_anim = Some((target, cycle, Instant::now()));
                    0
                }
            }
        };
        if tick != view.marquee_tick {
            view.marquee_tick = tick;
            *dirty = true;
        }
    } else {
        *marquee_anim = None;
        if view.marquee_tick != 0 {
            view.marquee_tick = 0;
            *dirty = true;
        }
    }
}

/// Adopt a workspace-switched snapshot handed back by a modal action.
fn apply_switched_state(state: &mut RunState<'_>) {
    if let Some(mut next) = state.view.switched_state.take() {
        crate::transcript_window::merge_state_transcript(&mut state.last_state, &mut next);
        state.last_state = next;
        state.last_revision = state_revision(&state.last_state);
        state.render.dirty = true;
    }
}

/// Poll the asynchronous clipboard reader and apply any completed paste.
fn apply_clipboard_result(state: &mut RunState<'_>, config: &RunConfig<'_>) {
    let RunState {
        view,
        clipboard_rx,
        render,
        ..
    } = state;
    let dirty = &mut render.dirty;
    if let Some(receiver) = clipboard_rx.take() {
        match receiver.try_recv() {
            Ok(result) => {
                apply_clipboard_paste(config.client, result, view);
                *dirty = true;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => *clipboard_rx = Some(receiver),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                view.notice = Some(String::from("Clipboard read failed"));
                *dirty = true;
            }
        }
    }
}

/// Apply a background fetch result before rendering and input handling.
fn drain_background_fetch(
    state: &mut RunState<'_>,
    config: &RunConfig<'_>,
    timings: &mut FrameTimings,
) {
    if let Some(fetcher) = config.state_fetcher.as_ref()
        && let Some(outcome) = fetcher.try_recv()
    {
        state.flags.fetch_in_flight = false;
        apply_outcome_to_state(state, config, outcome, timings);
    }
}

/// Fetch and prepend an older transcript page when the detached view nears top.
fn load_older_transcript(state: &mut RunState<'_>, config: &RunConfig<'_>) {
    let RunState {
        view,
        last_state,
        pending_prepend,
        page_fetch_backoff,
        generation,
        render,
        ..
    } = state;
    let dirty = &mut render.dirty;
    let metrics = view.conversation_metrics.get();
    let before = crate::transcript_window::transcript_start(last_state);
    let should_load_older = view.is_conversation()
        && !view.follow_live
        && view.modal.is_none()
        && view.picker.is_none()
        && view.theme_editor.is_none()
        && view.search.is_none()
        && metrics.content_height > 0
        && metrics.total_lines > 0
        && view.detached_top.unwrap_or(usize::MAX) <= TRANSCRIPT_PAGE_MARGIN
        && crate::transcript_window::may_load_older(last_state, MAX_LOADED_TRANSCRIPT_BLOCKS);
    let backed_off = page_fetch_backoff
        .as_ref()
        .is_some_and(|(start, at)| *start == before && at.elapsed() < Duration::from_secs(2));
    if should_load_older && before > 0 && !backed_off {
        match crate::transcript_window::fetch_page(
            config.client,
            Some(before),
            TRANSCRIPT_PAGE_BLOCKS,
        ) {
            Ok(page) => {
                *page_fetch_backoff = None;
                let added = crate::transcript_window::prepend_transcript_page(last_state, page);
                if added.is_some_and(|added| added > 0) {
                    *pending_prepend = Some((metrics.total_lines, view.detached_top.unwrap_or(0)));
                    *generation = generation.wrapping_add(1);
                    view.render_generation = Some(*generation);
                    *dirty = true;
                }
            }
            Err(_) => {
                *page_fetch_backoff = Some((before, Instant::now()));
            }
        }
    }
}

/// Dispatch a queued send-now draft once the active run settles.
fn finish_send_now(state: &mut RunState<'_>, config: &RunConfig<'_>) {
    let RunState {
        view,
        last_state,
        render,
        ..
    } = state;
    let dirty = &mut render.dirty;
    if let Some(text) = take_ready_send_now(view, status_of(last_state)) {
        if report_action(
            config.client,
            &submit_action(&text, SubmitMode::Queue),
            view,
        ) {
            view.notice = Some(String::from("Sent after stopping the active run"));
            view.jump_to_current();
        } else {
            view.draft = text;
            view.cursor = view.draft.chars().count();
        }
        *dirty = true;
    }
}

/// Append a stall-profile sample when profiling is enabled.
fn write_profile_log(
    state: &mut RunState<'_>,
    config: &RunConfig<'_>,
    loop_started: Instant,
    timings: &FrameTimings,
) {
    let RunState {
        view, last_state, ..
    } = state;
    let Some(path) = &config.profile_log else {
        return;
    };
    // Intentional poll waits are not UI work; exclude them so idle
    // frames stay near zero and only real blocking trips the watchdog.
    let total = loop_started.elapsed().saturating_sub(timings.wait);
    let (feed_parse_time, feed_signals) = config.state_feed.take_stats();
    if config.profile_all || total.as_millis() >= config.profile_stall_ms {
        use std::io::Write as _;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let mut line = format!(
                "frame total_ms={:.2} fetch_ms={:.2} parse_ms={:.2} feed_parse_ms={:.2} feed_signals={} render_ms={:.2}",
                total.as_secs_f64() * 1000.0,
                timings.fetch.as_secs_f64() * 1000.0,
                timings.parse.as_secs_f64() * 1000.0,
                feed_parse_time.as_secs_f64() * 1000.0,
                feed_signals,
                timings.render.as_secs_f64() * 1000.0,
            );
            if let Some(input) = timings.input_to_paint {
                let _ = write!(line, " input_ms={:.2}", input.as_secs_f64() * 1000.0);
            }
            let _ = write!(
                line,
                " tab={} status={} transcript={} loaded={}",
                view.plugin_tab
                    .as_deref()
                    .map_or_else(|| view.tab.upper().to_owned(), str::to_ascii_uppercase),
                status_of(last_state),
                crate::transcript_window::transcript_total(last_state),
                crate::transcript_window::loaded_blocks(last_state)
            );
            let _ = writeln!(file, "{line}");
        }
    }
}

fn state_revision(state: &Value) -> Option<(u64, u64)> {
    let epoch = state.get("epoch").and_then(Value::as_u64).unwrap_or(0);
    let revision = state.get("revision").and_then(Value::as_u64)?;
    Some((epoch, revision))
}

fn health_revision(health: &Value) -> Option<(u64, u64)> {
    let epoch = health.get("epoch").and_then(Value::as_u64).unwrap_or(0);
    let revision = health.get("revision").and_then(Value::as_u64)?;
    Some((epoch, revision))
}

fn context_round_key(round: &Value) -> Option<(u64, u64)> {
    Some((
        round.get("turn").and_then(Value::as_u64)?,
        round.get("round").and_then(Value::as_u64)?,
    ))
}

fn take_context_messages(state: &mut Value) -> BTreeMap<(u64, u64), Vec<Value>> {
    let mut messages = BTreeMap::new();
    let Some(rounds) = state
        .get_mut("context")
        .and_then(|context| context.get_mut("rounds"))
        .and_then(Value::as_array_mut)
    else {
        return messages;
    };
    for round in rounds {
        let Some(key) = context_round_key(round) else {
            continue;
        };
        let Some(fields) = round.as_object_mut() else {
            continue;
        };
        if let Some(Value::Array(items)) = fields.remove("messages") {
            messages.insert(key, items);
        }
    }
    messages
}

fn merge_context_messages(state: &mut Value, carried: &mut BTreeMap<(u64, u64), Vec<Value>>) {
    let Some(rounds) = state
        .get_mut("context")
        .and_then(|context| context.get_mut("rounds"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for round in rounds {
        if let Some(key) = context_round_key(round) {
            if round.get("messages").is_some() {
                carried.remove(&key);
                continue;
            }
            if let Some(messages) = carried.remove(&key) {
                round["messages"] = Value::Array(messages);
            }
        }
    }
}

fn context_rounds_missing(state: &Value) -> bool {
    state
        .get("context")
        .and_then(|context| context.get("rounds"))
        .and_then(Value::as_array)
        .is_some_and(|rounds| {
            rounds
                .iter()
                .any(|round| context_round_key(round).is_some() && round.get("messages").is_none())
        })
}

fn install_context_messages(state: &mut Value, rounds: Vec<Value>) -> bool {
    let Some(targets) = state
        .get_mut("context")
        .and_then(|context| context.get_mut("rounds"))
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    let mut sources: BTreeMap<(u64, u64), Value> = rounds
        .into_iter()
        .filter_map(|mut round| {
            let key = context_round_key(&round)?;
            let messages = round.as_object_mut()?.remove("messages")?;
            Some((key, messages))
        })
        .collect();
    let mut changed = false;
    for target in targets {
        let Some(key) = context_round_key(target) else {
            continue;
        };
        if target.get("messages").is_some() {
            continue;
        }
        if let Some(messages) = sources.remove(&key) {
            target["messages"] = messages;
            changed = true;
        }
    }
    changed
}

fn fill_context_rounds(client: &BackendClient, state: &mut Value) -> Result<bool, BackendError> {
    let missing: Vec<(u64, u64)> = state
        .get("context")
        .and_then(|context| context.get("rounds"))
        .and_then(Value::as_array)
        .map_or_default(|rounds| {
            rounds
                .iter()
                .filter(|round| {
                    context_round_key(round).is_some() && round.get("messages").is_none()
                })
                .filter_map(context_round_key)
                .collect()
        });
    if missing.is_empty() {
        return Ok(false);
    }
    let rounds = if missing.len() == 1 {
        let (turn, round) = missing[0];
        let answer = client.context_round(turn, round)?;
        answer.get("round").cloned().into_iter().collect()
    } else {
        client
            .context_rounds()?
            .get("rounds")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    Ok(install_context_messages(state, rounds))
}

/// Per-event key handling context.
struct KeyArgs<'a> {
    client: &'a BackendClient,
    snapshot: &'a Value,
    buffer: &'a CellBuffer,
    style: &'a mut String,
    theme: &'a mut String,
    keymap: &'a Keymap,
    view: &'a mut ViewState,
    history: &'a mut Vec<String>,
    history_index: &'a mut Option<usize>,
    quit: &'a mut bool,
    catalogs: &'a mut UiCatalogs,
    clipboard_rx: &'a mut Option<ClipboardReceiver>,
    width: usize,
    height: usize,
}

fn handle_key(mut args: KeyArgs<'_>, key: KeyEvent) {
    let semantic = crate::input::classify(args.keymap, key.code, key.modifiers);
    if handle_key_clipboard(&mut args, key, semantic) {
        return;
    }
    if handle_key_overlay(&mut args, key, semantic) {
        return;
    }
    if handle_key_cancel_and_modals(&mut args, key) {
        return;
    }
    if handle_key_session_commands(&mut args, key, semantic) {
        return;
    }
    if handle_key_style_commands(&mut args, key) {
        return;
    }
    if handle_key_plugin_submit(&mut args, key, semantic) {
        return;
    }
    handle_key_editing(&mut args, key, semantic);
}

fn handle_key_clipboard(
    args: &mut KeyArgs<'_>,
    key: KeyEvent,
    semantic: Option<SemanticAction>,
) -> bool {
    let view = &mut *args.view;
    let buffer = args.buffer;
    let keymap = args.keymap;
    let clipboard_rx = &mut *args.clipboard_rx;
    let quit = &mut *args.quit;
    if semantic == Some(SemanticAction::Copy) {
        if let Some(selection) = view.selection {
            copy_selection(buffer, selection, view);
        } else if !copy_draft_selection(view) {
            view.notice = Some(String::from("Select text to copy"));
        }
        return true;
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C'))
    {
        if let Some(selection) = view.selection {
            copy_selection(buffer, selection, view);
            return true;
        }
        if copy_draft_selection(view) {
            return true;
        }
    }
    if keymap.quit.matches(key.code, key.modifiers) {
        *quit = true;
        return true;
    }
    if semantic == Some(SemanticAction::PasteText) {
        paste_plain_into_draft(view);
        return true;
    }
    if semantic == Some(SemanticAction::Paste) {
        if clipboard_rx.is_some() {
            view.notice = Some(String::from("Clipboard read already in progress"));
        } else {
            *clipboard_rx = Some(crate::clipboard::read_paste_async());
            view.notice = Some(String::from("Reading clipboard..."));
        }
        return true;
    }
    if keymap.cancel.matches(key.code, key.modifiers)
        && (view.selection.is_some() || view.draft_selection.is_some())
    {
        view.selection = None;
        view.draft_selection = None;
        return true;
    }
    false
}

fn handle_key_overlay(
    args: &mut KeyArgs<'_>,
    key: KeyEvent,
    semantic: Option<SemanticAction>,
) -> bool {
    let client = args.client;
    let snapshot = args.snapshot;
    let buffer = args.buffer;
    let keymap = args.keymap;
    let width = args.width;
    let height = args.height;
    let view = &mut *args.view;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let history = &mut *args.history;
    let history_index = &mut *args.history_index;
    let catalogs = &mut *args.catalogs;
    if view.kernel_popup.is_some() {
        if keymap.cancel.matches(key.code, key.modifiers)
            || key.code == KeyCode::Enter
            || key.code == KeyCode::Esc
        {
            view.kernel_popup = None;
            view.kernel_popup_title = None;
        }
        return true;
    }
    if view.picker.is_some() {
        handle_picker_key(client, key, snapshot, style, theme, view, catalogs);
        return true;
    }
    if view.theme_editor.is_some() {
        handle_theme_editor_key(key, style, theme, view, catalogs);
        return true;
    }
    if view.modal.is_some() {
        handle_modal_key(ModalKeyArgs {
            client,
            key,
            snapshot,
            width,
            height,
            style,
            theme,
            keymap,
            view,
            catalogs,
        });
        return true;
    }
    if let Some(query) = slash_menu_active(view)
        && handle_slash_key(
            ui_mutation(client, snapshot, style, theme, view, catalogs),
            history,
            history_index,
            key,
            &query,
        )
    {
        return true;
    }
    if let Some(target) = tab_shortcut(snapshot, keymap, key, view) {
        view.switch_target(&target);
        return true;
    }
    if let Some(action) = semantic
        && (view.selection.is_some() || view.draft.is_empty())
        && extend_selection_with_action(buffer, action, view)
    {
        return true;
    }
    if key.modifiers.contains(KeyModifiers::SHIFT)
        && (view.selection.is_some() || view.draft.is_empty())
        && extend_selection_with_key(buffer, key.code, key.modifiers, view)
    {
        return true;
    }
    if view.selection.is_some()
        && !key.modifiers.contains(KeyModifiers::SHIFT)
        && matches!(
            key.code,
            KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::PageUp
                | KeyCode::PageDown
        )
    {
        view.selection = None;
    }
    false
}

fn handle_key_cancel_and_modals(args: &mut KeyArgs<'_>, key: KeyEvent) -> bool {
    let client = args.client;
    let snapshot = args.snapshot;
    let buffer = args.buffer;
    let keymap = args.keymap;
    let view = &mut *args.view;
    if keymap.cancel.matches(key.code, key.modifiers) {
        if view.error.is_some() {
            view.error = None;
        } else if view.search.is_some() {
            view.search = None;
            view.search_selected = 0;
            view.scroll = 0;
        } else if !view.is_conversation() {
            view.switch_tab(Tab::Conversation);
        } else if matches!(status_of(snapshot), "streaming" | "permission")
            && !fault::active("swallow-cancel")
        {
            report_action(client, &json!({"type": "cancel"}), view);
        }
        return true;
    }
    // Direct alt shortcuts are checked before printable insertion.
    if key.modifiers.contains(KeyModifiers::ALT) {
        match key.code {
            KeyCode::Char('n') => {
                cycle_search(
                    buffer,
                    view,
                    SearchStep::from(key.modifiers.contains(KeyModifiers::SHIFT)),
                );
                return true;
            }
            KeyCode::Char('N') => {
                cycle_search(buffer, view, SearchStep::Previous);
                return true;
            }
            _ => {}
        }
    }
    if keymap.palette.matches(key.code, key.modifiers) {
        view.modal = Some(String::from("palette"));
        view.palette_query.clear();
        view.palette_selected = 0;
        return true;
    }
    if keymap.help.matches(key.code, key.modifiers) {
        view.modal = Some(String::from("help"));
        return true;
    }
    if keymap.artifact.matches(key.code, key.modifiers) {
        view.modal = Some(String::from("artifact"));
        return true;
    }
    if keymap.permission.matches(key.code, key.modifiers) {
        view.modal = Some(String::from("permission"));
        return true;
    }
    if keymap.plugin_control.matches(key.code, key.modifiers) {
        view.modal = Some(String::from("plugin_control"));
        return true;
    }
    if keymap.approve.matches(key.code, key.modifiers) {
        decide_permission(client, snapshot, "approve", view);
        return true;
    }
    if keymap.deny.matches(key.code, key.modifiers) {
        decide_permission(client, snapshot, "deny", view);
        return true;
    }
    if keymap.search.matches(key.code, key.modifiers) {
        if view.is_conversation() {
            view.search_query = view.search.clone().unwrap_or_default();
            view.modal = Some(String::from("search"));
        }
        return true;
    }
    false
}

fn handle_key_session_commands(
    args: &mut KeyArgs<'_>,
    key: KeyEvent,
    semantic: Option<SemanticAction>,
) -> bool {
    let client = args.client;
    let snapshot = args.snapshot;
    let keymap = args.keymap;
    let view = &mut *args.view;
    if semantic == Some(SemanticAction::JumpCurrent) {
        view.jump_to_current();
        return true;
    }
    if semantic == Some(SemanticAction::Queue) {
        toggle_queue_mode(view);
        return true;
    }
    if semantic == Some(SemanticAction::Rewind) {
        open_rewind_modal(client, view, RewindOutcome::Rewind, WorkspaceRestore::Keep);
        return true;
    }
    if semantic == Some(SemanticAction::UndoRewind) {
        if report_action(client, &json!({"type": "rewind_undo"}), view) {
            finish_rewind_view(view, RewindOutcome::Rewind, 0);
            view.notice = Some(String::from(
                "Conversation rewind undone; files and kernel state are unchanged",
            ));
        }
        return true;
    }
    if keymap.new_session.matches(key.code, key.modifiers) {
        let action = if fault::active("wrong-action") {
            json!({"type": "cancel"})
        } else {
            new_session_action(client)
        };
        if report_action(client, &action, view) {
            view.search = None;
            view.search_selected = 0;
            view.expanded_shows.clear();
            view.clear_cell_state();
        }
        return true;
    }
    if keymap.next_session.matches(key.code, key.modifiers) {
        switch_session(client, snapshot, 1, view);
        return true;
    }
    if keymap.prev_session.matches(key.code, key.modifiers) {
        switch_session(client, snapshot, -1, view);
        return true;
    }
    if keymap.toggle_sidebar.matches(key.code, key.modifiers) {
        view.display.sidebar_visible = !view.display.sidebar_visible;
        return true;
    }
    if keymap.expand_all.matches(key.code, key.modifiers) {
        toggle_all_cells(snapshot, view);
        return true;
    }
    false
}

fn handle_key_style_commands(args: &mut KeyArgs<'_>, key: KeyEvent) -> bool {
    let client = args.client;
    let snapshot = args.snapshot;
    let keymap = args.keymap;
    let view = &mut *args.view;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let catalogs = &mut *args.catalogs;
    if keymap.style_cycle.matches(key.code, key.modifiers) {
        cycle_style(client, snapshot, style, theme, catalogs, view);
        return true;
    }
    if keymap.theme_picker.matches(key.code, key.modifiers) {
        open_picker("theme", snapshot, style, theme, view, catalogs);
        return true;
    }
    if keymap.effort_picker.matches(key.code, key.modifiers) {
        open_picker("effort", snapshot, style, theme, view, catalogs);
        return true;
    }
    if keymap.model_picker.matches(key.code, key.modifiers) {
        open_picker("model", snapshot, style, theme, view, catalogs);
        return true;
    }
    if keymap.model_cycle.matches(key.code, key.modifiers) {
        cycle_model(client, snapshot, view);
        return true;
    }
    if keymap.agent_cycle.matches(key.code, key.modifiers) {
        cycle_agent(client, snapshot, view);
        return true;
    }
    if keymap.rename_session.matches(key.code, key.modifiers)
        || (key.code == KeyCode::Char('r')
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT))
    {
        open_rename_modal(snapshot, view);
        return true;
    }
    if keymap.delete_session.matches(key.code, key.modifiers) {
        view.modal = Some(String::from("confirm_delete"));
        return true;
    }
    if keymap.close_tab.matches(key.code, key.modifiers) {
        if let Some(id) = active_session_id(snapshot) {
            close_session_tab(client, snapshot, view, id);
        }
        return true;
    }
    false
}

fn handle_key_plugin_submit(
    args: &mut KeyArgs<'_>,
    key: KeyEvent,
    semantic: Option<SemanticAction>,
) -> bool {
    let client = args.client;
    let snapshot = args.snapshot;
    let keymap = args.keymap;
    let view = &mut *args.view;
    let width = args.width;
    let height = args.height;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let history = &mut *args.history;
    let history_index = &mut *args.history_index;
    let catalogs = &mut *args.catalogs;
    if !keymap.builtin_matches(key.code, key.modifiers)
        && let Some(target) = match_plugin_key(snapshot, keymap, key, view)
    {
        match target {
            PluginKeyTarget::Action(action_id) => {
                invoke_plugin_action(client, &action_id, snapshot, style, theme, view, catalogs);
            }
            PluginKeyTarget::Command(command_id) => {
                let _ = invoke_plugin_command(
                    client,
                    &command_id,
                    snapshot,
                    style,
                    theme,
                    view,
                    catalogs,
                );
            }
        }
        return true;
    }
    if !view.is_conversation() {
        let area = crate::render::content_area(&view.style_spec, view, width, height);
        let Some(resolved) = resolved_theme(view, theme, catalogs) else {
            return true;
        };
        if view.plugin_tab.is_some() {
            handle_plugin_tab_key(client, key, snapshot, view, area, &resolved);
        } else {
            handle_tab_key(client, key, snapshot, view, area, &resolved);
        }
        return true;
    }
    if semantic == Some(SemanticAction::SendNow) {
        if begin_send_now(client, snapshot, view) {
            let trimmed = view.draft.trim().to_owned();
            if !trimmed.is_empty() {
                record_history(history, history_index, trimmed);
            }
        }
        return true;
    }
    if key.code == KeyCode::Enter
        && (key.modifiers.contains(KeyModifiers::ALT)
            || key.modifiers.contains(KeyModifiers::SHIFT))
    {
        insert_into_draft_replacing_selection(view, "\n");
        *history_index = None;
        return true;
    }
    if keymap.submit.matches(key.code, key.modifiers) {
        submit(
            ui_mutation(client, snapshot, style, theme, view, catalogs),
            history,
            history_index,
        );
        return true;
    }
    false
}

fn apply_semantic_action(view: &mut ViewState, action: SemanticAction) {
    match action {
        SemanticAction::MoveCharLeft => {
            view.draft_selection = None;
            view.cursor = grapheme_cursor_left(&view.draft, view.cursor);
        }
        SemanticAction::MoveCharRight => {
            view.draft_selection = None;
            view.cursor = grapheme_cursor_right(&view.draft, view.cursor);
        }
        SemanticAction::MoveWordLeft => {
            view.draft_selection = None;
            view.cursor = word_left(&view.draft, view.cursor);
        }
        SemanticAction::MoveWordRight => {
            view.draft_selection = None;
            view.cursor = word_right(&view.draft, view.cursor);
        }
        SemanticAction::MoveLineStart => {
            view.draft_selection = None;
            if view.draft.is_empty() {
                if view.is_conversation() {
                    view.scroll_conversation(-100_000);
                } else {
                    view.scroll = 1000;
                }
            } else {
                view.cursor = line_start_index(&view.draft, view.cursor);
            }
        }
        SemanticAction::MoveLineEnd => {
            view.draft_selection = None;
            if view.draft.is_empty() {
                if view.is_conversation() {
                    view.jump_to_current();
                } else {
                    view.scroll = 0;
                }
            } else {
                view.cursor = line_end_index(&view.draft, view.cursor);
            }
        }
        SemanticAction::MoveDocumentStart => {
            view.draft_selection = None;
            view.cursor = 0;
        }
        SemanticAction::MoveDocumentEnd => {
            view.draft_selection = None;
            view.cursor = view.draft.chars().count();
        }
        SemanticAction::DeleteCharBack => {
            if !delete_draft_selection(view) {
                backspace(&mut view.draft, &mut view.cursor);
            }
        }
        SemanticAction::DeleteCharForward => {
            if !delete_draft_selection(view) {
                delete_at(&mut view.draft, view.cursor);
            }
        }
        SemanticAction::DeleteWordBack => {
            if !delete_draft_selection(view) {
                delete_word(&mut view.draft, &mut view.cursor);
            }
        }
        SemanticAction::DeleteWordForward if !delete_draft_selection(view) => {
            delete_word_forward(&mut view.draft, view.cursor);
        }
        _ => {}
    }
}

fn handle_key_editing(args: &mut KeyArgs<'_>, key: KeyEvent, semantic: Option<SemanticAction>) {
    let view = &mut *args.view;
    let history = &mut *args.history;
    let history_index = &mut *args.history_index;
    if let Some(action) = semantic {
        apply_semantic_action(view, action);
        if matches!(
            action,
            SemanticAction::DeleteCharBack
                | SemanticAction::DeleteCharForward
                | SemanticAction::DeleteWordBack
                | SemanticAction::DeleteWordForward
        ) {
            view.draft_selection = None;
            view.slash_selected = 0;
            if view.draft.is_empty() {
                view.input.slash_dismissed = false;
            }
        }
        if matches!(
            action,
            SemanticAction::MoveCharLeft
                | SemanticAction::MoveCharRight
                | SemanticAction::MoveWordLeft
                | SemanticAction::MoveWordRight
                | SemanticAction::MoveLineStart
                | SemanticAction::MoveLineEnd
                | SemanticAction::MoveDocumentStart
                | SemanticAction::MoveDocumentEnd
                | SemanticAction::DeleteCharBack
                | SemanticAction::DeleteCharForward
                | SemanticAction::DeleteWordBack
                | SemanticAction::DeleteWordForward
        ) {
            return;
        }
    }
    handle_key_code_fallback(view, history, history_index, key);
}

fn handle_key_code_fallback(
    view: &mut ViewState,
    history: &[String],
    history_index: &mut Option<usize>,
    key: KeyEvent,
) {
    match key.code {
        KeyCode::Up => {
            view.draft_selection = None;
            if view.draft.contains('\n') && move_cursor_vertical(&view.draft, &mut view.cursor, -1)
            {
                *history_index = None;
            } else {
                history_previous(view, history, history_index);
            }
        }
        KeyCode::Down => {
            view.draft_selection = None;
            if view.draft.contains('\n') && move_cursor_vertical(&view.draft, &mut view.cursor, 1) {
                *history_index = None;
            } else {
                history_next(view, history, history_index);
            }
        }
        KeyCode::PageUp => {
            if view.is_conversation() {
                view.scroll_conversation(-8);
            } else {
                view.scroll = view.scroll.saturating_add(8);
            }
        }
        KeyCode::PageDown => {
            if view.is_conversation() {
                view.scroll_conversation(8);
            } else {
                view.scroll = view.scroll.saturating_sub(8);
            }
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.draft.clear();
            view.cursor = 0;
            view.draft_selection = None;
            view.slash_selected = 0;
            view.input.slash_dismissed = false;
            *history_index = None;
        }
        KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            insert_into_draft_replacing_selection(view, "\n");
            *history_index = None;
        }
        KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.draft_selection = None;
            view.cursor = 0;
        }
        KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.draft_selection = None;
            view.cursor = view.draft.chars().count();
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT)
                && !ch.is_control() =>
        {
            let was_empty = view.draft.is_empty();
            insert_into_draft_replacing_selection(view, &ch.to_string());
            if was_empty {
                view.input.slash_dismissed = false;
            }
            view.slash_selected = 0;
            *history_index = None;
        }
        _ => {}
    }
}

fn active_strip_index(snapshot: &Value, view: &ViewState) -> usize {
    let active = view.active_target();
    strip_targets(snapshot)
        .iter()
        .position(|target| target == &active)
        .unwrap_or(0)
}

fn tab_shortcut(
    snapshot: &Value,
    keymap: &Keymap,
    key: KeyEvent,
    view: &ViewState,
) -> Option<TabTarget> {
    let bindings = [
        &keymap.tab_1,
        &keymap.tab_2,
        &keymap.tab_3,
        &keymap.tab_4,
        &keymap.tab_5,
        &keymap.tab_6,
        &keymap.tab_7,
        &keymap.tab_8,
        &keymap.tab_9,
    ];
    let targets = strip_targets(snapshot);
    for (index, binding) in bindings.iter().enumerate() {
        if binding.matches(key.code, key.modifiers) {
            let target = targets.get(index)?;
            if fault::active("wrong-tab") && target == &TabTarget::Core(Tab::Repl) {
                return Some(TabTarget::Core(Tab::System));
            }
            return Some(target.clone());
        }
    }
    let current = active_strip_index(snapshot, view);
    if keymap.next_tab.matches(key.code, key.modifiers) && !targets.is_empty() {
        return Some(targets[(current + 1) % targets.len()].clone());
    }
    if keymap.prev_tab.matches(key.code, key.modifiers) && !targets.is_empty() {
        return Some(targets[(current + targets.len() - 1) % targets.len()].clone());
    }
    None
}

fn array_len(snapshot: &Value, key: &str) -> usize {
    snapshot
        .get(key)
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

fn toggle_cell_by_key(snapshot: &Value, view: &mut ViewState, key: &str) {
    let default = crate::render::cell_states(snapshot)
        .into_iter()
        .find(|(cell_key, _)| cell_key == key)
        .map_or(CellDefault::Closed, |(_, default_open)| {
            CellDefault::from(default_open)
        });
    view.toggle_cell(key, default);
}

fn toggle_all_cells(snapshot: &Value, view: &mut ViewState) {
    let states = crate::render::cell_states(snapshot);
    if states.is_empty() {
        return;
    }
    let all_open = states
        .iter()
        .all(|(key, default_open)| view.cell_is_expanded(key, CellDefault::from(*default_open)));
    for (key, _default_open) in states {
        if all_open {
            view.expanded_cells.remove(&key);
            view.collapsed_cells.insert(key);
        } else {
            view.collapsed_cells.remove(&key);
            view.expanded_cells.insert(key);
        }
    }
}

fn toggle_latest_terminal_cell(snapshot: &Value, view: &mut ViewState) {
    let Some(terminals) = snapshot.get("terminals").and_then(Value::as_array) else {
        return;
    };
    if terminals.is_empty() {
        return;
    }
    let terminal = &terminals[view.repl_selected.min(terminals.len() - 1)];
    let terminal_id = terminal.get("id").and_then(Value::as_str).unwrap_or("main");
    let Some(events) = terminal.get("events").and_then(Value::as_array) else {
        return;
    };
    let mut latest_run: Option<String> = None;
    for event in events {
        let payload = event.get("payload").unwrap_or(&Value::Null);
        let run_id = payload
            .get("run_id")
            .and_then(Value::as_str)
            .or_else(|| event.get("run_id").and_then(Value::as_str));
        if let Some(run_id) = run_id {
            latest_run = Some(run_id.to_owned());
        }
    }
    let Some(run_id) = latest_run else {
        return;
    };
    let state = events
        .iter()
        .rev()
        .find_map(|event| {
            let payload = event.get("payload").unwrap_or(&Value::Null);
            (event.get("kind").and_then(Value::as_str) == Some("run_finished")
                && payload.get("run_id").and_then(Value::as_str) == Some(run_id.as_str()))
            .then(|| payload.get("run_state").and_then(Value::as_str))
            .flatten()
        })
        .unwrap_or("running");
    let key = crate::views::run_key(terminal_id, &run_id);
    view.toggle_cell(
        &key,
        CellDefault::from(state == "error" || state == "failed"),
    );
}

fn move_selection(selected: &mut usize, len: usize, delta: isize) {
    if len == 0 {
        *selected = 0;
        return;
    }
    let max = len - 1;
    let current = (*selected).min(max).cast_signed();
    *selected = (current + delta)
        .clamp(0, max.cast_signed())
        .cast_unsigned();
}

fn handle_tab_key(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    view: &mut ViewState,
    area: crate::paint::Rect,
    theme: &replen_ui::Theme,
) {
    match view.tab {
        Tab::Conversation => {}
        Tab::Repl => handle_repl_tab_key(client, key, snapshot, view, area, theme),
        Tab::System => handle_system_tab_key(key, snapshot, view, area, theme),
        Tab::Symbols => handle_symbols_tab_key(key, snapshot, view),
        Tab::Subagents => handle_subagents_tab_key(client, key, snapshot, view),
    }
}

fn handle_repl_tab_key(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    view: &mut ViewState,
    area: crate::paint::Rect,
    theme: &replen_ui::Theme,
) {
    let terminal_len = snapshot
        .get("terminals")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if terminal_len > 0 {
        handle_repl_terminal_key(client, key, snapshot, view, area, theme);
        return;
    }
    handle_repl_cell_key(client, key, snapshot, view, area, theme);
}

fn handle_repl_terminal_key(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    view: &mut ViewState,
    area: crate::paint::Rect,
    theme: &replen_ui::Theme,
) {
    let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT);
    let page = area.h.saturating_sub(6).max(3);
    let terminal_len = snapshot
        .get("terminals")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if terminal_len > 0 {
        let wrap_w = area.w.saturating_sub(4).max(16);
        match key.code {
            KeyCode::Up | KeyCode::Left | KeyCode::Char('[')
                if plain || key.code == KeyCode::Up || key.code == KeyCode::Left =>
            {
                move_selection(&mut view.repl_selected, terminal_len, -1);
                view.scroll =
                    crate::render::terminal_focus_line(snapshot, theme, wrap_w, view.repl_selected);
            }
            KeyCode::Down | KeyCode::Right | KeyCode::Char(']')
                if plain || key.code == KeyCode::Down || key.code == KeyCode::Right =>
            {
                move_selection(&mut view.repl_selected, terminal_len, 1);
                view.scroll =
                    crate::render::terminal_focus_line(snapshot, theme, wrap_w, view.repl_selected);
            }
            KeyCode::Home => {
                view.repl_selected = 0;
                view.scroll = crate::render::terminal_focus_line(snapshot, theme, wrap_w, 0);
            }
            KeyCode::End => {
                view.repl_selected = terminal_len.saturating_sub(1);
                view.scroll =
                    crate::render::terminal_focus_line(snapshot, theme, wrap_w, view.repl_selected);
            }
            KeyCode::PageUp => view.scroll = view.scroll.saturating_sub(page),
            KeyCode::PageDown => {
                let limit = crate::view_blocks::scroll_limit(snapshot, theme, view, area);
                view.scroll = view.scroll.saturating_add(page).min(limit);
            }
            KeyCode::Char('f') if plain => {
                open_rewind_modal(client, view, RewindOutcome::Fork, WorkspaceRestore::Keep);
            }
            KeyCode::Char('t') if plain => {
                view.detail.repl_raw = !view.detail.repl_raw;
            }
            KeyCode::Char('o') if plain => {
                toggle_latest_terminal_cell(snapshot, view);
            }
            _ => {}
        }
    }
}

fn handle_repl_cell_key(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    view: &mut ViewState,
    area: crate::paint::Rect,
    theme: &replen_ui::Theme,
) {
    let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT);
    let page = area.h.saturating_sub(6).max(3);
    let len = crate::views::repl_cells_len(snapshot);
    match key.code {
        KeyCode::Up | KeyCode::Char('[') if plain || key.code == KeyCode::Up => {
            move_selection(&mut view.repl_selected, len, -1);
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        KeyCode::Down | KeyCode::Char(']') if plain || key.code == KeyCode::Down => {
            move_selection(&mut view.repl_selected, len, 1);
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        KeyCode::PageUp => {
            view.scroll = view.scroll.saturating_sub(page);
        }
        KeyCode::PageDown => {
            let limit = crate::view_blocks::scroll_limit(snapshot, theme, view, area);
            view.scroll = view.scroll.saturating_add(page).min(limit);
        }
        KeyCode::Home => {
            view.repl_selected = 0;
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        KeyCode::End => {
            view.repl_selected = len.saturating_sub(1);
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        KeyCode::Enter => {
            let cells = crate::views::repl_cells(snapshot);
            let has_displays = cells
                .iter()
                .enumerate()
                .nth(view.repl_selected.min(cells.len().saturating_sub(1)))
                .is_some_and(|(index, cell)| {
                    let displays = cell
                        .get("displays")
                        .and_then(Value::as_array)
                        .is_some_and(|displays| !displays.is_empty());
                    if displays {
                        view.cell_overlay_key = Some(crate::views::cell_key(cell, index));
                        view.cell_overlay_scroll = 0;
                        view.modal = Some(String::from("cell"));
                    }
                    displays
                });
            if !has_displays {
                view.detail.repl_raw = !view.detail.repl_raw;
                view.scroll = 0;
            }
        }
        KeyCode::Char('t') if plain => {
            view.detail.repl_raw = !view.detail.repl_raw;
            view.scroll = 0;
        }
        KeyCode::Char('o') if plain => {
            let cells = crate::views::repl_cells(snapshot);
            if let Some((index, cell)) = cells
                .iter()
                .enumerate()
                .nth(view.repl_selected.min(cells.len().saturating_sub(1)))
            {
                let key = crate::views::cell_key(cell, index);
                let default_open = CellDefault::from(crate::views::cell_default_expanded(cell));
                view.toggle_cell(&key, default_open);
            }
        }
        KeyCode::Char('r') if plain => {
            let cells = crate::views::repl_cells(snapshot);
            if let Some(cell) = cells.get(view.repl_selected.min(cells.len().saturating_sub(1))) {
                let n = cell.get("n").and_then(Value::as_u64).unwrap_or(0);
                report_action(client, &json!({"type": "rerun", "cell": n}), view);
            }
        }
        _ => {}
    }
}

fn handle_system_tab_key(
    key: KeyEvent,
    snapshot: &Value,
    view: &mut ViewState,
    area: crate::paint::Rect,
    theme: &replen_ui::Theme,
) {
    let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT);
    let page = area.h.saturating_sub(6).max(3);
    let rounds = snapshot
        .get("context")
        .and_then(|context| context.get("rounds"))
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let round_len = rounds.len();
    let round = if round_len == 0 {
        None
    } else {
        Some(&rounds[view.context_selected.min(round_len - 1)])
    };
    let block_len = crate::view_blocks::system_prompt_blocks(snapshot, round).len();
    match key.code {
        KeyCode::Up => {
            move_selection(&mut view.context_block_selected, block_len, -1);
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        KeyCode::Down => {
            move_selection(&mut view.context_block_selected, block_len, 1);
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        KeyCode::Left => {
            move_selection(&mut view.context_selected, round_len, -1);
            view.context_block_selected = 0;
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        KeyCode::Right => {
            move_selection(&mut view.context_selected, round_len, 1);
            view.context_block_selected = 0;
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        KeyCode::Char('[') if plain => {
            move_selection(&mut view.context_selected, round_len, -1);
            view.context_block_selected = 0;
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        KeyCode::Char(']') if plain => {
            move_selection(&mut view.context_selected, round_len, 1);
            view.context_block_selected = 0;
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        KeyCode::PageUp => {
            view.scroll = view.scroll.saturating_sub(page);
        }
        KeyCode::PageDown => {
            let limit = crate::view_blocks::scroll_limit(snapshot, theme, view, area);
            view.scroll = view.scroll.saturating_add(page).min(limit);
        }
        KeyCode::Home => {
            view.context_selected = 0;
            view.context_block_selected = 0;
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        KeyCode::End => {
            view.context_selected = round_len.saturating_sub(1);
            view.context_block_selected = 0;
            view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
        }
        _ => {}
    }
}

fn handle_symbols_tab_key(key: KeyEvent, snapshot: &Value, view: &mut ViewState) {
    let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT);
    let terminals = crate::views::symbol_terminals(snapshot);
    let terminal_idx = view
        .symbols_terminal_selected
        .min(terminals.len().saturating_sub(1));
    let terminal = &terminals[terminal_idx];
    let symbols = crate::views::symbols_for_terminal(snapshot, terminal);
    let len = symbols.len();
    let selected_key = symbols
        .get(view.symbols_selected.min(len.saturating_sub(1)))
        .map(|symbol| crate::views::symbol_inspect_key(terminal, symbol));
    match key.code {
        KeyCode::Up => move_selection(&mut view.symbols_selected, len, -1),
        KeyCode::Down => move_selection(&mut view.symbols_selected, len, 1),
        KeyCode::Left => {
            move_selection(&mut view.symbols_terminal_selected, terminals.len(), -1);
            view.symbols_selected = 0;
        }
        KeyCode::Right => {
            move_selection(&mut view.symbols_terminal_selected, terminals.len(), 1);
            view.symbols_selected = 0;
        }
        KeyCode::Char('[') if plain => {
            move_selection(&mut view.symbols_terminal_selected, terminals.len(), -1);
            view.symbols_selected = 0;
        }
        KeyCode::Char(']') if plain => {
            move_selection(&mut view.symbols_terminal_selected, terminals.len(), 1);
            view.symbols_selected = 0;
        }
        KeyCode::PageUp => move_selection(&mut view.symbols_selected, len, -4),
        KeyCode::PageDown => move_selection(&mut view.symbols_selected, len, 4),
        KeyCode::Home => view.symbols_selected = 0,
        KeyCode::End => view.symbols_selected = len.saturating_sub(1),
        KeyCode::Enter => {
            if let Some(key) = selected_key {
                if view.expanded_symbols.contains(&key) {
                    view.expanded_symbols.remove(&key);
                } else {
                    view.expanded_symbols.insert(key);
                }
            }
        }
        KeyCode::Char('v') if plain => {
            if let Some(key) = selected_key {
                view.expanded_symbols.insert(key);
            }
        }
        KeyCode::Char('^') => {
            if let Some(key) = selected_key {
                view.expanded_symbols.remove(&key);
            }
        }
        _ => {}
    }
}

fn handle_subagents_tab_key(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    view: &mut ViewState,
) {
    let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT);
    let len = array_len(snapshot, "subagents");
    match key.code {
        KeyCode::Up => {
            move_selection(&mut view.subagents_selected, len, -1);
            view.detail.subagent_trace = false;
        }
        KeyCode::Down => {
            move_selection(&mut view.subagents_selected, len, 1);
            view.detail.subagent_trace = false;
        }
        KeyCode::PageUp => move_selection(&mut view.subagents_selected, len, -4),
        KeyCode::PageDown => move_selection(&mut view.subagents_selected, len, 4),
        KeyCode::Home => view.subagents_selected = 0,
        KeyCode::End => view.subagents_selected = len.saturating_sub(1),
        KeyCode::Enter => view.detail.subagent_trace = !view.detail.subagent_trace,
        KeyCode::Char('s') if plain => {
            if let Some(agent) = snapshot
                .get("subagents")
                .and_then(Value::as_array)
                .and_then(|items| items.get(view.subagents_selected))
                && agent
                    .get("status")
                    .and_then(Value::as_str)
                    .is_some_and(subagent_live)
                && let Some(id) = agent.get("id").and_then(Value::as_str)
                && !fault::active("swallow-stop")
            {
                report_action(client, &json!({"type": "stop_subagent", "id": id}), view);
            }
        }
        _ => {}
    }
}

fn handle_plugin_tab_key(
    _client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    view: &mut ViewState,
    area: crate::paint::Rect,
    _theme: &replen_ui::Theme,
) {
    let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT);
    let Some(id) = view.plugin_tab.clone() else {
        return;
    };
    let Some(tab) = plugin_tab_by_id(snapshot, &id) else {
        view.switch_tab(Tab::Conversation);
        return;
    };
    let page = area.h.saturating_sub(4).max(2);
    if let crate::tabs::PluginTabKind::Panel(panel) = &tab.kind {
        let items = panel
            .get("items")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') if plain => {
                move_selection(&mut view.plugin_selected, items, -1);
            }
            KeyCode::Down | KeyCode::Char('j') if plain => {
                move_selection(&mut view.plugin_selected, items, 1);
            }
            KeyCode::PageUp => {
                move_selection(&mut view.plugin_selected, items, -page.cast_signed());
            }
            KeyCode::PageDown => {
                move_selection(&mut view.plugin_selected, items, page.cast_signed());
            }
            KeyCode::Home | KeyCode::Char('g') if plain || key.code == KeyCode::Home => {
                view.plugin_selected = 0;
            }
            KeyCode::End => view.plugin_selected = items.saturating_sub(1),
            _ => {}
        }
    } else {
        let max_scroll = 10_000usize;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') if plain => {
                view.scroll = view.scroll.saturating_sub(1).min(max_scroll);
            }
            KeyCode::Down | KeyCode::Char('j') if plain => {
                view.scroll = view.scroll.saturating_add(1).min(max_scroll);
            }
            KeyCode::PageUp => {
                view.scroll = view.scroll.saturating_sub(page).min(max_scroll);
            }
            KeyCode::PageDown => {
                view.scroll = view.scroll.saturating_add(page).min(max_scroll);
            }
            KeyCode::Home | KeyCode::Char('g') if plain || key.code == KeyCode::Home => {
                view.scroll = 0;
            }
            KeyCode::End => view.scroll = max_scroll,
            _ => {}
        }
    }
}

/// Arguments for modal key handling.
struct ModalKeyArgs<'a> {
    client: &'a BackendClient,
    key: KeyEvent,
    snapshot: &'a Value,
    width: usize,
    height: usize,
    style: &'a mut String,
    theme: &'a mut String,
    keymap: &'a Keymap,
    view: &'a mut ViewState,
    catalogs: &'a mut UiCatalogs,
}

fn handle_modal_key(args: ModalKeyArgs<'_>) {
    let ModalKeyArgs {
        client,
        key,
        snapshot,
        width,
        height,
        style,
        theme,
        keymap,
        view,
        catalogs,
    } = args;
    let modal = view.modal.clone().unwrap_or_default();
    if handle_modal_cancel(keymap, key, &modal, view) {
        return;
    }
    if handle_modal_toggle_close(keymap, key, &modal, view) {
        return;
    }
    if let Some(panel_id) = modal.strip_prefix("panel:") {
        handle_modal_panel(snapshot, key, panel_id, view);
        return;
    }
    match modal.as_str() {
        "palette" => handle_modal_palette(client, key, snapshot, style, theme, view, catalogs),
        "cell" => handle_modal_cell_overlay(key, view),
        "session_search" => handle_modal_session_search(client, key, view),
        "search" => handle_modal_search(key, view),
        "rename" => handle_modal_rename(client, key, view),
        "confirm_delete" => handle_modal_confirm_delete(client, key, view),
        "attach_path" => handle_modal_attach_path(client, key, view),
        "attachments" => handle_modal_attachments(client, key, view),
        "attachment_preview" => handle_modal_attachment_preview(key, view),
        "message_actions" => handle_modal_message_actions(client, key, snapshot, view),
        "rewind" => handle_modal_rewind(key, snapshot, view),
        "confirm_rewind" => handle_modal_confirm_rewind(client, key, snapshot, view),
        "permission" => handle_modal_permission(client, key, snapshot, keymap, width, height, view),
        "connect_provider" => handle_modal_connect_provider(client, key, view),
        "sessions" => handle_modal_sessions(client, key, snapshot, view),
        "providers" => handle_modal_providers(client, key, view),
        "workspace_picker" => handle_modal_workspace_picker(client, key, snapshot, view),
        "new_session_path" => handle_modal_new_session_path(client, key, view),
        "plugin_control"
            if key.code == KeyCode::Char('r')
                && !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            handle_modal_plugin_control_reload(style, theme, view, catalogs);
        }
        _ => {}
    }
}

fn handle_modal_cancel(keymap: &Keymap, key: KeyEvent, modal: &str, view: &mut ViewState) -> bool {
    if keymap.cancel.matches(key.code, key.modifiers) {
        if modal == "sessions" {
            if view.flow.sessions_filter_mode {
                view.flow.sessions_filter_mode = false;
                view.sessions_delete_armed = None;
                view.sessions_delete_armed_at = None;
                return true;
            }
            if view.sessions_delete_armed.is_some() {
                view.sessions_delete_armed = None;
                view.sessions_delete_armed_at = None;
                return true;
            }
        }
        view.modal = None;
        view.connect_key.clear();
        view.input.connect_key_step = false;
        view.sessions_delete_armed = None;
        view.sessions_delete_armed_at = None;
        view.flow.sessions_filter_mode = false;
        return true;
    }
    false
}

fn handle_modal_toggle_close(
    keymap: &Keymap,
    key: KeyEvent,
    modal: &str,
    view: &mut ViewState,
) -> bool {
    if keymap.palette.matches(key.code, key.modifiers) && modal == "palette" {
        view.modal = None;
        return true;
    }
    if keymap.help.matches(key.code, key.modifiers) && modal == "help" {
        view.modal = None;
        return true;
    }
    if keymap.artifact.matches(key.code, key.modifiers) && modal == "artifact" {
        view.modal = None;
        return true;
    }
    if keymap.permission.matches(key.code, key.modifiers) && modal == "permission" {
        view.modal = None;
        return true;
    }
    if keymap.plugin_control.matches(key.code, key.modifiers) && modal == "plugin_control" {
        view.modal = None;
        return true;
    }
    false
}

fn handle_modal_panel(snapshot: &Value, key: KeyEvent, panel_id: &str, view: &mut ViewState) {
    let count = snapshot
        .get("plugin_control")
        .and_then(|control| control.get("sidebar"))
        .and_then(Value::as_array)
        .and_then(|panels| {
            panels
                .iter()
                .find(|panel| panel.get("id").and_then(Value::as_str) == Some(panel_id))
        })
        .and_then(|panel| panel.get("items"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => {
            view.panel_selected = view.panel_selected.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j') if count > 0 => {
            view.panel_selected = (view.panel_selected + 1).min(count - 1);
        }
        _ => {}
    }
}

fn handle_modal_palette(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    style: &mut String,
    theme: &mut String,
    view: &mut ViewState,
    catalogs: &mut UiCatalogs,
) {
    match key.code {
        KeyCode::Up => {
            let count = filtered_palette_for_view(snapshot, &view.palette_query, view).len();
            if count > 0 {
                view.palette_selected = view.palette_selected.saturating_sub(1).min(count - 1);
            }
        }
        KeyCode::Down => {
            let count = filtered_palette_for_view(snapshot, &view.palette_query, view).len();
            if count > 0 {
                view.palette_selected = (view.palette_selected + 1).min(count - 1);
            }
        }
        KeyCode::Enter => {
            let items = filtered_palette_for_view(snapshot, &view.palette_query, view);
            if let Some(item) = items
                .get(view.palette_selected.min(items.len().saturating_sub(1)))
                .cloned()
            {
                view.modal = None;
                execute_palette(client, &item.id, snapshot, style, theme, view, catalogs);
            }
        }
        KeyCode::Backspace => {
            view.palette_query.pop();
            view.palette_selected = 0;
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.palette_query.clear();
            view.palette_selected = 0;
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.palette_query.push(ch);
            view.palette_selected = 0;
        }
        _ => {}
    }
}

fn handle_modal_session_search(client: &BackendClient, key: KeyEvent, view: &mut ViewState) {
    match key.code {
        KeyCode::Enter => {
            let query = view.session_search_query.trim().to_owned();
            if !query.is_empty() {
                match client.action(&json!({"type": "session_search", "query": query})) {
                    Ok(value) => {
                        view.session_search_hits = value
                            .get("session_search_hits")
                            .and_then(Value::as_array)
                            .map_or_default(|items| {
                                items
                                    .iter()
                                    .map(|hit| {
                                        format!(
                                            "{} [{}] {}",
                                            hit.get("source_link")
                                                .and_then(Value::as_str)
                                                .unwrap_or(""),
                                            hit.get("kind").and_then(Value::as_str).unwrap_or(""),
                                            hit.get("snippet")
                                                .and_then(Value::as_str)
                                                .unwrap_or("")
                                        )
                                    })
                                    .collect()
                            });
                        view.error = None;
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
            }
        }
        KeyCode::Backspace => {
            view.session_search_query.pop();
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.session_search_query.clear();
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.session_search_query.push(ch);
        }
        _ => {}
    }
}

fn handle_modal_search(key: KeyEvent, view: &mut ViewState) {
    match key.code {
        KeyCode::Enter => {
            let query = view.search_query.trim().to_owned();
            if query.is_empty() {
                view.search = None;
            } else {
                view.search = Some(query);
            }
            view.search_selected = 0;
            view.scroll = 0;
            view.modal = None;
        }
        KeyCode::Backspace => {
            view.search_query.pop();
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.search_query.clear();
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.search_query.push(ch);
        }
        _ => {}
    }
}

fn handle_modal_rename(client: &BackendClient, key: KeyEvent, view: &mut ViewState) {
    match key.code {
        KeyCode::Enter => {
            let title = view.rename_draft.trim().to_owned();
            let mut action = json!({"type": "rename_session", "title": title});
            if let Some(target) = view.rename_target.clone() {
                action["session"] = json!(target);
            }
            if !title.is_empty() && report_action(client, &action, view) {
                view.modal = None;
                view.rename_target = None;
            }
        }
        KeyCode::Esc => {
            view.modal = None;
            view.rename_target = None;
        }
        KeyCode::Backspace => {
            view.rename_draft.pop();
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.rename_draft.clear();
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.rename_draft.push(ch);
        }
        _ => {}
    }
}

fn handle_modal_confirm_delete(client: &BackendClient, key: KeyEvent, view: &mut ViewState) {
    {
        if key.code == KeyCode::Enter
            && report_action(client, &json!({"type": "delete_session"}), view)
        {
            view.modal = None;
        }
    }
}

fn handle_modal_attach_path(client: &BackendClient, key: KeyEvent, view: &mut ViewState) {
    match key.code {
        KeyCode::Enter => {
            let path = view.attach_path_draft.trim().to_owned();
            if path.is_empty() {
                view.notice = Some(String::from("Enter a file path to attach"));
            } else {
                match read_attach_path(&path) {
                    Ok((name, bytes)) => {
                        if let Some((id, stored)) = upload_attachment(client, &bytes, &name, view) {
                            insert_text(
                                &mut view.draft,
                                &mut view.cursor,
                                &format!("@attachment:{id} ({stored}) "),
                            );
                            view.notice =
                                Some(format!("Attached {stored} · {} bytes", bytes.len()));
                            view.modal = None;
                        }
                    }
                    Err(error) => {
                        view.error = Some(error);
                    }
                }
            }
        }
        KeyCode::Backspace => {
            view.attach_path_draft.pop();
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.attach_path_draft.clear();
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.attach_path_draft.push(ch);
        }
        _ => {}
    }
}

fn handle_modal_attachments(client: &BackendClient, key: KeyEvent, view: &mut ViewState) {
    {
        let attachments = crate::render::draft_attachments(&view.draft);
        match key.code {
            KeyCode::Up => {
                view.attachment_selected = view.attachment_selected.saturating_sub(1);
            }
            KeyCode::Down => {
                if view.attachment_selected + 1 < attachments.len() {
                    view.attachment_selected += 1;
                }
            }
            KeyCode::Delete | KeyCode::Backspace => {
                let index = view
                    .attachment_selected
                    .min(attachments.len().saturating_sub(1));
                if remove_attachment_mention_at(&mut view.draft, index) {
                    view.attachment_selected = view
                        .attachment_selected
                        .min(attachments.len().saturating_sub(2));
                    view.cursor = view.cursor.min(view.draft.chars().count());
                    view.notice = Some(String::from("Removed attachment mention"));
                }
            }
            KeyCode::Enter => {
                if let Some((id, _)) = attachments.get(
                    view.attachment_selected
                        .min(attachments.len().saturating_sub(1)),
                ) {
                    match client.action(&json!({"type": "attachment_get", "id": id})) {
                        Ok(value) => {
                            let meta = value.get("attachment").cloned().unwrap_or(Value::Null);
                            let bytes = match value
                                .get("data")
                                .and_then(Value::as_str)
                                .map(crate::clipboard::base64_decode)
                            {
                                Some(Ok(bytes)) => bytes,
                                Some(Err(error)) => {
                                    view.notice =
                                        Some(format!("Attachment preview failed: {error}"));
                                    return;
                                }
                                None => Vec::new(),
                            };
                            view.attachment_preview =
                                crate::attachment_preview::preview_lines(&meta, &bytes);
                            let mime = meta
                                .get("mime")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned();
                            view.attachment_preview_image =
                                mime.starts_with("image/").then_some((mime, bytes));
                            view.attachment_metadata.insert(id.clone(), meta);
                            view.modal = Some(String::from("attachment_preview"));
                        }
                        Err(error) => {
                            view.notice = Some(format!("Attachment preview failed: {error}"));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn handle_modal_attachment_preview(key: KeyEvent, view: &mut ViewState) {
    {
        if matches!(key.code, KeyCode::Enter) {
            view.modal = Some(String::from("attachments"));
        }
    }
}

fn handle_modal_message_actions(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    view: &mut ViewState,
) {
    match key.code {
        KeyCode::Up => {
            view.message_actions_selected = view.message_actions_selected.saturating_sub(1);
        }
        KeyCode::Down => {
            view.message_actions_selected = (view.message_actions_selected + 1).min(3);
        }
        KeyCode::Enter => {
            activate_message_action(client, snapshot, view, view.message_actions_selected);
        }
        KeyCode::Esc => {
            view.modal = None;
            view.message_actions_index = None;
        }
        _ => {}
    }
}

fn handle_modal_rewind(key: KeyEvent, snapshot: &Value, view: &mut ViewState) {
    {
        let count = crate::render::rewind_targets(snapshot).len();
        match key.code {
            KeyCode::Up => view.rewind_selected = view.rewind_selected.saturating_sub(1),
            KeyCode::Down => {
                if view.rewind_selected + 1 < count {
                    view.rewind_selected += 1;
                }
            }
            KeyCode::Enter if count > 0 => {
                view.modal = Some(String::from("confirm_rewind"));
            }
            _ => {}
        }
    }
}

fn handle_modal_confirm_rewind(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    view: &mut ViewState,
) {
    {
        if key.code == KeyCode::Enter {
            let targets = crate::render::rewind_targets(snapshot);
            if let Some((index, _)) =
                targets.get(view.rewind_selected.min(targets.len().saturating_sub(1)))
            {
                let forked = view.flow.rewind_fork;
                let action = if forked {
                    rewind_fork_action(*index, view.rewind_revision.as_deref())
                } else {
                    rewind_action(
                        *index,
                        view.rewind_revision.as_deref(),
                        WorkspaceRestore::from(view.flow.rewind_restore_workspace),
                    )
                };
                if report_action(client, &action, view) {
                    finish_rewind_view(view, RewindOutcome::from(forked), *index);
                }
            } else {
                view.modal = None;
            }
        }
    }
}

fn handle_modal_permission(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    keymap: &Keymap,
    width: usize,
    height: usize,
    view: &mut ViewState,
) {
    {
        let pending_ask = crate::render::pending_operator_ask(snapshot).map(question_options);
        if let Some(options) = pending_ask {
            if keymap.deny.matches(key.code, key.modifiers) {
                send_ask_answer(client, snapshot, json!({"decline": true}), view);
                return;
            }
            match key.code {
                KeyCode::PageUp => {
                    scroll_question_modal(snapshot, view, width, height, ScrollDirection::Up);
                    return;
                }
                KeyCode::PageDown => {
                    scroll_question_modal(snapshot, view, width, height, ScrollDirection::Down);
                    return;
                }
                KeyCode::Home => {
                    view.ask_scroll = 0;
                    return;
                }
                KeyCode::End => {
                    if let Some(modal) =
                        crate::render::question_modal_view(snapshot, view, width, height)
                    {
                        view.ask_scroll = modal.max_start;
                    }
                    return;
                }
                _ => {}
            }
            if options.is_empty() {
                match key.code {
                    KeyCode::Enter => {
                        let text = view.ask_answer.trim().to_owned();
                        if !text.is_empty() {
                            send_ask_answer(client, snapshot, json!({"text": text}), view);
                        }
                    }
                    KeyCode::Backspace => {
                        view.ask_answer.pop();
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        view.ask_answer.clear();
                    }
                    KeyCode::Char(ch)
                        if !key.modifiers.contains(KeyModifiers::CONTROL)
                            && !key.modifiers.contains(KeyModifiers::ALT) =>
                    {
                        view.ask_answer.push(ch);
                    }
                    _ => {}
                }
            } else if keymap.approve.matches(key.code, key.modifiers) {
                let index = view.ask_selected.min(options.len() - 1);
                send_ask_answer(client, snapshot, json!({"index": index}), view);
            } else {
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        view.ask_selected = view.ask_selected.saturating_sub(1);
                        ensure_question_selection_visible(snapshot, view, width, height);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        view.ask_selected = (view.ask_selected + 1).min(options.len() - 1);
                        ensure_question_selection_visible(snapshot, view, width, height);
                    }
                    KeyCode::Enter => {
                        let index = view.ask_selected.min(options.len() - 1);
                        send_ask_answer(client, snapshot, json!({"index": index}), view);
                    }
                    KeyCode::Char(digit @ '1'..='9') => {
                        let index = usize::from(digit as u8 - b'1');
                        if index < options.len() {
                            send_ask_answer(client, snapshot, json!({"index": index}), view);
                        }
                    }
                    _ => {}
                }
            }
            return;
        }
        if crate::render::question_modal_view(snapshot, view, width, height).is_some() {
            return;
        }
        if keymap.approve.matches(key.code, key.modifiers) {
            decide_permission(client, snapshot, "approve", view);
        } else if keymap.deny.matches(key.code, key.modifiers) {
            decide_permission(client, snapshot, "deny", view);
        }
    }
}

fn handle_modal_connect_provider(client: &BackendClient, key: KeyEvent, view: &mut ViewState) {
    {
        if view.input.connect_key_step {
            match key.code {
                KeyCode::Enter => {
                    let provider = view.connect_provider.clone();
                    let key_value = view.connect_key.clone();
                    if provider.is_empty() || key_value.is_empty() {
                        view.error = Some(String::from("credential value must not be empty"));
                    } else {
                        let action = json!({
                            "type": "credential_set",
                            "provider": provider,
                            "value": key_value,
                        });
                        if report_action(client, &action, view) {
                            view.modal = None;
                            view.connect_key.clear();
                            view.input.connect_key_step = false;
                            view.connect_provider.clear();
                        }
                    }
                }
                KeyCode::Backspace => {
                    view.connect_key.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    view.connect_key.clear();
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    view.connect_key.push(ch);
                }
                _ => {}
            }
        } else {
            match key.code {
                KeyCode::Enter => {
                    let provider = view.connect_provider.trim().to_owned();
                    if provider.is_empty() {
                        view.error = Some(String::from("provider id must not be empty"));
                    } else {
                        view.connect_provider = provider;
                        view.input.connect_key_step = true;
                        view.error = None;
                    }
                }
                KeyCode::Backspace => {
                    view.connect_provider.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    view.connect_provider.clear();
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    view.connect_provider.push(ch);
                }
                _ => {}
            }
        }
    }
}

fn handle_modal_workspace_picker(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    view: &mut ViewState,
) {
    match key.code {
        KeyCode::Enter => {
            let typed = view.workspace_draft.trim().to_owned();
            let path = if typed.is_empty() {
                known_workspaces(snapshot)
                    .get(view.workspace_selected)
                    .cloned()
                    .unwrap_or_default()
            } else {
                typed
            };
            if path.is_empty() {
                view.error = Some(String::from("workspace path must not be empty"));
            } else if switch_workspace(client, view, &path) {
                view.modal = None;
            }
        }
        KeyCode::Up => {
            view.workspace_selected = view.workspace_selected.saturating_sub(1);
        }
        KeyCode::Down => {
            let count = known_workspaces(snapshot).len();
            if count > 0 {
                view.workspace_selected = (view.workspace_selected + 1).min(count - 1);
            }
        }
        KeyCode::Backspace => {
            view.workspace_draft.pop();
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.workspace_draft.clear();
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.workspace_draft.push(ch);
        }
        KeyCode::Esc => {
            view.modal = None;
        }
        _ => {}
    }
}

fn handle_modal_new_session_path(client: &BackendClient, key: KeyEvent, view: &mut ViewState) {
    match key.code {
        KeyCode::Enter => {
            let path = view.new_workspace_draft.trim().to_owned();
            if path.is_empty() {
                view.error = Some(String::from("workspace path must not be empty"));
            } else if report_action(
                client,
                &json!({"type": "new_session", "workspace": path}),
                view,
            ) {
                view.modal = None;
                view.expanded_shows.clear();
                view.clear_cell_state();
            }
        }
        KeyCode::Backspace => {
            view.new_workspace_draft.pop();
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.new_workspace_draft.clear();
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.new_workspace_draft.push(ch);
        }
        _ => {}
    }
}

fn handle_modal_plugin_control_reload(
    style: &mut String,
    theme: &str,
    view: &mut ViewState,
    catalogs: &mut UiCatalogs,
) {
    match catalogs.reload() {
        Ok(()) => {
            view.error = None;
            if catalogs.styles.get(style).is_none() {
                *style = catalogs.styles.next(style);
            }
            if let Ok(resolved) = catalogs.themes.get(theme) {
                view.theme_override = Some(resolved.clone());
            }
        }
        Err(error) => view.error = Some(format!("skin reload failed: {error}")),
    }
}

fn handle_modal_sessions(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    view: &mut ViewState,
) {
    let entries = session_entries(snapshot, &view.sessions_query);
    let selected_index = view
        .sessions_selected_id
        .as_ref()
        .and_then(|id| entries.iter().position(|entry| &entry.0 == id))
        .unwrap_or_else(|| view.sessions_selected.min(entries.len().saturating_sub(1)));
    view.sessions_selected = selected_index;
    if let Some((id, ..)) = entries.get(selected_index)
        && view.sessions_selected_id.as_deref() != Some(id.as_str())
    {
        view.sessions_selected_id = Some(id.clone());
    }
    if view.flow.sessions_filter_mode {
        handle_modal_sessions_filter(key, view);
    } else {
        handle_modal_sessions_list(client, key, &entries, selected_index, view);
    }
}

fn handle_modal_sessions_filter(key: KeyEvent, view: &mut ViewState) {
    match key.code {
        KeyCode::Enter => {
            view.flow.sessions_filter_mode = false;
            view.sessions_delete_armed = None;
            view.sessions_delete_armed_at = None;
        }
        KeyCode::Backspace => {
            view.sessions_query.pop();
            view.sessions_selected = 0;
            view.sessions_selected_id = None;
            view.sessions_delete_armed = None;
            view.sessions_delete_armed_at = None;
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.sessions_query.clear();
            view.sessions_selected = 0;
            view.sessions_selected_id = None;
            view.sessions_delete_armed = None;
            view.sessions_delete_armed_at = None;
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.sessions_query.push(ch);
            view.sessions_selected = 0;
            view.sessions_selected_id = None;
            view.sessions_delete_armed = None;
            view.sessions_delete_armed_at = None;
        }
        _ => {}
    }
}

fn handle_modal_sessions_list(
    client: &BackendClient,
    key: KeyEvent,
    entries: &[(String, String, String, u64)],
    selected_index: usize,
    view: &mut ViewState,
) {
    let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Char('/') if plain => {
            view.flow.sessions_filter_mode = true;
            view.sessions_delete_armed = None;
            view.sessions_delete_armed_at = None;
        }
        KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.flow.sessions_filter_mode = true;
            view.sessions_delete_armed = None;
            view.sessions_delete_armed_at = None;
        }
        KeyCode::Up => {
            if !entries.is_empty() {
                let next = if selected_index == 0 {
                    entries.len() - 1
                } else {
                    selected_index - 1
                };
                view.sessions_selected = next;
                view.sessions_selected_id = Some(entries[next].0.clone());
            }
            view.sessions_delete_armed = None;
            view.sessions_delete_armed_at = None;
        }
        KeyCode::Down => {
            if !entries.is_empty() {
                let next = (selected_index + 1) % entries.len();
                view.sessions_selected = next;
                view.sessions_selected_id = Some(entries[next].0.clone());
            }
            view.sessions_delete_armed = None;
            view.sessions_delete_armed_at = None;
        }
        KeyCode::Enter => {
            if let Some((id, ..)) = entries.get(selected_index)
                && report_action(
                    client,
                    &json!({"type": "select_session", "session": id}),
                    view,
                )
            {
                view.modal = None;
                view.expanded_shows.clear();
                view.clear_cell_state();
                view.sessions_query.clear();
                view.flow.sessions_filter_mode = false;
                view.sessions_selected_id = None;
                view.sessions_delete_armed = None;
                view.sessions_delete_armed_at = None;
            }
        }
        KeyCode::Char('n') if plain => {
            if report_action(client, &new_session_action(client), view) {
                view.modal = None;
                view.expanded_shows.clear();
                view.clear_cell_state();
                view.sessions_query.clear();
                view.flow.sessions_filter_mode = false;
                view.sessions_selected_id = None;
                view.sessions_delete_armed = None;
                view.sessions_delete_armed_at = None;
            }
        }
        KeyCode::Char('d') if plain => {
            handle_modal_sessions_delete(client, entries, selected_index, view);
        }
        _ => {
            view.sessions_delete_armed = None;
            view.sessions_delete_armed_at = None;
        }
    }
}

fn handle_modal_sessions_delete(
    client: &BackendClient,
    entries: &[(String, String, String, u64)],
    selected_index: usize,
    view: &mut ViewState,
) {
    if let Some((id, ..)) = entries.get(selected_index) {
        let now = Instant::now();
        let armed = view.sessions_delete_armed.as_deref() == Some(id.as_str())
            && view
                .sessions_delete_armed_at
                .is_some_and(|at| now.duration_since(at) <= Duration::from_millis(2000));
        if armed {
            let next_id = entries
                .get(selected_index + 1)
                .or_else(|| {
                    selected_index
                        .checked_sub(1)
                        .and_then(|previous| entries.get(previous))
                })
                .map(|entry| entry.0.clone());
            if report_action(
                client,
                &json!({"type": "delete_session", "session": id}),
                view,
            ) {
                view.sessions_selected = selected_index.min(entries.len().saturating_sub(2));
                view.sessions_selected_id = next_id;
            }
            view.sessions_delete_armed = None;
            view.sessions_delete_armed_at = None;
        } else {
            view.sessions_delete_armed = Some(id.clone());
            view.sessions_delete_armed_at = Some(now);
        }
    }
}
fn handle_modal_providers(client: &BackendClient, key: KeyEvent, view: &mut ViewState) {
    match view.provider_step {
        0 => handle_modal_providers_list(key, view),
        1 | 4 => handle_modal_providers_key(client, key, view),
        2 | 3 => handle_modal_providers_custom(key, view),
        5 => handle_modal_providers_models(client, key, view),
        _ => {}
    }
}

fn handle_modal_providers_list(key: KeyEvent, view: &mut ViewState) {
    let custom = view.provider_query.trim().to_lowercase().contains("custom")
        || view.provider_query.is_empty();
    let indexes = provider_index(&view.provider_query, IncludeCustom::from(custom));
    match key.code {
        KeyCode::Up => {
            if !indexes.is_empty() {
                view.provider_selected = if view.provider_selected == 0 {
                    indexes.len() - 1
                } else {
                    view.provider_selected - 1
                };
            }
        }
        KeyCode::Down => {
            if !indexes.is_empty() {
                view.provider_selected = (view.provider_selected + 1) % indexes.len();
            }
        }
        KeyCode::Enter => {
            if let Some(index) = indexes.get(view.provider_selected).copied() {
                if index == KNOWN_PROVIDERS.len() {
                    view.provider_step = 2;
                    view.provider_id.clear();
                    view.provider_base.clear();
                    view.provider_key.clear();
                    view.provider_query.clear();
                } else {
                    let provider = KNOWN_PROVIDERS[index];
                    provider.id.clone_into(&mut view.provider_id);
                    provider.base_url.clone_into(&mut view.provider_base);
                    view.provider_key.clear();
                    view.provider_models = provider
                        .models
                        .iter()
                        .map(|model| (*model).to_owned())
                        .collect();
                    view.provider_step = 1;
                    view.error = None;
                }
            }
        }
        KeyCode::Char('c')
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.provider_step = 2;
            view.provider_id.clear();
            view.provider_base.clear();
            view.provider_key.clear();
            view.provider_query.clear();
        }
        KeyCode::Backspace => {
            view.provider_query.pop();
            view.provider_selected = 0;
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.provider_query.clear();
            view.provider_selected = 0;
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.provider_query.push(ch);
            view.provider_selected = 0;
        }
        _ => {}
    }
}

fn handle_modal_providers_key(client: &BackendClient, key: KeyEvent, view: &mut ViewState) {
    match key.code {
        KeyCode::Enter => {
            let provider = view.provider_id.clone();
            let base = view.provider_base.clone();
            let key = view.provider_key.clone();
            if connect_provider_action(client, &provider, &base, &key, view) {
                view.modal = Some(String::from("providers"));
            }
        }
        KeyCode::Backspace => {
            view.provider_key.pop();
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.provider_key.clear();
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.provider_key.push(ch);
        }
        _ => {}
    }
}

fn handle_modal_providers_custom(key: KeyEvent, view: &mut ViewState) {
    match key.code {
        KeyCode::Enter => {
            if view.provider_step == 2 {
                if view.provider_id.trim().is_empty() {
                    view.error = Some(String::from("provider id must not be empty"));
                } else {
                    view.provider_step = 3;
                    if view.provider_base.is_empty() {
                        view.provider_base = String::from("https://");
                    }
                    view.error = None;
                }
            } else if view.provider_base.trim().is_empty()
                || view.provider_base.trim() == "https://"
            {
                view.error = Some(String::from("base URL must not be empty"));
            } else {
                view.provider_step = 4;
                view.provider_key.clear();
                view.error = None;
            }
        }
        KeyCode::Backspace => {
            if view.provider_step == 2 {
                view.provider_id.pop();
            } else {
                view.provider_base.pop();
            }
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            if view.provider_step == 2 {
                view.provider_id.clear();
            } else {
                view.provider_base.clear();
            }
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            if view.provider_step == 2 {
                view.provider_id.push(ch);
            } else {
                view.provider_base.push(ch);
            }
        }
        _ => {}
    }
}

fn handle_modal_providers_models(client: &BackendClient, key: KeyEvent, view: &mut ViewState) {
    match key.code {
        KeyCode::Up => {
            if !view.provider_models.is_empty() {
                view.provider_models_selected = if view.provider_models_selected == 0 {
                    view.provider_models.len() - 1
                } else {
                    view.provider_models_selected - 1
                };
            }
        }
        KeyCode::Down => {
            if !view.provider_models.is_empty() {
                view.provider_models_selected =
                    (view.provider_models_selected + 1) % view.provider_models.len();
            }
        }
        KeyCode::Enter => {
            if let Some(model) = view
                .provider_models
                .get(view.provider_models_selected)
                .cloned()
            {
                let _ = report_action(client, &json!({"type": "set_model", "model": model}), view);
                view.modal = None;
            }
        }
        _ => {}
    }
}

/// Per-click dispatch context.
struct ClickArgs<'a> {
    client: &'a BackendClient,
    x: usize,
    y: usize,
    snapshot: &'a Value,
    width: usize,
    height: usize,
    buffer: &'a CellBuffer,
    regions: &'a HitMap,
    style: &'a mut String,
    theme: &'a mut String,
    keymap: &'a Keymap,
    view: &'a mut ViewState,
    history: &'a mut Vec<String>,
    catalogs: &'a mut UiCatalogs,
}

fn handle_click(mut args: ClickArgs<'_>) {
    let _ = args.keymap;
    if handle_click_picker(&mut args) {
        return;
    }
    if handle_click_region(&mut args) {
        return;
    }
    if handle_click_modal(&mut args) {
        return;
    }
    handle_click_tokens(&mut args);
}

fn handle_click_picker(args: &mut ClickArgs<'_>) -> bool {
    let client = args.client;
    let snapshot = args.snapshot;
    let regions = args.regions;
    let x = args.x;
    let y = args.y;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let view = &mut *args.view;
    let catalogs = &mut *args.catalogs;
    if view.picker.is_some() {
        if let Some(region) = regions.hit(x, y)
            && let Some(index) = region
                .strip_prefix("picker:")
                .and_then(|v| v.parse::<usize>().ok())
        {
            let query_offset = usize::from(!view.picker_query.is_empty());
            let item_index = index.saturating_sub(query_offset);
            if item_index < view.picker_ids.len() {
                view.picker_selected = item_index;
                if view.picker.as_deref() == Some("theme") {
                    preview_selected_theme(view, catalogs);
                }
                select_picker(client, snapshot, style, theme, view, catalogs);
                return true;
            }
        }
        close_picker(theme, view, catalogs, PickerRevert::Revert);
        return true;
    }
    view.theme_editor.is_some()
}

fn handle_click_region(args: &mut ClickArgs<'_>) -> bool {
    let Some(region) = args.regions.hit(args.x, args.y) else {
        return false;
    };
    let region = region.to_owned();
    handle_click_region_navigation(args, &region)
        || handle_click_region_content(args, &region)
        || handle_click_region_composer(args, &region)
}

fn handle_click_region_navigation(args: &mut ClickArgs<'_>, region: &str) -> bool {
    let client = args.client;
    let snapshot = args.snapshot;
    let view = &mut *args.view;
    match region {
        "conversation.jump_current" => {
            view.jump_to_current();
            return true;
        }
        "workspace.path" => {
            view.modal = Some(String::from("new_session_path"));
            snapshot
                .get("workspace")
                .and_then(|workspace| workspace.get("path").or(Some(workspace)))
                .and_then(Value::as_str)
                .unwrap_or("")
                .clone_into(&mut view.new_workspace_draft);
            return true;
        }
        other if other.starts_with("session-close:") => {
            let id = other.trim_start_matches("session-close:").to_owned();
            close_session_tab(client, snapshot, view, id);
            return true;
        }
        "session:tab_prev" => {
            switch_session(client, snapshot, -1, view);
            return true;
        }
        "session:tab_next" => {
            switch_session(client, snapshot, 1, view);
            return true;
        }
        "session:new" => {
            if report_action(client, &new_session_action(client), view) {
                view.expanded_shows.clear();
                view.clear_cell_state();
            }
            return true;
        }
        other if other.starts_with("session:") => {
            let id = other.trim_start_matches("session:").to_owned();
            if report_action(
                client,
                &json!({"type": "select_session", "session": id}),
                view,
            ) {
                view.expanded_shows.clear();
                view.clear_cell_state();
            }
            return true;
        }
        other if other.starts_with("show:toggle:") => {
            toggle_show(view, other.trim_start_matches("show:toggle:"));
            return true;
        }
        other if other.starts_with("repl:terminal:") => {
            if let Ok(index) = other.trim_start_matches("repl:terminal:").parse::<usize>() {
                let count = snapshot
                    .get("terminals")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                if index < count {
                    view.switch_tab(Tab::Repl);
                    view.repl_selected = index;
                    view.scroll = 0;
                }
            }
            return true;
        }
        "cell:toggle_all" => {
            toggle_all_cells(snapshot, view);
            return true;
        }
        other if other.starts_with("cell:toggle:") => {
            toggle_cell_by_key(snapshot, view, other.trim_start_matches("cell:toggle:"));
            return true;
        }
        other if other.starts_with("cell:open:") => {
            view.cell_overlay_key = Some(other.trim_start_matches("cell:open:").to_owned());
            view.cell_overlay_scroll = 0;
            view.modal = Some(String::from("cell"));
            return true;
        }
        _ => {}
    }
    false
}

fn handle_click_region_content(args: &mut ClickArgs<'_>, region: &str) -> bool {
    let snapshot = args.snapshot;
    let width = args.width;
    let height = args.height;
    let theme = &mut *args.theme;
    let view = &mut *args.view;
    let catalogs = &mut *args.catalogs;
    match region {
        other if other.starts_with("context:block:") => {
            if let Ok(index) = other.trim_start_matches("context:block:").parse::<usize>() {
                view.context_block_selected = index;
                let resolved = view
                    .theme_override
                    .clone()
                    .or_else(|| catalogs.themes.get(theme.as_str()).ok().cloned());
                if let Some(resolved) = resolved {
                    let area = crate::render::content_area(&view.style_spec, view, width, height);
                    view.scroll =
                        crate::view_blocks::focus_selected_block(snapshot, &resolved, view, area);
                }
            }
            return true;
        }
        other if other.starts_with("symbols:terminal:") => {
            if let Ok(index) = other
                .trim_start_matches("symbols:terminal:")
                .parse::<usize>()
            {
                view.symbols_terminal_selected = index;
                view.symbols_selected = 0;
            }
            return true;
        }
        other if other.starts_with("symbols:row:") => {
            if let Ok(index) = other.trim_start_matches("symbols:row:").parse::<usize>() {
                view.symbols_selected = index;
            }
            return true;
        }
        other if other.starts_with("plugin:item:") => {
            if let Ok(index) = other.trim_start_matches("plugin:item:").parse::<usize>() {
                view.plugin_selected = index;
            }
            return true;
        }
        other if other.starts_with("panel:toggle:") => {
            let id = other.trim_start_matches("panel:toggle:").to_owned();
            if !view.collapsed_panels.remove(&id) {
                view.collapsed_panels.insert(id);
            }
            return true;
        }
        _ => {}
    }
    false
}

fn handle_click_region_composer(args: &mut ClickArgs<'_>, region: &str) -> bool {
    let client = args.client;
    let snapshot = args.snapshot;
    let x = args.x;
    let y = args.y;
    let width = args.width;
    let height = args.height;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let view = &mut *args.view;
    let history = &mut *args.history;
    let catalogs = &mut *args.catalogs;
    match region {
        other if other.starts_with("message:") => {
            if let Ok(index) = other.trim_start_matches("message:").parse::<usize>() {
                view.message_actions_index = Some(index);
                view.message_actions_selected = 0;
                view.modal = Some(String::from("message_actions"));
            }
            return true;
        }
        other if other.starts_with("queue:cancel:") => {
            let id = other.trim_start_matches("queue:cancel:").to_owned();
            if report_action(client, &json!({"type": "queue_cancel", "id": id}), view) {
                view.notice = Some(String::from("Queued prompt cancelled"));
            }
            return true;
        }
        other if other.starts_with("queue:edit:") => {
            let id = other.trim_start_matches("queue:edit:").to_owned();
            take_queued_prompt(client, view, Some(&id));
            return true;
        }
        "composer.model" => {
            open_picker("model", snapshot, style, theme, view, catalogs);
            return true;
        }
        "composer.effort" => {
            open_picker("effort", snapshot, style, theme, view, catalogs);
            return true;
        }
        "composer.agent" => {
            open_picker("agent", snapshot, style, theme, view, catalogs);
            return true;
        }
        "composer.delivery" => {
            toggle_queue_mode(view);
            return true;
        }
        "composer.send" => {
            let mut none = None;
            submit(
                ui_mutation(client, snapshot, style, theme, view, catalogs),
                history,
                &mut none,
            );
            return true;
        }
        "composer.input" => {
            if let Some(cursor) = composer_cursor_at(view, x, y, width, height) {
                view.cursor = cursor;
                view.draft_selection = Some((cursor, cursor));
                view.selection = None;
            }
            return true;
        }
        other if other.starts_with("tab:") => {
            if let Some(index) = other
                .strip_prefix("tab:")
                .and_then(|value| value.parse::<usize>().ok())
                && let Some(target) = strip_targets(snapshot).get(index).cloned()
            {
                view.switch_target(&target);
                return true;
            }
        }
        other if other.starts_with("question:option:") => {
            if let Some(index) = other
                .strip_prefix("question:option:")
                .and_then(|value| value.parse::<usize>().ok())
            {
                let _ = send_ask_answer(client, snapshot, json!({"index": index}), view);
            }
            return true;
        }
        _ => {}
    }
    false
}

fn handle_click_modal(args: &mut ClickArgs<'_>) -> bool {
    let client = args.client;
    let buffer = args.buffer;
    let x = args.x;
    let y = args.y;
    let width = args.width;
    let height = args.height;
    let snapshot = args.snapshot;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let view = &mut *args.view;
    let catalogs = &mut *args.catalogs;
    if let Some(modal) = view.modal.clone() {
        match modal.as_str() {
            "palette" => {
                let filtered = filtered_palette_for_view(snapshot, &view.palette_query, view);
                let selected = view.palette_selected.min(filtered.len().saturating_sub(1));
                let max_rows = height.saturating_sub(6).max(1);
                let rows = crate::render::palette_rows(&filtered, selected, max_rows);
                let lines_len = 1 + rows.len();
                let box_width = width.saturating_sub(4).min(96).max(30.min(width));
                let box_height = (lines_len + 4).min(height.saturating_sub(2));
                let box_x = width.saturating_sub(box_width) / 2;
                let box_y = height.saturating_sub(box_height) / 2;
                if x >= box_x + 2
                    && x < box_x + box_width.saturating_sub(2)
                    && y >= box_y + 2
                    && y < box_y + 1 + lines_len
                {
                    let row_index = y - (box_y + 2);
                    if let Some(crate::render::PaletteRow::Item(index)) = rows.get(row_index)
                        && let Some(item) = filtered.get(*index).cloned()
                    {
                        view.modal = None;
                        execute_palette(client, &item.id, snapshot, style, theme, view, catalogs);
                    }
                }
            }
            "permission" | "confirm_delete" => {
                if click_token(buffer, x, y, "[ Approve once ]")
                    || click_token(buffer, x, y, "[ Delete ]")
                {
                    if modal == "permission" {
                        decide_permission(client, snapshot, "once", view);
                    } else if report_action(client, &json!({"type": "delete_session"}), view) {
                        view.modal = None;
                    }
                } else if click_token(buffer, x, y, "[ Session ]") {
                    decide_permission(client, snapshot, "session", view);
                } else if click_token(buffer, x, y, "[ Workspace ]") {
                    decide_permission(client, snapshot, "workspace", view);
                } else if click_token(buffer, x, y, "[ Global ]") {
                    decide_permission(client, snapshot, "global", view);
                } else if click_token(buffer, x, y, "[ Deny ]") {
                    decide_permission(client, snapshot, "deny", view);
                }
            }
            "message_actions" => {
                if click_token(buffer, x, y, "[ Revert to here ]") {
                    activate_message_action(client, snapshot, view, 0);
                } else if click_token(buffer, x, y, "[ Fork from here ]") {
                    activate_message_action(client, snapshot, view, 1);
                } else if click_token(buffer, x, y, "[ Copy markdown ]") {
                    activate_message_action(client, snapshot, view, 2);
                } else if click_token(buffer, x, y, "[ Close ]") {
                    view.modal = None;
                    view.message_actions_index = None;
                }
            }
            _ => {}
        }
        return true;
    }
    false
}

fn handle_click_tokens(args: &mut ClickArgs<'_>) {
    let client = args.client;
    let buffer = args.buffer;
    let x = args.x;
    let y = args.y;
    let width = args.width;
    let snapshot = args.snapshot;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let view = &mut *args.view;
    let history = &mut *args.history;
    let catalogs = &mut *args.catalogs;
    if let Some(target) = tab_at_click(buffer, x, y, width, style, &view.style_spec, snapshot) {
        if view.active_target() != target {
            view.switch_target(&target);
        }
        return;
    }
    if click_token(buffer, x, y, "[ Raw file ]") || click_token(buffer, x, y, "[ Rendered ]") {
        view.detail.repl_raw = !view.detail.repl_raw;
        return;
    }
    if click_token(buffer, x, y, "[ Open trace ]") {
        view.detail.subagent_trace = !view.detail.subagent_trace;
        return;
    }
    if click_token(buffer, x, y, "[ Stop ]") {
        stop_selected_subagent(client, snapshot, view);
        return;
    }
    if click_token(buffer, x, y, "[ Approve once ]") {
        decide_permission(client, snapshot, "once", view);
        return;
    }
    if click_token(buffer, x, y, "[ Session ]") {
        decide_permission(client, snapshot, "session", view);
        return;
    }
    if click_token(buffer, x, y, "[ Workspace ]") {
        decide_permission(client, snapshot, "workspace", view);
        return;
    }
    if click_token(buffer, x, y, "[ Global ]") {
        decide_permission(client, snapshot, "global", view);
        return;
    }
    if click_token(buffer, x, y, "[ Deny ]") {
        decide_permission(client, snapshot, "deny", view);
        return;
    }
    if click_token(buffer, x, y, "[ Send ]") {
        let mut none = None;
        submit(
            ui_mutation(client, snapshot, style, theme, view, catalogs),
            history,
            &mut none,
        );
    }
}

fn tab_at_click(
    buffer: &CellBuffer,
    x: usize,
    y: usize,
    _width: usize,
    _style: &str,
    spec: &crate::style::StyleSpec,
    snapshot: &Value,
) -> Option<TabTarget> {
    let rail = spec.navigation == crate::style::Navigation::LeftRail
        && spec.tabs == crate::style::TabStyle::Rail
        && spec.sidebar.is_on();
    if rail {
        return None;
    }
    let tabs_y = match spec.header {
        crate::style::HeaderStyle::Editorial => 3,
        _ => 1,
    };
    if y != tabs_y {
        return None;
    }
    let row = buffer.row_text(y);
    let mut best: Option<(usize, TabTarget)> = None;
    for tab in crate::tabs::strip_tabs(snapshot) {
        let label = if spec.tabs == crate::style::TabStyle::Numbered {
            tab.upper.clone()
        } else {
            tab.label.clone()
        };
        if let Some(col) = row.find(&label) {
            let width_cols = unicode_width::UnicodeWidthStr::width(label.as_str());
            if x >= col
                && x < col + width_cols + 4
                && best.as_ref().is_none_or(|(best_col, _)| col >= *best_col)
            {
                best = Some((col, tab.target));
            }
        }
    }
    best.map(|(_, target)| target)
}

fn stop_selected_subagent(client: &BackendClient, snapshot: &Value, view: &mut ViewState) {
    if let Some(agent) = snapshot
        .get("subagents")
        .and_then(Value::as_array)
        .and_then(|items| items.get(view.subagents_selected.min(items.len().saturating_sub(1))))
        && agent
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(subagent_live)
        && let Some(id) = agent.get("id").and_then(Value::as_str)
    {
        report_action(client, &json!({"type": "stop_subagent", "id": id}), view);
    }
}

fn subagent_live(status: &str) -> bool {
    matches!(
        status,
        "running" | "queued" | "planning" | "acting" | "reviewing" | "waiting"
    )
}

fn click_token(buffer: &CellBuffer, x: usize, y: usize, token: &str) -> bool {
    let len = token.chars().count();
    buffer_token_positions(buffer, token)
        .into_iter()
        .any(|(col, row)| row == y && x >= col && x < col + len)
}

fn insert_text(draft: &mut String, cursor: &mut usize, text: &str) {
    let mut chars: Vec<char> = draft.chars().collect();
    let mut position = (*cursor).min(chars.len());
    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        chars.insert(position, ch);
        position += 1;
    }
    *draft = chars.into_iter().collect();
    *cursor = position;
}

fn draft_selection_bounds(view: &ViewState) -> Option<(usize, usize)> {
    let (anchor, focus) = view.draft_selection?;
    let len = view.draft.chars().count();
    let lo = anchor.min(focus).min(len);
    let hi = anchor.max(focus).min(len);
    (lo < hi).then_some((lo, hi))
}

fn draft_selection_text(view: &ViewState) -> Option<String> {
    let (lo, hi) = draft_selection_bounds(view)?;
    Some(
        view.draft
            .chars()
            .skip(lo)
            .take(hi - lo)
            .collect::<String>(),
    )
}

fn delete_draft_selection(view: &mut ViewState) -> bool {
    let Some((lo, hi)) = draft_selection_bounds(view) else {
        view.draft_selection = None;
        return false;
    };
    let mut chars: Vec<char> = view.draft.chars().collect();
    chars.drain(lo..hi);
    view.draft = chars.into_iter().collect();
    view.cursor = lo;
    view.draft_selection = None;
    true
}

fn insert_into_draft_replacing_selection(view: &mut ViewState, text: &str) {
    if !delete_draft_selection(view) {
        view.draft_selection = None;
    }
    insert_text(&mut view.draft, &mut view.cursor, text);
}

fn copy_draft_selection(view: &mut ViewState) -> bool {
    let Some(text) = draft_selection_text(view) else {
        return false;
    };
    copy_text_to_clipboard(&text, "Nothing selected to copy", view);
    true
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

fn byte_to_char(text: &str, byte: usize) -> usize {
    let byte = byte.min(text.len());
    let mut byte = byte;
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    text[..byte].chars().count()
}

/// Snap a draft char cursor to the nearest preceding grapheme boundary.
#[cfg(test)]
fn snap_cursor_to_grapheme(text: &str, cursor: usize) -> usize {
    byte_to_char(
        text,
        replen_ui::selection::snap_to_grapheme_boundary(text, char_to_byte(text, cursor)),
    )
}

fn grapheme_cursor_left(text: &str, cursor: usize) -> usize {
    byte_to_char(
        text,
        replen_ui::selection::grapheme_left(text, char_to_byte(text, cursor)),
    )
}

fn grapheme_cursor_right(text: &str, cursor: usize) -> usize {
    byte_to_char(
        text,
        replen_ui::selection::grapheme_right(text, char_to_byte(text, cursor)),
    )
}

fn backspace(draft: &mut String, cursor: &mut usize) {
    if *cursor == 0 {
        return;
    }
    let end = (*cursor).min(draft.chars().count());
    let start = grapheme_cursor_left(draft, end);
    let mut chars: Vec<char> = draft.chars().collect();
    chars.drain(start..end);
    *draft = chars.into_iter().collect();
    *cursor = start;
}

fn delete_at(draft: &mut String, cursor: usize) {
    let total = draft.chars().count();
    let start = cursor.min(total);
    let end = grapheme_cursor_right(draft, start);
    if end > start {
        let mut chars: Vec<char> = draft.chars().collect();
        chars.drain(start..end);
        *draft = chars.into_iter().collect();
    }
}

fn delete_word(draft: &mut String, cursor: &mut usize) {
    let mut chars: Vec<char> = draft.chars().collect();
    let mut position = (*cursor).min(chars.len());
    while position > 0 && chars[position - 1].is_whitespace() {
        chars.remove(position - 1);
        position -= 1;
    }
    while position > 0 && !chars[position - 1].is_whitespace() {
        chars.remove(position - 1);
        position -= 1;
    }
    *draft = chars.into_iter().collect();
    *cursor = position;
}

fn move_cursor_vertical(draft: &str, cursor: &mut usize, delta: isize) -> bool {
    let chars: Vec<char> = draft.chars().collect();
    let position = (*cursor).min(chars.len());
    let line_start = chars[..position]
        .iter()
        .rposition(|ch| *ch == '\n')
        .map_or(0, |index| index + 1);
    let line_end = chars[position..]
        .iter()
        .position(|ch| *ch == '\n')
        .map_or(chars.len(), |index| position + index);
    let column = position - line_start;
    let target = if delta < 0 {
        line_start.checked_sub(1).map(|previous_end| {
            let start = chars[..previous_end]
                .iter()
                .rposition(|ch| *ch == '\n')
                .map_or(0, |index| index + 1);
            (start, previous_end)
        })
    } else {
        (line_end < chars.len()).then(|| {
            let start = line_end + 1;
            let end = chars[start..]
                .iter()
                .position(|ch| *ch == '\n')
                .map_or(chars.len(), |index| start + index);
            (start, end)
        })
    };
    if let Some((start, end)) = target {
        let offset = column.min(end.saturating_sub(start));
        *cursor = start + offset;
        return true;
    }
    false
}

fn record_history(history: &mut Vec<String>, history_index: &mut Option<usize>, entry: String) {
    if history.len() >= HISTORY_CAP {
        history.remove(0);
    }
    history.push(entry);
    *history_index = None;
}

fn history_previous(view: &mut ViewState, history: &[String], history_index: &mut Option<usize>) {
    if history.is_empty() {
        return;
    }
    let next = history_index.map_or_else(|| history.len() - 1, |index| index.saturating_sub(1));
    *history_index = Some(next);
    view.draft.clone_from(&history[next]);
    view.cursor = view.draft.chars().count();
}

fn history_next(view: &mut ViewState, history: &[String], history_index: &mut Option<usize>) {
    let Some(index) = *history_index else {
        return;
    };
    if index + 1 < history.len() {
        *history_index = Some(index + 1);
        view.draft.clone_from(&history[index + 1]);
        view.cursor = view.draft.chars().count();
    } else {
        *history_index = None;
        view.draft.clear();
        view.cursor = 0;
    }
}

fn select_word_at(
    buffer: &CellBuffer,
    point: crate::render::TextPoint,
) -> (crate::render::TextPoint, crate::render::TextPoint) {
    let Some(row) = (point.y < buffer.height()).then(|| buffer.row_text(point.y)) else {
        return (point, point);
    };
    let chars: Vec<char> = row.chars().collect();
    if chars.is_empty() {
        return (point, point);
    }
    let x = point.x.min(chars.len() - 1);
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_' || is_combining_mark(ch);
    if !is_word(chars[x]) {
        return (point, point);
    }
    let mut start = x;
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = x;
    while end + 1 < chars.len() && is_word(chars[end + 1]) {
        end += 1;
    }
    (
        crate::render::TextPoint {
            x: start,
            y: point.y,
        },
        crate::render::TextPoint { x: end, y: point.y },
    )
}

fn is_combining_mark(ch: char) -> bool {
    matches!(
        u32::from(ch),
        0x0300..=0x036f
            | 0x1ab0..=0x1aff
            | 0x1dc0..=0x1dff
            | 0x20d0..=0x20ff
            | 0xfe20..=0xfe2f
    )
}

fn select_line_at(
    buffer: &CellBuffer,
    point: crate::render::TextPoint,
) -> (crate::render::TextPoint, crate::render::TextPoint) {
    let Some(row) = (point.y < buffer.height()).then(|| buffer.row_text(point.y)) else {
        return (point, point);
    };
    let last = row
        .chars()
        .collect::<Vec<_>>()
        .iter()
        .rposition(|ch| !ch.is_whitespace());
    let Some(last) = last else {
        return (point, point);
    };
    (
        crate::render::TextPoint { x: 0, y: point.y },
        crate::render::TextPoint {
            x: last,
            y: point.y,
        },
    )
}

fn select_block_at(
    buffer: &CellBuffer,
    point: crate::render::TextPoint,
) -> (crate::render::TextPoint, crate::render::TextPoint) {
    if point.y >= buffer.height() {
        return (point, point);
    }
    let non_empty = |y: usize| !buffer.row_text(y).trim().is_empty();
    if !non_empty(point.y) {
        return select_line_at(buffer, point);
    }
    let mut first = point.y;
    while first > 0 && non_empty(first - 1) {
        first -= 1;
    }
    let mut last_row = point.y;
    while last_row + 1 < buffer.height() && non_empty(last_row + 1) {
        last_row += 1;
    }
    let last = buffer
        .row_text(last_row)
        .chars()
        .collect::<Vec<_>>()
        .iter()
        .rposition(|ch| !ch.is_whitespace())
        .unwrap_or(0);
    (
        crate::render::TextPoint { x: 0, y: first },
        crate::render::TextPoint {
            x: last,
            y: last_row,
        },
    )
}

fn line_start_index(text: &str, cursor: usize) -> usize {
    byte_to_char(
        text,
        replen_ui::selection::line_start(text, char_to_byte(text, cursor)),
    )
}

fn line_end_index(text: &str, cursor: usize) -> usize {
    byte_to_char(
        text,
        replen_ui::selection::line_end(text, char_to_byte(text, cursor)),
    )
}

fn extend_selection_with_action(
    buffer: &CellBuffer,
    action: crate::input::SemanticAction,
    view: &mut ViewState,
) -> bool {
    use crate::input::SemanticAction;
    let (code, modifiers) = match action {
        SemanticAction::ExtendCharLeft => (KeyCode::Left, KeyModifiers::SHIFT),
        SemanticAction::ExtendCharRight => (KeyCode::Right, KeyModifiers::SHIFT),
        SemanticAction::ExtendWordLeft => {
            (KeyCode::Left, KeyModifiers::SHIFT | KeyModifiers::CONTROL)
        }
        SemanticAction::ExtendWordRight => {
            (KeyCode::Right, KeyModifiers::SHIFT | KeyModifiers::CONTROL)
        }
        SemanticAction::ExtendLineStart => (KeyCode::Home, KeyModifiers::SHIFT),
        SemanticAction::ExtendLineEnd => (KeyCode::End, KeyModifiers::SHIFT),
        SemanticAction::ExtendDocumentStart => {
            (KeyCode::Home, KeyModifiers::SHIFT | KeyModifiers::CONTROL)
        }
        SemanticAction::ExtendDocumentEnd => {
            (KeyCode::End, KeyModifiers::SHIFT | KeyModifiers::CONTROL)
        }
        _ => return false,
    };
    extend_selection_with_key(buffer, code, modifiers, view)
}

fn extend_selection_with_key(
    buffer: &CellBuffer,
    code: KeyCode,
    modifiers: KeyModifiers,
    view: &mut ViewState,
) -> bool {
    if buffer.width() == 0 || buffer.height() == 0 {
        return false;
    }
    let clip = view.selection_clip.get();
    let point = |x: usize, y: usize| {
        let raw = crate::render::TextPoint {
            x: x.min(buffer.width().saturating_sub(1)),
            y: y.min(buffer.height().saturating_sub(1)),
        };
        clip.map_or(raw, |clip| clip.clamp(raw))
    };
    let selection = view.selection.unwrap_or_else(|| {
        let start = point(0, buffer.height().saturating_sub(4));
        crate::render::TextSelection {
            anchor: start,
            focus: start,
        }
    });
    let mut focus = selection.focus;
    let word_mode =
        modifiers.contains(KeyModifiers::CONTROL) || modifiers.contains(KeyModifiers::ALT);
    let left = clip.map_or(0, |clip| clip.x);
    let right = clip.map_or_else(
        || buffer.width().saturating_sub(1),
        |clip| clip.x.saturating_add(clip.w).saturating_sub(1),
    );
    match code {
        KeyCode::Left if word_mode => {
            let row = buffer.row_text(focus.y);
            focus.x = word_left(&row, focus.x.min(row.chars().count()));
        }
        KeyCode::Right if word_mode => {
            let row = buffer.row_text(focus.y);
            focus.x = word_right(&row, focus.x.min(row.chars().count()));
        }
        KeyCode::Left => focus.x = focus.x.saturating_sub(1),
        KeyCode::Right => focus.x = focus.x.saturating_add(1),
        KeyCode::Up => focus.y = focus.y.saturating_sub(1),
        KeyCode::Down => focus.y = focus.y.saturating_add(1),
        KeyCode::PageUp => focus.y = focus.y.saturating_sub(10),
        KeyCode::PageDown => focus.y = focus.y.saturating_add(10),
        KeyCode::Home => focus.x = left,
        KeyCode::End => focus.x = right,
        _ => return false,
    }
    focus = point(focus.x, focus.y);
    view.selection = Some(crate::render::TextSelection {
        anchor: clip.map_or(selection.anchor, |clip| clip.clamp(selection.anchor)),
        focus,
    });
    view.suspend_auto_follow_for_selection();
    true
}

fn copy_selection(
    buffer: &CellBuffer,
    selection: crate::render::TextSelection,
    view: &mut ViewState,
) {
    let clip = view.selection_clip.get();
    let text = view
        .selected_markdown(selection)
        .filter(|markdown| !markdown.trim().is_empty())
        .unwrap_or_else(|| crate::render::selected_text_clipped(buffer, selection, clip));
    copy_text_to_clipboard(&text, "Nothing selected to copy", view);
}

fn copy_text_to_clipboard(raw: &str, empty_message: &str, view: &mut ViewState) {
    let text = crate::clipboard::sanitize_pasted(raw);
    if text.trim().is_empty() {
        view.notice = Some(empty_message.to_owned());
        return;
    }
    match crate::clipboard::copy(&text) {
        Ok(crate::clipboard::CopyMethod::Native) => {
            view.notice = Some(format!("Copied {} chars", text.chars().count()));
        }
        Ok(crate::clipboard::CopyMethod::Osc52) => {
            use std::io::Write;
            let sequence = crate::clipboard::osc52(&text);
            let mut stdout = std::io::stdout();
            let _ = stdout.write_all(sequence.as_bytes());
            let _ = stdout.flush();
            view.notice = Some(format!("Copied {} chars (OSC 52)", text.chars().count()));
        }
        Ok(crate::clipboard::CopyMethod::Kitty) => {
            use std::io::Write;
            let sequence = crate::clipboard::kitty_write("text/plain", text.as_bytes());
            let mut stdout = std::io::stdout();
            let _ = stdout.write_all(sequence.as_bytes());
            let _ = stdout.flush();
            view.notice = Some(format!(
                "Copied {} chars (Kitty OSC 5522)",
                text.chars().count()
            ));
        }
        Err(error) => {
            view.notice = Some(format!("Copy failed: {error}"));
        }
    }
}

fn last_assistant_source(snapshot: &Value) -> Option<String> {
    snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .and_then(|blocks| {
            blocks.iter().rev().find_map(|block| {
                if block.get("type").and_then(Value::as_str) == Some("say") {
                    block
                        .get("text")
                        .and_then(Value::as_str)
                        .filter(|text| !text.trim().is_empty())
                        .map(str::to_owned)
                } else {
                    None
                }
            })
        })
}

fn first_code_block(source: &str) -> Option<String> {
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        if line.trim_start().starts_with("```") {
            let mut code = String::new();
            for body in lines.by_ref() {
                if body.trim_start().starts_with("```") {
                    return (!code.trim().is_empty()).then_some(code.trim_end().to_owned());
                }
                code.push_str(body);
                code.push('\n');
            }
            return (!code.trim().is_empty()).then_some(code.trim_end().to_owned());
        }
    }
    None
}

fn word_left(text: &str, cursor: usize) -> usize {
    byte_to_char(
        text,
        replen_ui::selection::word_left(text, char_to_byte(text, cursor)),
    )
}

fn word_right(text: &str, cursor: usize) -> usize {
    byte_to_char(
        text,
        replen_ui::selection::word_right(text, char_to_byte(text, cursor)),
    )
}

fn delete_word_forward(text: &mut String, cursor: usize) {
    let start = cursor;
    let end = word_right(text, start);
    if end <= start {
        return;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut next: String = chars[..start].iter().collect();
    next.extend(chars[end..].iter());
    *text = next;
}

fn slot_image_bytes(
    client: &BackendClient,
    snapshot: &Value,
    source: &replen_ui::show_media::MediaSource,
    cache: &mut std::collections::HashMap<String, Vec<u8>>,
) -> Option<Vec<u8>> {
    let key = source.label();
    if let Some(bytes) = cache.get(&key) {
        return Some(bytes.clone());
    }
    let bytes = match source {
        replen_ui::show_media::MediaSource::Attachment(id) => {
            let value = client
                .action(&serde_json::json!({"type": "attachment_get", "id": id}))
                .ok()?;
            let data = value.get("data").and_then(Value::as_str)?;
            crate::clipboard::base64_decode(data).ok()?
        }
        replen_ui::show_media::MediaSource::Path(path) => {
            let root = snapshot
                .get("workspace")
                .and_then(|workspace| workspace.get("path"))
                .and_then(Value::as_str)?;
            std::fs::read(std::path::Path::new(root).join(path)).ok()?
        }
    };
    cache.insert(key, bytes.clone());
    Some(bytes)
}

/// Inputs to the terminal pixel graphics overlay pass.
struct GraphicsOverlay<'a> {
    client: &'a BackendClient,
    snapshot: &'a Value,
    view: &'a ViewState,
    width: usize,
    height: usize,
    cache: &'a mut std::collections::HashMap<String, Vec<u8>>,
    last_key: &'a mut String,
    active: &'a mut bool,
}

/// Draw the visible image slots (and an open attachment preview) through the
/// terminal's pixel protocol after the cell diff has been written.
fn sync_graphics_overlay(overlay: GraphicsOverlay<'_>) {
    use crate::image_protocol::{GraphicsProtocol, is_pixel};
    let GraphicsOverlay {
        client,
        snapshot,
        view,
        width,
        height,
        cache,
        last_key,
        active,
    } = overlay;
    let protocol = GraphicsProtocol::detect();
    if !is_pixel(protocol) {
        if *active && protocol == GraphicsProtocol::Kitty {
            let mut stdout = std::io::stdout();
            let _ = stdout.write_all(crate::image_protocol::kitty_delete(1).as_bytes());
            let _ = stdout.flush();
        }
        *active = false;
        last_key.clear();
        return;
    }
    if view.modal.as_deref() == Some("attachment_preview") {
        sync_attachment_preview(view, width, height, protocol, last_key, active);
        return;
    }
    let slots = view.graphics_slots.borrow().clone();
    if slots.is_empty() {
        if *active && protocol == GraphicsProtocol::Kitty {
            let mut stdout = std::io::stdout();
            let _ = stdout.write_all(b"\x1b_Ga=d,d=A,q=2\x1b\\");
            let _ = stdout.flush();
        }
        *active = false;
        last_key.clear();
        return;
    }
    let key = slots
        .iter()
        .map(|slot| {
            format!(
                "{}@{}:{}:{}x{}",
                slot.source.label(),
                slot.x,
                slot.y,
                slot.cols,
                slot.rows
            )
        })
        .collect::<Vec<_>>()
        .join("|");
    if key == *last_key && *active {
        return;
    }
    sync_slot_images(client, snapshot, view, protocol, cache, active);
    *last_key = key;
}

/// Draw the image preview branch of the attachment modal.
fn sync_attachment_preview(
    view: &ViewState,
    width: usize,
    height: usize,
    protocol: crate::image_protocol::GraphicsProtocol,
    last_key: &mut String,
    active: &mut bool,
) {
    use crate::image_protocol::GraphicsProtocol;
    let mut stdout = std::io::stdout();
    if protocol == GraphicsProtocol::Kitty {
        let _ = stdout.write_all(b"\x1b_Ga=d,d=A,q=2\x1b\\");
    }
    let Some((_mime, bytes)) = &view.attachment_preview_image else {
        let _ = stdout.flush();
        *active = false;
        last_key.clear();
        last_key.push_str("modal:none");
        return;
    };
    let box_width = width.min(72).saturating_sub(4).max(30);
    let box_height = (view.attachment_preview.len() + 4).min(height.saturating_sub(2));
    let box_x = width.saturating_sub(box_width) / 2;
    let box_y = height.saturating_sub(box_height) / 2;
    let bottom = box_y + box_height.saturating_sub(1);
    let preview_start = view
        .attachment_preview
        .iter()
        .position(|line| line.contains("Cell-safe ") && line.contains("preview ("))
        .map(|index| index + 1);
    let (grid_y, cols, rows) = preview_start.map_or_else(
        || {
            let grid_y = box_y.saturating_add(2);
            let cols = box_width.saturating_sub(4).max(1);
            let rows = bottom
                .saturating_sub(grid_y)
                .max(1)
                .min(crate::attachment_preview::PREVIEW_ROWS as usize);
            (grid_y, cols, rows)
        },
        |start| {
            let grid_y = box_y.saturating_add(1).saturating_add(start);
            let cols = box_width
                .saturating_sub(4)
                .min(crate::attachment_preview::PREVIEW_COLUMNS as usize)
                .max(1);
            let rows = bottom
                .saturating_sub(grid_y)
                .min(crate::attachment_preview::PREVIEW_ROWS as usize)
                .max(1);
            (grid_y, cols, rows)
        },
    );
    let cols_u32 = u32::try_from(cols).unwrap_or(1);
    let rows_u32 = u32::try_from(rows).unwrap_or(1);
    let sequence = match protocol {
        GraphicsProtocol::Kitty => crate::image_protocol::to_png(bytes)
            .map(|(_, _, png)| crate::image_protocol::kitty_png(1, cols_u32, rows_u32, &png)),
        GraphicsProtocol::Iterm2 => crate::image_protocol::to_png(bytes)
            .map(|(_, _, png)| crate::image_protocol::iterm2_png(cols_u32, rows_u32, &png)),
        GraphicsProtocol::Sixel => crate::image_protocol::to_rgba(bytes)
            .map(|(width, height, rgba)| crate::image_protocol::sixel_rgba(width, height, &rgba)),
        GraphicsProtocol::None | GraphicsProtocol::Halfblocks => None,
    };
    if let Some(sequence) = sequence {
        let _ = stdout.write_all(format!("\x1b[{};{}H", grid_y + 1, box_x + 3).as_bytes());
        let _ = stdout.write_all(sequence.as_bytes());
        let _ = stdout.flush();
        *active = true;
        last_key.clear();
        last_key.push_str("modal");
    } else {
        let _ = stdout.flush();
        *active = false;
        last_key.clear();
        last_key.push_str("modal:none");
    }
}

/// Draw all viewport graphics slots with the active terminal protocol.
fn sync_slot_images(
    client: &BackendClient,
    snapshot: &Value,
    view: &ViewState,
    protocol: crate::image_protocol::GraphicsProtocol,
    cache: &mut std::collections::HashMap<String, Vec<u8>>,
    active: &mut bool,
) {
    use crate::image_protocol::GraphicsProtocol;
    let slots = view.graphics_slots.borrow().clone();
    let mut stdout = std::io::stdout();
    if protocol == GraphicsProtocol::Kitty {
        let _ = stdout.write_all(b"\x1b_Ga=d,d=A,q=2\x1b\\");
    }
    let mut emitted = false;
    for (index, slot) in slots.iter().enumerate() {
        let Some(bytes) = slot_image_bytes(client, snapshot, &slot.source, cache) else {
            continue;
        };
        let sequence = match protocol {
            GraphicsProtocol::Kitty => crate::image_protocol::to_png(&bytes).map(|(_, _, png)| {
                crate::image_protocol::kitty_png(
                    u32::try_from(index + 1).unwrap_or(1),
                    u32::try_from(slot.cols).unwrap_or(1),
                    u32::try_from(slot.rows).unwrap_or(1),
                    &png,
                )
            }),
            GraphicsProtocol::Iterm2 => crate::image_protocol::to_png(&bytes).map(|(_, _, png)| {
                crate::image_protocol::iterm2_png(
                    u32::try_from(slot.cols).unwrap_or(1),
                    u32::try_from(slot.rows).unwrap_or(1),
                    &png,
                )
            }),
            GraphicsProtocol::Sixel => {
                crate::image_protocol::to_rgba(&bytes).map(|(width, height, rgba)| {
                    crate::image_protocol::sixel_rgba(width, height, &rgba)
                })
            }
            GraphicsProtocol::None | GraphicsProtocol::Halfblocks => None,
        };
        if let Some(sequence) = sequence {
            let _ = stdout.write_all(format!("\x1b[{};{}H", slot.y + 1, slot.x + 1).as_bytes());
            let _ = stdout.write_all(sequence.as_bytes());
            emitted = true;
        }
    }
    let _ = stdout.flush();
    *active = emitted;
}

fn read_attach_path(path: &str) -> Result<(String, Vec<u8>), String> {
    const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
    let path_obj = std::path::Path::new(path);
    let metadata = std::fs::metadata(path_obj).map_err(|error| format!("{path}: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("{path}: not a regular file"));
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(format!("{path}: exceeds the 25 MiB attachment limit"));
    }
    let name = path_obj
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("attachment")
        .to_owned();
    let bytes = std::fs::read(path_obj).map_err(|error| format!("{path}: {error}"))?;
    Ok((name, bytes))
}

fn apply_clipboard_paste(
    client: &BackendClient,
    result: Result<crate::clipboard::ClipboardPaste, String>,
    view: &mut ViewState,
) {
    use crate::clipboard::ClipboardPaste;
    let paste = match result {
        Ok(paste) => paste,
        Err(error) => {
            view.notice = Some(format!("Clipboard read failed: {error}"));
            return;
        }
    };
    match paste {
        ClipboardPaste::Media(media) => {
            if let Some((id, name)) = upload_attachment(
                client,
                &media.bytes,
                crate::clipboard::clipboard_media_name(media.mime),
                view,
            ) {
                insert_into_draft_replacing_selection(view, &format!("@attachment:{id} ({name}) "));
                view.notice = Some(format!(
                    "Attached {name} · {} · {} bytes",
                    media.mime,
                    media.bytes.len()
                ));
            }
        }
        ClipboardPaste::Files(paths) => {
            let files = local_offer_files(&paths);
            let mut attached = 0usize;
            for (name, bytes) in files {
                if let Some((id, stored)) = upload_attachment(client, &bytes, &name, view) {
                    insert_into_draft_replacing_selection(
                        view,
                        &format!("@attachment:{id} ({stored}) "),
                    );
                    attached += 1;
                }
            }
            if attached > 0 {
                view.notice = Some(format!("Attached {attached} file(s) from clipboard"));
            }
        }
        ClipboardPaste::Text(text) => {
            let clean = crate::clipboard::sanitize_pasted(&text);
            if let Some(mention) = crate::clipboard::file_mention(&clean) {
                insert_into_draft_replacing_selection(view, &mention);
                view.notice = Some(format!("Attached file mention {}", mention.trim()));
            } else {
                let count = clean.chars().count();
                insert_into_draft_replacing_selection(view, &clean);
                view.notice = Some(format!("Pasted {count} chars"));
            }
        }
        ClipboardPaste::Empty => {
            view.notice = Some(String::from("Clipboard has no text"));
        }
    }
}

fn paste_into_draft_with_client(client: &BackendClient, view: &mut ViewState) {
    if let Ok(Some(media)) = crate::clipboard::read_media()
        && let Some((id, name)) = upload_attachment(
            client,
            &media.bytes,
            crate::clipboard::clipboard_media_name(media.mime),
            view,
        )
    {
        insert_into_draft_replacing_selection(view, &format!("@attachment:{id} ({name}) "));
        view.notice = Some(format!(
            "Attached {name} · {} · {} bytes",
            media.mime,
            media.bytes.len()
        ));
        return;
    }
    match crate::clipboard::read_uri_list() {
        Ok(paths) if !paths.is_empty() => {
            let files = local_offer_files(&paths);
            let mut attached = 0usize;
            for (name, bytes) in files {
                if let Some((id, stored)) = upload_attachment(client, &bytes, &name, view) {
                    insert_into_draft_replacing_selection(
                        view,
                        &format!("@attachment:{id} ({stored}) "),
                    );
                    attached += 1;
                }
            }
            if attached > 0 {
                view.notice = Some(format!("Attached {attached} file(s) from clipboard"));
                return;
            }
        }
        Ok(_) => {}
        Err(error) => {
            view.notice = Some(format!("Clipboard file offer failed: {error}"));
            return;
        }
    }
    paste_into_draft(view);
}

/// Read local clipboard file offers, skipping missing files, directories and
/// files above the daemon attachment size ceiling.
fn local_offer_files(paths: &[String]) -> Vec<(String, Vec<u8>)> {
    const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
    paths
        .iter()
        .filter_map(|raw| {
            let path = std::path::Path::new(raw);
            let metadata = std::fs::metadata(path).ok()?;
            if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
                return None;
            }
            let name = path.file_name()?.to_string_lossy().into_owned();
            let bytes = std::fs::read(path).ok()?;
            Some((name, bytes))
        })
        .collect()
}

fn upload_attachment(
    client: &BackendClient,
    bytes: &[u8],
    name: &str,
    view: &mut ViewState,
) -> Option<(String, String)> {
    let encoded = crate::clipboard::base64_encode(bytes);
    match client.action(&serde_json::json!({
        "type": "attachment_put",
        "name": name,
        "data": encoded,
    })) {
        Ok(value) => {
            let id = value
                .get("attachment")
                .and_then(|attachment| attachment.get("id"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)?;
            let stored = value
                .get("attachment")
                .and_then(|attachment| attachment.get("name"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or(name)
                .to_owned();
            if let Some(meta) = value.get("attachment").cloned() {
                view.attachment_metadata.insert(id.clone(), meta);
            }
            Some((id, stored))
        }
        Err(error) => {
            view.notice = Some(format!("Attachment upload failed: {error}"));
            None
        }
    }
}

fn paste_into_draft(view: &mut ViewState) {
    match crate::clipboard::paste() {
        Ok(Some(text)) => {
            let clean = crate::clipboard::sanitize_pasted(&text);
            insert_into_draft_replacing_selection(view, &clean);
            view.notice = Some(format!("Pasted {} chars", clean.chars().count()));
        }
        Ok(None) => {
            view.notice = Some(String::from("Clipboard has no text"));
        }
        Err(error) => {
            view.notice = Some(format!("Paste failed: {error}"));
        }
    }
}

fn paste_plain_into_draft(view: &mut ViewState) {
    paste_into_draft(view);
}

fn attachment_mention_span(text: &str, start: usize) -> Option<(usize, usize)> {
    let after = text.get(start + "@attachment:".len()..)?;
    let id_len: usize = after
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .map(char::len_utf8)
        .sum();
    if id_len != 64 {
        return None;
    }
    let mut end = start + "@attachment:".len() + id_len;
    let tail = &text[end..];
    if let Some(rest) = tail.strip_prefix(" (")
        && let Some(close) = rest.find(')')
    {
        end += 2 + close + 1;
    }
    if text[end..].starts_with(' ') {
        end += 1;
    }
    Some((start, end))
}

fn attachment_mention_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut rest = text;
    let mut offset = 0;
    while let Some(start) = rest.find("@attachment:") {
        let absolute = offset + start;
        if let Some((from, to)) = attachment_mention_span(text, absolute) {
            spans.push((from, to));
            offset = to;
            rest = &text[to..];
        } else {
            offset = absolute + "@attachment:".len();
            rest = &text[offset..];
        }
    }
    spans
}

fn remove_attachment_mention_at(draft: &mut String, index: usize) -> bool {
    let Some((start, end)) = attachment_mention_spans(draft).get(index).copied() else {
        return false;
    };
    draft.replace_range(start..end, "");
    true
}

fn remove_last_attachment_mention(draft: &mut String) -> bool {
    let Some(start) = draft.rfind("@attachment:") else {
        return false;
    };
    let Some((start, end)) = attachment_mention_span(draft, start) else {
        return false;
    };
    draft.replace_range(start..end, "");
    true
}

fn clear_attachment_mentions(draft: &mut String) -> bool {
    let mut changed = false;
    while remove_last_attachment_mention(draft) {
        changed = true;
    }
    changed
}

/// Move one queued prompt back into the composer for editing.
fn take_queued_prompt(client: &BackendClient, view: &mut ViewState, id: Option<&str>) {
    let mut action = json!({"type": "queue_take"});
    if let Some(id) = id {
        action["id"] = json!(id);
    }
    match client.action(&action) {
        Ok(value) => {
            if let Some(text) = value
                .get("taken")
                .and_then(|taken| taken.get("text"))
                .and_then(Value::as_str)
            {
                text.clone_into(&mut view.draft);
                view.cursor = view.draft.chars().count();
                view.error = None;
                view.notice = Some(String::from(
                    "Queued prompt moved to the composer; edit it and press Enter to send",
                ));
            } else {
                view.error = Some(String::from("no queued prompt to edit"));
            }
        }
        Err(error) => view.error = Some(error.to_string()),
    }
}

fn toggle_queue_mode(view: &mut ViewState) {
    view.queue_next_round = !view.queue_next_round;
    view.notice = Some(format!(
        "Queued prompts will be delivered: {}",
        if view.queue_next_round {
            "next model round"
        } else {
            "next turn"
        }
    ));
}

fn finish_rewind_view(view: &mut ViewState, forked: RewindOutcome, index: usize) {
    view.modal = None;
    view.rewind_revision = None;
    view.flow.rewind_fork = false;
    let restore_workspace = view.flow.rewind_restore_workspace;
    view.flow.rewind_restore_workspace = false;
    view.jump_to_current();
    view.selection = None;
    view.notice = Some(if forked.is_fork() {
        format!("Forked session at message {index}")
    } else if restore_workspace {
        format!(
            "Conversation rewound to message {index}; workspace restored from Git checkpoint (captured tracked/untracked files; later untracked files and external-command effects are not undone)"
        )
    } else {
        String::from("Conversation rewound; files and kernel state are unchanged")
    });
}

fn activate_message_action(
    client: &BackendClient,
    snapshot: &Value,
    view: &mut ViewState,
    option: usize,
) {
    let Some(target_index) = view.message_actions_index else {
        view.modal = None;
        return;
    };
    match option {
        0 | 1 => {
            let fork = option == 1;
            let targets = crate::render::rewind_targets(snapshot);
            let Some(position) = targets.iter().position(|(index, _)| *index == target_index)
            else {
                view.error = Some(String::from("this message is not a safe rewind boundary"));
                view.modal = None;
                return;
            };
            view.rewind_selected = position;
            view.flow.rewind_fork = fork;
            view.flow.rewind_restore_workspace = false;
            view.rewind_revision = client
                .action(&json!({"type": "rewind_revision"}))
                .ok()
                .and_then(|value| {
                    value
                        .get("revision")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                });
            view.modal = Some(String::from("confirm_rewind"));
        }
        2 => {
            let block = crate::transcript_window::block_at_index(snapshot, target_index);
            let text = block
                .and_then(|block| {
                    block
                        .get("text")
                        .or_else(|| block.get("summary"))
                        .or_else(|| block.get("prose"))
                })
                .and_then(Value::as_str)
                .unwrap_or("");
            copy_text_to_clipboard(text, "That message has no text to copy", view);
            view.modal = None;
            view.message_actions_index = None;
        }
        _ => {
            view.modal = None;
            view.message_actions_index = None;
        }
    }
}

fn open_rewind_modal(
    client: &BackendClient,
    view: &mut ViewState,
    fork: RewindOutcome,
    restore_workspace: WorkspaceRestore,
) {
    view.rewind_selected = 0;
    view.flow.rewind_fork = fork.is_fork();
    view.flow.rewind_restore_workspace = restore_workspace.is_restore() && !fork.is_fork();
    view.rewind_revision = client
        .action(&json!({"type": "rewind_revision"}))
        .ok()
        .and_then(|value| {
            value
                .get("revision")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    view.modal = Some(String::from("rewind"));
}

fn rewind_fork_action(index: usize, expected_revision: Option<&str>) -> Value {
    let mut action = json!({"type": "rewind_fork", "index": index});
    if let Some(revision) = expected_revision {
        action["expected_revision"] = json!(revision);
    }
    action
}

fn rewind_action(
    index: usize,
    expected_revision: Option<&str>,
    restore_workspace: WorkspaceRestore,
) -> Value {
    let mut action = json!({"type": "rewind", "index": index});
    if let Some(revision) = expected_revision {
        action["expected_revision"] = json!(revision);
    }
    if restore_workspace.is_restore() {
        action["restore_workspace"] = json!(true);
    }
    action
}

fn submit_action(text: &str, next_round: SubmitMode) -> Value {
    json!({
        "type": "submit",
        "text": text,
        "mode": if next_round.is_next_round() { "next_round" } else { "queue" },
    })
}

fn take_ready_send_now(view: &mut ViewState, status: &str) -> Option<String> {
    if matches!(status, "streaming" | "permission") {
        return None;
    }
    view.pending_send_now.take()
}

fn begin_send_now(client: &BackendClient, snapshot: &Value, view: &mut ViewState) -> bool {
    let trimmed = view.draft.trim().to_owned();
    if trimmed.is_empty() {
        view.error = Some(String::from("draft is empty"));
        return false;
    }
    if matches!(status_of(snapshot), "streaming" | "permission") {
        if report_action(client, &json!({"type": "cancel"}), view) {
            view.pending_send_now = Some(trimmed);
            view.draft.clear();
            view.cursor = 0;
            view.draft_selection = None;
            view.notice = Some(String::from(
                "Stopping the active run; the draft will be sent when it settles",
            ));
            return true;
        }
        return false;
    }
    if report_action(client, &submit_action(&trimmed, SubmitMode::Queue), view) {
        view.draft.clear();
        view.cursor = 0;
        view.draft_selection = None;
        view.jump_to_current();
        view.search = None;
        view.search_selected = 0;
        view.notice = Some(String::from("Sent now"));
        return true;
    }
    false
}

#[cfg(test)]
fn composer_click_position(
    view: &ViewState,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
) -> Option<(String, usize)> {
    composer_cursor_at(view, x, y, width, height).map(|cursor| (view.draft.clone(), cursor))
}

fn composer_cursor_at(
    view: &ViewState,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
) -> Option<usize> {
    crate::render::composer_cursor_at(view, x, y, width, height, CursorClamp::Unclamped)
}

fn slash_menu_active(view: &ViewState) -> Option<String> {
    if view.modal.is_some()
        || view.picker.is_some()
        || view.theme_editor.is_some()
        || view.input.slash_dismissed
        || !view.is_conversation()
    {
        return None;
    }
    replen_ui::slash::menu_query(&view.draft).map(str::to_owned)
}

fn accept_slash_submission(
    view: &mut ViewState,
    history: &mut Vec<String>,
    history_index: &mut Option<usize>,
    trimmed: String,
) {
    record_history(history, history_index, trimmed);
    view.draft.clear();
    view.cursor = 0;
    view.draft_selection = None;
    view.scroll = 0;
    view.search = None;
    view.slash_selected = 0;
    view.input.slash_dismissed = false;
}

/// Shared mutable backend/UI arguments for command and palette actions.
struct UiMutation<'a> {
    client: &'a BackendClient,
    snapshot: &'a Value,
    style: &'a mut String,
    theme: &'a mut String,
    view: &'a mut ViewState,
    catalogs: &'a mut UiCatalogs,
}

const fn ui_mutation<'a>(
    client: &'a BackendClient,
    snapshot: &'a Value,
    style: &'a mut String,
    theme: &'a mut String,
    view: &'a mut ViewState,
    catalogs: &'a mut UiCatalogs,
) -> UiMutation<'a> {
    UiMutation {
        client,
        snapshot,
        style,
        theme,
        view,
        catalogs,
    }
}

fn run_slash_command(ui: UiMutation<'_>, token: &str, args: &str) -> bool {
    let UiMutation {
        client,
        snapshot,
        style,
        theme,
        view,
        catalogs,
    } = ui;
    if let Some(command) =
        replen_ui::slash::find_builtin(replen_ui::slash::SlashSurface::Tui, token)
    {
        match command.action {
            "workspace_open" => {
                let path = args.trim();
                if path.is_empty() {
                    view.modal = Some(String::from("workspace_picker"));
                    view.workspace_draft.clear();
                    view.workspace_selected = 0;
                    return true;
                }
                return switch_workspace(client, view, path);
            }
            "harness_pause" => {
                if report_action(client, &json!({"type": "harness_pause"}), view) {
                    view.notice = Some(String::from("Harness paused; resume with /resume"));
                    return true;
                }
                return false;
            }
            "harness_resume" => {
                if report_action(client, &json!({"type": "harness_resume"}), view) {
                    view.notice = Some(String::from("Harness resumed"));
                    return true;
                }
                return false;
            }
            "goal" => {
                let args = args.trim().to_owned();
                let action = json!({
                    "type": "plugin_action",
                    "id": "replen-goal.command",
                    "context": {"args": args},
                });
                return report_action(client, &action, view);
            }
            "queue_toggle_mode" => {
                toggle_queue_mode(view);
                return true;
            }
            action => {
                execute_palette(client, action, snapshot, style, theme, view, catalogs);
                return true;
            }
        }
    }
    if let Some((command_id, _description)) = replen_ui::slash::find_plugin(snapshot, token) {
        return invoke_plugin_command_args(
            ui_mutation(client, snapshot, style, theme, view, catalogs),
            &command_id,
            args,
        );
    }
    false
}

fn handle_slash_key(
    ui: UiMutation<'_>,
    history: &mut Vec<String>,
    history_index: &mut Option<usize>,
    key: KeyEvent,
    query: &str,
) -> bool {
    let UiMutation {
        client,
        snapshot,
        style,
        theme,
        view,
        catalogs,
    } = ui;
    let entries =
        replen_ui::slash::menu_entries(snapshot, replen_ui::slash::SlashSurface::Tui, query);
    match key.code {
        KeyCode::Esc => {
            view.input.slash_dismissed = true;
            true
        }
        KeyCode::Up => {
            if !entries.is_empty() {
                let last = entries.len().saturating_sub(1);
                view.slash_selected = view.slash_selected.saturating_sub(1).min(last);
            }
            true
        }
        KeyCode::Down => {
            if !entries.is_empty() {
                view.slash_selected = (view.slash_selected + 1).min(entries.len() - 1);
            }
            true
        }
        KeyCode::Tab => {
            if let Some(entry) =
                entries.get(view.slash_selected.min(entries.len().saturating_sub(1)))
            {
                view.draft = format!("{} ", entry.name);
                view.cursor = view.draft.chars().count();
                view.slash_selected = 0;
                view.input.slash_dismissed = true;
            }
            true
        }
        KeyCode::Enter => {
            let Some(entry) = entries
                .get(view.slash_selected.min(entries.len().saturating_sub(1)))
                .cloned()
            else {
                return false;
            };
            if entry.arguments.is_some() {
                view.draft = format!("{} ", entry.name);
                view.cursor = view.draft.chars().count();
                view.slash_selected = 0;
                view.input.slash_dismissed = true;
                return true;
            }
            let trimmed = entry.name;
            if run_slash_command(
                ui_mutation(client, snapshot, style, theme, view, catalogs),
                &trimmed,
                "",
            ) {
                accept_slash_submission(view, history, history_index, trimmed);
            }
            true
        }
        _ => false,
    }
}

fn workspace_path(raw: &str) -> Result<std::path::PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(String::from("workspace path must not be empty"));
    }
    let path = if trimmed == "~" {
        std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .ok_or_else(|| String::from("HOME is not set"))?
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .ok_or_else(|| String::from("HOME is not set"))?
            .join(rest)
    } else {
        std::path::PathBuf::from(trimmed)
    };
    let absolute = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map_err(|error| format!("cannot read the current directory: {error}"))?
            .join(path)
    };
    let canonical = std::fs::canonicalize(&absolute)
        .map_err(|error| format!("cannot open {}: {error}", absolute.display()))?;
    if !canonical.is_dir() {
        return Err(format!("{} is not a directory", canonical.display()));
    }
    Ok(canonical)
}

fn state_has_session(state: &Value, session: &str) -> bool {
    state
        .get("sessions")
        .and_then(Value::as_array)
        .is_some_and(|sessions| {
            sessions
                .iter()
                .any(|row| row.get("id").and_then(Value::as_str) == Some(session))
        })
}

fn first_session_id(state: &Value) -> Option<String> {
    state
        .get("session")
        .and_then(|session| session.get("id"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            state
                .get("sessions")
                .and_then(Value::as_array)
                .and_then(|sessions| sessions.first())
                .and_then(|row| row.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
}

fn known_workspaces(snapshot: &Value) -> Vec<String> {
    snapshot
        .get("workspaces")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(|item| item.get("path").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        })
}

fn new_session_action(client: &BackendClient) -> Value {
    let mut action = json!({"type": "new_session"});
    if let Some(focus) = client.focus_workspace() {
        action["workspace"] = json!(focus);
    }
    action
}

fn switch_workspace(client: &BackendClient, view: &mut ViewState, raw: &str) -> bool {
    let path = match workspace_path(raw) {
        Ok(path) => path,
        Err(error) => {
            view.error = Some(error);
            return false;
        }
    };
    if let (Some(focus), Some(active)) = (client.focus_workspace(), view.active_session.clone()) {
        let _ = crate::session_store::SessionStore::open(Path::new(&focus), &view.tui_instance)
            .save(&active);
    }
    if let Err(error) = client.action(&json!({
        "type": "workspace_ensure",
        "workspace": path.display().to_string(),
    })) {
        view.error = Some(error.to_string());
        return false;
    }
    client.set_focus_workspace(Some(path.display().to_string()));
    let mut state = match client.state_tui() {
        Ok(state) => state,
        Err(error) => {
            view.error = Some(error.to_string());
            return false;
        }
    };
    let store = crate::session_store::SessionStore::open(&path, &view.tui_instance);
    let chosen = store
        .load()
        .filter(|session| state_has_session(&state, session))
        .or_else(|| first_session_id(&state));
    if let Some(session) = chosen {
        if let Err(error) = client.action(&json!({"type": "select_session", "session": session})) {
            view.error = Some(error.to_string());
            return false;
        }
        let _ = store.save(&session);
        if let Ok(focused) = client.state_tui() {
            state = focused;
        }
    }
    view.switched_state = Some(state.clone());
    view.sync_active_session(active_session_id(&state).as_deref());
    view.modal = None;
    view.workspace_draft.clear();
    view.workspace_selected = 0;
    view.notice = Some(format!("workspace {}", path.display()));
    true
}

fn submit(ui: UiMutation<'_>, history: &mut Vec<String>, history_index: &mut Option<usize>) {
    let UiMutation {
        client,
        snapshot,
        style,
        theme,
        view,
        catalogs,
    } = ui;
    let trimmed = view.draft.trim().to_owned();
    if trimmed.is_empty() || fault::active("swallow-submit") {
        return;
    }
    if let Some(path) = trimmed
        .strip_prefix(":cd ")
        .or_else(|| trimmed.strip_prefix(":workspace "))
    {
        if switch_workspace(client, view, path) {
            accept_slash_submission(view, history, history_index, trimmed);
        }
        return;
    }
    if let Some((token, args)) = replen_ui::slash::split_input(&trimmed)
        && run_slash_command(
            ui_mutation(client, snapshot, style, theme, view, catalogs),
            token,
            args,
        )
    {
        accept_slash_submission(view, history, history_index, trimmed);
        return;
    }
    // Send the mention id unchanged; the daemon resolves it from the
    // content-addressed store at dispatch, so base64 never rides in the draft.
    if report_action(
        client,
        &submit_action(&trimmed, SubmitMode::from(view.queue_next_round)),
        view,
    ) {
        record_history(history, history_index, trimmed);
        view.draft.clear();
        view.cursor = 0;
        view.draft_selection = None;
        view.slash_selected = 0;
        view.input.slash_dismissed = false;
        view.jump_to_current();
        view.search = None;
        view.search_selected = 0;
    }
}

fn plugin_keybindings(snapshot: &Value) -> Vec<(String, String, Vec<String>, String)> {
    snapshot
        .get("plugin_control")
        .and_then(|control| control.get("keybindings"))
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(|binding| {
                    let id = binding.get("id").and_then(Value::as_str)?.to_owned();
                    let label = binding
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_owned();
                    let keys = binding
                        .get("keys")
                        .and_then(Value::as_array)
                        .map_or_default(|keys| {
                            keys.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        });
                    let context = binding
                        .get("context")
                        .and_then(Value::as_str)
                        .unwrap_or("global")
                        .to_owned();
                    Some((id, label, keys, context))
                })
                .collect()
        })
}

fn plugin_context_matches(context: &str, view: &ViewState) -> bool {
    match context {
        "" | "global" => true,
        "conversation" | "composer" => view.is_conversation(),
        other => view.plugin_tab.as_deref().map_or_else(
            || other == view.tab.label().to_lowercase(),
            |plugin| plugin.eq_ignore_ascii_case(other),
        ),
    }
}

enum PluginKeyTarget {
    Action(String),
    Command(String),
}

fn plugin_commands(snapshot: &Value) -> Vec<(String, Vec<String>, Vec<String>)> {
    snapshot
        .get("plugin_commands")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(|command| {
                    let id = command.get("id").and_then(Value::as_str)?.to_owned();
                    let keys: Vec<String> = command
                        .get("keys")
                        .and_then(Value::as_array)
                        .map_or_default(|keys| {
                            keys.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        });
                    let contexts: Vec<String> = command
                        .get("contexts")
                        .and_then(Value::as_array)
                        .map_or_default(|contexts| {
                            contexts
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        });
                    (!keys.is_empty()).then_some((id, keys, contexts))
                })
                .collect()
        })
}

fn command_context_matches(contexts: &[String], view: &ViewState) -> bool {
    contexts
        .iter()
        .any(|context| plugin_context_matches(context, view))
}

fn canonical_plugin_action_id(id: &str) -> String {
    for (legacy, canonical) in [
        ("ui-panels.", "replen-ui."),
        ("go-ui-panels.", "replen-ui."),
        ("goal.", "replen-goal."),
        ("todo.", "replen-todo."),
    ] {
        if let Some(rest) = id.strip_prefix(legacy) {
            return format!("{canonical}{rest}");
        }
    }
    id.to_owned()
}

fn has_plugin_binding(keymap: &Keymap, canonical_id: &str) -> bool {
    keymap
        .plugin_bindings
        .keys()
        .any(|key| canonical_plugin_action_id(key) == canonical_id)
}

fn match_plugin_key(
    snapshot: &Value,
    keymap: &Keymap,
    key: KeyEvent,
    view: &ViewState,
) -> Option<PluginKeyTarget> {
    let bindings = plugin_keybindings(snapshot);
    let commands = plugin_commands(snapshot);
    // User bindings (action/command id -> key) override plugin defaults and
    // are consulted after built-in keys were already ruled out.
    for (raw_action_id, spec) in &keymap.plugin_bindings {
        let action_id = canonical_plugin_action_id(raw_action_id);
        if let Some((_, _, _, context)) = bindings.iter().find(|(id, _, _, _)| *id == action_id)
            && plugin_context_matches(context, view)
        {
            let binding = crate::keymap::KeyBinding::from(spec.clone());
            if binding.matches(key.code, key.modifiers) {
                return Some(PluginKeyTarget::Action(action_id));
            }
            continue;
        }
        if let Some((_, _, contexts)) = commands.iter().find(|(id, _, _)| *id == action_id)
            && command_context_matches(contexts, view)
        {
            let binding = crate::keymap::KeyBinding::from(spec.clone());
            if binding.matches(key.code, key.modifiers) {
                return Some(PluginKeyTarget::Command(action_id));
            }
        }
    }
    for (id, _, keys, context) in bindings {
        if has_plugin_binding(keymap, &id) {
            continue;
        }
        if !plugin_context_matches(&context, view) {
            continue;
        }
        for spec in keys {
            let binding = crate::keymap::KeyBinding::from(spec);
            if binding.matches(key.code, key.modifiers) {
                return Some(PluginKeyTarget::Action(id));
            }
        }
    }
    for (id, keys, contexts) in commands {
        if has_plugin_binding(keymap, &id) {
            continue;
        }
        if !command_context_matches(&contexts, view) {
            continue;
        }
        for spec in keys {
            let binding = crate::keymap::KeyBinding::from(spec);
            if binding.matches(key.code, key.modifiers) {
                return Some(PluginKeyTarget::Command(id));
            }
        }
    }
    None
}

fn invoke_plugin_action(
    client: &BackendClient,
    action_id: &str,
    snapshot: &Value,
    style: &mut String,
    theme: &mut String,
    view: &mut ViewState,
    catalogs: &mut UiCatalogs,
) {
    let context = plugin_action_context(view, style, theme, "");
    let action = json!({"type": "plugin_action", "id": action_id, "context": context});
    let _ = invoke_plugin_effect_action(client, &action, snapshot, style, theme, view, catalogs);
}

fn invoke_plugin_command(
    client: &BackendClient,
    command_id: &str,
    snapshot: &Value,
    style: &mut String,
    theme: &mut String,
    view: &mut ViewState,
    catalogs: &mut UiCatalogs,
) -> bool {
    invoke_plugin_command_args(
        ui_mutation(client, snapshot, style, theme, view, catalogs),
        command_id,
        "",
    )
}

fn invoke_plugin_command_args(ui: UiMutation<'_>, command_id: &str, args: &str) -> bool {
    let UiMutation {
        client,
        snapshot,
        style,
        theme,
        view,
        catalogs,
    } = ui;
    let context = plugin_action_context(view, style, theme, args);
    let action = json!({"type": "plugin_command", "id": command_id, "context": context});
    invoke_plugin_effect_action(client, &action, snapshot, style, theme, view, catalogs)
}

fn plugin_action_context(view: &ViewState, style: &str, theme: &str, args: &str) -> Value {
    let tab = view
        .plugin_tab
        .clone()
        .unwrap_or_else(|| view.tab.label().to_lowercase());
    let mut context = json!({
        "tab": tab,
        "style": style,
        "theme": theme,
    });
    if !args.is_empty() {
        context["args"] = json!(args);
    }
    context
}

fn invoke_plugin_effect_action(
    client: &BackendClient,
    action: &Value,
    snapshot: &Value,
    style: &mut String,
    theme: &mut String,
    view: &mut ViewState,
    catalogs: &mut UiCatalogs,
) -> bool {
    match client.action(action) {
        Ok(value) => {
            if let Some(error) = value
                .get("error")
                .and_then(Value::as_str)
                .filter(|error| !error.is_empty())
            {
                let code = value.get("code").and_then(Value::as_str);
                view.error = Some(format_error(error, code));
                return false;
            }
            view.error = None;
            if let Some(effects) = value.get("plugin_effects").and_then(Value::as_array) {
                apply_plugin_effects_json(client, effects, snapshot, style, theme, view, catalogs);
            }
            true
        }
        Err(error) => {
            view.error = Some(clean_backend_error(&error.to_string()));
            false
        }
    }
}

fn apply_plugin_effects_json(
    client: &BackendClient,
    effects: &[Value],
    snapshot: &Value,
    style: &mut String,
    theme: &mut String,
    view: &mut ViewState,
    catalogs: &mut UiCatalogs,
) {
    for effect in effects {
        let kind = effect.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "apply_theme" => {
                if let Some(name) = effect.get("theme").and_then(Value::as_str) {
                    name.clone_into(theme);
                    if let Ok(resolved) = catalogs.themes.get(name) {
                        view.theme_override = Some(resolved.clone());
                    }
                    persist_preferences(catalogs, style, theme, view);
                }
            }
            "apply_style" => {
                if let Some(name) = effect.get("style").and_then(Value::as_str) {
                    name.clone_into(style);
                    view.style_spec = catalogs.resolve_style(name);
                    if let Some(paired) = crate::render::paired_style_theme(name) {
                        paired.clone_into(theme);
                        if let Ok(resolved) = catalogs.themes.get(paired) {
                            view.theme_override = Some(resolved.clone());
                        }
                    }
                    persist_preferences(catalogs, style, theme, view);
                }
            }
            "notify" => {
                if let Some(text) = effect.get("text").and_then(Value::as_str) {
                    view.error = Some(text.to_owned());
                }
            }
            "open_pane" => {
                let pane = effect.get("pane").and_then(Value::as_str).unwrap_or("");
                let is_panel = !pane.is_empty()
                    && snapshot
                        .get("plugin_control")
                        .and_then(|control| control.get("sidebar"))
                        .and_then(Value::as_array)
                        .is_some_and(|panels| {
                            panels
                                .iter()
                                .any(|panel| panel.get("id").and_then(Value::as_str) == Some(pane))
                        });
                if is_panel {
                    view.modal = Some(format!("panel:{pane}"));
                    view.panel_selected = 0;
                } else {
                    view.modal = Some(String::from("plugin_control"));
                }
            }
            "dispatch_command" => {
                if let Some(command_id) = effect.get("command").and_then(Value::as_str) {
                    let _ = invoke_plugin_command(
                        client, command_id, snapshot, style, theme, view, catalogs,
                    );
                }
            }
            "palette_command" => {
                if let Some(id) = effect.get("id").and_then(Value::as_str) {
                    execute_palette(client, id, snapshot, style, theme, view, catalogs);
                }
            }
            _ => {}
        }
    }
}

fn resolved_theme(
    view: &ViewState,
    theme_name: &str,
    catalogs: &UiCatalogs,
) -> Option<replen_ui::Theme> {
    view.theme_override
        .clone()
        .or_else(|| catalogs.themes.get(theme_name).ok().cloned())
        .or_else(|| catalogs.themes.themes().first().cloned())
}

fn active_session_id(snapshot: &Value) -> Option<String> {
    snapshot
        .get("session")
        .and_then(|session| session.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            snapshot
                .get("open_sessions")
                .or_else(|| snapshot.get("sessions"))
                .and_then(Value::as_array)
                .and_then(|items| {
                    items
                        .iter()
                        .find(|item| item.get("active").and_then(Value::as_bool) == Some(true))
                        .or_else(|| items.first())
                })
                .and_then(|item| item.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
}

fn handle_wheel(
    snapshot: &Value,
    view: &mut ViewState,
    direction: ScrollDirection,
    modifiers: KeyModifiers,
    width: usize,
    height: usize,
    theme: &replen_ui::Theme,
) {
    let area = crate::render::content_area(&view.style_spec, view, width, height);
    let block_jump =
        modifiers.contains(KeyModifiers::CONTROL) || modifiers.contains(KeyModifiers::SHIFT);
    if let Some(id) = view.plugin_tab.clone() {
        if let Some(tab) = crate::tabs::plugin_tab_by_id(snapshot, &id)
            && let crate::tabs::PluginTabKind::Panel(panel) = &tab.kind
        {
            let items = panel
                .get("items")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            move_selection(
                &mut view.plugin_selected,
                items,
                if direction.is_up() { -1 } else { 1 },
            );
            return;
        }
        view.scroll = if direction.is_up() {
            view.scroll.saturating_sub(3)
        } else {
            view.scroll.saturating_add(3)
        };
        return;
    }
    match view.tab {
        Tab::Conversation => {
            if direction.is_up() {
                view.scroll_conversation(-3);
            } else {
                view.scroll_conversation(3);
            }
        }
        Tab::Repl => {
            if block_jump {
                let len = crate::views::repl_cells_len(snapshot);
                move_selection(
                    &mut view.repl_selected,
                    len,
                    if direction.is_up() { -1 } else { 1 },
                );
                view.scroll = crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
            } else {
                let limit = crate::view_blocks::scroll_limit(snapshot, theme, view, area);
                view.scroll = if direction.is_up() {
                    view.scroll.saturating_sub(3)
                } else {
                    view.scroll.saturating_add(3).min(limit)
                };
            }
        }
        Tab::System => {
            if block_jump {
                let rounds = snapshot
                    .get("context")
                    .and_then(|context| context.get("rounds"))
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice);
                let round = if rounds.is_empty() {
                    None
                } else {
                    Some(&rounds[view.context_selected.min(rounds.len() - 1)])
                };
                let blocks = crate::view_blocks::system_prompt_blocks(snapshot, round);
                if !blocks.is_empty() {
                    move_selection(
                        &mut view.context_block_selected,
                        blocks.len(),
                        if direction.is_up() { -1 } else { 1 },
                    );
                    view.scroll =
                        crate::view_blocks::focus_selected_block(snapshot, theme, view, area);
                }
            } else {
                let limit = crate::view_blocks::scroll_limit(snapshot, theme, view, area);
                view.scroll = if direction.is_up() {
                    view.scroll.saturating_sub(3)
                } else {
                    view.scroll.saturating_add(3).min(limit)
                };
            }
        }
        _ => {}
    }
}

fn close_session_tab(client: &BackendClient, snapshot: &Value, view: &mut ViewState, id: String) {
    let Some(index) = snapshot
        .get("open_sessions")
        .or_else(|| snapshot.get("sessions"))
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .position(|item| item.get("id").and_then(Value::as_str) == Some(id.as_str()))
        })
    else {
        return;
    };
    let active = active_session_id(snapshot).as_deref() == Some(id.as_str());
    if report_action(
        client,
        &json!({"type": "close_session_tab", "session": id}),
        view,
    ) {
        view.closed_session_tabs.push((id, index));
        if view.closed_session_tabs.len() > 25 {
            let excess = view.closed_session_tabs.len() - 25;
            view.closed_session_tabs.drain(..excess);
        }
        if active {
            view.draft.clear();
            view.cursor = 0;
            view.search = None;
            view.expanded_shows.clear();
            view.clear_cell_state();
        }
    }
}

fn reopen_closed_session_tab(client: &BackendClient, snapshot: &Value, view: &mut ViewState) {
    while let Some((id, index)) = view.closed_session_tabs.pop() {
        let exists = snapshot
            .get("sessions")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item.get("id").and_then(Value::as_str) == Some(id.as_str()))
            });
        if !exists {
            continue;
        }
        let already_open = snapshot
            .get("open_sessions")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item.get("id").and_then(Value::as_str) == Some(id.as_str()))
            });
        if already_open {
            continue;
        }
        if report_action(
            client,
            &json!({"type": "select_session", "session": id, "position": index}),
            view,
        ) {
            view.expanded_shows.clear();
            view.clear_cell_state();
        }
        return;
    }
}

fn report_action(client: &BackendClient, action: &Value, view: &mut ViewState) -> bool {
    match client.action(action) {
        Ok(value) => {
            if let Some(error) = value
                .get("error")
                .and_then(Value::as_str)
                .filter(|error| !error.is_empty())
            {
                let code = value.get("code").and_then(Value::as_str);
                view.error = Some(format_error(error, code));
                false
            } else {
                view.error = None;
                true
            }
        }
        Err(error) => {
            view.error = Some(clean_backend_error(&error.to_string()));
            false
        }
    }
}

fn format_error(message: &str, code: Option<&str>) -> String {
    match code {
        Some(code) if !code.is_empty() => format!("{message} ({code})"),
        _ => message.to_owned(),
    }
}

fn clean_backend_error(raw: &str) -> String {
    if let Some(index) = raw.rfind('{')
        && let Ok(value) = serde_json::from_str::<Value>(&raw[index..])
        && let Some(message) = value.get("error").and_then(Value::as_str)
    {
        return format_error(message, value.get("code").and_then(Value::as_str));
    }
    raw.to_owned()
}

fn pending_permission_block(snapshot: &Value) -> Option<&Value> {
    snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .and_then(|blocks| {
            blocks.iter().rev().find(|block| {
                block.get("type").and_then(Value::as_str) == Some("permission")
                    && block.get("state").and_then(Value::as_str) == Some("pending")
            })
        })
}

fn pending_permission_id(snapshot: &Value) -> Option<String> {
    pending_permission_block(snapshot)
        .and_then(|block| block.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn question_options(block: &Value) -> Vec<String> {
    block
        .get("options")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
}

fn sync_question_overlay(snapshot: &Value, view: &mut ViewState) -> bool {
    let pending = crate::render::pending_operator_ask(snapshot)
        .and_then(|block| block.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut changed = if pending == view.ask_question_id {
        false
    } else {
        view.ask_question_id.clone_from(&pending);
        view.ask_answer.clear();
        view.ask_selected = 0;
        view.ask_scroll = 0;
        true
    };
    if let Some(id) = pending {
        if view.ask_auto_open_id.as_deref() != Some(id.as_str()) {
            let modal_free = view.modal.is_none()
                && view.picker.is_none()
                && view.theme_editor.is_none()
                && view.kernel_popup.is_none();
            let already_showing = view.modal.as_deref() == Some("permission");
            if modal_free || already_showing {
                if !already_showing {
                    view.modal = Some(String::from("permission"));
                }
                view.ask_auto_open_id = Some(id);
                changed = true;
            }
        }
    } else {
        let had_pending = view.ask_auto_open_id.take().is_some();
        if had_pending {
            changed = true;
        }
        if had_pending
            && view.modal.as_deref() == Some("permission")
            && pending_permission_block(snapshot).is_none()
        {
            view.modal = None;
            changed = true;
        }
    }
    changed
}

fn scroll_question_modal(
    snapshot: &Value,
    view: &mut ViewState,
    width: usize,
    height: usize,
    direction: ScrollDirection,
) {
    let Some(modal) = crate::render::question_modal_view(snapshot, view, width, height) else {
        return;
    };
    let step = modal.content_rows.saturating_sub(1).max(1);
    let current = view.ask_scroll.min(modal.max_start);
    view.ask_scroll = if direction.is_up() {
        current.saturating_sub(step)
    } else {
        current.saturating_add(step).min(modal.max_start)
    };
}

fn ensure_question_selection_visible(
    snapshot: &Value,
    view: &mut ViewState,
    width: usize,
    height: usize,
) {
    let Some(modal) = crate::render::question_modal_view(snapshot, view, width, height) else {
        return;
    };
    let Some((start, end)) = modal.selected_range() else {
        return;
    };
    let rows = modal.content_rows.max(1);
    if start < view.ask_scroll {
        view.ask_scroll = start;
    } else if end > view.ask_scroll.saturating_add(rows) {
        view.ask_scroll = end.saturating_sub(rows);
    }
    view.ask_scroll = view.ask_scroll.min(modal.max_start);
}

fn send_ask_answer(
    client: &BackendClient,
    snapshot: &Value,
    reply: Value,
    view: &mut ViewState,
) -> bool {
    let Some(question) = crate::render::pending_operator_ask(snapshot)
        .and_then(|block| block.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        view.error = Some(String::from("no pending question"));
        return false;
    };
    let mut action = json!({"type": "ask_answer", "question": question});
    if let Value::Object(fields) = reply
        && let Some(target) = action.as_object_mut()
    {
        for (key, value) in fields {
            target.insert(key, value);
        }
    }
    let ok = report_action(client, &action, view);
    if ok {
        view.ask_answer.clear();
        view.ask_selected = 0;
        view.ask_scroll = 0;
        if view.modal.as_deref() == Some("permission") {
            view.modal = None;
        }
    }
    ok
}

fn decide_permission(
    client: &BackendClient,
    snapshot: &Value,
    decision: &str,
    view: &mut ViewState,
) {
    if let Some(block) = crate::render::pending_operator_ask(snapshot) {
        if decision == "deny" {
            send_ask_answer(client, snapshot, json!({"decline": true}), view);
            return;
        }
        let options = question_options(block);
        if options.is_empty() {
            let text = view.ask_answer.trim().to_owned();
            if text.is_empty() {
                view.modal = Some(String::from("permission"));
                return;
            }
            send_ask_answer(client, snapshot, json!({"text": text}), view);
        } else {
            let index = view.ask_selected.min(options.len().saturating_sub(1));
            send_ask_answer(client, snapshot, json!({"index": index}), view);
        }
        return;
    }
    let Some(permission) = pending_permission_id(snapshot) else {
        view.error = Some(String::from("no pending permission request"));
        return;
    };
    let normalized = match decision {
        "approve" => "once",
        other => other,
    };
    let decision = if fault::active("wrong-permission") {
        if normalized == "deny" { "once" } else { "deny" }
    } else {
        normalized
    };
    report_action(
        client,
        &json!({"type": "permission_answer", "permission": permission, "decision": decision}),
        view,
    );
}

fn switch_session(client: &BackendClient, snapshot: &Value, delta: isize, view: &mut ViewState) {
    let sessions = snapshot
        .get("open_sessions")
        .and_then(Value::as_array)
        .or_else(|| snapshot.get("sessions").and_then(Value::as_array))
        .cloned()
        .unwrap_or_default();
    if sessions.is_empty() {
        return;
    }
    let active = sessions
        .iter()
        .position(|item| item.get("active").and_then(Value::as_bool) == Some(true))
        .unwrap_or(0);
    let count = sessions.len().cast_signed();
    let next = ((active.cast_signed() + delta).rem_euclid(count)).cast_unsigned();
    if let Some(id) = sessions
        .get(next)
        .and_then(|item| item.get("id"))
        .and_then(Value::as_str)
        && report_action(
            client,
            &json!({"type": "select_session", "session": id}),
            view,
        )
    {
        view.search = None;
        view.expanded_shows.clear();
        view.clear_cell_state();
    }
}

fn toggle_show(view: &mut ViewState, id: &str) {
    if !view.expanded_shows.remove(id) {
        view.expanded_shows.insert(id.to_owned());
    }
}

fn cycle_style(
    client: &BackendClient,
    snapshot: &Value,
    style: &mut String,
    theme: &mut String,
    catalogs: &UiCatalogs,
    view: &mut ViewState,
) {
    let next = catalogs.styles.next(style);
    style.clone_from(&next);
    view.style_spec = catalogs.resolve_style(&next);
    if let Some(paired) = crate::render::paired_style_theme(&next) {
        paired.clone_into(theme);
        if let Ok(resolved) = catalogs.themes.get(paired) {
            view.theme_override = Some(resolved.clone());
        }
    }
    let _ = report_action(client, &json!({"type": "set_style", "style": next}), view);
    if snapshot.get("plugin_control").is_some() {
        let _ = report_action(
            client,
            &json!({
                "type": "plugin_control",
                "action": {"type": "apply", "style": next, "theme": theme}
            }),
            view,
        );
    }
    persist_preferences(catalogs, style, theme, view);
}

fn cycle_model(client: &BackendClient, snapshot: &Value, view: &mut ViewState) {
    let models: Vec<&str> = snapshot
        .get("models")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(|item| item.get("id").and_then(Value::as_str))
                .collect()
        });
    if models.is_empty() {
        return;
    }
    let current = snapshot
        .get("session")
        .and_then(|session| session.get("model"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let next = models
        .iter()
        .position(|id| *id == current)
        .map_or(models[0], |index| models[(index + 1) % models.len()]);
    let _ = report_action(client, &json!({"type": "set_model", "model": next}), view);
}

fn cycle_agent(client: &BackendClient, snapshot: &Value, view: &mut ViewState) {
    let current = snapshot
        .get("session")
        .and_then(|session| session.get("agent"))
        .and_then(Value::as_str)
        .unwrap_or("implementer");
    let next = if current == "plan" {
        "implementer"
    } else {
        "plan"
    };
    let _ = report_action(client, &json!({"type": "set_agent", "agent": next}), view);
}

fn reset_picker(view: &mut ViewState) {
    view.picker = None;
    view.picker_title.clear();
    view.picker_items.clear();
    view.picker_ids.clear();
    view.picker_selected = 0;
    view.picker_query.clear();
    view.picker_hint.clear();
}

fn open_picker(
    kind: &str,
    snapshot: &Value,
    style: &str,
    theme: &str,
    view: &mut ViewState,
    catalogs: &UiCatalogs,
) {
    if kind == "theme" {
        view.theme_before_picker = Some(theme.to_owned());
    }
    view.picker = Some(kind.to_owned());
    view.picker_query.clear();
    view.picker_selected = 0;
    refresh_picker_items(kind, snapshot, style, theme, view, catalogs);
    if let Some(current) = view
        .picker_ids
        .iter()
        .position(|id| id == style || id == theme)
    {
        view.picker_selected = current;
    }
    if kind == "theme" {
        preview_selected_theme(view, catalogs);
    }
}

fn refresh_picker_items(
    kind: &str,
    snapshot: &Value,
    style: &str,
    theme: &str,
    view: &mut ViewState,
    catalogs: &UiCatalogs,
) {
    let query = view.picker_query.to_lowercase();
    let items = match kind {
        "model" => picker_model_items(snapshot, &query),
        "effort" => picker_effort_items(snapshot),
        "agent" => picker_agent_items(snapshot),
        "theme" => picker_theme_items(catalogs, theme, &query),
        "skin" => picker_skin_items(catalogs, style, &query),
        "plugin_action" => picker_plugin_action_items(view, &query),
        _ => Vec::new(),
    };
    view.picker_items = items.iter().map(|(_, label)| label.clone()).collect();
    view.picker_ids = items.iter().map(|(id, _)| id.clone()).collect();
    view.picker_title = match kind {
        "model" => String::from("Select model"),
        "effort" => String::from("Select effort level"),
        "agent" => String::from("Select agent"),
        "theme" => String::from("Select theme (live preview)"),
        "skin" => String::from("Select skin layout"),
        "plugin_action" => String::from("Plugin actions"),
        _ => String::from("Select"),
    };
    view.picker_hint = match kind {
        "model" => String::from("type to filter · Enter select · Esc close"),
        "theme" => String::from("↑/↓ live preview · Enter apply · e edit copy · Esc revert"),
        "skin" => String::from("Enter apply · Esc close"),
        _ => String::from("Enter select · Esc close"),
    };
    if view.picker_selected >= view.picker_items.len() {
        view.picker_selected = view.picker_items.len().saturating_sub(1);
    }
    view.picker_selected = skip_group(view, view.picker_selected, PickerDirection::Forward);
}

fn picker_model_items(snapshot: &Value, query: &str) -> Vec<(String, String)> {
    let mut items = Vec::new();
    let current = snapshot
        .get("session")
        .and_then(|session| session.get("model"))
        .and_then(Value::as_str)
        .unwrap_or("");
    for model in snapshot
        .get("models")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
    {
        let id = text_value(model, "id");
        if id.is_empty() {
            continue;
        }
        let label = text_value(model, "label");
        let provider = text_value(model, "provider");
        let context = model.get("context").and_then(Value::as_u64).unwrap_or(0);
        let efforts = model
            .get("efforts")
            .and_then(Value::as_array)
            .map_or_default(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("/")
            });
        let auth = model
            .get("auth")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let context_source = model
            .get("context_source")
            .and_then(Value::as_str)
            .map_or_else(String::new, |source| format!(" ({source})"));
        let max_output = model
            .get("max_output")
            .and_then(Value::as_u64)
            .map_or_else(|| String::from("?"), |value| value.to_string());
        let capabilities = model
            .get("capabilities")
            .and_then(Value::as_array)
            .map_or_default(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            });
        let conflicts = model
            .get("conflicts")
            .and_then(Value::as_array)
            .map_or_default(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("; ")
            });
        let conflict_suffix = if conflicts.is_empty() {
            String::new()
        } else {
            format!("  conflict: {conflicts}")
        };
        let marker = if id == current { "●" } else { " " };
        let display = format!(
            "{marker} {provider}/{id}  {label}  ctx {}{context_source}  max_out {max_output}  effort {efforts}  caps [{capabilities}]  auth {auth}{conflict_suffix}",
            if context > 0 {
                format!("{}k", context / 1000)
            } else {
                String::from("?")
            }
        );
        if query.is_empty()
            || display.to_lowercase().contains(query)
            || id.to_lowercase().contains(query)
        {
            items.push((id, display));
        }
    }
    items
}

fn picker_effort_items(snapshot: &Value) -> Vec<(String, String)> {
    let mut items = Vec::new();
    let current = snapshot
        .get("effort")
        .and_then(|effort| effort.get("level"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let offered = snapshot
        .get("effort")
        .and_then(|effort| effort.get("offered"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for level in offered {
        let Some(level) = level.as_str() else {
            continue;
        };
        let marker = if level == current { "●" } else { " " };
        items.push((level.to_owned(), format!("{marker} {level}")));
    }
    items
}

fn picker_agent_items(snapshot: &Value) -> Vec<(String, String)> {
    let mut items = Vec::new();
    let current = snapshot
        .get("session")
        .and_then(|session| session.get("agent"))
        .and_then(Value::as_str)
        .unwrap_or("implementer");
    let agents = snapshot
        .get("agents")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if agents.is_empty() {
        for (id, label) in [("plan", "Plan"), ("implementer", "Build")] {
            let marker = if id == current { "●" } else { " " };
            items.push((id.to_owned(), format!("{marker} {label}  {id}")));
        }
    } else {
        for agent in agents {
            let id = text_value(&agent, "id");
            let label = text_value(&agent, "label");
            let description = text_value(&agent, "description");
            let marker = if id == current { "●" } else { " " };
            items.push((id.clone(), format!("{marker} {label}  {id}  {description}")));
        }
    }
    items
}

fn picker_theme_items(catalogs: &UiCatalogs, theme: &str, query: &str) -> Vec<(String, String)> {
    let mut items = Vec::new();
    let mut dark: Vec<&replen_ui::Theme> = Vec::new();
    let mut light: Vec<&replen_ui::Theme> = Vec::new();
    for item in catalogs.themes.themes() {
        if item.dark {
            dark.push(item);
        } else {
            light.push(item);
        }
    }
    let grouped = [("Dark themes", dark), ("Light themes", light)];
    for (group, entries) in grouped {
        if entries.is_empty() {
            continue;
        }
        if query.is_empty() || group.to_lowercase().contains(query) {
            items.push((String::from("__group__"), format!("── {group} ──")));
        }
        for item in entries {
            let label = format!("{}  {}  {}", item.name, item.label, item.description);
            if query.is_empty() || label.to_lowercase().contains(query) || item.name.contains(query)
            {
                let marker = if item.name == *theme { "●" } else { " " };
                items.push((item.name.clone(), format!("{marker} {label}")));
            }
        }
    }
    items
}

fn picker_skin_items(catalogs: &UiCatalogs, style: &str, query: &str) -> Vec<(String, String)> {
    let mut items = Vec::new();
    let mut dark: Vec<&crate::style::StyleSpec> = Vec::new();
    let mut light: Vec<&crate::style::StyleSpec> = Vec::new();
    for item in catalogs.styles.styles() {
        let is_dark = catalogs.themes.get(&item.name).map_or(true, |t| t.dark);
        if is_dark {
            dark.push(item);
        } else {
            light.push(item);
        }
    }
    let grouped = [("Dark styles", dark), ("Light styles", light)];
    for (group, entries) in grouped {
        if entries.is_empty() {
            continue;
        }
        if query.is_empty() || group.to_lowercase().contains(query) {
            items.push((String::from("__group__"), format!("── {group} ──")));
        }
        for item in entries {
            let label = format!("{}  {}  {}", item.name, item.label, item.description);
            if query.is_empty() || label.to_lowercase().contains(query) || item.name.contains(query)
            {
                let marker = if item.name == *style { "●" } else { " " };
                items.push((item.name.clone(), format!("{marker} {label}")));
            }
        }
    }
    items
}

fn picker_plugin_action_items(view: &ViewState, query: &str) -> Vec<(String, String)> {
    let mut items = Vec::new();
    for (id, label) in &view.plugin_commands {
        if query.is_empty() || label.to_lowercase().contains(query) || id.contains(query) {
            items.push((id.clone(), label.clone()));
        }
    }
    items
}

fn text_value(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn preview_selected_theme(view: &mut ViewState, catalogs: &UiCatalogs) {
    if let Some(id) = view.picker_ids.get(view.picker_selected).cloned()
        && let Ok(resolved) = catalogs.themes.get(&id)
    {
        view.theme_override = Some(resolved.clone());
    }
}

fn close_picker(theme: &str, view: &mut ViewState, catalogs: &UiCatalogs, revert: PickerRevert) {
    let kind = view.picker.clone().unwrap_or_default();
    if kind == "theme"
        && revert.is_revert()
        && let Some(original) = view.theme_before_picker.clone()
        && let Ok(resolved) = catalogs.themes.get(&original)
    {
        view.theme_override = Some(resolved.clone());
    }
    let _ = theme;
    view.theme_before_picker = None;
    reset_picker(view);
}

fn skip_group(view: &ViewState, mut index: usize, forward: PickerDirection) -> usize {
    let len = view.picker_ids.len();
    if len == 0 {
        return 0;
    }
    for _ in 0..len {
        let is_group = view
            .picker_ids
            .get(index)
            .is_some_and(|id| id == "__group__");
        if !is_group {
            return index;
        }
        index = if forward.is_forward() {
            (index + 1) % len
        } else if index == 0 {
            len - 1
        } else {
            index - 1
        };
    }
    index
}

fn apply_style_choice(
    client: &BackendClient,
    snapshot: &Value,
    style: &mut String,
    theme: &mut String,
    view: &mut ViewState,
    catalogs: &UiCatalogs,
    id: &str,
) {
    id.clone_into(style);
    view.style_spec = catalogs.resolve_style(id);
    if let Some(paired) = crate::render::paired_style_theme(id) {
        paired.clone_into(theme);
        if let Ok(resolved) = catalogs.themes.get(paired) {
            view.theme_override = Some(resolved.clone());
        }
    }
    let _ = report_action(client, &json!({"type": "set_style", "style": id}), view);
    if snapshot.get("plugin_control").is_some() {
        let _ = report_action(
            client,
            &json!({
                "type": "plugin_control",
                "action": {"type": "apply", "style": id, "theme": theme}
            }),
            view,
        );
    }
    persist_preferences(catalogs, style, theme, view);
}

fn select_picker(
    client: &BackendClient,
    snapshot: &Value,
    style: &mut String,
    theme: &mut String,
    view: &mut ViewState,
    catalogs: &mut UiCatalogs,
) {
    let kind = view.picker.clone().unwrap_or_default();
    let selected = skip_group(view, view.picker_selected, PickerDirection::Forward);
    let selected_id = view.picker_ids.get(selected).cloned();
    if selected_id.as_deref() == Some("__group__") {
        return;
    }
    let Some(id) = selected_id else {
        close_picker(theme, view, catalogs, PickerRevert::Revert);
        return;
    };
    match kind.as_str() {
        "model" => {
            let _ = report_action(client, &json!({"type": "set_model", "model": id}), view);
            reset_picker(view);
        }
        "effort" => {
            let _ = report_action(client, &json!({"type": "set_effort", "level": id}), view);
            reset_picker(view);
        }
        "agent" => {
            let _ = report_action(client, &json!({"type": "set_agent", "agent": id}), view);
            reset_picker(view);
        }
        "theme" => {
            theme.clone_from(&id);
            if let Ok(resolved) = catalogs.themes.get(&id) {
                view.theme_override = Some(resolved.clone());
            }
            if snapshot.get("plugin_control").is_some() {
                let _ = report_action(
                    client,
                    &json!({"type": "plugin_control", "action": {"type": "apply", "theme": id}}),
                    view,
                );
            }
            view.theme_before_picker = None;
            persist_preferences(catalogs, style, theme, view);
            reset_picker(view);
        }
        "skin" => {
            apply_style_choice(client, snapshot, style, theme, view, catalogs, &id);
            reset_picker(view);
        }
        "plugin_action" => {
            reset_picker(view);
            execute_palette(client, &id, snapshot, style, theme, view, catalogs);
        }
        _ => reset_picker(view),
    }
    let _ = theme;
}

fn handle_picker_key(
    client: &BackendClient,
    key: KeyEvent,
    snapshot: &Value,
    style: &mut String,
    theme: &mut String,
    view: &mut ViewState,
    catalogs: &mut UiCatalogs,
) {
    let kind = view.picker.clone().unwrap_or_default();
    match key.code {
        KeyCode::Esc => {
            close_picker(theme, view, catalogs, PickerRevert::Revert);
        }
        KeyCode::Up => {
            if !view.picker_ids.is_empty() {
                let len = view.picker_ids.len();
                let previous = if view.picker_selected == 0 {
                    len - 1
                } else {
                    view.picker_selected - 1
                };
                view.picker_selected = skip_group(view, previous, PickerDirection::Backward);
                if kind == "theme" {
                    preview_selected_theme(view, catalogs);
                }
            }
        }
        KeyCode::Down => {
            if !view.picker_ids.is_empty() {
                let next = (view.picker_selected + 1) % view.picker_ids.len();
                view.picker_selected = skip_group(view, next, PickerDirection::Forward);
                if kind == "theme" {
                    preview_selected_theme(view, catalogs);
                }
            }
        }
        KeyCode::Home => {
            view.picker_selected = skip_group(view, 0, PickerDirection::Forward);
            if kind == "theme" {
                preview_selected_theme(view, catalogs);
            }
        }
        KeyCode::End => {
            view.picker_selected = skip_group(
                view,
                view.picker_ids.len().saturating_sub(1),
                PickerDirection::Backward,
            );
            if kind == "theme" {
                preview_selected_theme(view, catalogs);
            }
        }
        KeyCode::Enter => {
            select_picker(client, snapshot, style, theme, view, catalogs);
        }
        KeyCode::Char('e')
            if kind == "theme"
                && !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            let source = view
                .picker_ids
                .get(view.picker_selected)
                .cloned()
                .unwrap_or_else(|| theme.clone());
            open_theme_editor(&source, theme, view, catalogs);
        }
        KeyCode::Backspace if kind == "model" => {
            view.picker_query.pop();
            view.picker_selected = 0;
            refresh_picker_items(&kind, snapshot, style, theme, view, catalogs);
        }
        KeyCode::Char(ch)
            if kind == "model"
                && !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.picker_query.push(ch);
            view.picker_selected = 0;
            refresh_picker_items(&kind, snapshot, style, theme, view, catalogs);
        }
        _ => {}
    }
}

fn open_theme_editor(source: &str, theme: &str, view: &mut ViewState, catalogs: &UiCatalogs) {
    let base = view
        .theme_override
        .clone()
        .or_else(|| catalogs.themes.get(source).ok().cloned())
        .or_else(|| catalogs.themes.get(theme).ok().cloned());
    let Some(mut draft) = base else {
        return;
    };
    let name = if source.ends_with("-custom") {
        source.to_owned()
    } else {
        format!("{source}-custom")
    };
    draft.name = name;
    draft.label = format!("{} Custom", draft.label);
    let original = theme.to_owned();
    view.theme_before_picker = Some(theme.to_owned());
    view.theme_editor = Some(crate::ThemeEditorState {
        theme: draft.clone(),
        original,
        role_index: 0,
        editing: false,
        input: String::new(),
        message: String::from("editing live preview — s save, Esc cancel"),
    });
    view.picker = None;
    view.theme_override = Some(draft);
    let _ = theme;
}

fn theme_editor_seed(editor: &crate::ThemeEditorState) -> String {
    let role = editor.selected_role();
    role.strip_prefix("syntax.").map_or_else(
        || {
            editor
                .theme
                .tokens
                .role(&role)
                .unwrap_or(&editor.theme.tokens.text)
                .to_owned()
        },
        |key| {
            let style = editor.theme.syntax_style(key);
            let mut attrs = String::new();
            if style.bold {
                attrs.push('B');
            }
            if style.italic {
                attrs.push('I');
            }
            if style.underline {
                attrs.push('U');
            }
            if style.dim {
                attrs.push('D');
            }
            if style.reverse {
                attrs.push('R');
            }
            match &style.bg {
                Some(bg) => format!("{} {attrs} {bg}", style.fg),
                None => format!("{} {attrs}", style.fg),
            }
        },
    )
}

fn handle_theme_editor_edit_key(editor: &mut crate::ThemeEditorState, key: KeyEvent) {
    match key.code {
        KeyCode::Enter => match editor.apply_input() {
            Ok(()) => {
                editor.editing = false;
                editor.input.clear();
                editor.message = String::from("applied — enter to edit again, s to save");
            }
            Err(error) => editor.message = error,
        },
        KeyCode::Esc => {
            editor.editing = false;
            editor.input.clear();
        }
        KeyCode::Backspace => {
            editor.input.pop();
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            editor.input.push(ch);
        }
        _ => {}
    }
}

fn handle_theme_editor_key(
    key: KeyEvent,
    style: &str,
    theme: &mut String,
    view: &mut ViewState,
    catalogs: &mut UiCatalogs,
) {
    let Some(editor) = view.theme_editor.as_mut() else {
        return;
    };
    if editor.editing {
        handle_theme_editor_edit_key(editor, key);
        let preview = editor.theme.clone();
        view.theme_override = Some(preview);
        return;
    }
    let roles = crate::ThemeEditorState::roles();
    match key.code {
        KeyCode::Esc => {
            let original = editor.original.clone();
            let restore_name = view
                .theme_before_picker
                .clone()
                .unwrap_or_else(|| theme.clone());
            let _ = original;
            view.theme_editor = None;
            view.theme_before_picker = None;
            if let Ok(resolved) = catalogs.themes.get(&restore_name) {
                view.theme_override = Some(resolved.clone());
            }
            let _ = theme;
            return;
        }
        KeyCode::Up => {
            editor.role_index = editor.role_index.saturating_sub(1);
            editor.message.clear();
        }
        KeyCode::Down => {
            editor.role_index = (editor.role_index + 1).min(roles.len().saturating_sub(1));
            editor.message.clear();
        }
        KeyCode::Enter => {
            editor.editing = true;
            editor.input = theme_editor_seed(editor);
            editor.message =
                String::from("type #rrggbb and optional flags B I U D R, Enter apply, Esc cancel");
        }
        KeyCode::Char('s') => {
            let draft = editor.theme.clone();
            match catalogs.save_theme(&draft) {
                Ok(path) => {
                    let name = draft.name.clone();
                    if let Err(error) = catalogs.reload() {
                        view.error = Some(format!("theme saved but reload failed: {error}"));
                    }
                    theme.clone_from(&name);
                    view.theme_override = catalogs.themes.get(&name).ok().cloned().or(Some(draft));
                    view.theme_editor = None;
                    view.theme_before_picker = None;
                    view.error = None;
                    persist_preferences(catalogs, style, theme, view);
                    let _ = path;
                    return;
                }
                Err(error) => {
                    editor.message = format!("save failed: {error}");
                }
            }
        }
        KeyCode::Char(ch)
            if matches!(
                ch,
                'b' | 'B' | 'i' | 'I' | 'u' | 'U' | 'd' | 'D' | 'r' | 'R' | 'h' | 'H'
            ) =>
        {
            let role = editor.selected_role();
            if let Some(key_name) = role.strip_prefix("syntax.") {
                let mut style = editor.theme.syntax_style(key_name);
                match ch.to_ascii_lowercase() {
                    'b' => style.bold = !style.bold,
                    'i' => style.italic = !style.italic,
                    'u' => style.underline = !style.underline,
                    'd' => style.dim = !style.dim,
                    'r' => style.reverse = !style.reverse,
                    'h' => {
                        style.bg = if style.bg.is_some() {
                            None
                        } else {
                            Some(editor.theme.tokens.selection.clone())
                        };
                    }
                    _ => {}
                }
                editor
                    .theme
                    .syntax_styles
                    .insert(key_name.to_owned(), style);
                editor.message = format!("toggled {} on {key_name}", ch.to_ascii_lowercase());
            } else {
                editor.message = String::from("attributes apply to syntax roles only");
            }
        }
        _ => {}
    }
    let preview = editor.theme.clone();
    view.theme_override = Some(preview);
}

#[derive(Clone, Copy)]
pub(crate) struct KnownProvider {
    pub(crate) id: &'static str,
    pub(crate) label: &'static str,
    pub(crate) base_url: &'static str,
    pub(crate) models: &'static [&'static str],
}

/// Curated known-provider catalogue offered by the Providers menu. The list is
/// intentionally broad: every entry can be connected with a secure credential
/// and its models populate the picker after discovery.
pub(crate) const KNOWN_PROVIDERS: &[KnownProvider] = &[
    KnownProvider {
        id: "refuseless",
        label: "Refuseless",
        base_url: "https://api.refuseless.com/v1",
        models: &[
            "deepseek-v4.1-flash-fast",
            "deepseek-v4.1-flash-1214",
            "glm-5.3-abliterated",
        ],
    },
    KnownProvider {
        id: "openai",
        label: "OpenAI",
        base_url: "https://api.openai.com/v1",
        models: &["gpt-5", "gpt-4.1", "o4-mini"],
    },
    KnownProvider {
        id: "anthropic",
        label: "Anthropic",
        base_url: "https://api.anthropic.com/v1",
        models: &["claude-sonnet-4-5", "claude-opus-4-1", "claude-haiku-4-5"],
    },
    KnownProvider {
        id: "google",
        label: "Google Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta",
        models: &["gemini-2.5-pro", "gemini-2.5-flash"],
    },
    KnownProvider {
        id: "openrouter",
        label: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        models: &["deepseek/deepseek-chat", "anthropic/claude-sonnet-4"],
    },
    KnownProvider {
        id: "deepseek",
        label: "DeepSeek",
        base_url: "https://api.deepseek.com/v1",
        models: &["deepseek-chat", "deepseek-reasoner"],
    },
    KnownProvider {
        id: "xai",
        label: "xAI Grok",
        base_url: "https://api.x.ai/v1",
        models: &["grok-4", "grok-code-fast-1"],
    },
    KnownProvider {
        id: "groq",
        label: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        models: &["llama-3.3-70b-versatile", "qwen/qwen3-32b"],
    },
    KnownProvider {
        id: "mistral",
        label: "Mistral",
        base_url: "https://api.mistral.ai/v1",
        models: &["mistral-large-latest", "codestral-latest"],
    },
    KnownProvider {
        id: "together",
        label: "Together AI",
        base_url: "https://api.together.xyz/v1",
        models: &["deepseek-ai/DeepSeek-V3", "Qwen/Qwen3-Coder"],
    },
    KnownProvider {
        id: "fireworks",
        label: "Fireworks AI",
        base_url: "https://api.fireworks.ai/inference/v1",
        models: &["accounts/fireworks/models/deepseek-v3"],
    },
    KnownProvider {
        id: "perplexity",
        label: "Perplexity",
        base_url: "https://api.perplexity.ai",
        models: &["sonar-pro", "sonar"],
    },
    KnownProvider {
        id: "cohere",
        label: "Cohere",
        base_url: "https://api.cohere.com/v2",
        models: &["command-a-03-2025"],
    },
    KnownProvider {
        id: "cerebras",
        label: "Cerebras",
        base_url: "https://api.cerebras.ai/v1",
        models: &["llama-4-scout-17b-16e-instruct"],
    },
    KnownProvider {
        id: "sambanova",
        label: "SambaNova",
        base_url: "https://api.sambanova.ai/v1",
        models: &["Meta-Llama-3.1-70B-Instruct"],
    },
    KnownProvider {
        id: "deepinfra",
        label: "DeepInfra",
        base_url: "https://api.deepinfra.com/v1/openai",
        models: &["deepseek-ai/DeepSeek-V3"],
    },
    KnownProvider {
        id: "novita",
        label: "Novita AI",
        base_url: "https://api.novita.ai/v3/openai",
        models: &["deepseek/deepseek-v3"],
    },
    KnownProvider {
        id: "hyperbolic",
        label: "Hyperbolic",
        base_url: "https://api.hyperbolic.xyz/v1",
        models: &["meta-llama/Llama-3.3-70B-Instruct"],
    },
    KnownProvider {
        id: "siliconflow",
        label: "SiliconFlow",
        base_url: "https://api.siliconflow.cn/v1",
        models: &["deepseek-ai/DeepSeek-V3"],
    },
    KnownProvider {
        id: "moonshot",
        label: "Moonshot Kimi",
        base_url: "https://api.moonshot.ai/v1",
        models: &["kimi-k2-0905-preview"],
    },
    KnownProvider {
        id: "zhipu",
        label: "Zhipu GLM",
        base_url: "https://open.bigmodel.cn/api/paas/v4",
        models: &["glm-4.6"],
    },
    KnownProvider {
        id: "dashscope",
        label: "Qwen DashScope",
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        models: &["qwen3-coder-plus", "qwen-max"],
    },
    KnownProvider {
        id: "minimax",
        label: "MiniMax",
        base_url: "https://api.minimax.io/v1",
        models: &["MiniMax-M2"],
    },
    KnownProvider {
        id: "synthetic",
        label: "Synthetic",
        base_url: "https://api.synthetic.new/v1",
        models: &["hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"],
    },
    KnownProvider {
        id: "opencode-go",
        label: "OpenCode Go",
        base_url: "https://api.opencode.ai/v1",
        models: &["deepseek-v4.1-flash"],
    },
    KnownProvider {
        id: "github-models",
        label: "GitHub Models",
        base_url: "https://models.github.ai/inference",
        models: &["openai/gpt-4.1"],
    },
    KnownProvider {
        id: "azure-openai",
        label: "Azure OpenAI",
        base_url: "https://YOUR-RESOURCE.openai.azure.com/openai/v1",
        models: &["gpt-4.1"],
    },
    KnownProvider {
        id: "ollama",
        label: "Ollama (local)",
        base_url: "http://127.0.0.1:11434/v1",
        models: &["qwen3", "deepseek-r1", "llama3"],
    },
    KnownProvider {
        id: "lmstudio",
        label: "LM Studio (local)",
        base_url: "http://127.0.0.1:1234/v1",
        models: &["local-model"],
    },
    KnownProvider {
        id: "vllm",
        label: "vLLM (local)",
        base_url: "http://127.0.0.1:8000/v1",
        models: &["local-model"],
    },
    KnownProvider {
        id: "llamacpp",
        label: "llama.cpp server",
        base_url: "http://127.0.0.1:8080/v1",
        models: &["local-model"],
    },
];

fn session_entries(snapshot: &Value, query: &str) -> Vec<(String, String, String, u64)> {
    let needle = query.trim().to_lowercase();
    let mut rows: Vec<(u64, String, String, String)> = snapshot
        .get("sessions")
        .and_then(Value::as_array)
        .map_or_default(|sessions| {
            sessions
                .iter()
                .filter_map(|item| {
                    let id = item.get("id").and_then(Value::as_str)?.to_owned();
                    let title = item
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("Session")
                        .to_owned();
                    let status = item
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("idle")
                        .to_owned();
                    let updated = item.get("updated_at").and_then(Value::as_u64).unwrap_or(0);
                    if !needle.is_empty()
                        && !title.to_lowercase().contains(&needle)
                        && !id.to_lowercase().contains(&needle)
                        && !status.to_lowercase().contains(&needle)
                    {
                        return None;
                    }
                    Some((updated, id, title, status))
                })
                .collect()
        });
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    rows.into_iter()
        .map(|(updated, id, title, status)| (id, title, status, updated))
        .collect()
}

fn provider_index(query: &str, custom: IncludeCustom) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    let mut out: Vec<usize> = KNOWN_PROVIDERS
        .iter()
        .enumerate()
        .filter(|(_, provider)| {
            needle.is_empty()
                || provider.id.contains(&needle)
                || provider.label.to_lowercase().contains(&needle)
        })
        .map(|(index, _)| index)
        .collect();
    if custom.is_included() {
        out.push(KNOWN_PROVIDERS.len());
    }
    out
}

fn connect_provider_action(
    client: &BackendClient,
    provider: &str,
    base_url: &str,
    api_key: &str,
    view: &mut ViewState,
) -> bool {
    if provider.trim().is_empty() || base_url.trim().is_empty() || api_key.is_empty() {
        view.error = Some(String::from(
            "provider id, base URL and API key are required",
        ));
        return false;
    }
    let action = json!({
        "type": "provider_connect",
        "provider": provider.trim(),
        "base_url": base_url.trim(),
        "api_key": api_key,
    });
    match client.action(&action) {
        Ok(value) => {
            if let Some(error) = value.get("error").and_then(Value::as_str) {
                view.error = Some(format!("provider connection failed: {error}"));
                return false;
            }
            let models: Vec<String> = value
                .get("provider_models")
                .and_then(Value::as_array)
                .map_or_default(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                });
            view.provider_models = models;
            view.provider_models_selected = 0;
            view.provider_key.clear();
            view.provider_step = 5;
            view.error = None;
            true
        }
        Err(error) => {
            view.error = Some(format!("provider connection failed: {error}"));
            false
        }
    }
}

fn persist_preferences(catalogs: &UiCatalogs, style: &str, theme: &str, view: &mut ViewState) {
    if let Err(error) = catalogs.save_preferences(
        theme,
        style,
        Transparency::from(view.display.transparent_background),
        CopyOnSelect::from(view.input.copy_on_select),
        view.currency.as_deref(),
    ) {
        view.error = Some(format!("preferences save failed: {error}"));
    }
}

/// Arguments for palette action execution.
struct PaletteArgs<'a> {
    client: &'a BackendClient,
    id: &'a str,
    snapshot: &'a Value,
    style: &'a mut String,
    theme: &'a mut String,
    view: &'a mut ViewState,
    catalogs: &'a mut UiCatalogs,
}

fn execute_palette(
    client: &BackendClient,
    id: &str,
    snapshot: &Value,
    style: &mut String,
    theme: &mut String,
    view: &mut ViewState,
    catalogs: &mut UiCatalogs,
) {
    let mut args = PaletteArgs {
        client,
        id,
        snapshot,
        style,
        theme,
        view,
        catalogs,
    };
    if palette_navigation(&mut args) {
        return;
    }
    if palette_plugin_memory(&mut args) {
        return;
    }
    if palette_registry(&mut args) {
        return;
    }
    if palette_automation_notifications(&mut args) {
        return;
    }
    if palette_automation_runs(&mut args) {
        return;
    }
    if palette_style_and_cells(&mut args) {
        return;
    }
    palette_actions_queue(&mut args);
    palette_actions_selection(&mut args);
    palette_actions_attachments_manage(&mut args);
    palette_actions_attachments_details(&mut args);
    palette_actions_menus(&mut args);
    palette_actions_modals(&mut args);
}

fn palette_navigation(args: &mut PaletteArgs<'_>) -> bool {
    let client = args.client;
    let id = args.id;
    let snapshot = args.snapshot;
    let view = &mut *args.view;
    if let Some(session) = id.strip_prefix("session:") {
        let _ = report_action(
            client,
            &json!({"type": "select_session", "session": session}),
            view,
        );
        return true;
    }
    if let Some(name) = id.strip_prefix("tab:") {
        if let Some(target) = crate::tabs::resolve_tab_target(snapshot, name) {
            view.switch_target(&target);
        }
        return true;
    }
    if let Some(index) = id
        .strip_prefix("terminal:")
        .and_then(|value| value.parse::<usize>().ok())
    {
        let count = snapshot
            .get("terminals")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        if index < count {
            view.switch_tab(Tab::Repl);
            view.repl_selected = index;
            view.scroll = 0;
        }
        return true;
    }
    if id == "tab_next" || id == "tab_prev" {
        let targets = strip_targets(snapshot);
        if !targets.is_empty() {
            let current = active_strip_index(snapshot, view);
            let index = if id == "tab_next" {
                (current + 1) % targets.len()
            } else {
                (current + targets.len() - 1) % targets.len()
            };
            view.switch_target(&targets[index]);
        }
        return true;
    }
    false
}

fn palette_plugin_memory(args: &mut PaletteArgs<'_>) -> bool {
    let client = args.client;
    let id = args.id;
    let snapshot = args.snapshot;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let view = &mut *args.view;
    let catalogs = &mut *args.catalogs;
    if let Some(action_id) = id.strip_prefix("plugin_action:") {
        invoke_plugin_action(client, action_id, snapshot, style, theme, view, catalogs);
        return true;
    }
    if let Some(command_id) = id.strip_prefix("plugin_command:") {
        if invoke_plugin_command(client, command_id, snapshot, style, theme, view, catalogs)
            && view.draft.trim().starts_with('/')
        {
            view.draft.clear();
            view.cursor = 0;
        }
        return true;
    }
    if id == "memory_toggle" {
        let enabled = snapshot
            .get("memory")
            .and_then(|memory| memory.get("policy"))
            .and_then(|policy| policy.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if report_action(
            client,
            &json!({"type": "memory_configure", "enabled": !enabled}),
            view,
        ) {
            view.notice = Some(String::from(if enabled {
                "Persistent memory disabled"
            } else {
                "Persistent memory enabled"
            }));
        }
        return true;
    }
    if id == "memory_clear" {
        if report_action(
            client,
            &json!({"type": "memory_clear", "scope": "workspace"}),
            view,
        ) {
            view.notice = Some(String::from("Workspace memories cleared"));
        }
        return true;
    }
    if id == "session_search_open" {
        view.modal = Some(String::from("session_search"));
        view.session_search_query.clear();
        view.session_search_hits.clear();
        return true;
    }
    if id == "session_search_rebuild" {
        if report_action(client, &json!({"type": "session_search_rebuild"}), view) {
            view.notice = Some(String::from("Session search index rebuilt"));
        }
        return true;
    }
    false
}

fn palette_registry(args: &mut PaletteArgs<'_>) -> bool {
    let client = args.client;
    let id = args.id;
    let view = &mut *args.view;
    for (prefix, action_type, verb) in [
        (
            "plugin_registry_preview:",
            "plugin_registry_preview",
            "preview",
        ),
        (
            "plugin_registry_install:",
            "plugin_registry_install",
            "install",
        ),
        (
            "plugin_registry_update:",
            "plugin_registry_update",
            "update",
        ),
        (
            "plugin_registry_disable:",
            "plugin_registry_disable",
            "disable",
        ),
        (
            "plugin_registry_enable:",
            "plugin_registry_enable",
            "enable",
        ),
        (
            "plugin_registry_rollback:",
            "plugin_registry_rollback",
            "rollback",
        ),
    ] {
        if let Some(package) = id.strip_prefix(prefix) {
            if report_action(
                client,
                &json!({"type": action_type, "package": package}),
                view,
            ) {
                view.notice = Some(format!("Registry {verb}: {package}"));
            }
            return true;
        }
    }
    false
}

fn palette_automation_notifications(args: &mut PaletteArgs<'_>) -> bool {
    let client = args.client;
    let id = args.id;
    let snapshot = args.snapshot;
    let view = &mut *args.view;
    if id == "automation_pause" {
        if report_action(client, &json!({"type": "automation_pause"}), view) {
            view.notice = Some(String::from("Automation scheduler paused"));
        }
        return true;
    }
    if id == "automation_resume" {
        if report_action(client, &json!({"type": "automation_resume"}), view) {
            view.notice = Some(String::from("Automation scheduler resumed"));
        }
        return true;
    }
    if id == "notification_toggle" {
        let enabled = snapshot
            .get("notifications")
            .and_then(|data| data.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if report_action(
            client,
            &json!({"type": "notification_settings", "enabled": !enabled}),
            view,
        ) {
            view.notice = Some(String::from(if enabled {
                "Notifications disabled"
            } else {
                "Notifications enabled"
            }));
        }
        return true;
    }
    if id == "notification_test" {
        if report_action(
            client,
            &json!({"type": "notification_test", "event": "test"}),
            view,
        ) {
            view.notice = Some(String::from("Notification test requested"));
        }
        return true;
    }
    if id == "notification_clear_quiet" {
        if report_action(
            client,
            &json!({"type": "notification_quiet", "clear": true}),
            view,
        ) {
            view.notice = Some(String::from("Notification quiet hours cleared"));
        }
        return true;
    }
    false
}

fn palette_automation_runs(args: &mut PaletteArgs<'_>) -> bool {
    let client = args.client;
    let id = args.id;
    let snapshot = args.snapshot;
    let view = &mut *args.view;
    if let Some(automation_id) = id.strip_prefix("automation_run:") {
        if report_action(
            client,
            &json!({"type": "automation_run_now", "id": automation_id}),
            view,
        ) {
            view.notice = Some(format!("Automation {automation_id} run requested"));
        }
        return true;
    }
    if let Some(automation_id) = id.strip_prefix("automation_toggle:") {
        let enabled = snapshot
            .get("automations")
            .and_then(|data| data.get("automations"))
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item.get("id").and_then(Value::as_str) == Some(automation_id))
            })
            .and_then(|item| item.get("enabled").and_then(Value::as_bool))
            .unwrap_or(false);
        let action_type = if enabled {
            "automation_disable"
        } else {
            "automation_enable"
        };
        if report_action(
            client,
            &json!({"type": action_type, "id": automation_id}),
            view,
        ) {
            view.notice = Some(format!(
                "Automation {automation_id} {}",
                if enabled { "disabled" } else { "enabled" }
            ));
        }
        return true;
    }
    if let Some(occurrence) = id.strip_prefix("automation_approve:") {
        if report_action(
            client,
            &json!({"type": "automation_approve", "occurrence": occurrence, "approve": true}),
            view,
        ) {
            view.notice = Some(format!("Automation occurrence {occurrence} approved"));
        }
        return true;
    }
    if let Some(occurrence) = id.strip_prefix("automation_deny:") {
        if report_action(
            client,
            &json!({"type": "automation_approve", "occurrence": occurrence, "approve": false}),
            view,
        ) {
            view.notice = Some(format!("Automation occurrence {occurrence} denied"));
        }
        return true;
    }
    false
}

fn palette_style_and_cells(args: &mut PaletteArgs<'_>) -> bool {
    let client = args.client;
    let id = args.id;
    let snapshot = args.snapshot;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let view = &mut *args.view;
    let catalogs = &mut *args.catalogs;
    if let Some(name) = id.strip_prefix("plugin_style:") {
        apply_style_choice(client, snapshot, style, theme, view, catalogs, name);
        return true;
    }
    if let Some(name) = id.strip_prefix("plugin_theme:") {
        name.clone_into(theme);
        if let Ok(resolved) = catalogs.themes.get(name) {
            view.theme_override = Some(resolved.clone());
        }
        if snapshot.get("plugin_control").is_some() {
            let _ = report_action(
                client,
                &json!({"type": "plugin_control", "action": {"type": "apply", "theme": name}}),
                view,
            );
        }
        persist_preferences(catalogs, style, theme, view);
        return true;
    }
    if id == "cell:toggle_all" {
        toggle_all_cells(snapshot, view);
        return true;
    }
    if let Some(key) = id.strip_prefix("cell:toggle:") {
        toggle_cell_by_key(snapshot, view, key);
        return true;
    }
    if let Some(show_id) = id.strip_prefix("show:toggle:") {
        toggle_show(view, show_id);
        return true;
    }
    false
}

fn palette_actions_queue(args: &mut PaletteArgs<'_>) {
    let client = args.client;
    let id = args.id;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let view = &mut *args.view;
    let catalogs = &mut *args.catalogs;
    match id {
        "init_agents" => {
            view.draft = String::from(
                "Inspect this workspace and initialize an AGENTS.md at the workspace root.                  Cover only verified build, test and style commands, repository layout and conventions.                  Do not include secrets or permission grants. If AGENTS.md exists, propose a merge instead of replacing it.",
            );
            view.notice = Some(String::from("AGENTS.md prompt ready; press Enter to run"));
        }
        "new_session" => {
            if report_action(client, &new_session_action(client), view) {
                view.search = None;
                view.expanded_shows.clear();
                view.clear_cell_state();
            }
        }
        "toggle_sidebar" => view.display.sidebar_visible = !view.display.sidebar_visible,
        "jump_current" => view.jump_to_current(),
        "queue_take_next" => match client.action(&json!({"type": "queue_take"})) {
            Ok(value) => {
                if let Some(text) = value
                    .get("taken")
                    .and_then(|taken| taken.get("text"))
                    .and_then(Value::as_str)
                {
                    text.clone_into(&mut view.draft);
                    view.cursor = view.draft.chars().count();
                    view.error = None;
                } else {
                    view.error = Some(String::from("no queued prompt to take back"));
                }
            }
            Err(error) => {
                view.error = Some(clean_backend_error(&error.to_string()));
            }
        },
        "queue_toggle_mode" => toggle_queue_mode(view),
        "queue_clear" => {
            let _ = report_action(client, &json!({"type": "queue_clear"}), view);
        }
        "queue_resume" => {
            let _ = report_action(client, &json!({"type": "queue_resume"}), view);
        }
        "toggle_copy_on_select" => {
            view.input.copy_on_select = !view.input.copy_on_select;
            persist_preferences(catalogs, style, theme, view);
            view.notice = Some(format!(
                "Copy on select: {}",
                if view.input.copy_on_select {
                    "on"
                } else {
                    "off"
                }
            ));
        }
        _ => {}
    }
}

fn palette_actions_selection(args: &mut PaletteArgs<'_>) {
    let client = args.client;
    let id = args.id;
    let view = &mut *args.view;
    match id {
        "clear_selection" => {
            view.selection = None;
            view.notice = Some(String::from("Selection cleared"));
        }
        "select_all_visible" => {
            let metrics = view.conversation_metrics.get();
            if metrics.content_height == 0 || metrics.viewport_w == 0 {
                view.notice = Some(String::from("No rendered conversation text to select"));
            } else {
                let clip = view.selection_clip.get().unwrap_or_else(|| {
                    crate::render::SelectionClip::new(
                        metrics.viewport_x,
                        metrics.viewport_y,
                        metrics.viewport_w,
                        metrics.content_height,
                    )
                });
                view.selection = Some(crate::render::TextSelection {
                    anchor: crate::render::TextPoint {
                        x: clip.x,
                        y: clip.y,
                    },
                    focus: crate::render::TextPoint {
                        x: clip.x + clip.w.saturating_sub(1),
                        y: clip.y + clip.h.saturating_sub(1),
                    },
                });
                view.suspend_auto_follow_for_selection();
                view.notice = Some(format!(
                    "Selected {} visible conversation line(s)",
                    metrics.content_height
                ));
            }
        }
        "rewind_conversation" => {
            open_rewind_modal(client, view, RewindOutcome::Rewind, WorkspaceRestore::Keep);
        }
        "rewind_conversation_workspace" => open_rewind_modal(
            client,
            view,
            RewindOutcome::Rewind,
            WorkspaceRestore::Restore,
        ),
        "fork_conversation" => {
            open_rewind_modal(client, view, RewindOutcome::Fork, WorkspaceRestore::Keep);
        }
        "undo_rewind" if report_action(client, &json!({"type": "rewind_undo"}), view) => {
            view.selection = None;
            view.jump_to_current();
            view.notice = Some(String::from(
                "Conversation rewind undone; files and kernel state are unchanged",
            ));
        }
        _ => {}
    }
}

fn palette_actions_attachments_manage(args: &mut PaletteArgs<'_>) {
    let client = args.client;
    let id = args.id;
    let snapshot = args.snapshot;
    let view = &mut *args.view;
    match id {
        "attachments_attach_path" => {
            view.attach_path_draft.clear();
            view.modal = Some(String::from("attach_path"));
        }
        "attachments_attach_clipboard" => {
            paste_into_draft_with_client(client, view);
        }
        "attachments_manage" => {
            if let Ok(value) = client.action(&json!({"type": "attachment_list"}))
                && let Some(items) = value.get("items").and_then(Value::as_array)
            {
                view.attachment_metadata.clear();
                for item in items {
                    if let Some(id) = item.get("id").and_then(Value::as_str) {
                        view.attachment_metadata.insert(id.to_owned(), item.clone());
                    }
                }
            }
            view.attachment_selected = 0;
            view.modal = Some(String::from("attachments"));
        }
        "copy_last_source" => match last_assistant_source(snapshot) {
            Some(source) => copy_text_to_clipboard(&source, "", view),
            None => view.notice = Some(String::from("No assistant response to copy")),
        },
        "copy_last_code_block" => match last_assistant_source(snapshot)
            .as_deref()
            .and_then(first_code_block)
        {
            Some(code) => copy_text_to_clipboard(&code, "", view),
            None => view.notice = Some(String::from("No fenced code block in the last response")),
        },
        "attachments_remove_last" => {
            if remove_last_attachment_mention(&mut view.draft) {
                view.cursor = view.cursor.min(view.draft.chars().count());
                view.notice = Some(String::from("Removed last attachment mention"));
            } else {
                view.notice = Some(String::from("No attachment mention in draft"));
            }
        }
        "attachments_clear" => {
            if clear_attachment_mentions(&mut view.draft) {
                view.cursor = 0;
                view.notice = Some(String::from("Cleared attachment mentions"));
            } else {
                view.notice = Some(String::from("No attachment mentions in draft"));
            }
        }
        _ => {}
    }
}

fn palette_actions_attachments_details(args: &mut PaletteArgs<'_>) {
    let client = args.client;
    let id = args.id;
    let snapshot = args.snapshot;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let view = &mut *args.view;
    let catalogs = &mut *args.catalogs;
    match id {
        "attachments_details" => {
            let mention = crate::render::draft_attachments(&view.draft).pop();
            if let Some((id, _)) = mention {
                match client.action(&json!({"type": "attachment_get", "id": id})) {
                    Ok(value) => {
                        let meta = value.get("attachment").cloned().unwrap_or(Value::Null);
                        view.notice = Some(
                            replen_ui::projection::AttachmentProjection::from_json(&meta)
                                .named_detail(),
                        );
                    }
                    Err(error) => {
                        view.notice = Some(format!("Attachment preview failed: {error}"));
                    }
                }
            } else {
                view.notice = Some(String::from("No attachment mention in draft"));
            }
        }
        "attachments_list" => match client.action(&json!({"type": "attachment_list"})) {
            Ok(value) => {
                let items = value.get("items").and_then(Value::as_array);
                let count = items.map_or(0, Vec::len);
                let names = items.map_or_default(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.get("name").and_then(Value::as_str))
                        .take(4)
                        .collect::<Vec<_>>()
                        .join(", ")
                });
                view.notice = Some(if count == 0 {
                    String::from("No session attachments")
                } else {
                    format!("{count} attachment(s): {names}")
                });
            }
            Err(error) => {
                view.notice = Some(format!("Attachment list failed: {error}"));
            }
        },
        "toggle_transparent_background" => {
            view.display.transparent_background = !view.display.transparent_background;
            persist_preferences(catalogs, style, theme, view);
        }
        "next_session" => switch_session(client, snapshot, 1, view),
        "prev_session" => switch_session(client, snapshot, -1, view),
        "style_cycle" => cycle_style(client, snapshot, style, theme, catalogs, view),
        _ => {}
    }
}

fn palette_actions_menus(args: &mut PaletteArgs<'_>) {
    let id = args.id;
    let snapshot = args.snapshot;
    let style = &mut *args.style;
    let theme = &mut *args.theme;
    let view = &mut *args.view;
    let catalogs = &mut *args.catalogs;
    match id {
        "sessions_menu" => {
            view.modal = Some(String::from("sessions"));
            view.sessions_query.clear();
            view.sessions_selected = 0;
            view.flow.sessions_filter_mode = false;
            view.sessions_selected_id = None;
            view.sessions_delete_armed = None;
            view.sessions_delete_armed_at = None;
        }
        "theme_menu" => {
            open_picker("theme", snapshot, style, theme, view, catalogs);
        }
        "style_menu" => {
            open_picker("skin", snapshot, style, theme, view, catalogs);
        }
        "providers_menu" => {
            view.modal = Some(String::from("providers"));
            view.provider_query.clear();
            view.provider_selected = 0;
            view.provider_step = 0;
            view.provider_id.clear();
            view.provider_base.clear();
            view.provider_key.clear();
            view.provider_models.clear();
            view.provider_models_selected = 0;
        }
        "workspace_picker" => {
            view.modal = Some(String::from("workspace_picker"));
            view.workspace_draft.clear();
            view.workspace_selected = 0;
        }
        "new_session_path" => {
            view.modal = Some(String::from("new_session_path"));
            snapshot
                .get("workspace")
                .and_then(|workspace| workspace.get("path").or(Some(workspace)))
                .and_then(Value::as_str)
                .unwrap_or("")
                .clone_into(&mut view.new_workspace_draft);
        }
        "theme_picker" | "edit_theme" => {
            open_picker("theme", snapshot, style, theme, view, catalogs);
            if id == "edit_theme" {
                let source = theme.clone();
                open_theme_editor(&source, theme, view, catalogs);
            }
        }
        "skin_picker" => open_picker("skin", snapshot, style, theme, view, catalogs),
        "effort_picker" => open_picker("effort", snapshot, style, theme, view, catalogs),
        "model_picker" => open_picker("model", snapshot, style, theme, view, catalogs),
        _ => {}
    }
}

fn palette_actions_modals(args: &mut PaletteArgs<'_>) {
    let client = args.client;
    let id = args.id;
    let snapshot = args.snapshot;
    let view = &mut *args.view;
    match id {
        "agent_cycle" => cycle_agent(client, snapshot, view),
        "send_now" => {
            let _ = begin_send_now(client, snapshot, view);
        }
        "stop" => {
            if matches!(status_of(snapshot), "streaming" | "permission") {
                report_action(client, &json!({"type": "cancel"}), view);
            }
        }
        "search" => {
            view.search_query = view.search.clone().unwrap_or_default();
            view.modal = Some(String::from("search"));
        }
        "help" => view.modal = Some(String::from("help")),
        "permission_modal" => view.modal = Some(String::from("permission")),
        "plugin_control" => view.modal = Some(String::from("plugin_control")),
        "connect_provider" => {
            view.modal = Some(String::from("connect_provider"));
            view.connect_provider.clear();
            view.connect_key.clear();
            view.input.connect_key_step = false;
        }
        "approve_permission" => decide_permission(client, snapshot, "approve", view),
        "deny_permission" => decide_permission(client, snapshot, "deny", view),
        "rename_session" => {
            open_rename_modal(snapshot, view);
        }
        "delete_session" => view.modal = Some(String::from("confirm_delete")),
        "close_session_tab" => {
            if let Some(id) = active_session_id(snapshot) {
                close_session_tab(client, snapshot, view, id);
            }
        }
        "reopen_session_tab" => reopen_closed_session_tab(client, snapshot, view),
        _ => {}
    }
}

fn cycle_search(buffer: &CellBuffer, view: &mut ViewState, previous: SearchStep) {
    if view.search.is_none() {
        return;
    }
    let count = footer_match_count(buffer);
    if count == 0 {
        view.search_selected = 0;
        return;
    }
    if previous.is_previous() {
        view.search_selected = if view.search_selected == 0 {
            count - 1
        } else {
            view.search_selected - 1
        };
    } else {
        view.search_selected = (view.search_selected + 1) % count;
    }
}

fn footer_match_count(buffer: &CellBuffer) -> usize {
    for y in 0..buffer.height() {
        let row = buffer.row_text(y);
        if let Some(index) = row.find("Search:") {
            let rest = &row[index..];
            for token in rest.split_whitespace() {
                if let Some((left, right)) = token.split_once('/')
                    && left.chars().all(|ch| ch.is_ascii_digit())
                    && !left.is_empty()
                    && let Ok(count) = right.parse::<usize>()
                {
                    return count;
                }
            }
        }
    }
    0
}

fn sync_plugin_control(args: PluginControlArgs<'_>) {
    let PluginControlArgs {
        snapshot,
        catalogs,
        last_control,
        view,
        style,
        theme,
        apply_default_style,
        apply_default_theme,
    } = args;
    let Some(control) = snapshot
        .get("plugin_control")
        .filter(|control| !control.is_null())
    else {
        return;
    };
    if last_control.as_ref() == Some(control) {
        view.session_tabs = catalogs.session_tabs.clone();
        view.region_overlay.clone_from(&catalogs.region_overlay);
        return;
    }
    let first_control = last_control.is_none();
    *last_control = Some(control.clone());
    match catalogs.apply_plugin_control(control) {
        Ok(()) => {
            let ignore_default = fault::active("ignore-plugin-default");
            if first_control
                && apply_default_style
                && !ignore_default
                && let Some(default) = catalogs.default_style.clone()
                && catalogs.styles.get(&default).is_some()
            {
                *style = default;
            }
            if first_control
                && apply_default_theme
                && !ignore_default
                && let Some(default) = catalogs.default_theme.clone()
                && catalogs.themes.get(&default).is_ok()
            {
                *theme = default;
            }
        }
        Err(error) => {
            view.error = Some(format!("plugin control rejected: {error}"));
        }
    }
    view.session_tabs = catalogs.session_tabs.clone();
    view.region_overlay.clone_from(&catalogs.region_overlay);
}

/// Open the kernel error/crash popup once per reported generation.
fn sync_kernel_popup(state: &Value, view: &mut ViewState, seen: &mut Option<u64>) {
    let Some(kernel) = state.get("kernel") else {
        return;
    };
    let generation = kernel
        .get("generation")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let state_name = kernel.get("state").and_then(Value::as_str).unwrap_or("");
    let crashed = kernel
        .get("crashed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let error = kernel.get("error").and_then(Value::as_str);
    let bad = crashed || matches!(state_name, "error" | "crashed");
    let Some(error) = error.filter(|_| bad) else {
        return;
    };
    if *seen == Some(generation) {
        return;
    }
    *seen = Some(generation);
    let restarts = kernel.get("restarts").and_then(Value::as_u64).unwrap_or(0);
    let pid = kernel
        .get("pid")
        .and_then(Value::as_u64)
        .map_or_else(|| String::from("-"), |pid| pid.to_string());
    view.kernel_popup_title = Some(if crashed {
        String::from("Kernel crashed")
    } else {
        String::from("Kernel error")
    });
    view.kernel_popup = Some(format!(
        "{error}\n\nstate: {state_name}   restarts: {restarts}   pid: {pid}"
    ));
}

fn status_of(snapshot: &Value) -> &str {
    snapshot
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("idle")
}

/// Whether the run is genuinely animating streaming output. Wire status stays
/// `streaming` for busy clients, but waiting for a model reply or running a
/// tool must not animate a streaming spinner.
fn streaming_animation_active(snapshot: &Value) -> bool {
    let status = status_of(snapshot);
    if !matches!(status, "streaming" | "permission") {
        return false;
    }
    let phase = snapshot
        .get("run_state")
        .and_then(|run| run.get("phase"))
        .and_then(Value::as_str)
        .unwrap_or("");
    !matches!(phase, "waiting_model" | "tool")
}

fn tool_cards_animation_active(snapshot: &Value) -> bool {
    snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .is_some_and(|blocks| {
            blocks.iter().any(|block| {
                block.get("type").and_then(Value::as_str) == Some("cell")
                    && block.get("state").and_then(Value::as_str) == Some("running")
            })
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardActivity {
    Running,
    Settled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardMotion {
    Animate,
    Reduced,
}

fn tool_card_states(snapshot: &Value) -> Vec<(String, CardActivity)> {
    let loaded_start = crate::transcript_window::transcript_start(snapshot);
    snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |blocks| {
            blocks
                .iter()
                .enumerate()
                .filter_map(|(index, block)| {
                    if block.get("type").and_then(Value::as_str) != Some("cell") {
                        return None;
                    }
                    let displays = block.get("displays").and_then(Value::as_array)?;
                    if displays.is_empty() {
                        return None;
                    }
                    let key = crate::views::cell_key(block, loaded_start.saturating_add(index));
                    let activity = if block.get("state").and_then(Value::as_str) == Some("running")
                    {
                        CardActivity::Running
                    } else {
                        CardActivity::Settled
                    };
                    Some((key, activity))
                })
                .collect()
        })
}

/// Track running-to-settled tool card transitions and expose the reveal age
/// map the renderer reads. Returns true when the caller should redraw.
fn update_card_reveals(
    cards: &[(String, CardActivity)],
    active: &mut BTreeSet<String>,
    settled_at: &mut BTreeMap<String, u64>,
    elapsed: &mut BTreeMap<String, u64>,
    motion: CardMotion,
    now_ms: u64,
) -> bool {
    let had_state = !active.is_empty() || !settled_at.is_empty() || !elapsed.is_empty();
    if motion == CardMotion::Reduced {
        active.clear();
        settled_at.clear();
        elapsed.clear();
        return had_state;
    }
    let mut changed = false;
    let mut next_active = BTreeSet::new();
    for (key, activity) in cards {
        if *activity == CardActivity::Running {
            next_active.insert(key.clone());
            if settled_at.remove(key).is_some() {
                changed = true;
            }
        } else if active.contains(key) && !settled_at.contains_key(key) {
            settled_at.insert(key.clone(), now_ms);
            changed = true;
        }
    }
    if *active != next_active {
        *active = next_active;
        changed = true;
    }
    let before = settled_at.len();
    settled_at
        .retain(|_, start| now_ms.saturating_sub(*start) < crate::render::CARD_REVEAL_WINDOW_MS);
    if settled_at.len() != before {
        changed = true;
    }
    let had_elapsed = !elapsed.is_empty();
    elapsed.clear();
    for (key, start) in settled_at.iter() {
        elapsed.insert(key.clone(), now_ms.saturating_sub(*start));
    }
    changed || had_elapsed || !elapsed.is_empty()
}

fn session_title(snapshot: &Value) -> String {
    snapshot
        .get("session")
        .and_then(|session| session.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

/// The tab Ctrl-R/Alt-R renames: the hovered session tab when the pointer is
/// over one, else the active session. Returns (session id, current title).
fn rename_target_for(snapshot: &Value, view: &ViewState) -> (String, String) {
    let active_id = snapshot
        .get("session")
        .and_then(|session| session.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let hovered_id = view.hovered.as_deref().and_then(|hovered| {
        hovered
            .strip_prefix("session-close:")
            .or_else(|| hovered.strip_prefix("session:"))
            .filter(|id| *id != "new")
    });
    let id = hovered_id
        .filter(|id| {
            snapshot
                .get("open_sessions")
                .or_else(|| snapshot.get("sessions"))
                .and_then(Value::as_array)
                .is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item.get("id").and_then(Value::as_str) == Some(*id))
                })
        })
        .map_or(active_id, str::to_owned);
    let title = snapshot
        .get("open_sessions")
        .or_else(|| snapshot.get("sessions"))
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("id").and_then(Value::as_str) == Some(id.as_str()))
        })
        .and_then(|item| item.get("title").and_then(Value::as_str))
        .map_or_else(|| session_title(snapshot), str::to_owned);
    (id, title)
}

fn open_rename_modal(snapshot: &Value, view: &mut ViewState) {
    let (id, title) = rename_target_for(snapshot, view);
    view.rename_draft = title;
    view.rename_target = if id.is_empty() { None } else { Some(id) };
    view.modal = Some(String::from("rename"));
}

/// Whether the process is running on an interactive terminal.
#[must_use]
pub fn is_interactive_terminal() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

#[cfg(test)]
mod tests {
    use super::{
        CardActivity, CardMotion, RewindOutcome, ScrollDirection, SubmitMode, WorkspaceRestore,
        execute_palette, handle_repl_cell_key, handle_wheel, streaming_animation_active,
        update_card_reveals,
    };
    use crate::BackendClient;
    use crate::ViewState;
    use crate::custom::UiCatalogs;
    use crate::preferences::Preferences;
    use crate::render_snapshot_view_frame;
    use crate::tabs::Tab;
    use crossterm::event::{KeyCode, KeyModifiers};
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::path::{Path, PathBuf};

    fn theme() -> replen_ui::Theme {
        UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .unwrap_or_else(|_| panic!("theme"))
            .clone()
    }

    fn snapshot() -> serde_json::Value {
        json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "model": "m", "agent": "implementer", "status": "complete", "effort": "low"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [],
            "context": {"rounds": []},
            "repl": {"cells": [
                {"n": 0, "state": "ok", "code": "value = 1", "stdout": "", "result": "", "annotations": []},
                {"n": 1, "state": "ok", "code": "value = 2", "stdout": "", "result": "", "annotations": []}
            ]}
        })
    }

    #[test]
    fn jump_to_current_returns_to_live_edge_and_new_output_does_not_move_detached_view() {
        let mut snapshot = snapshot();
        let mut blocks = Vec::new();
        for index in 0..18 {
            blocks.push(json!({
                "type": "user", "id": format!("user-{index}"),
                "text": format!("question {index}")
            }));
            blocks.push(json!({
                "type": "say", "id": format!("say-{index}"), "say_kind": "markdown",
                "title": "", "text": format!("answer {index}\n\nsecond line for {index}")
            }));
        }
        snapshot["transcript"] = json!(blocks);
        snapshot["status"] = json!("streaming");
        let theme = theme();
        let mut view = ViewState {
            tab: Tab::Conversation,
            ..ViewState::default()
        };

        let (buffer, regions) =
            render_snapshot_view_frame(&snapshot, 80, 24, "loom", "ayu-slate", &view);
        assert!(!(0..buffer.height()).any(|y| buffer.row_text(y).contains("Jump to current")));
        assert!(
            regions
                .regions()
                .iter()
                .all(|region| region.id != "conversation.jump_current")
        );

        handle_wheel(
            &snapshot,
            &mut view,
            ScrollDirection::Up,
            KeyModifiers::NONE,
            80,
            24,
            &theme,
        );
        assert!(view.conversation_detached());
        let top_before = view.detached_top.unwrap_or_else(|| panic!("anchored top"));
        let (buffer, regions) =
            render_snapshot_view_frame(&snapshot, 80, 24, "loom", "ayu-slate", &view);
        let jump = regions
            .regions()
            .iter()
            .find(|region| region.id == "conversation.jump_current")
            .unwrap_or_else(|| panic!("jump button region"));
        assert!(buffer.row_text(jump.rect.y).contains("Jump to current"));

        // More output arrives while the reader is detached: the anchored top
        // line stays fixed, and the button advertises the new output.
        snapshot["transcript"]
            .as_array_mut()
            .unwrap_or_else(|| panic!("transcript"))
            .push(json!({
                "type": "say", "id": "say-new", "say_kind": "markdown",
                "title": "", "text": "new output".repeat(40)
            }));
        let (_, region_before) =
            render_snapshot_view_frame(&snapshot, 80, 24, "loom", "ayu-slate", &view);
        assert_eq!(view.detached_top, Some(top_before));
        let _ = region_before;
        let (buffer, _) = render_snapshot_view_frame(&snapshot, 80, 24, "loom", "ayu-slate", &view);
        assert!((0..buffer.height()).any(|y| buffer.row_text(y).contains("Jump to current · new")));

        // Jumping reattaches and hides the button again.
        execute_palette(
            &BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client")),
            "jump_current",
            &snapshot,
            &mut String::from("loom"),
            &mut String::from("ayu-slate"),
            &mut view,
            &mut UiCatalogs::bundled(),
        );
        assert!(!view.conversation_detached());
        let (buffer, regions) =
            render_snapshot_view_frame(&snapshot, 80, 24, "loom", "ayu-slate", &view);
        assert!(!(0..buffer.height()).any(|y| buffer.row_text(y).contains("Jump to current")));
        assert!(
            regions
                .regions()
                .iter()
                .all(|region| region.id != "conversation.jump_current")
        );
    }

    #[test]
    fn wheel_direction_is_consistent_and_debug_raw_is_not_inverted() {
        let mut snapshot = snapshot();
        snapshot["repl"]["cells"][0]["code"] = json!(
            (0..60)
                .map(|n| format!("line_{n} = {n}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let theme = theme();
        let mut view = ViewState {
            tab: Tab::Conversation,
            ..ViewState::default()
        };
        handle_wheel(
            &snapshot,
            &mut view,
            ScrollDirection::Up,
            KeyModifiers::NONE,
            100,
            30,
            &theme,
        );
        assert_eq!(view.scroll, 3);
        handle_wheel(
            &snapshot,
            &mut view,
            ScrollDirection::Down,
            KeyModifiers::NONE,
            100,
            30,
            &theme,
        );
        assert_eq!(view.scroll, 0);

        view.tab = Tab::Repl;
        view.scroll = 0;
        view.repl_selected = 1;
        view.expanded_cells.insert(String::from("cell:0"));
        handle_wheel(
            &snapshot,
            &mut view,
            ScrollDirection::Up,
            KeyModifiers::SHIFT,
            100,
            30,
            &theme,
        );
        assert_eq!(view.repl_selected, 0);
        handle_wheel(
            &snapshot,
            &mut view,
            ScrollDirection::Down,
            KeyModifiers::SHIFT,
            100,
            30,
            &theme,
        );
        assert_eq!(view.repl_selected, 1);
        view.repl_selected = 0;
        view.scroll = 10;
        handle_wheel(
            &snapshot,
            &mut view,
            ScrollDirection::Up,
            KeyModifiers::NONE,
            100,
            30,
            &theme,
        );
        assert_eq!(view.scroll, 7);
        handle_wheel(
            &snapshot,
            &mut view,
            ScrollDirection::Down,
            KeyModifiers::NONE,
            100,
            30,
            &theme,
        );
        assert_eq!(view.scroll, 10);
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = PathBuf::from("/tmp/opencode").join(format!(
            "replen-tui-interactive-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |time| time.as_nanos())
        ));
        fs::create_dir_all(&dir).unwrap_or_else(|_| panic!("create temp dir"));
        dir
    }

    fn cleanup(dir: &Path) {
        fs::remove_dir_all(dir).unwrap_or_else(|_| panic!("remove temp dir"));
    }

    #[test]
    fn palette_toggle_flips_transparency_and_persists_it() {
        let dir = temp_dir("toggle");
        let path = dir.join("preferences.toml");
        let mut catalogs = UiCatalogs::bundled();
        catalogs.set_preferences_path(Some(path.clone()));
        let client = BackendClient::parse("http://127.0.0.1:1")
            .unwrap_or_else(|_| panic!("loopback client"));
        let snapshot = json!({});
        let mut style = String::from("loom");
        let mut theme = String::from("ayu-slate");
        let mut view = ViewState::default();
        execute_palette(
            &client,
            "toggle_transparent_background",
            &snapshot,
            &mut style,
            &mut theme,
            &mut view,
            &mut catalogs,
        );
        assert!(view.display.transparent_background);
        let saved = Preferences::load(&path)
            .unwrap_or_else(|_| panic!("load preferences"))
            .unwrap_or_else(|| panic!("preferences file exists"));
        assert!(saved.transparent_background);
        assert_eq!(saved.theme.as_deref(), Some("ayu-slate"));
        assert_eq!(saved.style.as_deref(), Some("loom"));
        execute_palette(
            &client,
            "toggle_transparent_background",
            &snapshot,
            &mut style,
            &mut theme,
            &mut view,
            &mut catalogs,
        );
        assert!(!view.display.transparent_background);
        let saved = Preferences::load(&path)
            .unwrap_or_else(|_| panic!("load preferences"))
            .unwrap_or_else(|| panic!("preferences file exists"));
        assert!(!saved.transparent_background);
        cleanup(&dir);
    }

    #[test]
    fn lean_context_messages_survive_refresh_and_fill_by_turn_round() {
        let mut full = json!({
            "epoch": 1,
            "revision": 2,
            "context": {
                "used": 1,
                "window": 10,
                "rounds": [{
                    "turn": 1, "round": 1,
                    "prompt_tokens": 1, "completion_tokens": 2,
                    "messages": [{"role": "user", "n": 1, "tokens_est": 1, "text": "hi"}]
                }]
            }
        });
        assert_eq!(super::state_revision(&full), Some((1, 2)));
        assert_eq!(
            super::health_revision(&json!({"epoch": 1, "revision": 2})),
            Some((1, 2))
        );
        assert!(!super::context_rounds_missing(&full));
        let mut carried = super::take_context_messages(&mut full);
        assert!(full["context"]["rounds"][0].get("messages").is_none());
        assert!(super::context_rounds_missing(&full));
        let mut merged = full;
        super::merge_context_messages(&mut merged, &mut carried);
        assert_eq!(merged["context"]["rounds"][0]["messages"][0]["text"], "hi");
        assert!(!super::context_rounds_missing(&merged));

        let mut lean = json!({
            "context": {"rounds": [
                {"turn": 1, "round": 1},
                {"turn": 2, "round": 1}
            ]}
        });
        assert!(super::install_context_messages(
            &mut lean,
            vec![json!({
                "turn": 2, "round": 1,
                "messages": [{"role": "user", "n": 1, "text": "next"}]
            })]
        ));
        assert!(lean["context"]["rounds"][0].get("messages").is_none());
        assert_eq!(lean["context"]["rounds"][1]["messages"][0]["text"], "next");
    }

    #[test]
    fn rewind_targets_only_complete_messages_and_palette_opens_modal() {
        let snapshot = json!({
            "status": "complete",
            "transcript": [
                {"type": "user", "id": "u1", "text": "first prompt"},
                {"type": "cell", "id": "c1", "n": 0, "state": "ok"},
                {"type": "say", "id": "s1", "say_kind": "markdown", "text": "final answer"},
                {"type": "permission", "id": "p1", "state": "approved"}
            ]
        });
        let targets = crate::render::rewind_targets(&snapshot);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].0, 0);
        assert_eq!(targets[1].0, 2);
        let mut view = ViewState::default();
        execute_palette(
            &BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client")),
            "rewind_conversation",
            &snapshot,
            &mut String::from("loom"),
            &mut String::from("ayu-slate"),
            &mut view,
            &mut UiCatalogs::bundled(),
        );
        assert_eq!(view.modal.as_deref(), Some("rewind"));
        let (buffer, _) = render_snapshot_view_frame(&snapshot, 80, 24, "loom", "ayu-slate", &view);
        assert!((0..buffer.height()).any(|y| buffer.row_text(y).contains("choose a message")));
    }

    #[test]
    fn clipboard_file_offers_read_existing_local_files_only() {
        let dir = temp_dir("file-offer");
        let image = dir.join("shot.png");
        fs::write(&image, b"PNG-fixture").unwrap_or_else(|_| panic!("write fixture"));
        let missing = dir.join("missing.bin");
        let files = super::local_offer_files(&[
            image.display().to_string(),
            dir.display().to_string(),
            missing.display().to_string(),
        ]);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "shot.png");
        assert_eq!(files[0].1, b"PNG-fixture");
        cleanup(&dir);
    }

    #[test]
    fn word_navigation_and_forward_delete_are_unicode_safe() {
        let text = "alpha beta  gamma";
        assert_eq!(super::word_right(text, 0), 6);
        assert_eq!(super::word_right(text, 6), 12);
        assert_eq!(super::word_left(text, 16), 12);
        assert_eq!(super::word_left(text, 5), 0);
        let mut draft = String::from("hello world");
        let cursor = 0;
        super::delete_word_forward(&mut draft, cursor);
        assert_eq!(draft, "world");
        let unicode = "café 東京";
        assert_eq!(super::word_right(unicode, 0), 5);
        assert_eq!(super::word_left(unicode, 7), 5);
    }

    #[test]
    fn draft_editing_and_click_snap_respect_grapheme_clusters() {
        let text = "e\u{301}x";
        assert_eq!(super::grapheme_cursor_right(text, 0), 2);
        assert_eq!(super::grapheme_cursor_left(text, 2), 0);
        assert_eq!(super::grapheme_cursor_left(text, 3), 2);
        let mut draft = String::from(text);
        let mut cursor = 2;
        super::backspace(&mut draft, &mut cursor);
        assert_eq!(draft, "x");
        assert_eq!(cursor, 0);
        let mut draft = String::from(text);
        let cursor = 0;
        super::delete_at(&mut draft, cursor);
        assert_eq!(draft, "x");
        assert_eq!(cursor, 0);
        assert_eq!(super::snap_cursor_to_grapheme(text, 1), 0);
        assert_eq!(super::snap_cursor_to_grapheme(text, 2), 2);
    }

    #[test]
    fn draft_attachment_tray_parses_and_removes_mentions() {
        let digest = "a".repeat(64);
        let mut draft = format!("look @attachment:{digest} (shot.png) and more");
        let parsed = crate::render::draft_attachments(&draft);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, digest);
        assert_eq!(parsed[0].1, "shot.png");
        assert!(super::remove_last_attachment_mention(&mut draft));
        assert!(!draft.contains("@attachment:"));
        assert!(
            draft.contains("look and more")
                || draft.contains("look  and more")
                || draft.contains("look")
        );
        assert!(!super::remove_last_attachment_mention(&mut draft));
        let mut multiple = format!(
            "@attachment:{digest} (a.png) @attachment:{} (b.png)",
            "b".repeat(64)
        );
        assert_eq!(crate::render::draft_attachments(&multiple).len(), 2);
        assert!(super::clear_attachment_mentions(&mut multiple));
        assert_eq!(multiple.trim(), "");
    }

    #[test]
    fn attachment_modal_removes_the_selected_mention() {
        let first = "a".repeat(64);
        let second = "b".repeat(64);
        let mut draft = format!(
            "one @attachment:{first} (first.png) two @attachment:{second} (second.png) three"
        );
        assert_eq!(super::attachment_mention_spans(&draft).len(), 2);
        assert!(super::remove_attachment_mention_at(&mut draft, 0));
        assert!(!draft.contains(&first));
        assert!(draft.contains(&second));
        let parsed = crate::render::draft_attachments(&draft);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].1, "second.png");
        let mut view = ViewState {
            draft,
            modal: Some(String::from("attachments")),
            ..ViewState::default()
        };
        let snapshot = snapshot();
        super::handle_modal_key(super::ModalKeyArgs {
            client: &BackendClient::parse("http://127.0.0.1:1")
                .unwrap_or_else(|_| panic!("client")),
            key: crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Delete,
                KeyModifiers::NONE,
            ),
            snapshot: &snapshot,
            width: 80,
            height: 24,
            style: &mut String::from("loom"),
            theme: &mut String::from("ayu-slate"),
            keymap: &crate::Keymap::default(),
            view: &mut view,
            catalogs: &mut UiCatalogs::bundled(),
        });
        assert!(!view.draft.contains("@attachment:"));
        let (buffer, _) = render_snapshot_view_frame(
            &snapshot,
            80,
            24,
            "loom",
            "ayu-slate",
            &ViewState {
                draft: format!("x @attachment:{first} (first.png)"),
                modal: Some(String::from("attachments")),
                ..ViewState::default()
            },
        );
        assert!((0..buffer.height()).any(|y| buffer.row_text(y).contains("Draft attachments")));
        let digest = first;
        let mut metadata = std::collections::BTreeMap::new();
        metadata.insert(
            digest.clone(),
            json!({
                "kind": "image", "mime": "image/png", "bytes": 1234,
                "width": 800, "height": 600
            }),
        );
        let (buffer, _) = render_snapshot_view_frame(
            &snapshot,
            100,
            30,
            "loom",
            "ayu-slate",
            &ViewState {
                draft: format!("x @attachment:{digest} (first.png)"),
                modal: Some(String::from("attachments")),
                attachment_metadata: metadata,
                ..ViewState::default()
            },
        );
        let rendered = (0..buffer.height())
            .map(|y| buffer.row_text(y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("800x600"), "{rendered}");
        assert!(rendered.contains("provider"), "{rendered}");
        assert!(rendered.contains("redaction"), "{rendered}");
    }

    #[test]
    fn source_and_code_copy_helpers_select_last_assistant_block() {
        let snapshot = json!({
            "transcript": [
                {"type": "say", "text": "old"},
                {"type": "user", "text": "prompt"},
                {"type": "say", "text": "new\n\n```rust\nfn main() {}\n```\nend"}
            ]
        });
        let source = super::last_assistant_source(&snapshot).unwrap_or_else(|| panic!("source"));
        assert!(source.starts_with("new"));
        assert_eq!(
            super::first_code_block(&source),
            Some(String::from("fn main() {}"))
        );
        let no_code = json!({"transcript": [{"type": "say", "text": "plain"}]});
        assert!(
            super::first_code_block(
                super::last_assistant_source(&no_code)
                    .unwrap_or_default()
                    .as_str()
            )
            .is_none()
        );
    }

    #[test]
    fn word_and_line_selection_helpers_cover_double_and_triple_click() {
        let mut buffer = crate::buffer::CellBuffer::new(30, 2);
        buffer.write_text(0, 0, "  alpha beta_2", 30, crate::buffer::Style::default());
        let point = crate::render::TextPoint { x: 4, y: 0 };
        let (start, end) = super::select_word_at(&buffer, point);
        assert_eq!((start.x, end.x), (2, 6));
        let (start, end) = super::select_line_at(&buffer, point);
        assert_eq!((start.x, end.x), (0, 13));
        let mut block = crate::buffer::CellBuffer::new(20, 5);
        block.write_text(0, 0, "line one", 20, crate::buffer::Style::default());
        block.write_text(0, 1, "line two", 20, crate::buffer::Style::default());
        block.write_text(0, 3, "next block", 20, crate::buffer::Style::default());
        let (start, end) = super::select_block_at(&block, crate::render::TextPoint { x: 2, y: 1 });
        assert_eq!((start.y, end.y), (0, 1));
        assert_eq!(end.x, 7);
        let mut selection = crate::render::TextSelection {
            anchor: point,
            focus: point,
        };
        let mut view = ViewState {
            selection: Some(selection),
            ..ViewState::default()
        };
        assert!(super::extend_selection_with_key(
            &buffer,
            crossterm::event::KeyCode::Right,
            KeyModifiers::SHIFT,
            &mut view
        ));
        selection.focus = view.selection.unwrap_or_else(|| panic!("selection")).focus;
        assert_eq!(selection.focus.x, 5);
        assert!(super::extend_selection_with_key(
            &buffer,
            crossterm::event::KeyCode::Right,
            KeyModifiers::SHIFT | KeyModifiers::CONTROL,
            &mut view
        ));
        let selection = view.selection.unwrap_or_else(|| panic!("selection"));
        assert_eq!(selection.focus.x, 8, "Ctrl+Shift+Right moves by word");
    }

    #[test]
    fn queue_delivery_mode_toggles_and_is_forwarded_on_submit() {
        let mut view = ViewState::default();
        assert!(
            view.queue_next_round,
            "steer at the next model round is the default"
        );
        let action = super::submit_action("hello", SubmitMode::from(view.queue_next_round));
        assert_eq!(action["type"], "submit");
        assert_eq!(action["mode"], "next_round");
        super::toggle_queue_mode(&mut view);
        assert!(!view.queue_next_round);
        assert!(view.notice.as_deref().unwrap_or("").contains("next turn"));
        let action = super::submit_action("hello", SubmitMode::from(view.queue_next_round));
        assert_eq!(action["mode"], "queue");
        super::toggle_queue_mode(&mut view);
        assert!(view.queue_next_round);
        assert!(
            view.notice
                .as_deref()
                .unwrap_or("")
                .contains("next model round")
        );
        let action = super::submit_action("hello", SubmitMode::from(view.queue_next_round));
        assert_eq!(action["mode"], "next_round");
    }

    #[test]
    fn rewind_action_carries_the_revision_confirmed_by_the_modal() {
        let action = super::rewind_action(2, Some("rev-abc"), WorkspaceRestore::Keep);
        assert_eq!(action["type"], "rewind");
        assert_eq!(action["index"], 2);
        assert_eq!(action["expected_revision"], "rev-abc");
        let missing = super::rewind_action(0, None, WorkspaceRestore::Keep);
        assert!(missing.get("expected_revision").is_none());
        let restore = super::rewind_action(3, Some("rev-abc"), WorkspaceRestore::Restore);
        assert_eq!(restore["restore_workspace"], true);
        let fork = super::rewind_fork_action(1, Some("rev-abc"));
        assert_eq!(fork["type"], "rewind_fork");
        assert_eq!(fork["index"], 1);
        assert_eq!(fork["expected_revision"], "rev-abc");
    }

    #[test]
    fn rewinding_clears_stale_selection_and_returns_to_live_edge() {
        let mut view = ViewState {
            modal: Some(String::from("confirm_rewind")),
            rewind_revision: Some(String::from("rev")),
            selection: Some(crate::render::TextSelection {
                anchor: crate::render::TextPoint { x: 0, y: 20 },
                focus: crate::render::TextPoint { x: 4, y: 20 },
            }),
            follow_live: false,
            detached_top: Some(4),
            ..ViewState::default()
        };
        super::finish_rewind_view(&mut view, RewindOutcome::Rewind, 3);
        assert!(view.selection.is_none());
        assert!(view.follow_live);
        assert!(view.detached_top.is_none());
        assert!(view.modal.is_none());
        assert!(view.rewind_revision.is_none());
        assert!(
            view.notice
                .as_deref()
                .unwrap_or("")
                .contains("Conversation rewound")
        );
    }

    #[test]
    fn selecting_text_freezes_auto_follow_at_the_current_top_line() {
        use crate::render::{ConversationMetrics, TextPoint, TextSelection};
        let mut view = ViewState::default();
        view.conversation_metrics.set(ConversationMetrics {
            total_lines: 100,
            content_height: 10,
            search_active: false,
            viewport_x: 2,
            viewport_y: 5,
            viewport_w: 40,
        });
        view.follow_live = true;
        view.suspend_auto_follow_for_selection();
        assert!(!view.follow_live);
        assert_eq!(view.detached_top, Some(90));
        assert_eq!(view.detached_baseline, 100);
        // Selection starts a session; further calls keep the original anchor.
        view.conversation_metrics.set(ConversationMetrics {
            total_lines: 130,
            content_height: 10,
            search_active: false,
            ..ConversationMetrics::default()
        });
        view.suspend_auto_follow_for_selection();
        assert_eq!(view.detached_top, Some(90));
        let mut selected = view;
        selected.selection = Some(TextSelection {
            anchor: TextPoint { x: 0, y: 2 },
            focus: TextPoint { x: 3, y: 2 },
        });
        selected.jump_to_current();
        assert!(selected.follow_live);
        assert!(selected.detached_top.is_none());
    }

    #[test]
    fn session_viewport_detach_state_survives_session_switches() {
        let mut view = ViewState::default();
        assert!(view.sync_active_session(Some("a")));
        view.follow_live = false;
        view.detached_top = Some(7);
        view.detached_baseline = 50;
        view.scroll = 3;
        assert!(view.sync_active_session(Some("b")));
        assert!(view.follow_live);
        assert_eq!(view.detached_top, None);
        assert_eq!(view.scroll, 0);
        assert!(view.sync_active_session(Some("a")));
        assert!(!view.follow_live);
        assert_eq!(view.detached_top, Some(7));
        assert_eq!(view.detached_baseline, 50);
        assert_eq!(view.scroll, 3);
        assert!(
            !view.sync_active_session(Some("a")),
            "same session is a no-op"
        );
    }

    #[test]
    fn composer_drafts_survive_session_switches() {
        let mut view = ViewState::default();
        assert!(view.sync_active_session(Some("a")));
        view.draft = String::from("draft for a");
        view.cursor = 4;
        assert!(view.sync_active_session(Some("b")));
        assert_eq!(view.draft, "");
        view.draft = String::from("draft for b");
        view.cursor = view.draft.chars().count();
        assert!(view.sync_active_session(Some("a")));
        assert_eq!(view.draft, "draft for a");
        assert_eq!(view.cursor, 4);
        assert!(view.sync_active_session(Some("b")));
        assert_eq!(view.draft, "draft for b");
    }

    #[test]
    fn send_now_waits_for_the_cancelled_run_to_settle_before_dispatch() {
        let mut view = ViewState {
            pending_send_now: Some(String::from("send after cancel")),
            ..ViewState::default()
        };
        assert!(super::take_ready_send_now(&mut view, "streaming").is_none());
        assert_eq!(view.pending_send_now.as_deref(), Some("send after cancel"));
        assert!(super::take_ready_send_now(&mut view, "permission").is_none());
        assert_eq!(
            super::take_ready_send_now(&mut view, "stopped").as_deref(),
            Some("send after cancel")
        );
        assert!(view.pending_send_now.is_none());
    }

    #[test]
    fn select_all_visible_is_limited_to_materialised_conversation_rows() {
        use crate::render::ConversationMetrics;
        let mut view = ViewState::default();
        view.conversation_metrics.set(ConversationMetrics {
            total_lines: 500,
            content_height: 12,
            search_active: false,
            viewport_x: 4,
            viewport_y: 3,
            viewport_w: 80,
        });
        super::execute_palette(
            &BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client")),
            "select_all_visible",
            &json!({}),
            &mut String::from("loom"),
            &mut String::from("ayu-slate"),
            &mut view,
            &mut UiCatalogs::bundled(),
        );
        let selection = view
            .selection
            .unwrap_or_else(|| panic!("visible selection"));
        assert_eq!(selection.anchor.x, 4);
        assert_eq!(selection.anchor.y, 3);
        assert_eq!(selection.focus.x, 83);
        assert_eq!(selection.focus.y, 14);
        assert!(view.notice.as_deref().unwrap_or("").contains("12 visible"));
        view.conversation_metrics
            .set(ConversationMetrics::default());
        view.selection = None;
        super::execute_palette(
            &BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client")),
            "select_all_visible",
            &json!({}),
            &mut String::from("loom"),
            &mut String::from("ayu-slate"),
            &mut view,
            &mut UiCatalogs::bundled(),
        );
        assert!(
            view.selection.is_none(),
            "nothing materialised means no selection"
        );
    }

    #[test]
    fn composer_click_places_caret_inside_wrapped_text() {
        let view = ViewState {
            draft: String::from("abcdefghij"),
            cursor: 0,
            style_spec: crate::style::StyleSpec::builtin("loom").unwrap_or_else(|| panic!("loom")),
            ..ViewState::default()
        };
        let rect = crate::render::composer_rect(&view.style_spec, &view, 80, 36)
            .unwrap_or_else(|| panic!("composer rect"));
        let (_, cursor) = super::composer_click_position(&view, rect.x + 4 + 3, rect.y + 1, 80, 36)
            .unwrap_or_else(|| {
                panic!("clicking the visible composer input should resolve a caret position")
            });
        assert_eq!(cursor, 3);
        let (buffer, regions) = crate::render::render_snapshot_view_frame(
            &json!({"status": "idle", "transcript": [], "workspace": {"name": "w", "path": "/tmp"}}),
            80,
            36,
            "loom",
            "ayu-slate",
            &view,
        );
        let _ = buffer;
        assert!(
            regions
                .regions()
                .iter()
                .any(|region| region.id == "composer.input"),
            "composer input must be addressable"
        );
    }

    #[test]
    fn draft_selection_copy_text_replace_and_delete_helpers() {
        let mut view = ViewState {
            draft: String::from("alpha beta gamma"),
            cursor: 11,
            draft_selection: Some((10, 6)),
            ..ViewState::default()
        };
        assert_eq!(super::draft_selection_text(&view).as_deref(), Some("beta"));
        super::insert_into_draft_replacing_selection(&mut view, "B");
        assert_eq!(view.draft, "alpha B gamma");
        assert_eq!(view.cursor, 7);
        assert!(view.draft_selection.is_none());
        view.draft_selection = Some((0, 5));
        assert!(super::delete_draft_selection(&mut view));
        assert_eq!(view.draft, " B gamma");
        assert_eq!(view.cursor, 0);
        assert!(view.draft_selection.is_none());
    }

    #[test]
    fn clipboard_paste_replaces_selected_draft_text() {
        let client =
            BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client"));
        let mut view = ViewState {
            draft: String::from("hello world"),
            cursor: 11,
            draft_selection: Some((6, 11)),
            ..ViewState::default()
        };
        super::apply_clipboard_paste(
            &client,
            Ok(crate::clipboard::ClipboardPaste::Text(String::from(
                "there",
            ))),
            &mut view,
        );
        assert_eq!(view.draft, "hello there");
        assert_eq!(view.cursor, 11);
        assert!(view.draft_selection.is_none());
    }

    #[test]
    fn attach_path_modal_reads_local_files_and_rejects_directories() {
        let dir = temp_dir("attach-path");
        let file = dir.join("note.txt");
        fs::write(&file, b"hello attach").unwrap_or_else(|_| panic!("fixture"));
        let (name, bytes) =
            super::read_attach_path(&file.display().to_string()).unwrap_or_else(|_| panic!("read"));
        assert_eq!(name, "note.txt");
        assert_eq!(bytes, b"hello attach");
        assert!(
            super::read_attach_path(&dir.display().to_string())
                .err()
                .unwrap_or_else(|| panic!("directory must be rejected"))
                .contains("not a regular file")
        );
        let view = ViewState {
            attach_path_draft: file.display().to_string(),
            modal: Some(String::from("attach_path")),
            ..ViewState::default()
        };
        let snapshot = json!({
            "status": "idle",
            "session": {"id": "s", "title": "s", "status": "idle", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [],
            "context": {"rounds": []},
            "workspace": {"name": "w", "path": "/tmp"}
        });
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view);
        let rendered = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("Attach file"), "{rendered}");
        assert!(rendered.contains("Path:"), "{rendered}");
        assert!(rendered.contains("Enter upload"), "{rendered}");
        cleanup(&dir);
    }

    #[test]
    fn asynchronous_clipboard_payloads_apply_without_blocking_the_loop() {
        let client =
            BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client"));
        let mut view = ViewState::default();
        super::apply_clipboard_paste(
            &client,
            Ok(crate::clipboard::ClipboardPaste::Text(String::from(
                "hello clip",
            ))),
            &mut view,
        );
        assert_eq!(view.draft, "hello clip");
        assert_eq!(view.cursor, 10);
        view.draft.clear();
        view.cursor = 0;
        super::apply_clipboard_paste(
            &client,
            Ok(crate::clipboard::ClipboardPaste::Empty),
            &mut view,
        );
        assert_eq!(view.draft, "");
        super::apply_clipboard_paste(&client, Err(String::from("denied")), &mut view);
        assert!(
            view.notice
                .as_deref()
                .is_some_and(|notice| notice.contains("Clipboard read failed"))
        );
    }

    #[test]
    fn remapped_semantic_action_moves_the_draft_cursor() {
        use crate::Keymap;
        use crossterm::event::{KeyCode, KeyModifiers};
        let client =
            BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client"));
        let snapshot = snapshot();
        let buffer = crate::buffer::CellBuffer::new(80, 24);
        let keymap: Keymap = serde_json::from_str(r#"{"move_word_left":"alt+h"}"#)
            .unwrap_or_else(|_| panic!("keymap"));
        let mut view = ViewState {
            draft: String::from("alpha beta"),
            cursor: 10,
            ..ViewState::default()
        };
        let mut history = Vec::new();
        let mut history_index = None;
        let mut quit = false;
        let mut style = String::from("loom");
        let mut theme = String::from("ayu-slate");
        let mut catalogs = UiCatalogs::bundled();
        let mut clipboard = None;
        super::handle_key(
            super::KeyArgs {
                client: &client,
                snapshot: &snapshot,
                buffer: &buffer,
                style: &mut style,
                theme: &mut theme,
                keymap: &keymap,
                view: &mut view,
                history: &mut history,
                history_index: &mut history_index,
                quit: &mut quit,
                catalogs: &mut catalogs,
                clipboard_rx: &mut clipboard,
                width: 80,
                height: 24,
            },
            crossterm::event::KeyEvent::new(KeyCode::Char('h'), KeyModifiers::ALT),
        );
        assert_eq!(view.cursor, 6);
        assert!(!quit);
    }

    #[test]
    fn ctrl_r_rename_targets_the_hovered_tab_or_active_tab() {
        let snapshot = json!({
            "session": {"id": "s1", "title": "One"},
            "open_sessions": [
                {"id": "s1", "title": "One", "active": true},
                {"id": "s2", "title": "Two", "active": false}
            ]
        });
        let mut view = ViewState::default();
        assert_eq!(
            super::rename_target_for(&snapshot, &view),
            ("s1".to_owned(), "One".to_owned())
        );
        view.hovered = Some(String::from("session:s2"));
        assert_eq!(
            super::rename_target_for(&snapshot, &view),
            ("s2".to_owned(), "Two".to_owned())
        );
        view.hovered = Some(String::from("session-close:s2"));
        assert_eq!(
            super::rename_target_for(&snapshot, &view),
            ("s2".to_owned(), "Two".to_owned())
        );
        view.hovered = Some(String::from("session:new"));
        assert_eq!(
            super::rename_target_for(&snapshot, &view),
            ("s1".to_owned(), "One".to_owned())
        );
    }

    #[test]
    fn repl_cells_are_collapsed_by_default_and_toggle_from_the_region() {
        let client =
            BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client"));
        let snapshot = json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "model": "m", "agent": "implementer", "status": "complete"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [],
            "repl": {"count": 1, "annotations": [], "cells": [{
                "n": 0, "state": "ok", "duration": "0.1s", "code": "print(42)",
                "stdout": "hidden stdout\n", "result": "42", "annotations": []
            }]},
            "context": {"rounds": []}
        });
        let mut view = ViewState {
            tab: Tab::Repl,
            ..ViewState::default()
        };
        let (buffer, regions) =
            render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view);
        let rendered = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("REPL cell 0"), "{rendered}");
        assert!(rendered.contains("1 stdout line"), "{rendered}");
        assert!(!rendered.contains("hidden stdout"), "{rendered}");
        assert!(!rendered.contains("print(42)"), "{rendered}");
        let toggle = regions
            .regions()
            .iter()
            .find(|region| region.id == "cell:toggle:cell:0")
            .unwrap_or_else(|| panic!("repl cell toggle region"));
        let mut style = String::from("loom");
        let mut theme_name = String::from("ayu-slate");
        let keymap = crate::Keymap::default();
        let mut history = Vec::new();
        let mut catalogs = UiCatalogs::bundled();
        super::handle_click(super::ClickArgs {
            client: &client,
            x: toggle.rect.x + 1,
            y: toggle.rect.y,
            snapshot: &snapshot,
            width: 100,
            height: 30,
            buffer: &buffer,
            regions: &regions,
            style: &mut style,
            theme: &mut theme_name,
            keymap: &keymap,
            view: &mut view,
            history: &mut history,
            catalogs: &mut catalogs,
        });
        assert!(view.expanded_cells.contains("cell:0"));
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view);
        let expanded = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(expanded.contains("print(42)"), "{expanded}");
        assert!(expanded.contains("hidden stdout"), "{expanded}");
        assert!(expanded.contains("=> 42"), "{expanded}");
        assert!(expanded.contains("REPL cell 0"), "{expanded}");
    }

    #[test]
    fn transcript_repl_cell_toggles_and_session_switch_clears_state() {
        let client =
            BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client"));
        let snapshot = json!({
            "status": "complete",
            "session": {"id": "s1", "title": "s1", "model": "m", "agent": "implementer", "status": "complete"},
            "sessions": [{"id": "s1", "title": "s1", "active": true}, {"id": "s2", "title": "s2", "active": false}],
            "open_sessions": [{"id": "s1", "title": "s1", "active": true}, {"id": "s2", "title": "s2", "active": false}],
            "transcript": [
                {"type": "user", "id": "u1", "text": "show me"},
                {"type": "cell", "id": "cell-1", "n": 1, "state": "ok", "duration": "0.1s",
                 "code": "print(7)", "stdout": "seven\n", "result": "", "annotations": []}
            ],
            "repl": {"count": 0, "annotations": []},
            "context": {"rounds": []}
        });
        let mut view = ViewState::default();
        let (buffer, regions) =
            render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view);
        let collapsed = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(collapsed.contains("REPL cell 1"), "{collapsed}");
        assert!(collapsed.contains("1 stdout line"), "{collapsed}");
        assert!(!collapsed.contains("print(7)"), "{collapsed}");
        assert!(!collapsed.contains("seven"), "{collapsed}");
        let toggle = regions
            .regions()
            .iter()
            .find(|region| region.id == "cell:toggle:id:cell-1")
            .unwrap_or_else(|| panic!("transcript cell toggle region"));
        let mut style = String::from("loom");
        let mut theme_name = String::from("ayu-slate");
        let keymap = crate::Keymap::default();
        let mut history = Vec::new();
        let mut catalogs = UiCatalogs::bundled();
        super::handle_click(super::ClickArgs {
            client: &client,
            x: toggle.rect.x + 1,
            y: toggle.rect.y,
            snapshot: &snapshot,
            width: 100,
            height: 30,
            buffer: &buffer,
            regions: &regions,
            style: &mut style,
            theme: &mut theme_name,
            keymap: &keymap,
            view: &mut view,
            history: &mut history,
            catalogs: &mut catalogs,
        });
        assert!(view.expanded_cells.contains("id:cell-1"));
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view);
        let expanded = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(expanded.contains("print(7)"), "{expanded}");
        assert!(expanded.contains("seven"), "{expanded}");
        assert!(view.sync_active_session(Some("s2")));
        assert!(view.expanded_cells.is_empty() && view.collapsed_cells.is_empty());
    }

    #[test]
    fn terminal_run_toggles_and_global_toggle_expands_all_cells() {
        let client =
            BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client"));
        let snapshot = json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "model": "m", "agent": "implementer", "status": "complete"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [],
            "terminals": [{
                "id": "main", "purpose": "primary python", "state": "idle", "unread": 0,
                "events": [
                    {"seq": 1, "kind": "run_started", "run_id": "run1",
                     "payload": {"run_id": "run1", "text": "print(9)", "state": "ok", "cell_index": 0}},
                    {"seq": 2, "kind": "output_delta", "run_id": "run1",
                     "payload": {"text": "nine\n"}},
                    {"seq": 3, "kind": "run_finished", "run_id": "run1",
                     "payload": {"run_id": "run1", "run_state": "ok"}}
                ]
            }],
            "repl": {"count": 1, "annotations": []},
            "context": {"rounds": []}
        });
        let mut view = ViewState {
            tab: Tab::Repl,
            ..ViewState::default()
        };
        let (buffer, regions) =
            render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view);
        let toggle = regions
            .regions()
            .iter()
            .find(|region| region.id == "cell:toggle:run:main:run1")
            .unwrap_or_else(|| panic!("terminal run toggle region"));
        let mut style = String::from("loom");
        let mut theme_name = String::from("ayu-slate");
        let keymap = crate::Keymap::default();
        let mut history = Vec::new();
        let mut catalogs = UiCatalogs::bundled();
        super::handle_click(super::ClickArgs {
            client: &client,
            x: toggle.rect.x + 1,
            y: toggle.rect.y,
            snapshot: &snapshot,
            width: 100,
            height: 30,
            buffer: &buffer,
            regions: &regions,
            style: &mut style,
            theme: &mut theme_name,
            keymap: &keymap,
            view: &mut view,
            history: &mut history,
            catalogs: &mut catalogs,
        });
        assert!(view.expanded_cells.contains("run:main:run1"));
        super::toggle_all_cells(&snapshot, &mut view);
        assert!(view.expanded_cells.is_empty());
        assert!(view.collapsed_cells.contains("run:main:run1"));
        super::toggle_all_cells(&snapshot, &mut view);
        assert!(view.expanded_cells.contains("run:main:run1"));
    }

    #[test]
    fn message_actions_modal_offers_revert_fork_and_markdown_copy() {
        let snapshot = json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "model": "m", "agent": "implementer", "status": "complete"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [{"type": "say", "id": "say-1", "say_kind": "markdown",
                            "title": "", "text": "hello **markdown**"}],
            "context": {"rounds": []}
        });
        let view = ViewState {
            modal: Some(String::from("message_actions")),
            message_actions_index: Some(0),
            ..ViewState::default()
        };
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view);
        let rendered = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        for needle in [
            "Message actions",
            "[ Revert to here ]",
            "[ Fork from here ]",
            "[ Copy markdown ]",
            "[ Close ]",
        ] {
            assert!(rendered.contains(needle), "missing {needle}: {rendered}");
        }
    }

    #[test]
    fn plugin_sidebar_panels_collapse_from_their_header_region() {
        let client =
            BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client"));
        let snapshot = json!({
            "status": "complete",
            "style": "ayu-slate",
            "theme": "ayu-slate",
            "session": {"id": "s", "title": "s", "model": "m", "agent": "implementer", "status": "complete"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "workspace": {"name": "w", "path": "/tmp"},
            "transcript": [],
            "context": {"used": 10, "window": 1000, "percent": 1, "rounds": []},
            "plugin_control": {
                "label": "TUI controls",
                "sidebar": [{
                    "id": "plugin.activity", "title": "Plugins", "plugin": "replen-tui-panel",
                    "items": [{"id": "go", "label": "replen-tui-panel", "state": "active"}]
                }]
            }
        });
        let mut view = ViewState {
            style_spec: crate::style::StyleSpec::builtin("ayu-slate")
                .unwrap_or_else(|| panic!("style")),
            theme_override: Some(theme()),
            ..ViewState::default()
        };
        let (buffer, regions) =
            render_snapshot_view_frame(&snapshot, 140, 36, "ayu-slate", "ayu-slate", &view);
        let rendered = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("Plugins"), "{rendered}");
        assert!(rendered.contains("replen-tui-panel"), "{rendered}");
        let header = regions
            .regions()
            .iter()
            .find(|region| region.id == "panel:toggle:plugin.activity")
            .unwrap_or_else(|| panic!("panel toggle region"));
        let mut style = String::from("ayu-slate");
        let mut theme_name = String::from("ayu-slate");
        let keymap = crate::Keymap::default();
        let mut history = Vec::new();
        let mut catalogs = UiCatalogs::bundled();
        super::handle_click(super::ClickArgs {
            client: &client,
            x: header.rect.x + 1,
            y: header.rect.y,
            snapshot: &snapshot,
            width: 140,
            height: 36,
            buffer: &buffer,
            regions: &regions,
            style: &mut style,
            theme: &mut theme_name,
            keymap: &keymap,
            view: &mut view,
            history: &mut history,
            catalogs: &mut catalogs,
        });
        assert!(view.collapsed_panels.contains("plugin.activity"));
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 140, 36, "ayu-slate", "ayu-slate", &view);
        let collapsed = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!collapsed.contains("replen-tui-panel"), "{collapsed}");
        assert!(collapsed.contains("Plugins (1)"), "{collapsed}");
    }

    #[test]
    fn terminals_and_subagents_collapse_with_state_in_their_headers() {
        let snapshot = json!({
            "status": "complete",
            "style": "ayu-slate",
            "theme": "ayu-slate",
            "session": {"id": "s", "title": "s", "model": "m", "agent": "implementer", "status": "complete"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "workspace": {"name": "w", "path": "/tmp"},
            "transcript": [],
            "terminals": [{"id": "main", "state": "running", "unread": 2}],
            "subagents": [{"name": "child", "status": "running", "model": "m"}],
            "context": {"used": 10, "window": 1000, "percent": 1, "rounds": []}
        });
        let mut view = ViewState {
            style_spec: crate::style::StyleSpec::builtin("ayu-slate")
                .unwrap_or_else(|| panic!("style")),
            theme_override: Some(theme()),
            ..ViewState::default()
        };
        view.collapsed_panels.insert(String::from("terminals"));
        view.collapsed_panels.insert(String::from("subagents"));
        let (buffer, regions) =
            render_snapshot_view_frame(&snapshot, 140, 36, "ayu-slate", "ayu-slate", &view);
        let rendered = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join(
                "
",
            );
        assert!(
            regions
                .regions()
                .iter()
                .any(|region| region.id == "panel:toggle:terminals")
        );
        assert!(
            regions
                .regions()
                .iter()
                .any(|region| region.id == "panel:toggle:subagents")
        );
        assert!(rendered.contains("▸ Terminals (1) · 1 runni"), "{rendered}");
        assert!(rendered.contains("▸ Subagents (1) · 1 runni"), "{rendered}");
        assert!(!rendered.contains("main  running"), "{rendered}");
        assert!(!rendered.contains("child · running"), "{rendered}");
    }

    #[test]
    fn question_overlay_auto_opens_once_and_closes_when_answered() {
        let mut snapshot = snapshot();
        snapshot["status"] = json!("permission");
        snapshot["transcript"] = json!([
            {"type": "permission", "id": "ask_1", "action": "operator.ask", "resource": "operator",
             "ask": "First question?", "options": ["one", "two"], "state": "pending"}
        ]);
        let mut view = ViewState::default();
        assert!(super::sync_question_overlay(&snapshot, &mut view));
        assert_eq!(view.modal.as_deref(), Some("permission"));
        assert_eq!(view.ask_question_id.as_deref(), Some("ask_1"));
        view.ask_answer = String::from("half typed");
        view.ask_selected = 1;
        view.ask_scroll = 3;
        view.modal = None;
        assert!(!super::sync_question_overlay(&snapshot, &mut view));
        assert_eq!(view.modal, None);
        assert_eq!(view.ask_selected, 1);

        let mut next = snapshot.clone();
        next["transcript"] = json!([
            {"type": "permission", "id": "ask_2", "action": "operator.ask", "resource": "operator",
             "ask": "Second question?", "options": [], "state": "pending"}
        ]);
        assert!(super::sync_question_overlay(&next, &mut view));
        assert_eq!(view.modal.as_deref(), Some("permission"));
        assert_eq!(view.ask_question_id.as_deref(), Some("ask_2"));
        assert_eq!(view.ask_answer, "");
        assert_eq!(view.ask_selected, 0);
        assert_eq!(view.ask_scroll, 0);

        let mut answered = next.clone();
        answered["transcript"][0]["state"] = json!("answered");
        answered["transcript"][0]["answer"] = json!("done");
        assert!(super::sync_question_overlay(&answered, &mut view));
        assert_eq!(view.modal, None);
        assert_eq!(view.ask_question_id, None);
    }

    #[test]
    fn prompt_history_is_bounded() {
        let mut history = Vec::new();
        let mut index = Some(0);
        for n in 0..super::HISTORY_CAP + 5 {
            super::record_history(&mut history, &mut index, format!("p{n}"));
        }
        assert_eq!(history.len(), super::HISTORY_CAP);
        assert_eq!(history.first().map(String::as_str), Some("p5"));
        assert_eq!(history.last().map(String::as_str), Some("p260"));
        assert_eq!(index, None);
    }

    #[test]
    fn background_state_fetch_is_throttled_and_coalesced() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap_or_else(|_| panic!("listener"));
        let address = listener.local_addr().unwrap_or_else(|_| panic!("address"));
        listener
            .set_nonblocking(true)
            .unwrap_or_else(|_| panic!("nonblocking"));
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(AtomicUsize::new(0));
        let worker_stop = Arc::clone(&stop);
        let worker_requests = Arc::clone(&requests);
        let server = std::thread::spawn(move || {
            let mut scratch = [0u8; 512];
            while !worker_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        let _ = stream.read(&mut scratch);
                        let body = "{}";
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(response.as_bytes());
                        worker_requests.fetch_add(1, Ordering::SeqCst);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        let client = BackendClient::parse(&format!("http://127.0.0.1:{}", address.port()))
            .unwrap_or_else(|_| panic!("client"));
        let fetcher =
            super::BackgroundStateFetcher::start(client).unwrap_or_else(|| panic!("fetcher"));
        let started = Instant::now();
        let mut outcomes = 0usize;
        while started.elapsed() < Duration::from_millis(420) {
            let _ = fetcher.request();
            while fetcher.try_recv().is_some() {
                outcomes += 1;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(fetcher);
        stop.store(true, Ordering::SeqCst);
        let _ = server.join();
        let request_count = requests.load(Ordering::SeqCst);
        assert!(
            (2..=8).contains(&request_count),
            "420 ms of continuous signals should coalesce to about one fetch per 80 ms, got {request_count} requests and {outcomes} outcomes"
        );
    }

    #[test]
    fn card_reveal_tracks_completion_then_expires_and_reduced_motion_clears_it() {
        let mut active = BTreeSet::new();
        let mut settled_at = BTreeMap::new();
        let mut elapsed = BTreeMap::new();
        let running = vec![(String::from("id:cell-1"), CardActivity::Running)];
        assert!(update_card_reveals(
            &running,
            &mut active,
            &mut settled_at,
            &mut elapsed,
            CardMotion::Animate,
            1000,
        ));
        assert!(active.contains("id:cell-1"));
        assert!(elapsed.is_empty());
        let done = vec![(String::from("id:cell-1"), CardActivity::Settled)];
        assert!(update_card_reveals(
            &done,
            &mut active,
            &mut settled_at,
            &mut elapsed,
            CardMotion::Animate,
            1100,
        ));
        assert_eq!(elapsed.get("id:cell-1"), Some(&0));
        assert!(update_card_reveals(
            &done,
            &mut active,
            &mut settled_at,
            &mut elapsed,
            CardMotion::Animate,
            1150,
        ));
        assert_eq!(elapsed.get("id:cell-1"), Some(&50));
        assert!(update_card_reveals(
            &done,
            &mut active,
            &mut settled_at,
            &mut elapsed,
            CardMotion::Animate,
            1300,
        ));
        assert!(elapsed.is_empty());
        assert!(!update_card_reveals(
            &done,
            &mut active,
            &mut settled_at,
            &mut elapsed,
            CardMotion::Animate,
            1400,
        ));
        active.insert(String::from("id:cell-1"));
        settled_at.insert(String::from("id:cell-1"), 1400);
        elapsed.insert(String::from("id:cell-1"), 10);
        assert!(update_card_reveals(
            &running,
            &mut active,
            &mut settled_at,
            &mut elapsed,
            CardMotion::Reduced,
            1450,
        ));
        assert!(active.is_empty());
        assert!(settled_at.is_empty());
        assert!(elapsed.is_empty());
        assert!(!update_card_reveals(
            &running,
            &mut active,
            &mut settled_at,
            &mut elapsed,
            CardMotion::Reduced,
            1500,
        ));
    }

    #[test]
    fn enter_on_selected_card_opens_raw_overlay_and_legacy_cell_keeps_raw_toggle() {
        let client =
            BackendClient::parse("http://127.0.0.1:1").unwrap_or_else(|_| panic!("client"));
        let snapshot = json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "model": "m", "agent": "implementer", "status": "complete"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [
                {"type": "cell", "id": "cell-1", "n": 1, "state": "ok", "call": "call-1",
                 "code": "raw()", "stdout": "", "result": "", "annotations": [],
                 "displays": [{"kind": "show", "data": {"kind": "markdown", "value": "ok",
                 "fallback": "ok", "targets": ["user"]}}]},
                {"type": "cell", "id": "cell-legacy", "n": 2, "state": "ok",
                 "code": "legacy()", "stdout": "out", "result": "", "annotations": []}
            ],
            "context": {"rounds": []}
        });
        let theme = theme();
        let area = crate::paint::Rect::new(0, 0, 100, 30);
        let mut view = ViewState {
            tab: Tab::Repl,
            repl_selected: 0,
            ..ViewState::default()
        };
        handle_repl_cell_key(
            &client,
            crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &snapshot,
            &mut view,
            area,
            &theme,
        );
        assert_eq!(view.modal.as_deref(), Some("cell"));
        assert_eq!(view.cell_overlay_key.as_deref(), Some("id:cell-1"));
        view.modal = None;
        view.cell_overlay_key = None;
        view.repl_selected = 1;
        view.detail.repl_raw = false;
        handle_repl_cell_key(
            &client,
            crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &snapshot,
            &mut view,
            area,
            &theme,
        );
        assert_eq!(view.modal, None);
        assert!(view.detail.repl_raw);
    }

    #[test]
    fn streaming_animation_waits_for_real_deltas_not_waiting_or_tool_phase() {
        let waiting = json!({
            "status": "streaming",
            "run_state": {"active": true, "phase": "waiting_model"}
        });
        let tool = json!({
            "status": "streaming",
            "run_state": {"active": true, "phase": "tool"}
        });
        let streaming = json!({
            "status": "streaming",
            "run_state": {"active": true, "phase": "streaming"}
        });
        assert!(!streaming_animation_active(&waiting));
        assert!(!streaming_animation_active(&tool));
        assert!(streaming_animation_active(&streaming));
    }
}
