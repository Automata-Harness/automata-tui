use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use automata_tui::custom::UiCatalogs;
use automata_tui::interactive::{InteractiveOptions, RunDefaults, RunPreferences, run_interactive};
use automata_tui::preferences::{Preferences, path_in_config_root};
use automata_tui::{BackendClient, Keymap, ViewState, render_snapshot_view, style_theme};
use automata_ui::server::{BackendOptions, ensure_backend};
use crossterm::terminal;
use serde_json::{Value, json};

#[derive(Default)]
struct OutputFlags {
    once: bool,
    colour: bool,
    force_color: bool,
}

#[derive(Default)]
struct RunFlags {
    bridge: bool,
    no_start: bool,
    help: bool,
}

#[derive(Default)]
struct ViewFlags {
    trace_open: bool,
    inspect_symbols: bool,
}

struct Args {
    backend: Option<String>,
    width: Option<usize>,
    height: Option<usize>,
    output: OutputFlags,
    color_profile: Option<String>,
    print_skin: Option<String>,
    run: RunFlags,
    keymap_path: Option<PathBuf>,
    theme: Option<String>,
    style: String,
    style_explicit: bool,
    workspace: Option<PathBuf>,
    port: Option<u16>,
    state_dir: Option<PathBuf>,
    style_file: Option<PathBuf>,
    repl_style: Option<automata_tui::style::ReplStyle>,
    theme_file: Option<PathBuf>,
    initial_view: Option<String>,
    instance: Option<String>,
    view: ViewFlags,
}

struct Book {
    catalogs: UiCatalogs,
    preferences: Preferences,
    preferences_warning: Option<String>,
}

struct Appearance {
    style: String,
    resolved_theme: String,
    saved_style_applied: bool,
    saved_theme_applied: bool,
    profile: automata_ui::ColourProfile,
}

struct DaemonRuntime {
    status: Arc<Mutex<Option<String>>>,
    restart: automata_tui::interactive::DaemonRestart,
    log: PathBuf,
}

fn next_arg<'a>(args: &'a [String], index: &mut usize) -> Option<&'a String> {
    *index += 1;
    args.get(*index)
}

fn parse_args(raw: &[String]) -> Result<Args, ExitCode> {
    let mut args = Args {
        backend: None,
        width: None,
        height: None,
        output: OutputFlags {
            once: false,
            colour: std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
            force_color: false,
        },
        color_profile: None,
        print_skin: None,
        run: RunFlags::default(),
        keymap_path: None,
        theme: None,
        style: String::from("pulse"),
        style_explicit: false,
        workspace: None,
        port: None,
        state_dir: None,
        style_file: None,
        repl_style: None,
        theme_file: None,
        initial_view: None,
        instance: None,
        view: ViewFlags::default(),
    };
    let mut index = 0;
    while index < raw.len() {
        match raw[index].as_str() {
            "--backend" => args.backend = next_arg(raw, &mut index).cloned(),
            "--width" => {
                args.width = next_arg(raw, &mut index).and_then(|value| value.parse().ok());
            }
            "--height" => {
                args.height = next_arg(raw, &mut index).and_then(|value| value.parse().ok());
            }
            "--once" => args.output.once = true,
            "--color" => {
                args.output.colour = true;
                args.output.force_color = true;
            }
            "--color-profile" => args.color_profile = next_arg(raw, &mut index).cloned(),
            "--view" => {
                let Some(name) = next_arg(raw, &mut index).cloned() else {
                    eprintln!("automata-tui: --view needs a view name");
                    return Err(ExitCode::from(2));
                };
                args.initial_view = Some(name);
            }
            "--trace" => args.view.trace_open = true,
            "--inspect-symbols" => args.view.inspect_symbols = true,
            "--print-skin" => args.print_skin = next_arg(raw, &mut index).cloned(),
            "--bridge" => args.run.bridge = true,
            "--keymap" => args.keymap_path = next_arg(raw, &mut index).map(PathBuf::from),
            "--style" => {
                args.style = next_arg(raw, &mut index)
                    .cloned()
                    .unwrap_or_else(|| String::from("pulse"));
                args.style_explicit = true;
            }
            "--theme" => args.theme = next_arg(raw, &mut index).cloned(),
            "--style-file" => args.style_file = next_arg(raw, &mut index).map(PathBuf::from),
            "--repl-style" => {
                let Some(name) = next_arg(raw, &mut index).map(String::as_str) else {
                    eprintln!("automata-tui: --repl-style needs notebook, ledger or instrument");
                    return Err(ExitCode::from(2));
                };
                let Some(parsed) = automata_tui::style::ReplStyle::parse(name) else {
                    eprintln!("automata-tui: unknown repl style {name}");
                    return Err(ExitCode::from(2));
                };
                args.repl_style = Some(parsed);
            }
            "--theme-file" => args.theme_file = next_arg(raw, &mut index).map(PathBuf::from),
            "--instance" => args.instance = next_arg(raw, &mut index).cloned(),
            "--workspace" => args.workspace = next_arg(raw, &mut index).map(PathBuf::from),
            "--port" => {
                args.port = next_arg(raw, &mut index).and_then(|value| value.parse().ok());
            }
            "--state-dir" => args.state_dir = next_arg(raw, &mut index).map(PathBuf::from),
            "--no-start" => args.run.no_start = true,
            "--help" | "-h" => {
                args.run.help = true;
                break;
            }
            other => {
                eprintln!("automata-tui: unknown argument `{other}`");
                return Err(ExitCode::from(2));
            }
        }
        index += 1;
    }
    Ok(args)
}

