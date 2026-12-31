//! MCP tool surface for driving the headless TUI.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use automata_mcp::gate::{Basis, Call, Gate, Verdict};
use automata_mcp::server::{Reach, Refusal, Server, Tool, Tools, WriteAccess};
use serde_json::{Value, json};

use crate::screen::IncludeCells;
use crate::session::SessionManager;

/// Development-only gate: the TUI MCP server is a local test harness.
pub struct AllowTui {
    _private: (),
}

impl AllowTui {
    /// Build the allow gate.
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

impl Default for AllowTui {
    fn default() -> Self {
        Self::new()
    }
}

impl Gate for AllowTui {
    fn decide(&self, _call: &Call) -> Verdict {
        Verdict::allow(Basis::Rule)
    }
}

/// The TUI MCP provider.
pub struct TuiTools {
    sessions: Mutex<SessionManager>,
    traces: Mutex<HashMap<String, Vec<Value>>>,
}

impl TuiTools {
    /// Create an empty provider.
    #[must_use]
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(SessionManager::default()),
            traces: Mutex::new(HashMap::new()),
        }
    }
}

impl Default for TuiTools {
    fn default() -> Self {
        Self::new()
    }
}

fn key_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "session": {"type": "string"},
            "keys": {"type": "array", "items": {"type": ["string", "object"], "description": "Named key/chord string or {key, action} object"}},
            "key": {"type": "string"},
            "action": {"type": "string", "enum": ["press", "down", "repeat", "up"], "description": "Key transition; releases require Kitty key events"},
            "text": {"type": "string"},
            "paste": {"type": "string"},
            "bracketed": {"type": "boolean", "description": "Force bracketed paste on/off; default follows the app mode"},
            "raw": {"type": "string"},
            "settle": {"type": "string", "enum": ["auto", "frame", "idle", "none"]},
            "settle_timeout_ms": {"type": "integer"},
            "settle_quiet_ms": {"type": "integer"}
        },
        "required": ["session"]
    })
}

fn object_schema(properties: &Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
    })
}

fn open_schema() -> Value {
    object_schema(
        &json!({
            "program": {"type": "string"},
            "args": {"type": "array", "items": {"type": "string"}},
            "backend": {"type": "string"},
            "fixture": {"type": "string", "description": "Deterministic fixture scenario: showcase, empty, permission, streaming, long, error"},
            "workspace": {"type": "string"},
            "state_dir": {"type": "string"},
            "cols": {"type": "integer"},
            "rows": {"type": "integer"},
            "style": {"type": "string"},
            "theme": {"type": "string"},
            "style_file": {"type": "string"},
            "theme_file": {"type": "string"},
            "keymap": {"type": "string"},
            "env": {"type": "object"},
            "no_color": {"type": "boolean"},
            "fg": {"type": "string", "description": "Terminal default foreground hex colour"},
            "bg": {"type": "string", "description": "Terminal default background hex colour"},
            "cursor_colour": {"type": "string"}
        }),
        &[],
    )
}

impl TuiTools {
    fn screen_result(&self, session: &str, include_cells: IncludeCells) -> Result<Value, Refusal> {
        let guard = self.sessions.lock().map_err(|_| poisoned())?;
        let session = guard.get(session).map_err(refusal)?;
        let screen = session.screen();
        let state = session.state_json();
        drop(guard);
        Ok(json!({
            "ok": true,
            "screen": screen.to_json(include_cells),
            "text": screen.text,
            "state": state,
        }))
    }

    fn record_trace(&self, session: &str, event: Value) {
        if let Ok(mut traces) = self.traces.lock() {
            traces.entry(session.to_owned()).or_default().push(event);
        }
    }
}

fn tool_open() -> Tool {
    Tool::new(
        "tui_open",
        "Open a real automata-tui process in a headless PTY. Uses a deterministic fixture backend by default when `fixture` is set; otherwise pass `backend` or let the TUI auto-start a daemon.",
        open_schema(),
        Reach::Write,
    )
}

fn tool_close() -> Tool {
    Tool::new(
        "tui_close",
        "Close a TUI session, kill the PTY process and clean up its temp state.",
        object_schema(&json!({"session": {"type": "string"}}), &["session"]),
        Reach::Write,
    )
}

