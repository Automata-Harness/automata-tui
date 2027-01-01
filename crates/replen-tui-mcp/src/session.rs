//! PTY-backed interactive TUI sessions for the MCP harness.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde_json::{Value, json};

use crate::fixture::Fixture;
use crate::screen::{CellSnapshot, IncludeCells, ScreenSnapshot, diff_snapshots};
use crate::terminal::{
    EscapeScanner, FrameDetail, Query, TerminalCore, TerminalModes, TerminalProfile,
    escape_visible, frame_summary, handle_scanned, timeline_json,
};

const JOURNAL_CAP: usize = 4096;

struct IoJournal {
    entries: VecDeque<Value>,
    next_seq: u64,
    started: Instant,
}

impl IoJournal {
    fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            next_seq: 1,
            started: Instant::now(),
        }
    }

    fn record(&mut self, kind: &str, mut fields: Value) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        if let Some(object) = fields.as_object_mut() {
            object.insert(String::from("seq"), json!(seq));
            object.insert(String::from("kind"), json!(kind));
            object.insert(
                String::from("at_ms"),
                json!(u64::try_from(self.started.elapsed().as_millis()).unwrap_or(0)),
            );
        }
        if self.entries.len() >= JOURNAL_CAP {
            self.entries.pop_front();
        }
        self.entries.push_back(fields);
        seq
    }
}

fn preview_bytes(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut preview: String = text.chars().take(2048).collect();
    if text.chars().count() > 2048 {
        preview.push('…');
    }
    escape_visible(preview.as_bytes())
}

const DEFAULT_COLS: u16 = 120;
const DEFAULT_ROWS: u16 = 36;

/// A live TUI process attached to a headless PTY emulator.
pub struct TuiSession {
    /// Session name used by MCP tools.
    pub id: String,
    /// Process id of the TUI child.
    pub pid: u32,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    terminal: Arc<Mutex<TerminalCore>>,
    journal: Arc<Mutex<IoJournal>>,
    raw: Arc<Mutex<Vec<u8>>>,
    output_total: Arc<AtomicU64>,
    reader_done: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    /// Fixture server owned by this session, when fixture mode is active.
    pub fixture: Option<Arc<Fixture>>,
    /// Isolated state directory for this session.
    pub state_dir: PathBuf,
    /// Workspace directory for this session.
    pub workspace: PathBuf,
    /// Whether this session created the state directory and may remove it.
    owns_state_dir: bool,
    /// Whether this session created the workspace and may remove it.
    owns_workspace: bool,
    /// Daemon pid discovered before this session, so cleanup leaves it alone.
    initial_daemon_pid: Option<u32>,
    /// Recorded trace entries for replay.
    trace: Vec<Value>,
    /// Whether `close` was called.
    closed: bool,
}

struct SessionDirs {
    state_dir: PathBuf,
    owns_state_dir: bool,
    workspace: PathBuf,
    owns_workspace: bool,
    initial_daemon_pid: Option<u32>,
}

fn session_dirs(params: &Value) -> Result<SessionDirs, String> {
    let caller_state_dir = params
        .get("state_dir")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let owns_state_dir = caller_state_dir.is_none();
    let state_dir = caller_state_dir.unwrap_or_else(|| unique_temp_dir("replen-tui-mcp-state"));
    let caller_workspace = params
        .get("workspace")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let owns_workspace = caller_workspace.is_none();
    let workspace = caller_workspace.unwrap_or_else(|| unique_temp_dir("replen-tui-mcp-ws"));
    fs::create_dir_all(&state_dir).map_err(|error| format!("state dir: {error}"))?;
    fs::create_dir_all(&workspace).map_err(|error| format!("workspace: {error}"))?;
    let initial_daemon_pid = read_daemon_pid(&state_dir);
    Ok(SessionDirs {
        state_dir,
        owns_state_dir,
        workspace,
        owns_workspace,
        initial_daemon_pid,
    })
}

fn start_fixture(params: &Value) -> Result<Option<Arc<Fixture>>, String> {
    if let Some(scenario) = params.get("fixture").and_then(Value::as_str) {
        Ok(Some(Arc::new(Fixture::start(scenario)?)))
    } else if params.get("fixture").and_then(Value::as_bool) == Some(true) {
        Ok(Some(Arc::new(Fixture::start("showcase")?)))
    } else {
        Ok(None)
    }
}

fn resolve_program(params: &Value) -> Result<PathBuf, String> {
    let explicit = params
        .get("program")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("REPLEN_TUI_BIN").map(PathBuf::from));
    let program = match explicit {
        Some(program) => program,
        None => default_tui_binary()?,
    };
    // Relative program paths are relative to the MCP server's working
    // directory, not the per-session workspace used as the child's cwd.
    let program = if program.is_relative() {
        std::env::current_dir()
            .map(|cwd| cwd.join(&program))
            .unwrap_or(program)
    } else {
        program
    };
    if !program.is_file() {
        return Err(format!("TUI binary {} does not exist", program.display()));
    }
    Ok(program)
}

fn build_command(
    params: &Value,
    program: &Path,
    dirs: &SessionDirs,
    fixture: Option<&Fixture>,
) -> CommandBuilder {
    let mut command = CommandBuilder::new(program);
    command.env_clear();
    for name in [
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "XDG_RUNTIME_DIR",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "REPLEN_HOME",
        "REPLEN_BUNDLED_PLUGINS",
        "REPLEN_PYTHON_PATH",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    let no_color = params
        .get("no_color")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if no_color {
        command.env("NO_COLOR", "1");
    } else {
        command.env_remove("NO_COLOR");
    }
    command.env("REPLEN_STATE_DIR", &dirs.state_dir);
    command.env("REPLEN_WORKSPACE", &dirs.workspace);
    if let Some(env) = params.get("env").and_then(Value::as_object) {
        for (key, value) in env {
            if let Some(value) = value.as_str() {
                command.env(key, value);
            }
        }
    }
    if let Some(backend) = params.get("backend").and_then(Value::as_str) {
        command.arg("--backend");
        command.arg(backend);
    } else if let Some(fixture) = fixture {
        command.arg("--backend");
        command.arg(fixture.url());
    }
    for (key, flag) in [
        ("style", "--style"),
        ("theme", "--theme"),
        ("style_file", "--style-file"),
        ("theme_file", "--theme-file"),
        ("keymap", "--keymap"),
    ] {
        if let Some(value) = params.get(key).and_then(Value::as_str) {
            command.arg(flag);
            command.arg(value);
        }
    }
    if let Some(extra) = params.get("args").and_then(Value::as_array) {
        for arg in extra {
            if let Some(arg) = arg.as_str() {
                command.arg(arg);
            }
        }
    }
    command.cwd(&dirs.workspace);
    command
}

struct ReaderState {
    terminal: Arc<Mutex<TerminalCore>>,
    journal: Arc<Mutex<IoJournal>>,
    raw: Arc<Mutex<Vec<u8>>>,
    total: Arc<AtomicU64>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    done: Arc<AtomicBool>,
}

fn spawn_reader(
    mut reader: Box<dyn Read + Send>,
    state: ReaderState,
) -> Result<JoinHandle<()>, String> {
    thread::Builder::new()
        .name(String::from("replen-tui-mcp-reader"))
        .spawn(move || {
            let mut buffer = [0u8; 8192];
            let mut scanner = EscapeScanner::new();
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => handle_output_chunk(&buffer[..read], &state, &mut scanner),
                }
            }
            state.done.store(true, Ordering::SeqCst);
        })
        .map_err(|error| format!("reader thread: {error}"))
}

fn handle_output_chunk(bytes: &[u8], state: &ReaderState, scanner: &mut EscapeScanner) {
    let ReaderState {
        terminal: terminal_thread,
        journal: journal_thread,
        raw: raw_thread,
        total: total_thread,
        writer: writer_thread,
        done: _,
    } = state;
    let read = bytes.len();
    total_thread.fetch_add(read as u64, Ordering::SeqCst);
    if let Ok(mut raw) = raw_thread.lock() {
        raw.extend_from_slice(bytes);
        let excess = raw.len().saturating_sub(1_048_576);
        if excess > 0 {
            raw.drain(..excess);
        }
    }
    if let Ok(mut journal) = journal_thread.lock() {
        journal.record("output", json!({"len": read, "data": preview_bytes(bytes)}));
    }
    let feed = scanner.feed(bytes);
    let mut queries: Vec<Query> = Vec::new();
    if !feed.is_empty() {
        let protocol = match terminal_thread.lock() {
            Ok(core) => Arc::clone(&core.protocol),
            Err(_) => return,
        };
        if let Ok(mut proto) = protocol.lock() {
            for item in &feed {
                if let Some(query) = handle_scanned(&mut proto, item) {
                    queries.push(query);
                }
            }
        }
    }
    let before_seq = terminal_thread
        .lock()
        .map_or(0, |core| core.timeline.latest_seq());
    if let Ok(mut core) = terminal_thread.lock() {
        core.process(bytes, "output");
    }
    let frames: Vec<(u64, String, u64)> = {
        let Ok(core) = terminal_thread.lock() else {
            return;
        };
        core.timeline
            .frames
            .iter()
            .filter(|frame| frame.seq > before_seq)
            .map(|frame| (frame.seq, frame.hash.clone(), frame.at_ms))
            .collect()
    };
    if !frames.is_empty()
        && let Ok(mut journal) = journal_thread.lock()
    {
        for (seq, hash, at_ms) in frames {
            journal.record(
                "frame",
                json!({
                    "frame_seq": seq,
                    "hash": hash,
                    "frame_at_ms": at_ms,
                }),
            );
        }
    }
    let mut replies = Vec::new();
    if !queries.is_empty()
        && let Ok(core) = terminal_thread.lock()
    {
        for query in &queries {
            core.note_query();
            if let Some(reply) = core.answer_query(query) {
                core.note_reply();
                replies.push(reply);
            }
        }
    }
    for reply in replies {
        let bytes_reply = reply.bytes.as_bytes().to_vec();
        if let Ok(mut writer) = writer_thread.lock() {
            let _ = writer.write_all(&bytes_reply);
            let _ = writer.flush();
        }
        if let Ok(mut journal) = journal_thread.lock() {
            journal.record(
                "reply",
                json!({
                    "label": reply.label,
                    "len": bytes_reply.len(),
                    "data": reply.bytes,
                }),
            );
        }
    }
}