fn print_usage() {
    println!(
        "usage: automata-tui [--backend URL] [--workspace DIR] [--port N] [--state-dir DIR] [--instance NAME] [--no-start]
       [--style NAME --style-file FILE --repl-style notebook|ledger|instrument]
       [--theme NAME --theme-file FILE --keymap FILE]
       [--width N --height N --once --color]
       [--view conversation|terminals|system|symbols|subagents|plugins|mcp|todolist|<plugin-tab>] [--trace]"
    );
}

fn run_bridge() -> ExitCode {
    match automata_tui::bridge::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("automata-tui bridge: {error}");
            ExitCode::FAILURE
        }
    }
}

fn load_book(args: &Args) -> Result<Book, ExitCode> {
    let style_file = args
        .style_file
        .clone()
        .or_else(|| std::env::var_os("AUTOMATA_TUI_STYLE_FILE").map(PathBuf::from));
    let theme_file = args
        .theme_file
        .clone()
        .or_else(|| std::env::var_os("AUTOMATA_TUI_THEME_FILE").map(PathBuf::from));
    let mut catalogs = match UiCatalogs::load_files(style_file.as_deref(), theme_file.as_deref()) {
        Ok(catalogs) => catalogs,
        Err(error) => {
            eprintln!("automata-tui: {error}");
            return Err(ExitCode::from(2));
        }
    };
    // User skin discovery: XDG config dir, then the workspace's .automata/skins.
    let config_root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    let workspace_root = args
        .workspace
        .clone()
        .or_else(|| std::env::var_os("AUTOMATA_WORKSPACE").map(PathBuf::from))
        .or_else(|| std::env::current_dir().ok());
    let mut skin_dirs = Vec::new();
    if let Some(root) = config_root.as_ref() {
        skin_dirs.push(root.join("automata").join("skins"));
    }
    if let Some(root) = workspace_root.as_ref() {
        skin_dirs.push(root.join(".automata").join("skins"));
    }
    catalogs.set_sources(style_file, theme_file, skin_dirs.clone());
    let preferences_path = config_root.as_ref().map(|root| path_in_config_root(root));
    let mut preferences = Preferences::default();
    let mut preferences_warning = None;
    if let Some(path) = preferences_path.as_deref() {
        match Preferences::load(path) {
            Ok(Some(loaded)) => preferences = loaded,
            Ok(None) => {}
            Err(error) => {
                let warning = format!("preferences: {error}; using defaults");
                eprintln!("automata-tui: {warning}");
                preferences_warning = Some(warning);
            }
        }
    }
    catalogs.set_preferences_path(preferences_path);
    for dir in &skin_dirs {
        if let Err(error) = catalogs.load_skin_dir(dir) {
            eprintln!("automata-tui: {error}");
            return Err(ExitCode::from(2));
        }
    }
    Ok(Book {
        catalogs,
        preferences,
        preferences_warning,
    })
}