fn tool_list() -> Tool {
    Tool::new(
        "tui_list",
        "List active TUI sessions.",
        object_schema(&json!({}), &[]),
        Reach::Read,
    )
}

fn tool_keys() -> Tool {
    Tool::new(
        "tui_keys",
        "Send mode-aware semantic keys/chords/transitions, text, paste and/or raw bytes; returns a fresh frame summary and settle info.",
        key_schema(),
        Reach::Write,
    )
}

fn tool_mouse() -> Tool {
    Tool::new(
        "tui_mouse",
        "Send a mode-aware mouse move/hover, click (with count), down/up, drag path or wheel event; coordinates may be replaced by a text/regex locator.",
        object_schema(
            &json!({
                "session": {"type": "string"},
                "action": {"type": "string", "enum": ["click", "down", "up", "move", "hover", "drag", "wheel_up", "wheel_down", "wheel_left", "wheel_right"]},
                "x": {"type": "integer", "description": "1-based column"},
                "y": {"type": "integer", "description": "1-based row"},
                "to_x": {"type": "integer"},
                "to_y": {"type": "integer"},
                "button": {"type": "string"},
                "clicks": {"type": "integer", "minimum": 1, "maximum": 3},
                "text": {"type": "string", "description": "Click the center of the first matching text"},
                "regex": {"type": "string"},
                "occurrence": {"type": "integer", "minimum": 1},
                "force": {"type": "boolean", "description": "Allow sending even if the app did not negotiate the mode"},
                "shift": {"type": "boolean"},
                "alt": {"type": "boolean"},
                "ctrl": {"type": "boolean"},
                "settle": {"type": "string", "enum": ["auto", "frame", "idle", "none"]},
                "settle_timeout_ms": {"type": "integer"},
                "settle_quiet_ms": {"type": "integer"}
            }),
            &["session"],
        ),
        Reach::Write,
    )
}

fn tool_resize() -> Tool {
    Tool::new(
        "tui_resize",
        "Resize the PTY and terminal emulator.",
        object_schema(
            &json!({"session": {"type": "string"}, "cols": {"type": "integer"}, "rows": {"type": "integer"}}),
            &["session", "cols", "rows"],
        ),
        Reach::Write,
    )
}

fn tool_signal() -> Tool {
    Tool::new(
        "tui_signal",
        "Send a Unix signal to the TUI child.",
        object_schema(
            &json!({"session": {"type": "string"}, "signal": {"type": "string"}}),
            &["session", "signal"],
        ),
        Reach::Write,
    )
}

fn tool_wait() -> Tool {
    Tool::new(
        "tui_wait",
        "Wait until screen text/absence/regex, cursor state, or process state matches.",
        object_schema(
            &json!({
                "session": {"type": "string"},
                "text": {"type": "string"},
                "absent": {"type": "string"},
                "regex": {"type": "string"},
                "exit": {"type": "boolean"},
                "running": {"type": "boolean"},
                "cursor_hidden": {"type": "boolean"},
                "cursor_row": {"type": "integer"},
                "cursor_col": {"type": "integer"},
                "cursor_style": {"type": "string"},
                "title": {},
                "clipboard": {},
                "bells_min": {"type": "integer"},
                "cell": {"type": "object", "description": "Cell predicate: row, col, ch, fg, bg, bold, dim, italic, underline, inverse, wide"},
                "mode": {"type": "object", "description": "Negotiated mode predicates, e.g. bracketed_paste=true"},
                "frame_gte": {"type": "integer"},
                "frame_gt": {"type": "integer"},
                "stable_ms": {"type": "integer"},
                "idle_ms": {"type": "integer"},
                "timeout_ms": {"type": "integer"}
            }),
            &["session"],
        ),
        Reach::Read,
    )
}

fn tool_screen() -> Tool {
    Tool::new(
        "tui_screen",
        "Capture the current emulated terminal screen as text, ANSI, cursor/mode metadata and optionally all cells.",
        object_schema(
            &json!({"session": {"type": "string"}, "cells": {"type": "boolean"}}),
            &["session"],
        ),
        Reach::Read,
    )
}