struct MouseGeometry {
    x: u16,
    y: u16,
    to_x: u16,
    to_y: u16,
    clicks: u64,
}

struct MouseEncoding {
    sgr: bool,
    pixels: bool,
}

/// Whether mouse mode validation is bypassed for a protocol probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ForceOverride {
    Force,
    Enforce,
}

impl ForceOverride {
    const fn is_forced(self) -> bool {
        matches!(self, Self::Force)
    }
}

impl From<bool> for ForceOverride {
    fn from(force: bool) -> Self {
        if force { Self::Force } else { Self::Enforce }
    }
}

/// Whether a mouse event reports a button press or release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MousePress {
    Press,
    Release,
}

impl MousePress {
    const fn is_press(self) -> bool {
        matches!(self, Self::Press)
    }
}

/// Whether terminal synchronized output is currently active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncActive {
    Active,
    Inactive,
}

impl SyncActive {
    const fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }
}

/// Whether a keyboard modifier is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModifierState {
    Held,
    Absent,
}

impl ModifierState {
    const fn is_held(self) -> bool {
        matches!(self, Self::Held)
    }
}

impl From<bool> for ModifierState {
    fn from(held: bool) -> Self {
        if held { Self::Held } else { Self::Absent }
    }
}

/// Whether the terminal uses application cursor key encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CursorMode {
    Application,
    Normal,
}

impl CursorMode {
    const fn is_application(self) -> bool {
        matches!(self, Self::Application)
    }
}

impl From<bool> for CursorMode {
    fn from(application: bool) -> Self {
        if application {
            Self::Application
        } else {
            Self::Normal
        }
    }
}

fn validate_mouse_modes(
    action: &str,
    modes: &TerminalModes,
    force: ForceOverride,
) -> Result<(), String> {
    if force.is_forced() {
        return Ok(());
    }
    if modes.mouse_mode == "none" {
        return Err(String::from(
            "application has not enabled mouse reporting (use force:true for a protocol probe)",
        ));
    }
    if matches!(action, "move" | "hover") && modes.mouse_mode != "any-motion" {
        return Err(format!(
            "hover/move requires mouse mode any-motion (1003), active mode is {}",
            modes.mouse_mode
        ));
    }
    if action == "drag" && !matches!(modes.mouse_mode.as_str(), "button-motion" | "any-motion") {
        return Err(format!(
            "drag requires mouse mode button-motion (1002) or any-motion (1003), active mode is {}",
            modes.mouse_mode
        ));
    }
    Ok(())
}

fn encode_mouse_event(
    bytes: &mut Vec<u8>,
    code: u32,
    cx: u16,
    cy: u16,
    press: MousePress,
    modifier_bits: u32,
    encoding: &MouseEncoding,
) {
    let coordinate = |value: u16, vertical: u16| -> u16 {
        if encoding.pixels {
            value.saturating_mul(if vertical == 0 { 8 } else { 16 })
        } else {
            value
        }
    };
    let px = coordinate(cx, 0);
    let py = coordinate(cy, 1);
    if encoding.sgr {
        let final_char = if press.is_press() { 'M' } else { 'm' };
        bytes.extend_from_slice(format!("\x1b[<{code};{px};{py}{final_char}").as_bytes());
    } else {
        let code_byte = if press.is_press() {
            code
        } else {
            3 + modifier_bits
        };
        let column_byte = u8::try_from(px.saturating_add(32).min(255)).unwrap_or(255);
        let row_byte = u8::try_from(py.saturating_add(32).min(255)).unwrap_or(255);
        bytes.push(0x1b);
        bytes.push(b'[');
        bytes.push(b'M');
        bytes.push(u8::try_from(code_byte.min(255)).unwrap_or(255));
        bytes.push(column_byte);
        bytes.push(row_byte);
    }
}

fn build_mouse_drag(
    bytes: &mut Vec<u8>,
    base: u32,
    modifier_bits: u32,
    geometry: &MouseGeometry,
    encoding: &MouseEncoding,
) -> usize {
    encode_mouse_event(
        bytes,
        base + modifier_bits,
        geometry.x,
        geometry.y,
        MousePress::Press,
        modifier_bits,
        encoding,
    );
    let mut events = 1;
    let dx = i32::from(geometry.to_x) - i32::from(geometry.x);
    let dy = i32::from(geometry.to_y) - i32::from(geometry.y);
    let steps = dx.abs().max(dy.abs()).max(1);
    for step in 1..=steps {
        let current_x = u16::try_from(
            (i32::from(geometry.x) + dx * step / steps).clamp(1, i32::from(u16::MAX)),
        )
        .unwrap_or(geometry.x);
        let current_y = u16::try_from(
            (i32::from(geometry.y) + dy * step / steps).clamp(1, i32::from(u16::MAX)),
        )
        .unwrap_or(geometry.y);
        encode_mouse_event(
            bytes,
            base + modifier_bits + 32,
            current_x,
            current_y,
            MousePress::Press,
            modifier_bits,
            encoding,
        );
        events += 1;
    }
    encode_mouse_event(
        bytes,
        base + modifier_bits,
        geometry.to_x,
        geometry.to_y,
        MousePress::Release,
        modifier_bits,
        encoding,
    );
    events + 1
}

fn build_mouse_events(
    action: &str,
    base: u32,
    modifier_bits: u32,
    geometry: &MouseGeometry,
    encoding: &MouseEncoding,
) -> Result<(Vec<u8>, usize), String> {
    let mut bytes = Vec::new();
    let mut events = 0usize;
    match action {
        "click" => {
            for _ in 0..geometry.clicks {
                encode_mouse_event(
                    &mut bytes,
                    base + modifier_bits,
                    geometry.x,
                    geometry.y,
                    MousePress::Press,
                    modifier_bits,
                    encoding,
                );
                encode_mouse_event(
                    &mut bytes,
                    base + modifier_bits,
                    geometry.x,
                    geometry.y,
                    MousePress::Release,
                    modifier_bits,
                    encoding,
                );
                events += 2;
            }
        }
        "down" => {
            encode_mouse_event(
                &mut bytes,
                base + modifier_bits,
                geometry.x,
                geometry.y,
                MousePress::Press,
                modifier_bits,
                encoding,
            );
            events = 1;
        }
        "up" => {
            encode_mouse_event(
                &mut bytes,
                base + modifier_bits,
                geometry.x,
                geometry.y,
                MousePress::Release,
                modifier_bits,
                encoding,
            );
            events = 1;
        }
        "move" | "hover" => {
            encode_mouse_event(
                &mut bytes,
                35 + modifier_bits,
                geometry.x,
                geometry.y,
                MousePress::Press,
                modifier_bits,
                encoding,
            );
            events = 1;
        }
        "drag" => {
            events = build_mouse_drag(&mut bytes, base, modifier_bits, geometry, encoding);
        }
        "wheel_up" | "wheel_down" | "wheel_left" | "wheel_right" => {
            let wheel = match action {
                "wheel_up" => 64,
                "wheel_down" => 65,
                "wheel_left" => 66,
                _ => 67,
            };
            encode_mouse_event(
                &mut bytes,
                wheel + modifier_bits,
                geometry.x,
                geometry.y,
                MousePress::Press,
                modifier_bits,
                encoding,
            );
            events = 1;
        }
        other => return Err(format!("unknown mouse action `{other}`")),
    }
    Ok((bytes, events))
}

struct WaitConditions<'a> {
    text: Option<&'a str>,
    absent: Option<&'a str>,
    compiled: Option<regex::Regex>,
    exit_expected: Option<bool>,
    running_expected: Option<bool>,
    cursor_hidden: Option<bool>,
    cursor_row: Option<u64>,
    cursor_col: Option<u64>,
    cursor_style: Option<&'a str>,
    title: Option<&'a Value>,
    clipboard: Option<&'a Value>,
    bells_min: Option<u64>,
    cell: Option<&'a Value>,
    mode: Option<&'a serde_json::Map<String, Value>>,
    frame_gte: Option<u64>,
    frame_gt: Option<u64>,
    stable_ms: Option<Duration>,
    idle_ms: Option<Duration>,
}