fn validate_explicit_choices(args: &Args, catalogs: &UiCatalogs) -> Result<(), ExitCode> {
    if args.style_explicit && catalogs.styles.get(&args.style).is_none() {
        eprintln!("automata-tui: unknown style `{}`", args.style);
        return Err(ExitCode::from(2));
    }
    if let Some(explicit) = args.theme.as_deref()
        && catalogs.themes.get(explicit).is_err()
    {
        eprintln!("automata-tui: unknown theme `{explicit}`");
        return Err(ExitCode::from(2));
    }
    Ok(())
}

fn connect_backend(args: &Args) -> Result<(BackendClient, BackendOptions), ExitCode> {
    let options = BackendOptions {
        backend: args.backend.clone(),
        port: args.port,
        workspace: args.workspace.clone(),
        state_dir: args.state_dir.clone(),
        no_start: args.run.no_start,
        daemon_binary: None,
    };
    let client = match ensure_backend(&options) {
        Ok(client) => {
            let focus = automata_ui::server::resolved_workspace(&options);
            client
                .with_surface("tui")
                .with_focus_workspace(&focus.display().to_string())
        }
        Err(error) => {
            eprintln!("automata-tui: {error}");
            return Err(ExitCode::FAILURE);
        }
    };
    Ok((client, options))
}

fn spawn_daemon_supervisor(client: &BackendClient, options: BackendOptions) -> DaemonRuntime {
    // Daemon supervisor: like OpenCode's managed background service, a lost
    // or stopped daemon is restarted automatically with backoff while the TUI
    // stays attached to the same loopback endpoint. After a crash loop the TUI
    // surfaces Retry/Log/Quit and the supervisor waits for health or a manual R.
    let status: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let restart_options = options.clone();
    let restart: automata_tui::interactive::DaemonRestart =
        Arc::new(move || ensure_backend(&restart_options).map(|_| ()));
    let log = options
        .state_dir
        .clone()
        .unwrap_or_else(automata_ui::server::state_dir)
        .join("daemon.log");
    {
        let supervisor_client = client.clone();
        let supervisor_options = options;
        let supervisor_status = Arc::clone(&status);
        let _ = std::thread::Builder::new()
            .name(String::from("automata-tui-daemon-supervisor"))
            .spawn(move || {
                let mut backoff = std::time::Duration::from_millis(250);
                let mut halted = false;
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(1000));
                    if supervisor_client.health().is_ok() {
                        if let Ok(mut slot) = supervisor_status.lock() {
                            *slot = None;
                        }
                        backoff = std::time::Duration::from_millis(250);
                        halted = false;
                        continue;
                    }
                    if halted {
                        continue;
                    }
                    if let Ok(mut slot) = supervisor_status.lock() {
                        *slot = Some(String::from("Daemon disconnected; restarting..."));
                    }
                    let mut recovered = false;
                    for attempt in 1..=5_u32 {
                        if ensure_backend(&supervisor_options).is_ok() {
                            recovered = true;
                            break;
                        }
                        if let Ok(mut slot) = supervisor_status.lock() {
                            *slot = Some(format!(
                                "Daemon disconnected; restarting (attempt {attempt}/5)..."
                            ));
                        }
                        std::thread::sleep(backoff);
                        backoff = (backoff * 2).min(std::time::Duration::from_secs(30));
                    }
                    if recovered {
                        backoff = std::time::Duration::from_millis(250);
                    } else {
                        halted = true;
                        if let Ok(mut slot) = supervisor_status.lock() {
                            *slot = Some(String::from(
                                "Daemon restart failed; press R to retry, L for log, Q to quit",
                            ));
                        }
                    }
                }
            });
    }
    DaemonRuntime {
        status,
        restart,
        log,
    }
}