fn tool_screenshot() -> Tool {
    Tool::new(
        "tui_screenshot",
        "Save text, ANSI, JSON, SVG and PNG screenshot artifacts for the current screen.",
        object_schema(
            &json!({
                "session": {"type": "string"},
                "name": {"type": "string"},
                "dir": {"type": "string"},
                "frame": {"type": "integer", "description": "Save a committed frame from the timeline instead of the live screen"}
            }),
            &["session"],
        ),
        Reach::Write,
    )
}

fn tool_state() -> Tool {
    Tool::new(
        "tui_state",
        "Return process, cursor, terminal-mode, raw-output and session metadata.",
        object_schema(&json!({"session": {"type": "string"}}), &["session"]),
        Reach::Read,
    )
}

fn tool_fixture() -> Tool {
    Tool::new(
        "tui_fixture",
        "Control the deterministic fixture backend: scenario, set_state, patch_state, step, snapshot, actions, clear_actions, fault.",
        object_schema(
            &json!({
                "session": {"type": "string"},
                "op": {"type": "string"},
                "name": {"type": "string"},
                "state": {"type": "object"},
                "patch": {"type": "object"},
                "action_error": {"type": "boolean"},
                "state_error": {"type": "boolean"}
            }),
            &["session", "op"],
        ),
        Reach::Write,
    )
}

fn tool_trace() -> Tool {
    Tool::new(
        "tui_trace",
        "Return the recorded tool trace for a session.",
        object_schema(&json!({"session": {"type": "string"}}), &["session"]),
        Reach::Read,
    )
}

fn tool_replay() -> Tool {
    Tool::new(
        "tui_replay",
        "Replay a trace of input/mouse/resize/signal steps against a session.",
        object_schema(
            &json!({"session": {"type": "string"}, "steps": {"type": "array"}}),
            &["session", "steps"],
        ),
        Reach::Write,
    )
}

fn tool_diff() -> Tool {
    Tool::new(
        "tui_diff",
        "Compare the current screen with a previously captured `screen` snapshot, including cells, styles, cursor and protocol metadata.",
        object_schema(
            &json!({"session": {"type": "string"}, "before": {"type": "object"}}),
            &["session", "before"],
        ),
        Reach::Read,
    )
}

fn tool_find() -> Tool {
    Tool::new(
        "tui_find",
        "Find text or regex matches on the current screen and return styled bounds usable as mouse locators.",
        object_schema(
            &json!({
                "session": {"type": "string"},
                "text": {"type": "string"},
                "regex": {"type": "string"},
                "case_sensitive": {"type": "boolean"}
            }),
            &["session"],
        ),
        Reach::Read,
    )
}

fn tool_focus() -> Tool {
    Tool::new(
        "tui_focus",
        "Send a terminal focus-in/focus-out event when the application enabled DECSET 1004.",
        object_schema(
            &json!({
                "session": {"type": "string"},
                "state": {"type": "string", "enum": ["in", "out"]},
                "force": {"type": "boolean"},
                "settle": {"type": "string", "enum": ["auto", "frame", "idle", "none"]}
            }),
            &["session"],
        ),
        Reach::Write,
    )
}

fn tool_clipboard() -> Tool {
    Tool::new(
        "tui_clipboard",
        "Read, set or clear the emulated terminal clipboard used for OSC 52 writes and read queries.",
        object_schema(
            &json!({
                "session": {"type": "string"},
                "op": {"type": "string", "enum": ["get", "set", "clear"]},
                "text": {"type": "string"}
            }),
            &["session"],
        ),
        Reach::Write,
    )
}

fn tool_frames() -> Tool {
    Tool::new(
        "tui_frames",
        "Read the committed frame timeline (since/limit/full) or one full frame by seq.",
        object_schema(
            &json!({
                "session": {"type": "string"},
                "seq": {"type": "integer"},
                "since": {"type": "integer"},
                "limit": {"type": "integer"},
                "full": {"type": "boolean"}
            }),
            &["session"],
        ),
        Reach::Read,
    )
}