fn wait_conditions(params: &Value) -> Result<WaitConditions<'_>, String> {
    let regex = params.get("regex").and_then(Value::as_str);
    let conditions = WaitConditions {
        text: params.get("text").and_then(Value::as_str),
        absent: params.get("absent").and_then(Value::as_str),
        compiled: match regex {
            Some(pattern) => {
                Some(regex::Regex::new(pattern).map_err(|error| format!("regex: {error}"))?)
            }
            None => None,
        },
        exit_expected: params.get("exit").and_then(Value::as_bool),
        running_expected: params.get("running").and_then(Value::as_bool),
        cursor_hidden: params.get("cursor_hidden").and_then(Value::as_bool),
        cursor_row: params.get("cursor_row").and_then(Value::as_u64),
        cursor_col: params.get("cursor_col").and_then(Value::as_u64),
        cursor_style: params.get("cursor_style").and_then(Value::as_str),
        title: params.get("title"),
        clipboard: params.get("clipboard"),
        bells_min: params.get("bells_min").and_then(Value::as_u64),
        cell: params.get("cell"),
        mode: params.get("mode").and_then(Value::as_object),
        frame_gte: params.get("frame_gte").and_then(Value::as_u64),
        frame_gt: params.get("frame_gt").and_then(Value::as_u64),
        stable_ms: params
            .get("stable_ms")
            .and_then(Value::as_u64)
            .map(Duration::from_millis),
        idle_ms: params
            .get("idle_ms")
            .and_then(Value::as_u64)
            .map(Duration::from_millis),
    };
    let has_condition = conditions.text.is_some()
        || conditions.absent.is_some()
        || conditions.compiled.is_some()
        || conditions.exit_expected.is_some()
        || conditions.running_expected.is_some()
        || conditions.cursor_hidden.is_some()
        || conditions.cursor_row.is_some()
        || conditions.cursor_col.is_some()
        || conditions.cursor_style.is_some()
        || conditions.title.is_some()
        || conditions.clipboard.is_some()
        || conditions.bells_min.is_some()
        || conditions.cell.is_some()
        || conditions.mode.is_some()
        || conditions.frame_gte.is_some()
        || conditions.frame_gt.is_some()
        || conditions.stable_ms.is_some()
        || conditions.idle_ms.is_some();
    if !has_condition {
        return Err(String::from(
            "wait needs at least one condition (text/absent/regex/cell/mode/title/clipboard/bells/cursor/frame/stable_ms/idle_ms/exit/running)",
        ));
    }
    Ok(conditions)
}

fn wait_ready(
    conditions: &WaitConditions,
    screen: &ScreenSnapshot,
    process: &Value,
    sig_since: Instant,
    output_since: Instant,
    sync_active: SyncActive,
) -> bool {
    let mut ready = true;
    if let Some(text) = conditions.text {
        ready &= screen.text.contains(text);
    }
    if let Some(absent) = conditions.absent {
        ready &= !screen.text.contains(absent);
    }
    if let Some(regex) = &conditions.compiled {
        ready &= regex.is_match(&screen.text);
    }
    if let Some(exit) = conditions.exit_expected {
        ready &= (process["running"] == json!(false)) == exit;
    }
    if let Some(running) = conditions.running_expected {
        ready &= process["running"] == json!(running);
    }
    if let Some(hidden) = conditions.cursor_hidden {
        ready &= screen.cursor_hidden == hidden;
    }
    if let Some(row) = conditions.cursor_row {
        ready &= u64::from(screen.cursor.0) == row;
    }
    if let Some(col) = conditions.cursor_col {
        ready &= u64::from(screen.cursor.1) == col;
    }
    if let Some(style) = conditions.cursor_style {
        ready &= screen.cursor_style == style;
    }
    if let Some(expected) = conditions.title {
        ready &= match expected {
            Value::Null => screen.title.is_none(),
            Value::String(value) => screen.title.as_deref() == Some(value.as_str()),
            _ => false,
        };
    }
    if let Some(expected) = conditions.clipboard {
        ready &= match expected {
            Value::Null => screen.clipboard.is_none(),
            Value::String(value) => screen.clipboard.as_deref() == Some(value.as_str()),
            _ => false,
        };
    }
    if let Some(minimum) = conditions.bells_min {
        ready &= screen.bells >= minimum;
    }
    if let Some(spec) = conditions.cell {
        ready &= cell_matches(screen, spec);
    }
    if let Some(expected_modes) = conditions.mode {
        let actual = serde_json::to_value(&screen.modes).unwrap_or(Value::Null);
        for (key, value) in expected_modes {
            ready &= actual.get(key) == Some(value);
        }
    }
    if let Some(minimum) = conditions.frame_gte {
        ready &= screen.frame_seq >= minimum;
    }
    if let Some(minimum) = conditions.frame_gt {
        ready &= screen.frame_seq > minimum;
    }
    if let Some(stable) = conditions.stable_ms {
        ready &= sig_since.elapsed() >= stable;
    }
    if let Some(idle) = conditions.idle_ms {
        ready &= !sync_active.is_active() && output_since.elapsed() >= idle;
    }
    ready
}