fn ensure_focus_workspace(client: &BackendClient) {
    if let Some(focus) = client.focus_workspace()
        && client
            .health()
            .ok()
            .and_then(|health| health.get("daemon").cloned())
            .and_then(|daemon| daemon.get("multi_workspace").and_then(Value::as_bool))
            == Some(true)
    {
        let _ = client.action(&json!({
            "type": "workspace_ensure",
            "workspace": focus,
        }));
    }
}

fn resolve_runtime_appearance(
    args: &Args,
    catalogs: &mut UiCatalogs,
    preferences: &Preferences,
    snapshot: &Value,
) -> Result<Appearance, ExitCode> {
    if let Some(control) = snapshot.get("plugin_control") {
        let _ = catalogs.apply_plugin_control(control);
    }
    let ignore_plugin_default = automata_tui::fault::active("ignore-plugin-default");
    let (resolved_style, resolved_theme, saved_style_applied, saved_theme_applied, warnings) =
        resolve_appearance(
            &args.style,
            if args.style_explicit {
                StyleSource::Explicit
            } else {
                StyleSource::Default
            },
            args.theme.as_deref(),
            catalogs,
            preferences,
            if ignore_plugin_default {
                PluginDefault::Ignored
            } else {
                PluginDefault::Applied
            },
        );
    for warning in warnings {
        eprintln!("automata-tui: {warning}");
    }
    if catalogs.styles.get(&resolved_style).is_none() {
        eprintln!("automata-tui: unknown style `{resolved_style}`");
        return Err(ExitCode::from(2));
    }
    if catalogs.themes.get(&resolved_theme).is_err() {
        eprintln!("automata-tui: unknown theme `{resolved_theme}`");
        return Err(ExitCode::from(2));
    }
    let profile = if let Some(name) = args.color_profile.as_deref() {
        if let Some(profile) = automata_ui::ColourProfile::parse(name) {
            profile
        } else {
            eprintln!("automata-tui: unknown color profile `{name}`");
            return Err(ExitCode::from(2));
        }
    } else if std::env::var_os("NO_COLOR").is_some() {
        automata_ui::ColourProfile::Mono
    } else if args.output.force_color {
        automata_ui::ColourProfile::Truecolor
    } else if args.output.colour {
        automata_ui::ColourProfile::detect()
    } else {
        automata_ui::ColourProfile::Mono
    };
    Ok(Appearance {
        style: resolved_style,
        resolved_theme,
        saved_style_applied,
        saved_theme_applied,
        profile,
    })
}