fn tool_io() -> Tool {
    Tool::new(
        "tui_io",
        "Read a filtered slice of the bidirectional terminal I/O journal (output, input, reply, resize, signal, frame, clipboard).",
        object_schema(
            &json!({
                "session": {"type": "string"},
                "since": {"type": "integer"},
                "kind": {"type": "string"},
                "limit": {"type": "integer"}
            }),
            &["session"],
        ),
        Reach::Read,
    )
}

impl Tools for TuiTools {
    fn catalog(&self) -> Vec<Tool> {
        vec![
            tool_open(),
            tool_close(),
            tool_list(),
            tool_keys(),
            tool_mouse(),
            tool_resize(),
            tool_signal(),
            tool_wait(),
            tool_screen(),
            tool_screenshot(),
            tool_state(),
            tool_fixture(),
            tool_trace(),
            tool_replay(),
            tool_diff(),
            tool_find(),
            tool_focus(),
            tool_clipboard(),
            tool_frames(),
            tool_io(),
        ]
    }

    fn invoke(&self, tool: &str, arguments: &Value) -> Result<Value, Refusal> {
        let session = arguments
            .get("session")
            .and_then(Value::as_str)
            .unwrap_or("");
        match tool {
            "tui_open" | "tui_close" | "tui_list" | "tui_keys" | "tui_mouse" | "tui_resize"
            | "tui_signal" | "tui_wait" | "tui_focus" => {
                self.invoke_session(tool, session, arguments)
            }
            "tui_screen" | "tui_screenshot" | "tui_state" | "tui_find" | "tui_clipboard"
            | "tui_frames" | "tui_io" | "tui_fixture" => {
                self.invoke_inspect(tool, session, arguments)
            }
            "tui_trace" | "tui_replay" | "tui_diff" => self.invoke_meta(tool, session, arguments),
            other => Err(refusal(format!("unknown tool `{other}`"))),
        }
    }
}

impl TuiTools {
    fn invoke_session(
        &self,
        tool: &str,
        session: &str,
        arguments: &Value,
    ) -> Result<Value, Refusal> {
        match tool {
            "tui_open" => {
                let mut guard = self.sessions.lock().map_err(|_| poisoned())?;
                let result = guard.open(arguments).map_err(refusal)?;
                drop(guard);
                if let Some(id) = result.get("session_id").and_then(Value::as_str) {
                    self.record_trace(id, json!({"op": "open", "params": arguments}));
                }
                Ok(result)
            }
            "tui_close" => {
                let mut guard = self.sessions.lock().map_err(|_| poisoned())?;
                let result = guard.close(session).map_err(refusal)?;
                drop(guard);
                if let Ok(mut traces) = self.traces.lock() {
                    traces.remove(session);
                }
                Ok(result)
            }
            "tui_list" => {
                let guard = self.sessions.lock().map_err(|_| poisoned())?;
                let list = guard.list();
                drop(guard);
                Ok(list)
            }
            "tui_keys" => {
                let session_id = session.to_owned();
                let mut guard = self.sessions.lock().map_err(|_| poisoned())?;
                let session_ref = guard.get_mut(&session_id).map_err(refusal)?;
                let result = session_ref.send_input(arguments).map_err(refusal)?;
                drop(guard);
                self.record_trace(&session_id, json!({"op": "keys", "params": arguments}));
                Ok(result)
            }
            "tui_mouse" => {
                let mut guard = self.sessions.lock().map_err(|_| poisoned())?;
                let session_ref = guard.get_mut(session).map_err(refusal)?;
                let result = session_ref.mouse(arguments).map_err(refusal)?;
                drop(guard);
                self.record_trace(session, json!({"op": "mouse", "params": arguments}));
                Ok(result)
            }
            "tui_resize" => {
                let cols = arguments.get("cols").and_then(Value::as_u64).unwrap_or(120);
                let rows = arguments.get("rows").and_then(Value::as_u64).unwrap_or(36);
                let cols = u16::try_from(cols).map_err(|_| refusal("cols out of range"))?;
                let rows = u16::try_from(rows).map_err(|_| refusal("rows out of range"))?;
                let mut guard = self.sessions.lock().map_err(|_| poisoned())?;
                let session_ref = guard.get_mut(session).map_err(refusal)?;
                let result = session_ref.resize(cols, rows).map_err(refusal)?;
                drop(guard);
                self.record_trace(session, json!({"op": "resize", "params": arguments}));
                Ok(result)
            }
            "tui_signal" => {
                let signal = arguments
                    .get("signal")
                    .and_then(Value::as_str)
                    .unwrap_or("SIGTERM");
                let mut guard = self.sessions.lock().map_err(|_| poisoned())?;
                let session_ref = guard.get_mut(session).map_err(refusal)?;
                let result = session_ref.signal(signal).map_err(refusal)?;
                drop(guard);
                self.record_trace(session, json!({"op": "signal", "params": arguments}));
                Ok(result)
            }
            "tui_wait" => {
                let guard = self.sessions.lock().map_err(|_| poisoned())?;
                let session_ref = guard.get(session).map_err(refusal)?;
                let result = session_ref.wait(arguments).map_err(refusal)?;
                drop(guard);
                Ok(result)
            }
            "tui_focus" => {
                let mut guard = self.sessions.lock().map_err(|_| poisoned())?;
                let session_ref = guard.get_mut(session).map_err(refusal)?;
                let result = session_ref.focus(arguments).map_err(refusal)?;
                drop(guard);
                self.record_trace(session, json!({"op": "focus", "params": arguments}));
                Ok(result)
            }
            other => Err(refusal(format!("unknown session tool `{other}`"))),
        }
    }