impl TuiSession {
    /// Spawn a new TUI process.
    ///
    /// Supported params: `program`, `args`, `backend`, `fixture` (scenario name),
    /// `workspace`, `state_dir`, `cols`, `rows`, `style`, `theme`, `keymap`,
    /// `env` object, `no_color` bool, `cleanup_daemon` bool.
    ///
    /// # Errors
    /// Returns a message when arguments are invalid, the PTY cannot be opened or
    /// the program cannot be spawned.
    pub fn open(params: &Value) -> Result<Self, String> {
        let cols = params
            .get("cols")
            .and_then(Value::as_u64)
            .and_then(|value| u16::try_from(value).ok())
            .unwrap_or(DEFAULT_COLS)
            .max(20);
        let rows = params
            .get("rows")
            .and_then(Value::as_u64)
            .and_then(|value| u16::try_from(value).ok())
            .unwrap_or(DEFAULT_ROWS)
            .max(5);
        let dirs = session_dirs(params)?;
        let fixture = start_fixture(params)?;
        let program = resolve_program(params)?;
        let command = build_command(params, &program, &dirs, fixture.as_deref());

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| format!("openpty: {error}"))?;
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| format!("spawn {}: {error}", program.display()))?;
        let pid = child.process_id().unwrap_or(0);
        let killer = child.clone_killer();
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|error| format!("pty reader: {error}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|error| format!("pty writer: {error}"))?;
        let writer = Arc::new(Mutex::new(writer));
        let profile = TerminalProfile::from_params(params);
        let terminal = Arc::new(Mutex::new(TerminalCore::new(rows, cols, profile)));
        let journal = Arc::new(Mutex::new(IoJournal::new()));
        let raw = Arc::new(Mutex::new(Vec::new()));
        let output_total = Arc::new(AtomicU64::new(0));
        let reader_done = Arc::new(AtomicBool::new(false));
        let handle = spawn_reader(
            reader,
            ReaderState {
                terminal: Arc::clone(&terminal),
                journal: Arc::clone(&journal),
                raw: Arc::clone(&raw),
                total: Arc::clone(&output_total),
                writer: Arc::clone(&writer),
                done: Arc::clone(&reader_done),
            },
        )?;

        let id = format!("tui-{pid}");
        Ok(Self {
            id,
            pid,
            child: Mutex::new(child),
            killer: Mutex::new(killer),
            master: Mutex::new(pair.master),
            writer,
            terminal,
            journal,
            raw,
            output_total,
            reader_done,
            reader: Some(handle),
            fixture,
            state_dir: dirs.state_dir,
            workspace: dirs.workspace,
            owns_state_dir: dirs.owns_state_dir,
            owns_workspace: dirs.owns_workspace,
            initial_daemon_pid: dirs.initial_daemon_pid,
            trace: Vec::new(),
            closed: false,
        })
    }

    /// The backend URL this session is attached to.
    #[must_use]
    pub fn backend_url(&self) -> Option<String> {
        self.fixture.as_ref().map(|fixture| fixture.url())
    }

    /// Snapshot of the emulated terminal screen.
    #[must_use]
    pub fn screen(&self) -> ScreenSnapshot {
        let terminal = self
            .terminal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        terminal.screen()
    }

    /// Return a committed frame snapshot by sequence number.
    #[must_use]
    pub fn frame_snapshot(&self, seq: u64) -> Option<ScreenSnapshot> {
        let terminal = self
            .terminal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        terminal
            .timeline
            .frames
            .iter()
            .find(|frame| frame.seq == seq)
            .map(|frame| frame.screen.clone())
    }

    /// Total output bytes observed since launch (monotonic).
    #[must_use]
    pub fn output_total(&self) -> u64 {
        self.output_total.load(Ordering::SeqCst)
    }

    /// Raw terminal output bytes (last 1 MiB).
    #[must_use]
    pub fn raw_output(&self) -> Vec<u8> {
        self.raw
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Number of output bytes seen.
    #[must_use]
    pub fn raw_len(&self) -> usize {
        self.raw
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Process state: running, exit code, signal, reader-done.
    #[must_use]
    pub fn process_state(&self) -> Value {
        let status = {
            let mut child = self
                .child
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            child.try_wait().ok().flatten()
        };
        json!({
            "pid": self.pid,
            "running": status.is_none(),
            "exit_code": status.as_ref().map(portable_pty::ExitStatus::exit_code),
            "signal": status.as_ref().and_then(portable_pty::ExitStatus::signal),
            "reader_done": self.reader_done.load(Ordering::SeqCst),
        })
    }

    /// Send raw bytes to the TUI's stdin.
    ///
    /// # Errors
    /// Returns a message when writing fails.
    pub fn send_raw(&mut self, bytes: &[u8]) -> Result<(), String> {
        {
            let mut writer = self
                .writer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            writer
                .write_all(bytes)
                .map_err(|error| format!("pty write: {error}"))?;
            writer
                .flush()
                .map_err(|error| format!("pty flush: {error}"))?;
        }
        if let Ok(mut journal) = self.journal.lock() {
            journal.record(
                "input",
                json!({"len": bytes.len(), "data": preview_bytes(bytes)}),
            );
        }
        Ok(())
    }

    /// Current committed frame sequence.
    #[must_use]
    pub fn frame_seq(&self) -> u64 {
        self.terminal.lock().map_or(0, |core| core.frame_seq())
    }

    fn settle_after(&self, params: &Value, before_frame: u64, _before_output: u64) -> Value {
        let mode = params
            .get("settle")
            .and_then(Value::as_str)
            .unwrap_or("auto");
        let started = Instant::now();
        if mode == "none" {
            return json!({
                "mode": "none",
                "settled": true,
                "waited_ms": 0,
                "frame_seq": self.frame_seq(),
            });
        }
        let default_timeout = if mode == "auto" { 80 } else { 2500 };
        let timeout = Duration::from_millis(
            params
                .get("settle_timeout_ms")
                .and_then(Value::as_u64)
                .unwrap_or(default_timeout),
        );
        let quiet = Duration::from_millis(
            params
                .get("settle_quiet_ms")
                .and_then(Value::as_u64)
                .unwrap_or(25),
        );
        let deadline = started + timeout;
        let mut settled = false;
        let mut last_output = self.output_total();
        let mut quiet_since = Instant::now();
        loop {
            let frame_now = self.frame_seq();
            let output_now = self.output_total();
            if output_now != last_output {
                last_output = output_now;
                quiet_since = Instant::now();
            }
            let sync_active = self.terminal.lock().is_ok_and(|core| core.sync_active());
            match mode {
                "auto" | "frame" => {
                    if frame_now > before_frame {
                        settled = true;
                        break;
                    }
                }
                "idle" => {
                    if !sync_active && quiet_since.elapsed() >= quiet {
                        settled = true;
                        break;
                    }
                }
                other => {
                    return json!({
                        "mode": mode,
                        "settled": false,
                        "error": format!("unknown settle mode `{other}`"),
                        "waited_ms": 0,
                        "frame_seq": frame_now,
                    });
                }
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        json!({
            "mode": mode,
            "settled": settled,
            "waited_ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
            "frame_seq": self.frame_seq(),
            "frame_hash": self.screen().frame_hash,
        })
    }

    fn send_key_spec(
        &mut self,
        spec: &str,
        action: &str,
        modes: &TerminalModes,
        sent: &mut Vec<Value>,
    ) -> Result<(), String> {
        let encoded = encode_key(spec, action, modes)?;
        if let Some(bytes) = encoded {
            self.send_raw(&bytes)?;
            sent.push(json!({"key": spec, "action": action, "bytes": bytes.len()}));
        } else {
            sent.push(json!({
                "key": spec,
                "action": action,
                "bytes": 0,
                "skipped": "terminal mode cannot encode this key transition",
            }));
        }
        Ok(())
    }

    /// Send semantic key names/chords, text and paste through the PTY.
    ///
    /// # Errors
    /// Returns a message when a spec is invalid or writing fails.
    pub fn send_input(&mut self, params: &Value) -> Result<Value, String> {
        let before_frame = self.frame_seq();
        let before_output = self.output_total();
        let modes = self
            .terminal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .modes();
        let mut sent = Vec::new();
        if let Some(keys) = params.get("keys").and_then(Value::as_array) {
            for item in keys {
                if let Some(spec) = item.as_str() {
                    self.send_key_spec(spec, "press", &modes, &mut sent)?;
                } else if let Some(object) = item.as_object() {
                    let spec = object
                        .get("key")
                        .and_then(Value::as_str)
                        .ok_or("each key object needs a string `key`")?;
                    let action = object
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or("press");
                    self.send_key_spec(spec, action, &modes, &mut sent)?;
                } else {
                    return Err(String::from("each key must be a string or object"));
                }
            }
        }
        if let Some(key) = params.get("key").and_then(Value::as_str) {
            let action = params
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("press");
            self.send_key_spec(key, action, &modes, &mut sent)?;
        }
        if let Some(text) = params.get("text").and_then(Value::as_str) {
            self.send_raw(text.as_bytes())?;
            sent.push(json!({"text": text}));
        }
        if let Some(paste) = params.get("paste").and_then(Value::as_str) {
            let bracketed = params
                .get("bracketed")
                .and_then(Value::as_bool)
                .unwrap_or(modes.bracketed_paste);
            if bracketed {
                self.send_raw(b"\x1b[200~")?;
                self.send_raw(paste.as_bytes())?;
                self.send_raw(b"\x1b[201~")?;
            } else {
                self.send_raw(paste.as_bytes())?;
            }
            sent.push(json!({"paste": paste, "bracketed": bracketed}));
        }
        if let Some(raw) = params.get("raw").and_then(Value::as_str) {
            let bytes = raw.as_bytes();
            self.send_raw(bytes)?;
            sent.push(json!({"raw_bytes": bytes.len()}));
        }
        let settle = self.settle_after(params, before_frame, before_output);
        self.trace.push(json!({"op": "input", "sent": sent}));
        Ok(json!({"ok": true, "sent": sent, "settle": settle}))
    }

    /// Find text or regex matches in the current screen, with styled bounds.
    ///
    /// # Errors
    /// Returns a message when no query is supplied or the regex is invalid.
    pub fn find(&self, params: &Value) -> Result<Value, String> {
        use unicode_width::UnicodeWidthChar as _;
        let screen = self.screen();
        let text = params.get("text").and_then(Value::as_str);
        let regex = params.get("regex").and_then(Value::as_str);
        if text.is_none() && regex.is_none() {
            return Err(String::from("find needs `text` or `regex`"));
        }
        let case_sensitive = params
            .get("case_sensitive")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let compiled = match regex {
            Some(pattern) => Some(
                regex::RegexBuilder::new(pattern)
                    .case_insensitive(!case_sensitive)
                    .build()
                    .map_err(|error| format!("regex: {error}"))?,
            ),
            None => None,
        };
        let needle = text.map(|value| {
            if case_sensitive {
                value.to_owned()
            } else {
                value.to_lowercase()
            }
        });
        let mut matches = Vec::new();
        for (row, line) in screen.lines.iter().enumerate() {
            let spans: Vec<(usize, usize)> = compiled.as_ref().map_or_else(
                || {
                    let Some(needle) = &needle else {
                        return Vec::new();
                    };
                    let haystack = if case_sensitive {
                        line.clone()
                    } else {
                        line.to_lowercase()
                    };
                    let mut found = Vec::new();
                    let mut offset = 0;
                    while let Some(pos) = haystack[offset..].find(needle) {
                        let start = offset + pos;
                        let end = start + needle.len();
                        found.push((start, end));
                        offset = end.max(start + 1);
                    }
                    found
                },
                |compiled| {
                    compiled
                        .find_iter(line)
                        .map(|found| (found.start(), found.end()))
                        .collect()
                },
            );
            for (start_byte, end_byte) in spans {
                if start_byte > line.len() || end_byte > line.len() {
                    continue;
                }
                let prefix = &line[..start_byte];
                let matched_text = &line[start_byte..end_byte];
                let col: usize = prefix.chars().map(|ch| ch.width().unwrap_or(0)).sum();
                let width: usize = matched_text
                    .chars()
                    .map(|ch| ch.width().unwrap_or(0))
                    .sum::<usize>()
                    .max(1);
                let cell = screen.cells.get(row).and_then(|cells| cells.get(col));
                let style = cell.map_or(Value::Null, |cell| {
                    json!({
                        "fg": cell.fg,
                        "bg": cell.bg,
                        "bold": cell.emphasis.bold,
                        "dim": cell.emphasis.dim,
                        "italic": cell.visual.italic,
                        "underline": cell.visual.underline,
                        "inverse": cell.visual.inverse,
                    })
                });
                matches.push(json!({
                    "row": row,
                    "col": col,
                    "x": col + 1,
                    "y": row + 1,
                    "width": width,
                    "height": 1,
                    "text": matched_text,
                    "style": style,
                }));
            }
        }
        Ok(json!({
            "ok": true,
            "matches": matches,
            "count": matches.len(),
            "frame_seq": screen.frame_seq,
            "frame_hash": screen.frame_hash,
        }))
    }

    fn resolve_pointer(&self, params: &Value) -> Result<(u16, u16, Value), String> {
        if params.get("text").is_some() || params.get("regex").is_some() {
            let found = self.find(params)?;
            let matches = found
                .get("matches")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let occurrence = params
                .get("occurrence")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .max(1);
            let picked = matches
                .get(usize::try_from(occurrence - 1).unwrap_or(0))
                .ok_or_else(|| {
                    format!(
                        "locator matched {} time(s), occurrence {occurrence} not found",
                        matches.len()
                    )
                })?;
            let col = picked.get("col").and_then(Value::as_u64).unwrap_or(0);
            let row = picked.get("row").and_then(Value::as_u64).unwrap_or(0);
            let width = picked.get("width").and_then(Value::as_u64).unwrap_or(1);
            let center_offset = width.saturating_sub(1) / 2;
            let x = u16::try_from(col + center_offset + 1).unwrap_or(1);
            let y = u16::try_from(row + 1).unwrap_or(1);
            return Ok((x, y, picked.clone()));
        }
        let x = params
            .get("x")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, 65535);
        let y = params
            .get("y")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, 65535);
        Ok((
            u16::try_from(x).unwrap_or(1),
            u16::try_from(y).unwrap_or(1),
            Value::Null,
        ))
    }

    /// Inject a mode-aware mouse event, gesture or drag.
    ///
    /// # Errors
    /// Returns a message when the event or terminal mode is invalid.
    pub fn mouse(&mut self, params: &Value) -> Result<Value, String> {
        let before_frame = self.frame_seq();
        let before_output = self.output_total();
        let modes = self
            .terminal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .modes();
        let requested_action = params
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("click");
        let button_name = params
            .get("button")
            .and_then(Value::as_str)
            .unwrap_or("left");
        let action = match (requested_action, button_name) {
            ("click", "wheel_up" | "up") => "wheel_up",
            ("click", "wheel_down" | "down") => "wheel_down",
            _ => requested_action,
        };
        let force = ForceOverride::from(
            params
                .get("force")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        );
        validate_mouse_modes(action, &modes, force)?;
        let (x, y, locator) = self.resolve_pointer(params)?;
        let to_x = u16::try_from(
            params
                .get("to_x")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| u64::from(x))
                .clamp(1, 65535),
        )
        .unwrap_or(x);
        let to_y = u16::try_from(
            params
                .get("to_y")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| u64::from(y))
                .clamp(1, 65535),
        )
        .unwrap_or(y);
        let shift = params.get("shift").and_then(Value::as_bool) == Some(true);
        let alt = params.get("alt").and_then(Value::as_bool) == Some(true);
        let ctrl = params.get("ctrl").and_then(Value::as_bool) == Some(true);
        let clicks = params
            .get("clicks")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, 3);
        let base = match button_name {
            "left" | "up" | "down" | "wheel_up" | "wheel_down" => 0u32,
            "middle" => 1,
            "right" => 2,
            other => return Err(format!("unknown mouse button `{other}`")),
        };
        let modifier_bits = u32::from(shift) * 4 + u32::from(alt) * 8 + u32::from(ctrl) * 16;
        let sgr = modes.mouse_encoding == "sgr" || modes.input.sgr_pixels;
        let encoding = if sgr { "sgr" } else { "legacy" };
        let geometry = MouseGeometry {
            x,
            y,
            to_x,
            to_y,
            clicks,
        };
        let mouse_encoding = MouseEncoding {
            sgr,
            pixels: modes.input.sgr_pixels,
        };
        let (bytes, events) =
            build_mouse_events(action, base, modifier_bits, &geometry, &mouse_encoding)?;
        self.send_raw(&bytes)?;
        let settle = self.settle_after(params, before_frame, before_output);
        self.trace.push(json!({"op": "mouse", "params": params}));
        Ok(json!({
            "ok": true,
            "action": action,
            "x": x,
            "y": y,
            "to_x": to_x,
            "to_y": to_y,
            "events": events,
            "encoding": encoding,
            "mouse_mode": modes.mouse_mode,
            "locator": locator,
            "bytes": bytes.len(),
            "settle": settle,
        }))
    }

    /// Focus reporting event (DECSET 1004).
    ///
    /// # Errors
    /// Returns a message when focus reporting is not enabled.
    pub fn focus(&mut self, params: &Value) -> Result<Value, String> {
        let before_frame = self.frame_seq();
        let before_output = self.output_total();
        let modes = self
            .terminal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .modes();
        let force = params
            .get("force")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !modes.input.focus_events && !force {
            return Err(String::from(
                "application has not enabled focus reporting (DECSET 1004); use force:true for a protocol probe",
            ));
        }
        let state = params
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("in")
            .to_ascii_lowercase();
        let bytes: &[u8] = match state.as_str() {
            "in" | "focus_in" | "gained" => b"\x1b[I",
            "out" | "focus_out" | "lost" => b"\x1b[O",
            other => return Err(format!("unknown focus state `{other}`")),
        };
        self.send_raw(bytes)?;
        let settle = self.settle_after(params, before_frame, before_output);
        let result = json!({
            "ok": true,
            "state": state,
            "bytes": bytes.len(),
            "settle": settle,
        });
        self.trace.push(json!({"op": "focus", "params": params}));
        Ok(result)
    }

    /// Read, set or clear the terminal clipboard (OSC 52 side).
    ///
    /// # Errors
    /// Returns a message when the operation is unknown.
    pub fn clipboard(&self, params: &Value) -> Result<Value, String> {
        let op = params.get("op").and_then(Value::as_str).unwrap_or("get");
        if op == "set" {
            let text = params.get("text").and_then(Value::as_str).unwrap_or("");
            {
                let terminal = self
                    .terminal
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Ok(mut state) = terminal.protocol.lock() {
                    state.clipboard = Some(text.to_owned());
                }
            }
            if let Ok(mut journal) = self.journal.lock() {
                journal.record("clipboard", json!({"op": "set", "text": text}));
            }
        } else if op == "clear" {
            {
                let terminal = self
                    .terminal
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Ok(mut state) = terminal.protocol.lock() {
                    state.clipboard = None;
                }
            }
            if let Ok(mut journal) = self.journal.lock() {
                journal.record("clipboard", json!({"op": "clear"}));
            }
        } else if op != "get" {
            return Err(format!("unknown clipboard op `{op}`"));
        }
        let clipboard = {
            let terminal = self
                .terminal
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = terminal
                .protocol
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.clipboard.clone()
        };
        Ok(json!({
            "ok": true,
            "clipboard": clipboard,
            "op": op,
        }))
    }

    /// Resize the PTY and the headless emulator.
    ///
    /// # Errors
    /// Returns a message when the resize fails.
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<Value, String> {
        let cols = cols.max(20);
        let rows = rows.max(5);
        {
            let master = self
                .master
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            master
                .resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|error| format!("pty resize: {error}"))?;
        }
        {
            let mut terminal = self
                .terminal
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            terminal.resize(cols, rows);
        }
        if let Ok(mut journal) = self.journal.lock() {
            journal.record("resize", json!({"cols": cols, "rows": rows}));
        }
        self.trace
            .push(json!({"op": "resize", "cols": cols, "rows": rows}));
        Ok(json!({"ok": true, "cols": cols, "rows": rows}))
    }

    /// Send a Unix signal to the TUI process.
    ///
    /// # Errors
    /// Returns a message when the signal name is unknown or sending fails.
    pub fn signal(&mut self, name: &str) -> Result<Value, String> {
        use nix::sys::signal::{Signal, kill};
        use nix::unistd::Pid;
        let signal = match name.to_ascii_uppercase().as_str() {
            "SIGINT" | "INT" | "2" => Signal::SIGINT,
            "SIGTERM" | "TERM" | "15" => Signal::SIGTERM,
            "SIGHUP" | "HUP" | "1" => Signal::SIGHUP,
            "SIGQUIT" | "QUIT" | "3" => Signal::SIGQUIT,
            "SIGKILL" | "KILL" | "9" => Signal::SIGKILL,
            "SIGTSTP" | "TSTP" | "20" => Signal::SIGTSTP,
            "SIGCONT" | "CONT" | "18" => Signal::SIGCONT,
            other => return Err(format!("unknown signal `{other}`")),
        };
        kill(Pid::from_raw(self.pid.cast_signed()), signal)
            .map_err(|error| format!("signal {name}: {error}"))?;
        if let Ok(mut journal) = self.journal.lock() {
            journal.record("signal", json!({"signal": name}));
        }
        self.trace.push(json!({"op": "signal", "signal": name}));
        Ok(json!({"ok": true, "signal": name}))
    }

    /// Wait until a condition on the screen, protocol or process becomes true.
    ///
    /// Supports text/absent/regex, cell/style predicates, cursor state, modes,
    /// title, clipboard, bells, frame sequence, stable/idle windows and process
    /// exit/running state.
    ///
    /// # Errors
    /// Returns a timeout or invalid-condition message.
    pub fn wait(&self, params: &Value) -> Result<Value, String> {
        let timeout = Duration::from_millis(
            params
                .get("timeout_ms")
                .and_then(Value::as_u64)
                .unwrap_or(5000),
        );
        let deadline = Instant::now() + timeout;
        let conditions = wait_conditions(params)?;
        let mut last_sig = String::new();
        let mut sig_since = Instant::now();
        let mut last_output = self.output_total();
        let mut output_since = Instant::now();
        loop {
            let screen = self.screen();
            let process = self.process_state();
            let output_now = self.output_total();
            if output_now != last_output {
                last_output = output_now;
                output_since = Instant::now();
            }
            let signature = format!(
                "{}|{}|{}|{:?}|{:?}|{}|{}",
                screen.frame_hash,
                screen.cursor.0,
                screen.cursor.1,
                screen.title,
                screen.clipboard,
                screen.bells,
                screen.cursor_hidden
            );
            if signature != last_sig {
                last_sig = signature;
                sig_since = Instant::now();
            }
            let sync_active = if conditions.idle_ms.is_some()
                && self.terminal.lock().is_ok_and(|core| core.sync_active())
            {
                SyncActive::Active
            } else {
                SyncActive::Inactive
            };
            if wait_ready(
                &conditions,
                &screen,
                &process,
                sig_since,
                output_since,
                sync_active,
            ) {
                return Ok(json!({
                    "ok": true,
                    "waited_ms": timeout.saturating_sub(deadline.saturating_duration_since(Instant::now())).as_millis(),
                    "process": process,
                    "screen": screen.to_json(IncludeCells::Included),
                    "text": screen.text,
                    "modes": screen.modes,
                    "title": screen.title,
                    "clipboard": screen.clipboard,
                    "bells": screen.bells,
                    "links": screen.links,
                    "frame_seq": screen.frame_seq,
                    "frame_hash": screen.frame_hash,
                }));
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "timeout after {}ms waiting for {}, frame_seq={} title={:?} modes={}, screen:\n{}",
                    timeout.as_millis(),
                    params,
                    screen.frame_seq,
                    screen.title,
                    serde_json::to_string(&screen.modes).unwrap_or_default(),
                    screen.text
                ));
            }
            thread::sleep(Duration::from_millis(15));
        }
    }

    /// Return state metadata including protocol modes and counters.
    #[must_use]
    pub fn state_json(&self) -> Value {
        let screen = {
            let terminal = self
                .terminal
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            terminal.screen()
        };
        let protocol = {
            let terminal = self
                .terminal
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let protocol = terminal
                .protocol
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            json!({
                "icon_name": protocol.icon_name,
                "visual_bell_count": protocol.visual_bell_count,
                "unhandled": protocol.unhandled,
                "unhandled_count": protocol.unhandled_count,
                "query_count": protocol.query_count,
                "reply_count": protocol.reply_count,
            })
        };
        let sync_active = self
            .terminal
            .lock()
            .is_ok_and(|terminal| terminal.sync_active());
        let raw = self.raw_output();
        let raw_has_clear = raw.windows(4).any(|window| window == b"\x1b[2J");
        let raw_has_newline = raw.contains(&b'\n');
        json!({
            "id": self.id,
            "pid": self.pid,
            "process": self.process_state(),
            "backend_url": self.backend_url(),
            "state_dir": self.state_dir.display().to_string(),
            "workspace": self.workspace.display().to_string(),
            "cols": screen.cols,
            "rows": screen.rows,
            "cursor": {"row": screen.cursor.0, "col": screen.cursor.1, "hidden": screen.cursor_hidden, "style": screen.cursor_style, "blink": screen.cursor_blink},
            "alternate_screen": screen.alternate_screen,
            "scrollback": screen.scrollback,
            "modes": screen.modes,
            "title": screen.title,
            "icon_name": protocol["icon_name"],
            "clipboard": screen.clipboard,
            "bells": screen.bells,
            "visual_bells": protocol["visual_bell_count"],
            "links": screen.links,
            "unhandled": protocol["unhandled"],
            "unhandled_count": protocol["unhandled_count"],
            "query_count": protocol["query_count"],
            "reply_count": protocol["reply_count"],
            "frame_seq": screen.frame_seq,
            "frame_hash": screen.frame_hash,
            "sync_active": sync_active,
            "raw_len": raw.len(),
            "raw_total": self.output_total(),
            "raw_has_clear": raw_has_clear,
            "raw_has_newline": raw_has_newline,
            "reader_done": self.reader_done.load(Ordering::SeqCst),
            "closed": self.closed,
        })
    }

    /// Return a bounded frame timeline slice or one full frame.
    #[must_use]
    pub fn frames(&self, params: &Value) -> Value {
        let terminal = self
            .terminal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(seq) = params.get("seq").and_then(Value::as_u64) {
            let frame = terminal
                .timeline
                .frames
                .iter()
                .find(|frame| frame.seq == seq);
            return frame.map_or_else(
                || {
                    json!({
                        "ok": false,
                        "error": format!("frame {seq} is not in the retained timeline"),
                        "latest_seq": terminal.timeline.latest_seq(),
                        "total": terminal.timeline.total,
                    })
                },
                |frame| json!({"ok": true, "frame": frame_summary(frame, FrameDetail::Full)}),
            );
        }
        let since = params.get("since").and_then(Value::as_u64).unwrap_or(0);
        let limit = usize::try_from(params.get("limit").and_then(Value::as_u64).unwrap_or(64))
            .unwrap_or(64)
            .clamp(1, 256);
        let full = params.get("full").and_then(Value::as_bool).unwrap_or(false);
        let mut value = timeline_json(&terminal.timeline, since, limit, FrameDetail::from(full));
        drop(terminal);
        if let Some(object) = value.as_object_mut() {
            object.insert(String::from("ok"), json!(true));
        }
        value
    }

    /// Return a filtered slice of the bidirectional I/O journal.
    #[must_use]
    pub fn io(&self, params: &Value) -> Value {
        let since = params.get("since").and_then(Value::as_u64).unwrap_or(0);
        let kind = params.get("kind").and_then(Value::as_str);
        let limit = usize::try_from(params.get("limit").and_then(Value::as_u64).unwrap_or(200))
            .unwrap_or(200)
            .clamp(1, 4096);
        let journal = self
            .journal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entries: Vec<Value> = journal
            .entries
            .iter()
            .filter(|entry| entry.get("seq").and_then(Value::as_u64).unwrap_or(0) > since)
            .filter(|entry| {
                kind.is_none_or(|kind| entry.get("kind").and_then(Value::as_str) == Some(kind))
            })
            .take(limit)
            .cloned()
            .collect();
        json!({
            "ok": true,
            "entries": entries,
            "count": entries.len(),
            "next_seq": journal.next_seq,
            "retained": journal.entries.len(),
        })
    }

    /// Trace entries recorded so far.
    #[must_use]
    pub fn trace_json(&self) -> Value {
        json!({"ok": true, "trace": self.trace})
    }

    /// Compare current screen with earlier snapshot stored in `params` or diff two states.
    #[must_use]
    pub fn diff_against(&self, before: &Value) -> Value {
        diff_snapshots(&screen_from_json(before), &self.screen())
    }

    /// Close the TUI process and clean up resources owned by this session.
    ///
    /// # Errors
    /// Returns a message when cleanup could not complete, though it always tries.
    pub fn close(&mut self) -> Result<Value, String> {
        if self.closed {
            return Ok(json!({"ok": true, "already_closed": true}));
        }
        self.closed = true;
        let _ = self.signal("SIGTERM");
        let deadline = Instant::now() + Duration::from_millis(800);
        loop {
            let status = {
                let mut child = self
                    .child
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                child.try_wait().ok().flatten()
            };
            if status.is_some() || Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        let still_running = {
            let mut child = self
                .child
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            child.try_wait().ok().flatten().is_none()
        };
        if still_running {
            let mut killer = self
                .killer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = killer.kill();
        }
        let _ = self.writer.lock().map(|mut writer| {
            let _ = writer.flush();
        });
        drop(self.writer.lock());
        // Wake the reader if the slave is still attached.
        let _ = self.signal("SIGKILL");
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
        // Kill a daemon this session auto-started, but never one that existed
        // before the session opened.
        let current_pid = read_daemon_pid(&self.state_dir);
        if let Some(pid) = current_pid
            && Some(pid) != self.initial_daemon_pid
        {
            use nix::sys::signal::{Signal, kill};
            use nix::unistd::Pid;
            let _ = kill(Pid::from_raw(pid.cast_signed()), Signal::SIGTERM);
            let deadline = Instant::now() + Duration::from_millis(500);
            while Instant::now() < deadline {
                if !Path::new(&format!("/proc/{pid}")).exists() {
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
            if Path::new(&format!("/proc/{pid}")).exists() {
                let _ = kill(Pid::from_raw(pid.cast_signed()), Signal::SIGKILL);
            }
        }
        // Only remove directories this session created. Caller-supplied
        // workspaces and state directories belong to the caller and must
        // survive close (a real repository was once deleted here).
        if self.owns_state_dir {
            let _ = fs::remove_dir_all(&self.state_dir);
        }
        if self.owns_workspace {
            let _ = fs::remove_dir_all(&self.workspace);
        }
        Ok(json!({"ok": true, "closed": self.id}))
    }
}

impl Drop for TuiSession {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.close();
        }
    }
}