fn run_snapshot(args: &Args, book: &Book, snapshot: &Value, appearance: &Appearance) -> ExitCode {
    let width = args.width.unwrap_or(120);
    let height = args.height.unwrap_or(36);
    let mut view = ViewState::default();
    if let Some(name) = args.initial_view.as_deref() {
        match automata_tui::tabs::resolve_tab_target(snapshot, name) {
            Some(automata_tui::tabs::TabTarget::Core(tab)) => view.tab = tab,
            Some(automata_tui::tabs::TabTarget::Plugin(id)) => view.switch_plugin_tab(&id),
            None => {
                eprintln!("automata-tui: unknown view `{name}`");
                return ExitCode::from(2);
            }
        }
    }
    view.detail.subagent_trace = args.view.trace_open;
    if args.view.inspect_symbols
        && let Some(symbols) = snapshot.get("symbols").and_then(Value::as_array)
    {
        for symbol in symbols {
            let terminal = symbol
                .get("terminal_id")
                .and_then(Value::as_str)
                .unwrap_or("main");
            let name = symbol.get("name").and_then(Value::as_str).unwrap_or("");
            if !name.is_empty() {
                view.expanded_symbols.insert(format!("{terminal}:{name}"));
            }
        }
    }
    view.style_spec = book.catalogs.resolve_style(&appearance.style);
    view.repl_style_override = args.repl_style;
    view.theme_override = book
        .catalogs
        .themes
        .get(&appearance.resolved_theme)
        .ok()
        .cloned();
    view.plugin_hints.clone_from(&book.catalogs.plugin_hints);
    view.plugin_label.clone_from(&book.catalogs.plugin_label);
    view.control_styles
        .clone_from(&book.catalogs.control_styles);
    view.control_themes
        .clone_from(&book.catalogs.control_themes);
    view.session_tabs = book.catalogs.session_tabs.clone();
    view.region_overlay
        .clone_from(&book.catalogs.region_overlay);
    view.display.transparent_background = book.preferences.transparent_background;
    view.input.copy_on_select = book.preferences.copy_on_select;
    view.currency.clone_from(&book.preferences.currency);
    let buffer = render_snapshot_view(
        snapshot,
        width,
        height,
        &appearance.style,
        &appearance.resolved_theme,
        &view,
    );
    if appearance.profile == automata_ui::ColourProfile::Mono {
        println!("{}", buffer.as_text());
    } else {
        let base_bg = if view.display.transparent_background {
            None
        } else {
            view.theme_override
                .as_ref()
                .map(|theme| automata_tui::buffer::Colour::hex(&theme.tokens.bg))
        };
        print!("{}", buffer.ansi_full_profile(appearance.profile, base_bg));
    }
    ExitCode::SUCCESS
}