    fn save_screenshot(&self, session: &str, arguments: &Value) -> Result<Value, Refusal> {
        let name = arguments
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("screen");
        let default_dir = repo_root().join("tests/tui/artifacts/mcp");
        let dir = arguments
            .get("dir")
            .and_then(Value::as_str)
            .map_or(default_dir, std::path::PathBuf::from);
        let screen = {
            let guard = self.sessions.lock().map_err(|_| poisoned())?;
            let session_ref = guard.get(session).map_err(refusal)?;
            let screen = if let Some(seq) = arguments.get("frame").and_then(Value::as_u64) {
                session_ref
                    .frame_snapshot(seq)
                    .ok_or_else(|| refusal(format!("frame {seq} is not retained")))?
            } else {
                session_ref.screen()
            };
            drop(guard);
            screen
        };
        let artifacts = screen.save_artifacts(&dir, name).map_err(refusal)?;
        Ok(json!({
            "ok": true,
            "artifacts": artifacts,
            "text": screen.text,
            "frame_seq": screen.frame_seq,
            "frame_hash": screen.frame_hash,
        }))
    }

    fn invoke_inspect(
        &self,
        tool: &str,
        session: &str,
        arguments: &Value,
    ) -> Result<Value, Refusal> {
        match tool {
            "tui_screen" => {
                let cells = IncludeCells::from(
                    arguments
                        .get("cells")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                );
                self.screen_result(session, cells)
            }
            "tui_screenshot" => self.save_screenshot(session, arguments),
            "tui_state" => {
                let state = {
                    let guard = self.sessions.lock().map_err(|_| poisoned())?;
                    let session_ref = guard.get(session).map_err(refusal)?;
                    let state = session_ref.state_json();
                    drop(guard);
                    state
                };
                Ok(json!({"ok": true, "state": state}))
            }
            "tui_find" => {
                let result = {
                    let guard = self.sessions.lock().map_err(|_| poisoned())?;
                    let session_ref = guard.get(session).map_err(refusal)?;
                    let result = session_ref.find(arguments).map_err(refusal)?;
                    drop(guard);
                    result
                };
                Ok(result)
            }
            "tui_clipboard" => {
                let result = {
                    let guard = self.sessions.lock().map_err(|_| poisoned())?;
                    let session_ref = guard.get(session).map_err(refusal)?;
                    let result = session_ref.clipboard(arguments).map_err(refusal)?;
                    drop(guard);
                    result
                };
                Ok(result)
            }
            "tui_frames" => {
                let result = {
                    let guard = self.sessions.lock().map_err(|_| poisoned())?;
                    let session_ref = guard.get(session).map_err(refusal)?;
                    let result = session_ref.frames(arguments);
                    drop(guard);
                    result
                };
                Ok(result)
            }
            "tui_io" => {
                let result = {
                    let guard = self.sessions.lock().map_err(|_| poisoned())?;
                    let session_ref = guard.get(session).map_err(refusal)?;
                    let result = session_ref.io(arguments);
                    drop(guard);
                    result
                };
                Ok(result)
            }
            "tui_fixture" => {
                let op = arguments.get("op").and_then(Value::as_str).unwrap_or("");
                let fixture = {
                    let guard = self.sessions.lock().map_err(|_| poisoned())?;
                    let session_ref = guard.get(session).map_err(refusal)?;
                    let fixture = session_ref
                        .fixture
                        .clone()
                        .ok_or_else(|| refusal("this session has no fixture backend"))?;
                    drop(guard);
                    fixture
                };
                fixture.control(op, arguments).map_err(refusal)
            }
            other => Err(refusal(format!("unknown inspect tool `{other}`"))),
        }
    }