fn read_daemon_pid(state_dir: &Path) -> Option<u32> {
    let text = fs::read_to_string(state_dir.join("server.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok())
}

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let base = std::path::PathBuf::from("/tmp/replen-tui-mcp");
    let _ = fs::create_dir_all(&base);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    base.join(format!("{prefix}-{}-{nanos}", std::process::id()))
}

fn companion_tui_binary(current: &Path) -> Option<PathBuf> {
    let sibling = current.parent()?.join("replen-tui");
    sibling.is_file().then_some(sibling)
}

fn default_tui_binary() -> Result<PathBuf, String> {
    if let Ok(current) = std::env::current_exe()
        && let Some(sibling) = companion_tui_binary(&current)
    {
        return Ok(sibling);
    }
    if let Some(result) =
        replen_core::devbuild::ensure_same_checkout_binary("replen-tui", "replen-tui")
    {
        return result;
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    Ok(manifest.parent().and_then(Path::parent).map_or_else(
        || PathBuf::from("target/debug/replen-tui"),
        |root| root.join("target/debug/replen-tui"),
    ))
}

fn screen_lines(value: &Value) -> Vec<String> {
    value
        .get("lines")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
}

fn screen_cells(value: &Value) -> Vec<Vec<CellSnapshot>> {
    value
        .get("cells")
        .cloned()
        .and_then(|cells| serde_json::from_value(cells).ok())
        .unwrap_or_default()
}

fn screen_from_json(value: &Value) -> ScreenSnapshot {
    let lines = screen_lines(value);
    let cols =
        usize::try_from(value.get("cols").and_then(Value::as_u64).unwrap_or(120)).unwrap_or(120);
    let rows =
        usize::try_from(value.get("rows").and_then(Value::as_u64).unwrap_or(36)).unwrap_or(36);
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .map_or_else(|| lines.join("\n"), str::to_owned);
    let cursor = value.get("cursor");
    ScreenSnapshot {
        cols,
        rows,
        lines,
        text,
        ansi: value
            .get("ansi")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        cursor: (
            u16::try_from(
                cursor
                    .and_then(|c| c.get("row"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            )
            .unwrap_or(u16::MAX),
            u16::try_from(
                cursor
                    .and_then(|c| c.get("col"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            )
            .unwrap_or(u16::MAX),
        ),
        cursor_hidden: cursor
            .and_then(|c| c.get("hidden"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        alternate_screen: value
            .get("alternate_screen")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        scrollback: usize::try_from(value.get("scrollback").and_then(Value::as_u64).unwrap_or(0))
            .unwrap_or(usize::MAX),
        cells: screen_cells(value),
        cursor_style: value
            .get("cursor_style")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_owned(),
        cursor_blink: value
            .get("cursor_blink")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        title: value
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_owned),
        clipboard: value
            .get("clipboard")
            .and_then(Value::as_str)
            .map(str::to_owned),
        bells: value.get("bells").and_then(Value::as_u64).unwrap_or(0),
        links: value
            .get("links")
            .and_then(Value::as_array)
            .map_or_default(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            }),
        modes: value
            .get("modes")
            .cloned()
            .and_then(|modes| serde_json::from_value(modes).ok())
            .unwrap_or_default(),
        rows_wrapped: value
            .get("rows_wrapped")
            .and_then(Value::as_array)
            .map_or_else(
                || vec![false; rows],
                |items| items.iter().filter_map(Value::as_bool).collect(),
            ),
        frame_seq: value.get("frame_seq").and_then(Value::as_u64).unwrap_or(0),
        frame_hash: value
            .get("frame_hash")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
    }
}

fn function_key(number: u32, mods: u32) -> Vec<u8> {
    if mods > 1 {
        format!("\x1b[{number};{mods}~").into_bytes()
    } else {
        format!("\x1b[{number}~").into_bytes()
    }
}

fn encode_key(spec: &str, action: &str, modes: &TerminalModes) -> Result<Option<Vec<u8>>, String> {
    let action = action.to_ascii_lowercase();
    if !matches!(action.as_str(), "press" | "down" | "repeat" | "up") {
        return Err(format!("unknown key action `{action}`"));
    }
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(String::from("empty key spec"));
    }
    let parts: Vec<&str> = trimmed.split('+').collect();
    let (mut ctrl, mut alt, mut shift, mut super_key, mut meta) =
        (false, false, false, false, false);
    let key_raw = if parts.len() > 1 {
        for modifier in &parts[..parts.len() - 1] {
            match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" | "option" => alt = true,
                "meta" => meta = true,
                "shift" => shift = true,
                "super" | "cmd" | "command" => super_key = true,
                other => return Err(format!("unknown modifier `{other}` in `{spec}`")),
            }
        }
        parts[parts.len() - 1]
    } else {
        trimmed
    };
    let key = key_raw.to_ascii_lowercase();
    let modifier_bits = || {
        u32::from(shift)
            + u32::from(alt) * 2
            + u32::from(ctrl) * 4
            + u32::from(super_key) * 8
            + u32::from(meta) * 16
    };
    let kitty = modes.kitty_keyboard_flags > 0;
    let event_type: u32 = match action.as_str() {
        "repeat" => 2,
        "up" => 3,
        _ => 1,
    };
    let modifiers = 1 + modifier_bits();
    if kitty {
        if let Some(bytes) = encode_kitty_single(
            key_raw,
            &key,
            modifiers,
            event_type,
            ModifierState::from(alt),
            ModifierState::from(shift),
            modes.kitty_keyboard_flags,
        ) {
            return Ok(Some(bytes));
        }
    } else if action == "up" {
        return Ok(None);
    }
    let mut bytes = if ctrl && key == "tab" {
        if shift {
            b"\x1b[9;6u".to_vec()
        } else {
            b"\x1b[9;5u".to_vec()
        }
    } else if ctrl && key.chars().count() == 1 {
        let ch = key.chars().next().unwrap_or('a');
        if ch.is_ascii_alphabetic() {
            vec![(ch.to_ascii_lowercase() as u8) & 0x1f]
        } else {
            match ch {
                ' ' | '@' => vec![0],
                '[' => vec![0x1b],
                '\\' => vec![0x1c],
                ']' => vec![0x1d],
                '^' => vec![0x1e],
                '_' => vec![0x1f],
                _ => return Err(format!("unencodable ctrl key `{spec}`")),
            }
        }
    } else {
        encode_named_key(
            key_raw,
            &key,
            modifiers,
            ModifierState::from(shift),
            spec,
            CursorMode::from(modes.application_cursor),
        )?
    };
    if alt && !bytes.starts_with(&[0x1b]) {
        let mut prefixed = vec![0x1b];
        prefixed.extend_from_slice(&bytes);
        bytes = prefixed;
    }
    if kitty && action != "press" && modes.kitty_keyboard_flags & 2 == 0 {
        return Ok(None);
    }
    Ok(Some(bytes))
}

fn encode_kitty_single(
    key_raw: &str,
    key: &str,
    modifiers: u32,
    event_type: u32,
    alt: ModifierState,
    shift: ModifierState,
    flags: u32,
) -> Option<Vec<u8>> {
    if key.chars().count() != 1 {
        return None;
    }
    let mut ch = key_raw.chars().next().unwrap_or(' ');
    if shift.is_held() && ch.is_ascii_lowercase() {
        ch = ch.to_ascii_uppercase();
    }
    let cp = ch as u32;
    let include_event = flags & 2 != 0 || event_type != 1;
    let seq = if !include_event && flags & 1 == 0 {
        if alt.is_held() {
            format!("\x1b{ch}")
        } else {
            ch.to_string()
        }
    } else if include_event {
        format!("\x1b[{cp};{modifiers}:{event_type}u")
    } else {
        format!("\x1b[{cp};{modifiers}u")
    };
    Some(seq.into_bytes())
}

fn encode_named_key(
    key_raw: &str,
    key: &str,
    modifiers: u32,
    shift: ModifierState,
    spec: &str,
    application_cursor: CursorMode,
) -> Result<Vec<u8>, String> {
    let arrow_suffix = |final_char: &str| -> Vec<u8> {
        if modifiers > 1 {
            format!("\x1b[1;{modifiers}{final_char}").into_bytes()
        } else if application_cursor.is_application() {
            format!("\x1bO{final_char}").into_bytes()
        } else {
            format!("\x1b[{final_char}").into_bytes()
        }
    };
    Ok(match key {
        "enter" | "return" => vec![b'\r'],
        "esc" | "escape" => vec![0x1b],
        "backspace" | "bs" => vec![0x7f],
        "tab" => {
            if shift.is_held() {
                b"\x1b[Z".to_vec()
            } else {
                vec![b'\t']
            }
        }
        "space" => vec![b' '],
        "delete" | "del" => {
            if modifiers > 1 {
                format!("\x1b[3;{modifiers}~").into_bytes()
            } else {
                b"\x1b[3~".to_vec()
            }
        }
        "insert" | "ins" => {
            if modifiers > 1 {
                format!("\x1b[2;{modifiers}~").into_bytes()
            } else {
                b"\x1b[2~".to_vec()
            }
        }
        "up" => arrow_suffix("A"),
        "down" => arrow_suffix("B"),
        "right" => arrow_suffix("C"),
        "left" => arrow_suffix("D"),
        "home" => arrow_suffix("H"),
        "end" => arrow_suffix("F"),
        "pageup" | "pgup" | "page-up" => {
            if modifiers > 1 {
                format!("\x1b[5;{modifiers}~").into_bytes()
            } else {
                b"\x1b[5~".to_vec()
            }
        }
        "pagedown" | "pgdn" | "page-down" => {
            if modifiers > 1 {
                format!("\x1b[6;{modifiers}~").into_bytes()
            } else {
                b"\x1b[6~".to_vec()
            }
        }
        "f1" => if modifiers > 1 {
            format!("\x1b[1;{modifiers}P")
        } else {
            String::from("\x1bOP")
        }
        .into_bytes(),
        "f2" => if modifiers > 1 {
            format!("\x1b[1;{modifiers}Q")
        } else {
            String::from("\x1bOQ")
        }
        .into_bytes(),
        "f3" => if modifiers > 1 {
            format!("\x1b[1;{modifiers}R")
        } else {
            String::from("\x1bOR")
        }
        .into_bytes(),
        "f4" => if modifiers > 1 {
            format!("\x1b[1;{modifiers}S")
        } else {
            String::from("\x1bOS")
        }
        .into_bytes(),
        "f5" => function_key(15, modifiers),
        "f6" => function_key(17, modifiers),
        "f7" => function_key(18, modifiers),
        "f8" => function_key(19, modifiers),
        "f9" => function_key(20, modifiers),
        "f10" => function_key(21, modifiers),
        "f11" => function_key(23, modifiers),
        "f12" => function_key(24, modifiers),
        other if other.chars().count() == 1 => {
            let mut ch = key_raw.chars().next().unwrap_or(' ');
            if shift.is_held() && ch.is_ascii_lowercase() {
                ch = ch.to_ascii_uppercase();
            }
            ch.to_string().into_bytes()
        }
        other => return Err(format!("unknown key `{other}` in `{spec}`")),
    })
}

/// Shape check helper for tests.
#[must_use]
pub fn key_bytes(spec: &str) -> Option<Vec<u8>> {
    encode_key(spec, "press", &TerminalModes::default())
        .ok()
        .flatten()
}

fn parse_color_value(value: &Value) -> Option<(u8, u8, u8)> {
    if let Some(text) = value.as_str() {
        let hex = text.strip_prefix('#').unwrap_or(text);
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some((r, g, b));
        }
    }
    let array = value.as_array()?;
    if array.len() != 3 {
        return None;
    }
    Some((
        u8::try_from(array[0].as_u64()?).ok()?,
        u8::try_from(array[1].as_u64()?).ok()?,
        u8::try_from(array[2].as_u64()?).ok()?,
    ))
}

fn cell_matches(screen: &ScreenSnapshot, spec: &Value) -> bool {
    let Some(object) = spec.as_object() else {
        return false;
    };
    let row = object
        .get("row")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok());
    let col = object
        .get("col")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok());
    let (Some(row), Some(col)) = (row, col) else {
        return false;
    };
    let Some(cell) = screen.cells.get(row).and_then(|cells| cells.get(col)) else {
        return false;
    };
    if let Some(ch) = object.get("ch").and_then(Value::as_str)
        && cell.ch != ch
    {
        return false;
    }
    if let Some(fg) = object.get("fg").and_then(parse_color_value)
        && cell.fg != fg
    {
        return false;
    }
    if let Some(bg) = object.get("bg").and_then(parse_color_value)
        && cell.bg != bg
    {
        return false;
    }
    for key in ["bold", "dim", "italic", "underline", "inverse", "wide"] {
        if let Some(expected) = object.get(key).and_then(Value::as_bool) {
            let actual = match key {
                "bold" => cell.emphasis.bold,
                "dim" => cell.emphasis.dim,
                "italic" => cell.visual.italic,
                "underline" => cell.visual.underline,
                "inverse" => cell.visual.inverse,
                _ => cell.layout.wide,
            };
            if actual != expected {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod key_encoding_tests {
    use super::{encode_key, key_bytes};
    use crate::terminal::TerminalModes;

    #[test]
    fn semantic_keys_encode_crossterm_sequences() {
        assert_eq!(key_bytes("enter"), Some(vec![b'\r']));
        assert_eq!(key_bytes("ctrl+p"), Some(vec![0x10]));
        assert_eq!(key_bytes("alt+a"), Some(vec![0x1b, b'a']));
        assert_eq!(key_bytes("shift+a"), Some(vec![b'A']));
        assert_eq!(key_bytes("up"), Some(b"\x1b[A".to_vec()));
        assert_eq!(key_bytes("f1"), Some(b"\x1bOP".to_vec()));
        let app = TerminalModes {
            application_cursor: true,
            ..TerminalModes::default()
        };
        assert_eq!(
            encode_key("up", "press", &app).unwrap_or_else(|_| panic!("unexpected Err")),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            encode_key("ctrl+left", "press", &app).unwrap_or_else(|_| panic!("unexpected Err")),
            Some(b"\x1b[1;5D".to_vec())
        );
    }

    #[test]
    fn kitty_modes_and_key_transitions_are_mode_aware() {
        let plain = TerminalModes::default();
        assert_eq!(
            encode_key("a", "up", &plain).unwrap_or_else(|_| panic!("unexpected Err")),
            None
        );
        let kitty = TerminalModes {
            kitty_keyboard_flags: 3,
            ..TerminalModes::default()
        };
        assert_eq!(
            encode_key("a", "up", &kitty).unwrap_or_else(|_| panic!("unexpected Err")),
            Some(b"\x1b[97;1:3u".to_vec())
        );
        assert_eq!(
            encode_key("shift+a", "press", &kitty).unwrap_or_else(|_| panic!("unexpected Err")),
            Some(b"\x1b[65;2:1u".to_vec())
        );
    }

    #[test]
    fn unknown_chord_is_refused() {
        assert!(encode_key("ctrl+?", "press", &TerminalModes::default()).is_err());
        assert!(encode_key("hyper+x", "press", &TerminalModes::default()).is_err());
    }
}

/// Collection of sessions managed by the MCP server.
#[derive(Default)]
pub struct SessionManager {
    sessions: HashMap<String, TuiSession>,
    next_id: u64,
}

impl SessionManager {
    /// Open a session and register it.
    ///
    /// # Errors
    /// Returns a message when opening fails.
    pub fn open(&mut self, params: &Value) -> Result<Value, String> {
        let session = TuiSession::open(params)?;
        let id = session.id.clone();
        let state = session.state_json();
        let default_view = session.screen();
        self.sessions.insert(id.clone(), session);
        self.next_id = self.next_id.saturating_add(1);
        Ok(json!({
            "ok": true,
            "session_id": id,
            "state": state,
            "screen": default_view.to_json(IncludeCells::Included),
            "text": default_view.text,
        }))
    }

    /// Retrieve one session.
    ///
    /// # Errors
    /// Returns a message when the id is unknown.
    pub fn get(&self, id: &str) -> Result<&TuiSession, String> {
        self.sessions
            .get(id)
            .ok_or_else(|| format!("unknown session `{id}`"))
    }

    /// Retrieve one mutable session.
    ///
    /// # Errors
    /// Returns a message when the id is unknown.
    pub fn get_mut(&mut self, id: &str) -> Result<&mut TuiSession, String> {
        self.sessions
            .get_mut(id)
            .ok_or_else(|| format!("unknown session `{id}`"))
    }

    /// List sessions.
    #[must_use]
    pub fn list(&self) -> Value {
        let sessions: Vec<Value> = self.sessions.values().map(TuiSession::state_json).collect();
        json!({"ok": true, "sessions": sessions})
    }

    /// Close one session.
    ///
    /// # Errors
    /// Returns a message when the id is unknown or cleanup fails.
    pub fn close(&mut self, id: &str) -> Result<Value, String> {
        let mut session = self
            .sessions
            .remove(id)
            .ok_or_else(|| format!("unknown session `{id}`"))?;
        session.close()
    }

    /// Close every session.
    pub fn close_all(&mut self) {
        let ids: Vec<String> = self.sessions.keys().cloned().collect();
        for id in ids {
            if let Some(mut session) = self.sessions.remove(&id) {
                let _ = session.close();
            }
        }
    }
}

impl Drop for SessionManager {
    fn drop(&mut self) {
        self.close_all();
    }
}

#[cfg(test)]
mod tests {
    use super::companion_tui_binary;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "replen-tui-mcp-companion-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn the_server_prefers_the_tui_binary_in_its_own_directory() {
        let dir = scratch_dir();
        let server = dir.join("replen-tui-mcp");
        fs::write(&server, b"").unwrap_or_else(|_| panic!("server marker"));
        assert_eq!(companion_tui_binary(&server), None);
        let tui = dir.join("replen-tui");
        fs::write(&tui, b"").unwrap_or_else(|_| panic!("tui marker"));
        assert_eq!(companion_tui_binary(&server), Some(tui));
        let _ = fs::remove_dir_all(&dir);
    }
}