fn run_interactive_mode(
    args: &Args,
    book: Book,
    appearance: Appearance,
    client: &BackendClient,
    daemon: DaemonRuntime,
) -> ExitCode {
    let stdout_is_tty = std::io::stdout().is_terminal();
    if !stdout_is_tty {
        eprintln!("automata-tui: interactive mode needs a terminal; pass --once for a frame");
        return ExitCode::from(2);
    }
    let keymap_path = args
        .keymap_path
        .clone()
        .or_else(|| std::env::var_os("AUTOMATA_TUI_KEYMAP").map(PathBuf::from));
    let keymap = match Keymap::load(keymap_path.as_deref()) {
        Ok(keymap) => keymap,
        Err(error) => {
            eprintln!("automata-tui: {error}");
            return ExitCode::from(2);
        }
    };
    let (mut cols, mut rows) = terminal::size().unwrap_or((120, 36));
    if let Err(error) = terminal::enable_raw_mode() {
        eprintln!("automata-tui: raw mode: {error}");
        return ExitCode::FAILURE;
    }
    if let Err(error) = crossterm::execute!(
        std::io::stdout(),
        terminal::EnterAlternateScreen,
        crossterm::event::EnableMouseCapture,
        crossterm::event::EnableBracketedPaste,
        crossterm::event::EnableFocusChange,
        crossterm::cursor::Hide
    ) {
        let _ = terminal::disable_raw_mode();
        eprintln!("automata-tui: terminal setup: {error}");
        return ExitCode::FAILURE;
    }
    let enhanced_keyboard = terminal::supports_keyboard_enhancement().unwrap_or(false)
        && crossterm::execute!(
            std::io::stdout(),
            crossterm::event::PushKeyboardEnhancementFlags(
                crossterm::event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | crossterm::event::KeyboardEnhancementFlags::REPORT_EVENT_TYPES
            )
        )
        .is_ok();
    let mut active_style = appearance.style;
    let mut active_theme = appearance.resolved_theme;
    let apply_default_style = !args.style_explicit && !appearance.saved_style_applied;
    let apply_default_theme =
        !args.style_explicit && args.theme.is_none() && !appearance.saved_theme_applied;
    let instance = automata_tui::session_store::instance_key(args.instance.as_deref());
    let Book {
        mut catalogs,
        preferences,
        preferences_warning,
    } = book;
    let result = run_interactive(
        client,
        &mut active_style,
        &mut active_theme,
        &mut cols,
        &mut rows,
        &mut catalogs,
        InteractiveOptions {
            profile: appearance.profile,
            keymap: &keymap,
            defaults: RunDefaults {
                style: apply_default_style,
                theme: apply_default_theme,
            },
            preferences: RunPreferences {
                transparent_background: preferences.transparent_background,
                copy_on_select: preferences.copy_on_select,
                currency: preferences.currency,
                startup_warning: preferences_warning,
                repl_style: args.repl_style,
                instance,
            },
            daemon_status: Some(Arc::clone(&daemon.status)),
            daemon_restart: Some(daemon.restart),
            daemon_log: Some(daemon.log),
        },
    );
    cleanup_terminal(if enhanced_keyboard {
        KeyboardEnhancement::Pushed
    } else {
        KeyboardEnhancement::Default
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("automata-tui: {error}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_args(&raw) {
        Ok(args) => args,
        Err(code) => return code,
    };
    if args.run.help {
        print_usage();
        return ExitCode::SUCCESS;
    }
    if args.run.bridge {
        return run_bridge();
    }
    let mut book = match load_book(&args) {
        Ok(book) => book,
        Err(code) => return code,
    };
    if let Some(name) = args.print_skin.as_deref() {
        match book.catalogs.export_skin(name) {
            Ok(text) => {
                print!("{text}");
                return ExitCode::SUCCESS;
            }
            Err(error) => {
                eprintln!("automata-tui: {error}");
                return ExitCode::from(2);
            }
        }
    }
    if let Err(code) = validate_explicit_choices(&args, &book.catalogs) {
        return code;
    }
    let (client, options) = match connect_backend(&args) {
        Ok(pair) => pair,
        Err(code) => return code,
    };
    let daemon = spawn_daemon_supervisor(&client, options);
    ensure_focus_workspace(&client);
    let snapshot = match client.state_tui() {
        Ok(snapshot) => snapshot,
        Err(error) => {
            eprintln!("automata-tui: {error}");
            return ExitCode::FAILURE;
        }
    };
    let appearance =
        match resolve_runtime_appearance(&args, &mut book.catalogs, &book.preferences, &snapshot) {
            Ok(appearance) => appearance,
            Err(code) => return code,
        };
    if args.output.once {
        return run_snapshot(&args, &book, &snapshot, &appearance);
    }
    run_interactive_mode(&args, book, appearance, &client, daemon)
}

fn is_retired_sidebar_style(name: &str) -> bool {
    matches!(
        name,
        "ayu-slate"
            | "loom"
            | "folio"
            | "signal"
            | "phosphor-lab"
            | "orchid-blueprint"
            | "nord-fjord"
            | "gruvbox-cabin"
            | "tokyo-signal"
            | "cobalt-ledger"
            | "rose-dusk"
            | "verdant-field"
            | "base16-tomorrow"
            | "atrium"
            | "foundry"
    )
}

/// Whether the style was chosen on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StyleSource {
    /// The caller passed a style explicitly.
    Explicit,
    /// The style is resolved from preferences and defaults.
    Default,
}

impl StyleSource {
    const fn is_explicit(self) -> bool {
        matches!(self, Self::Explicit)
    }
}

/// Whether a style saved in preferences wins over the initial style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PluginDefault {
    /// A saved or plugin style applies.
    Applied,
    /// The initial style and its derived theme stay in place.
    Ignored,
}

impl PluginDefault {
    const fn is_ignored(self) -> bool {
        matches!(self, Self::Ignored)
    }
}