    fn invoke_meta(&self, tool: &str, session: &str, arguments: &Value) -> Result<Value, Refusal> {
        match tool {
            "tui_trace" => {
                let trace = {
                    let traces = self.traces.lock().map_err(|_| poisoned())?;
                    traces.get(session).cloned().unwrap_or_default()
                };
                Ok(json!({"ok": true, "trace": trace}))
            }
            "tui_replay" => {
                let steps = arguments
                    .get("steps")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut results = Vec::new();
                for step in steps {
                    let op = step.get("op").and_then(Value::as_str).unwrap_or("");
                    let params = step.get("params").cloned().unwrap_or_else(|| json!({}));
                    let mut merged = params.as_object().cloned().unwrap_or_default();
                    merged.insert(String::from("session"), json!(session));
                    let call = Value::Object(merged);
                    let result = match op {
                        "keys" => self.invoke("tui_keys", &call),
                        "mouse" => self.invoke("tui_mouse", &call),
                        "focus" => self.invoke("tui_focus", &call),
                        "clipboard" => self.invoke("tui_clipboard", &call),
                        "resize" => self.invoke("tui_resize", &call),
                        "signal" => self.invoke("tui_signal", &call),
                        "wait" => self.invoke("tui_wait", &call),
                        "find" => self.invoke("tui_find", &call),
                        other => Err(refusal(format!("cannot replay op `{other}`"))),
                    };
                    results.push(match result {
                        Ok(value) => json!({"op": op, "ok": true, "result": value}),
                        Err(error) => {
                            json!({"op": op, "ok": false, "error": error.to_string()})
                        }
                    });
                }
                Ok(json!({"ok": true, "results": results}))
            }
            "tui_diff" => {
                let (diff, current) = {
                    let guard = self.sessions.lock().map_err(|_| poisoned())?;
                    let session_ref = guard.get(session).map_err(refusal)?;
                    let before = arguments
                        .get("before")
                        .ok_or_else(|| refusal("`before` is required"))?;
                    let diff = session_ref.diff_against(before);
                    let current = session_ref.screen().to_json(IncludeCells::Omitted);
                    drop(guard);
                    (diff, current)
                };
                Ok(json!({"ok": true, "diff": diff, "current": current}))
            }
            other => Err(refusal(format!("unknown meta tool `{other}`"))),
        }
    }
}

fn refusal(message: impl Into<String>) -> Refusal {
    Refusal::new(Refusal::UNKNOWN, message)
}

fn poisoned() -> Refusal {
    Refusal::new(Refusal::UNKNOWN, "TUI MCP session lock poisoned")
}

fn repo_root() -> std::path::PathBuf {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(std::path::Path::parent)
        .map_or_else(
            || std::path::PathBuf::from("."),
            std::path::Path::to_path_buf,
        )
}

/// Serve the TUI MCP protocol on stdin/stdout until EOF.
///
/// # Errors
/// Returns a message when the server loop fails.
pub fn serve_stdio() -> Result<(), String> {
    let tools = Arc::new(TuiTools::new());
    let mut server = Server::new(Arc::new(AllowTui::new()))
        .with_tools(tools)
        .with_writes(WriteAccess::Enabled);
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    server
        .serve(stdin.lock(), stdout.lock())
        .map_err(|error| format!("TUI MCP server: {error}"))
}