fn resolve_appearance(
    initial_style: &str,
    style_explicit: StyleSource,
    explicit_theme: Option<&str>,
    catalogs: &UiCatalogs,
    preferences: &Preferences,
    ignore_plugin_default: PluginDefault,
) -> (String, String, bool, bool, Vec<String>) {
    let mut warnings = Vec::new();
    let mut style = initial_style.to_owned();
    let mut saved_style_applied = false;
    if !style_explicit.is_explicit() {
        if let Some(saved) = preferences.style.as_deref() {
            if catalogs.styles.get(saved).is_some() {
                saved.clone_into(&mut style);
                saved_style_applied = true;
            } else if !is_retired_sidebar_style(saved) {
                warnings.push(format!(
                    "saved style `{saved}` is unavailable; falling back"
                ));
            }
        }
        if ignore_plugin_default.is_ignored() && !saved_style_applied {
            // Fault-injection oracle: skipping the plugin default falls back
            // to an old built-in reading layout instead of Pulse.
            style = String::from("paper-editorial");
        } else if !saved_style_applied && let Some(default) = catalogs.default_style.clone() {
            style = default;
        }
    }
    let saved_style_retired = !style_explicit.is_explicit()
        && preferences.style.as_deref().is_some_and(|saved| {
            catalogs.styles.get(saved).is_none() && is_retired_sidebar_style(saved)
        });
    let mut saved_theme_applied = false;
    let mut theme = explicit_theme.map_or_else(
        || {
            if style_explicit.is_explicit() {
                style_theme(&style).to_owned()
            } else {
                let mut chosen = None;
                if let Some(saved) = preferences.theme.as_deref() {
                    if saved_style_retired {
                        // A retired sidebar style's slot is replaced by Pulse's signal theme.
                    } else if catalogs.themes.get(saved).is_ok() {
                        chosen = Some(saved.to_owned());
                        saved_theme_applied = true;
                    } else {
                        warnings.push(format!(
                            "saved theme `{saved}` is unavailable; falling back"
                        ));
                    }
                }
                chosen.unwrap_or_else(|| {
                    if ignore_plugin_default.is_ignored() {
                        style_theme(&style).to_owned()
                    } else {
                        catalogs
                            .default_theme
                            .clone()
                            .unwrap_or_else(|| style_theme(&style).to_owned())
                    }
                })
            }
        },
        std::borrow::ToOwned::to_owned,
    );
    if explicit_theme.is_none()
        && catalogs.themes.get(&theme).is_err()
        && let Ok(fallback) = catalogs
            .themes
            .get("ayu-dark")
            .map(|_| String::from("ayu-dark"))
    {
        theme = fallback;
    }
    (
        style,
        theme,
        saved_style_applied,
        saved_theme_applied,
        warnings,
    )
}

/// Whether the terminal accepted the enhanced keyboard protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyboardEnhancement {
    /// The enhanced keyboard flags were pushed.
    Pushed,
    /// The terminal stays with its default keyboard protocol.
    Default,
}

impl KeyboardEnhancement {
    const fn is_pushed(self) -> bool {
        matches!(self, Self::Pushed)
    }
}

fn cleanup_terminal(enhanced_keyboard: KeyboardEnhancement) {
    if automata_tui::fault::active("no-cleanup") {
        return;
    }
    if enhanced_keyboard.is_pushed() {
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::PopKeyboardEnhancementFlags
        );
    }
    let _ = std::io::Write::write_all(&mut std::io::stdout(), b"\x1b[?2026l");
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::cursor::Show,
        crossterm::event::DisableFocusChange,
        crossterm::event::DisableBracketedPaste,
        crossterm::event::DisableMouseCapture,
        terminal::LeaveAlternateScreen
    );
    let _ = terminal::disable_raw_mode();
    let _ = std::io::stdout().flush();
}

#[cfg(test)]
mod tests {
    use super::{PluginDefault, StyleSource, resolve_appearance};
    use automata_tui::custom::UiCatalogs;
    use automata_tui::preferences::Preferences;

    fn saved_preferences(theme: Option<&str>, style: Option<&str>) -> Preferences {
        Preferences {
            theme: theme.map(str::to_owned),
            style: style.map(str::to_owned),
            transparent_background: true,
            ..Preferences::default()
        }
    }

    #[test]
    fn saved_preferences_override_plugin_defaults() {
        let mut catalogs = UiCatalogs::bundled();
        let mut custom =
            automata_tui::style::StyleSpec::builtin("pulse").unwrap_or_else(|| panic!("pulse"));
        custom.name = String::from("nocturne-custom");
        custom.label = String::from("Nocturne Custom");
        catalogs
            .styles
            .insert(custom)
            .unwrap_or_else(|_| panic!("custom style"));
        let preferences = saved_preferences(Some("rose-pine"), Some("nocturne-custom"));
        let (style, theme, style_applied, theme_applied, warnings) = resolve_appearance(
            "pulse",
            StyleSource::Default,
            None,
            &catalogs,
            &preferences,
            PluginDefault::Applied,
        );
        assert_eq!(style, "nocturne-custom");
        assert_eq!(theme, "rose-pine");
        assert!(style_applied);
        assert!(theme_applied);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    }

    #[test]
    fn explicit_cli_flags_win_over_saved_preferences() {
        let catalogs = UiCatalogs::bundled();
        let preferences = saved_preferences(Some("rose-pine"), Some("nocturne"));
        let (style, theme, style_applied, theme_applied, warnings) = resolve_appearance(
            "pulse",
            StyleSource::Explicit,
            Some("paper-editorial"),
            &catalogs,
            &preferences,
            PluginDefault::Applied,
        );
        assert_eq!(style, "pulse");
        assert_eq!(theme, "paper-editorial");
        assert!(!style_applied);
        assert!(!theme_applied);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

        let (style, theme, _, _, _) = resolve_appearance(
            "pulse",
            StyleSource::Explicit,
            None,
            &catalogs,
            &preferences,
            PluginDefault::Applied,
        );
        assert_eq!(style, "pulse");
        assert_eq!(theme, "signal");
    }

    #[test]
    fn unavailable_saved_names_fall_back_with_warnings() {
        let catalogs = UiCatalogs::bundled();
        let preferences = saved_preferences(Some("missing-theme"), Some("missing-style"));
        let (style, theme, style_applied, theme_applied, warnings) = resolve_appearance(
            "pulse",
            StyleSource::Default,
            None,
            &catalogs,
            &preferences,
            PluginDefault::Applied,
        );
        assert_eq!(style, "pulse");
        assert_eq!(theme, "signal");
        assert!(!style_applied);
        assert!(!theme_applied);
        assert_eq!(warnings.len(), 2, "warnings: {warnings:?}");
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("missing-style"))
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("missing-theme"))
        );
    }

    #[test]
    fn plugin_defaults_apply_when_no_preference_is_saved() {
        let catalogs = UiCatalogs::bundled();
        let preferences = Preferences::default();
        let (style, theme, style_applied, theme_applied, warnings) = resolve_appearance(
            "pulse",
            StyleSource::Default,
            None,
            &catalogs,
            &preferences,
            PluginDefault::Applied,
        );
        assert_eq!(style, "pulse");
        assert_eq!(theme, "signal");
        assert!(!style_applied);
        assert!(!theme_applied);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    }

    #[test]
    fn ignore_plugin_default_keeps_initial_style_and_derives_theme() {
        let catalogs = UiCatalogs::bundled();
        let preferences = Preferences::default();
        let (style, theme, _, _, warnings) = resolve_appearance(
            "pulse",
            StyleSource::Default,
            None,
            &catalogs,
            &preferences,
            PluginDefault::Ignored,
        );
        assert_eq!(style, "paper-editorial");
        assert_eq!(theme, "paper-editorial");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    }

    #[test]
    fn enhanced_keyboard_sequences_push_and_pop_cleanly() {
        use crossterm::event::{
            KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
        };
        let mut pushed = Vec::new();
        crossterm::queue!(
            pushed,
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
            )
        )
        .unwrap_or_else(|_| panic!("queue push"));
        assert_eq!(
            String::from_utf8(pushed).unwrap_or_else(|_| panic!("utf8")),
            "\x1b[>3u"
        );
        let mut popped = Vec::new();
        crossterm::queue!(popped, PopKeyboardEnhancementFlags)
            .unwrap_or_else(|_| panic!("queue pop"));
        assert_eq!(
            String::from_utf8(popped).unwrap_or_else(|_| panic!("utf8")),
            "\x1b[<1u"
        );
    }
}
