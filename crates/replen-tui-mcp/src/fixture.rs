//! Deterministic loopback backend used by the TUI MCP path tests.
//!
//! It speaks the same tiny HTTP contract as `replen-web` (`/api/health`,
//! `/api/state`, `/api/action`) but owns its state in-process so tests can set
//! scenarios, step streaming work and inspect recorded TUI actions without
//! spawning a daemon or depending on wall-clock timing.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};

/// Whether a fixture fault injection toggle is enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorInjection {
    Enabled,
    Disabled,
}

impl ErrorInjection {
    const fn is_enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

impl From<bool> for ErrorInjection {
    fn from(enabled: bool) -> Self {
        if enabled {
            Self::Enabled
        } else {
            Self::Disabled
        }
    }
}

/// One deterministic fixture backend.
pub struct Fixture {
    addr: String,
    state: Arc<Mutex<Value>>,
    actions: Arc<Mutex<Vec<Value>>>,
    action_error: Arc<AtomicBool>,
    state_error: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Fixture {
    /// Start a deterministic fixture server on an ephemeral loopback port.
    ///
    /// # Errors
    /// Returns a message when the listener cannot bind.
    pub fn start(scenario: &str) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|error| format!("fixture bind: {error}"))?;
        let addr = listener
            .local_addr()
            .map_err(|error| format!("fixture address: {error}"))?
            .to_string();
        let state =
            Arc::new(Mutex::new(scenario_value(scenario).unwrap_or_else(|| {
                scenario_value("showcase").unwrap_or(Value::Null)
            })));
        let actions = Arc::new(Mutex::new(Vec::new()));
        let action_error = Arc::new(AtomicBool::new(false));
        let state_error = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_state = Arc::clone(&state);
        let thread_actions = Arc::clone(&actions);
        let thread_action_error = Arc::clone(&action_error);
        let thread_state_error = Arc::clone(&state_error);
        let thread_stop = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name(String::from("replen-tui-fixture"))
            .spawn(move || {
                let _ = listener.set_nonblocking(true);
                while !thread_stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = handle_connection(
                                stream,
                                &thread_state,
                                &thread_actions,
                                &thread_action_error,
                                &thread_state_error,
                            );
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(4));
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|error| format!("fixture thread: {error}"))?;
        Ok(Self {
            addr,
            state,
            actions,
            action_error,
            state_error,
            stop,
            handle: Some(handle),
        })
    }

    /// The base URL the TUI should use as `--backend`.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Current backend snapshot.
    #[must_use]
    pub fn snapshot(&self) -> Value {
        lock(&self.state).clone()
    }

    /// Replace the backend snapshot directly.
    pub fn set_snapshot(&self, value: Value) {
        *lock(&self.state) = value;
    }

    /// Recorded actions posted by the TUI.
    #[must_use]
    pub fn recorded_actions(&self) -> Vec<Value> {
        lock(&self.actions).clone()
    }

    /// Clear the recorded action log.
    pub fn clear_actions(&self) {
        lock(&self.actions).clear();
    }

    /// Set or clear action error injection.
    pub fn set_action_error(&self, enabled: ErrorInjection) {
        self.action_error
            .store(enabled.is_enabled(), Ordering::SeqCst);
    }

    /// Set or clear state error injection.
    pub fn set_state_error(&self, enabled: ErrorInjection) {
        self.state_error
            .store(enabled.is_enabled(), Ordering::SeqCst);
    }

    /// Apply a fixture-only operation from the MCP tool.
    ///
    /// # Errors
    /// Returns a message for unknown operations or malformed parameters.
    pub fn control(&self, operation: &str, params: &Value) -> Result<Value, String> {
        match operation {
            "plugin_control" => {
                let Some(control) = params.get("control") else {
                    return Err(String::from("`control` is required for plugin_control"));
                };
                let mut state = lock(&self.state);
                if control.is_null() {
                    if let Some(object) = state.as_object_mut() {
                        object.remove("plugin_control");
                    }
                } else {
                    state["plugin_control"] = control.clone();
                }
                bump_revision(&mut state);
                Ok(json!({"ok": true, "snapshot": state.clone()}))
            }
            "scenario" => {
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("showcase");
                let Some(value) = scenario_value(name) else {
                    return Err(format!("unknown fixture scenario `{name}`"));
                };
                let mut state = lock(&self.state);
                *state = value;
                bump_revision(&mut state);
                lock(&self.actions).clear();
                Ok(json!({"ok": true, "scenario": name, "snapshot": state.clone()}))
            }
            "set_state" => {
                let Some(value) = params.get("state") else {
                    return Err(String::from("`state` is required"));
                };
                let mut state = lock(&self.state);
                *state = value.clone();
                bump_revision(&mut state);
                Ok(json!({"ok": true, "snapshot": state.clone()}))
            }
            "patch_state" => {
                let Some(patch) = params.get("patch").and_then(Value::as_object) else {
                    return Err(String::from("`patch` must be an object"));
                };
                let mut state = lock(&self.state);
                if let Some(object) = state.as_object_mut() {
                    for (key, value) in patch {
                        object.insert(key.clone(), value.clone());
                    }
                    if !patch.contains_key("open_sessions")
                        && let Some(sessions) = object.get("sessions").cloned()
                    {
                        object.insert(String::from("open_sessions"), sessions);
                    }
                }
                sync_open_sessions(&mut state);
                bump_revision(&mut state);
                Ok(json!({"ok": true, "snapshot": state.clone()}))
            }
            "step" => {
                let mut state = lock(&self.state);
                advance_streaming(&mut state);
                bump_revision(&mut state);
                Ok(json!({"ok": true, "snapshot": state.clone()}))
            }
            "snapshot" => Ok(json!({"ok": true, "snapshot": lock(&self.state).clone()})),
            "actions" => Ok(json!({"ok": true, "actions": lock(&self.actions).clone()})),
            "clear_actions" => {
                lock(&self.actions).clear();
                Ok(json!({"ok": true}))
            }
            "fault" => {
                if let Some(value) = params.get("action_error").and_then(Value::as_bool) {
                    self.set_action_error(ErrorInjection::from(value));
                }
                if let Some(value) = params.get("state_error").and_then(Value::as_bool) {
                    self.set_state_error(ErrorInjection::from(value));
                }
                Ok(json!({
                    "ok": true,
                    "action_error": self.action_error.load(Ordering::SeqCst),
                    "state_error": self.state_error.load(Ordering::SeqCst),
                }))
            }
            other => Err(format!("unknown fixture operation `{other}`")),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn read_request(stream: &mut TcpStream) -> Result<Option<(String, String, String)>, String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let read = stream.read(&mut chunk).map_err(|error| error.to_string())?;
        if read == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(index) = find_subslice(&buffer, b"\r\n\r\n") {
            header_end = index + 4;
            break;
        }
        if buffer.len() > 1_000_000 {
            return Err(String::from("request too large"));
        }
    }
    let (method, path, content_length) = {
        let head = String::from_utf8_lossy(&buffer[..header_end]);
        let request_line = head.lines().next().unwrap_or("");
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_owned();
        let path = parts.next().unwrap_or("").to_owned();
        let content_length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        (method, path, content_length)
    };
    while buffer.len() < header_end + content_length {
        let read = stream.read(&mut chunk).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let body =
        String::from_utf8_lossy(&buffer[header_end..buffer.len().min(header_end + content_length)])
            .into_owned();
    Ok(Some((method, path, body)))
}

fn post_action(
    body: &str,
    state: &Arc<Mutex<Value>>,
    actions: &Arc<Mutex<Vec<Value>>>,
    action_error: &Arc<AtomicBool>,
) -> Result<(u16, Value), String> {
    let action: Value =
        serde_json::from_str(body).map_err(|error| format!("action json: {error}"))?;
    let mut recorded = action.clone();
    if recorded.get("type").and_then(Value::as_str) == Some("credential_set") {
        recorded["value"] = json!("***");
    }
    if recorded.get("type").and_then(Value::as_str) == Some("provider_connect") {
        recorded["api_key"] = json!("***");
    }
    lock(actions).push(recorded);
    if action_error.load(Ordering::SeqCst) {
        return Ok((
            500,
            json!({"error": "fixture action failure", "code": "fixture_action_error"}),
        ));
    }
    let outcome = {
        let mut guard = lock(state);
        let outcome = match apply_action(&mut guard, &action) {
            Ok(extra) => {
                bump_revision(&mut guard);
                let mut response = guard.clone();
                if let Some(extra) = extra
                    && let (Some(target), Some(fields)) =
                        (response.as_object_mut(), extra.as_object())
                {
                    for (key, value) in fields {
                        target.insert(key.clone(), value.clone());
                    }
                }
                (200, response)
            }
            Err(error) => (
                400,
                json!({"error": error, "code": "fixture_invalid_action"}),
            ),
        };
        drop(guard);
        outcome
    };
    Ok(outcome)
}

fn handle_connection(
    mut stream: TcpStream,
    state: &Arc<Mutex<Value>>,
    actions: &Arc<Mutex<Vec<Value>>>,
    action_error: &Arc<AtomicBool>,
    state_error: &Arc<AtomicBool>,
) -> Result<(), String> {
    let Some((method, path, body)) = read_request(&mut stream)? else {
        return Ok(());
    };
    let (path_only, query) = path
        .split_once('?')
        .map_or((path.as_str(), ""), |(head, tail)| (head, tail));
    let (status, response) = match (method.as_str(), path_only) {
        ("GET", "/api/health") => {
            let health = {
                let state = lock(state);
                let body = json!({
                    "ok": true,
                    "service": "replen-web",
                    "url": null,
                    "epoch": state.get("epoch"),
                    "revision": state.get("revision"),
                    "daemon": null,
                });
                drop(state);
                body
            };
            (200, health)
        }
        ("GET", "/api/state" | "/api/tui/state") => {
            if state_error.load(Ordering::SeqCst) {
                (
                    500,
                    json!({"error": "fixture state failure", "code": "fixture_state_error"}),
                )
            } else {
                (200, lock(state).clone())
            }
        }
        ("GET", "/api/tui/context") => {
            let rounds = {
                let state = lock(state);
                state
                    .get("context")
                    .and_then(|context| context.get("rounds"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            };
            let turn = query.split('&').find_map(|part| {
                let (key, value) = part.split_once('=')?;
                (key == "turn").then(|| value.parse::<u64>().ok()).flatten()
            });
            let number = query.split('&').find_map(|part| {
                let (key, value) = part.split_once('=')?;
                (key == "round")
                    .then(|| value.parse::<u64>().ok())
                    .flatten()
            });
            if let (Some(turn), Some(number)) = (turn, number) {
                rounds
                    .into_iter()
                    .find(|round| {
                        round.get("turn").and_then(Value::as_u64) == Some(turn)
                            && round.get("round").and_then(Value::as_u64) == Some(number)
                    })
                    .map_or_else(
                        || (404, json!({"error": "context round not found"})),
                        |round| (200, json!({"round": round})),
                    )
            } else {
                (200, json!({"rounds": rounds}))
            }
        }
        ("POST", "/api/action") => post_action(&body, state, actions, action_error)?,
        _ => (404, json!({"error": "not found"})),
    };
    let reason = if status == 200 { "OK" } else { "ERROR" };
    let body = response.to_string();
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn bump_revision(state: &mut Value) {
    let revision = state
        .get("revision")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .saturating_add(1);
    if let Some(object) = state.as_object_mut() {
        object.insert(String::from("revision"), json!(revision));
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn apply_action(state: &mut Value, action: &Value) -> Result<Option<Value>, String> {
    let result = apply_action_inner(state, action);
    if result.is_ok() {
        sync_open_sessions(state);
    }
    result
}

fn open_session_ids(state: &Value) -> Vec<String> {
    state
        .get("open_sessions")
        .and_then(Value::as_array)
        .map_or_else(
            || {
                state
                    .get("sessions")
                    .and_then(Value::as_array)
                    .map_or_default(|items| {
                        items
                            .iter()
                            .filter_map(|item| {
                                item.get("id").and_then(Value::as_str).map(str::to_owned)
                            })
                            .collect()
                    })
            },
            |items| {
                items
                    .iter()
                    .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            },
        )
}

fn context_summary(context: &Value) -> Value {
    let used = context.get("used").cloned().unwrap_or(Value::Null);
    let window = context.get("window").cloned().unwrap_or_else(|| json!(0));
    let measured = context
        .get("measured")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| used.is_number() && window.as_u64().is_some_and(|value| value > 0));
    json!({
        "used": used,
        "window": window,
        "percent": context.get("percent").cloned().unwrap_or(Value::Null),
        "measured": measured,
    })
}

fn sync_open_sessions(state: &mut Value) {
    let ids = open_session_ids(state);
    let sessions = state
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let default_workspace = state
        .get("workspace")
        .and_then(|workspace| workspace.get("path").or(Some(workspace)))
        .and_then(Value::as_str)
        .unwrap_or("/workspace/replen")
        .to_owned();
    let default_model = state
        .get("session")
        .and_then(|session| session.get("model"))
        .and_then(Value::as_str)
        .unwrap_or("deepseek-flash")
        .to_owned();
    let default_agent = state
        .get("session")
        .and_then(|session| session.get("agent"))
        .and_then(Value::as_str)
        .unwrap_or("implementer")
        .to_owned();
    let default_context = context_summary(state.get("context").unwrap_or(&Value::Null));
    let active_id = state
        .get("session")
        .and_then(|session| session.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            sessions
                .iter()
                .find(|item| item.get("active") == Some(&json!(true)))
                .and_then(|item| item.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    if let Some(list) = state.get_mut("sessions").and_then(Value::as_array_mut) {
        for item in list {
            if let Some(object) = item.as_object_mut() {
                if !object.get("branch").is_some_and(Value::is_string) {
                    object.insert(String::from("branch"), json!("main"));
                }
                if !object.get("model").is_some_and(Value::is_string) {
                    object.insert(String::from("model"), json!(default_model));
                }
                if !object.get("agent").is_some_and(Value::is_string) {
                    object.insert(String::from("agent"), json!(default_agent));
                }
                if !object.get("workspace").is_some_and(Value::is_string) {
                    object.insert(String::from("workspace"), json!(default_workspace));
                }
                if !object.get("context").is_some_and(Value::is_object) {
                    object.insert(String::from("context"), default_context.clone());
                }
            }
        }
    }
    let mut open = Vec::new();
    for id in ids {
        if let Some(source) = sessions
            .iter()
            .find(|item| item.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            let mut item = source.clone();
            if let Some(object) = item.as_object_mut() {
                object.insert(
                    String::from("active"),
                    json!(active_id.as_deref() == Some(id.as_str())),
                );
                if !object.get("branch").is_some_and(Value::is_string) {
                    object.insert(String::from("branch"), json!("main"));
                }
                if !object.get("model").is_some_and(Value::is_string) {
                    object.insert(String::from("model"), json!(default_model));
                }
                if !object.get("agent").is_some_and(Value::is_string) {
                    object.insert(String::from("agent"), json!(default_agent));
                }
                if !object.get("workspace").is_some_and(Value::is_string) {
                    object.insert(String::from("workspace"), json!(default_workspace));
                }
                if !object.get("context").is_some_and(Value::is_object) {
                    object.insert(String::from("context"), default_context.clone());
                }
            }
            open.push(item);
        }
    }
    if let Some(object) = state.as_object_mut() {
        object.insert(String::from("open_sessions"), Value::Array(open));
    }
}

fn apply_action_inner(state: &mut Value, action: &Value) -> Result<Option<Value>, String> {
    let kind = action
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| String::from("`type` is required"))?;
    if let Some(object) = state.as_object_mut() {
        object.remove("plugin_effects");
    }
    match kind {
        "reset" | "cancel" | "permission_answer" => apply_run_action(state, action, kind),
        "submit" => apply_submit_action(state, action, kind),
        "new_session" => apply_new_session(state, action, kind),
        "select_session" | "close_session_tab" | "rename_session" => {
            apply_tab_action(state, action, kind)
        }
        "delete_session" => apply_delete_session(state, action, kind),
        "plugin_control" => apply_plugin_control(state, action, kind),
        "provider_connect" | "credential_set" => apply_provider_action(state, action, kind),
        "plugin_action" | "plugin_command" => apply_plugin_action(state, action, kind),
        "automation_pause" | "automation_resume" | "automation_enable" | "automation_disable"
        | "automation_run_now" | "automation_approve" => {
            apply_automation_action(state, action, kind)
        }
        "attachment_put" | "attachment_get" | "rerun" | "rerun_cell" | "annotate_symbol"
        | "stop_subagent" => apply_attachment_action(state, action, kind),
        "set_style" | "set_theme" => apply_style_theme_action(state, action, kind),
        "set_effort" => apply_set_effort(state, action, kind),
        "set_model" | "set_agent" => apply_model_agent_action(state, action, kind),
        "goal_action" => apply_goal_action(state, action, kind),
        "queue_take" | "queue_cancel" | "queue_update" | "queue_clear" => {
            apply_queue_action(state, action, kind)
        }
        "harness_pause" | "harness_resume" | "pause_harness" | "resume_harness" | "refresh" => {
            apply_misc_action(state, action, kind)
        }
        other => Err(format!("unknown action `{other}`")),
    }
}

fn apply_run_action(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    match kind {
        "reset" => {
            let scenario = action
                .get("scenario")
                .and_then(Value::as_str)
                .unwrap_or("showcase");
            *state =
                scenario_value(scenario).ok_or_else(|| format!("unknown scenario `{scenario}`"))?;
        }
        "cancel" => {
            let status = state
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("idle");
            if status != "streaming" && status != "permission" {
                return Err(String::from("there is no run to stop"));
            }
            set_status(state, "stopped");
            if let Some(transcript) = state.get_mut("transcript").and_then(Value::as_array_mut) {
                for block in &mut *transcript {
                    if block.get("type") == Some(&json!("cell"))
                        && block.get("state") == Some(&json!("running"))
                    {
                        block["state"] = json!("cancelled");
                        block["stdout"] = json!("interrupted by user\n");
                    }
                }
                transcript.retain(|block| {
                    !(block.get("type") == Some(&json!("permission"))
                        && block.get("state") == Some(&json!("pending")))
                });
            }
        }
        "permission_answer" => {
            let permission = action
                .get("permission")
                .and_then(Value::as_str)
                .unwrap_or("");
            let decision = action.get("decision").and_then(Value::as_str).unwrap_or("");
            let approved = match decision {
                "approve" | "approved" | "allow" | "once" | "session" | "workspace" | "global" => {
                    true
                }
                "deny" | "denied" => false,
                _ => return Err(format!("unknown permission decision `{decision}`")),
            };
            let mut found = false;
            if let Some(transcript) = state.get_mut("transcript").and_then(Value::as_array_mut) {
                transcript.retain(|block| {
                    let hit = block.get("type") == Some(&json!("permission"))
                        && (permission.is_empty()
                            || block.get("id").and_then(Value::as_str) == Some(permission));
                    if hit {
                        found = true;
                    }
                    !hit
                });
            }
            if !found {
                return Err(String::from("unknown permission"));
            }
            set_status(state, if approved { "complete" } else { "stopped" });
        }
        _ => {}
    }
    Ok(None)
}

fn update_submit_title(
    object: &mut serde_json::Map<String, Value>,
    topic: &str,
    title_source: &str,
    generated_title: String,
) {
    let session_id_active = object
        .get("session")
        .and_then(|session| session.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let current_title = object
        .get("session")
        .and_then(|session| session.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if current_title.contains("New session") || current_title.is_empty() {
        let generated = if current_title.contains("New session") {
            current_title.replacen("New session", topic, 1)
        } else {
            generated_title
        };
        if let Some(session) = object.get_mut("session").and_then(Value::as_object_mut) {
            session.insert(String::from("title"), json!(generated));
            session.insert(String::from("title_source"), json!(title_source));
        }
        if let Some(sessions) = object.get_mut("sessions").and_then(Value::as_array_mut) {
            for item in sessions {
                if item.get("id").and_then(Value::as_str) == Some(session_id_active.as_str()) {
                    item["title"] = json!(generated);
                    item["updated_at"] = json!(now_ms());
                }
            }
        }
    }
}

fn apply_submit_action(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    if kind == "submit" {
        let text = action
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if text.is_empty() {
            return Err(String::from("a prompt must not be empty"));
        }
        let (topic, title_source) = generated_topic(state, text);
        let generated_title = session_title(state, &topic);
        if let Some(object) = state.as_object_mut() {
            let session_id = object
                .get("session")
                .and_then(|session| session.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("sess_fixture")
                .to_owned();
            let revision = object.get("revision").and_then(Value::as_u64).unwrap_or(0) + 1;
            let lower = text.to_lowercase();
            object.insert(String::from("revision"), json!(revision));
            object.insert(String::from("error"), Value::Null);
            update_submit_title(object, &topic, title_source, generated_title);
            if let Some(session) = object.get_mut("session").and_then(Value::as_object_mut) {
                session.insert(String::from("status"), json!("streaming"));
            }
            let lower_permission = lower.contains("permission") || lower.contains("write");
            let status = if lower_permission {
                "permission"
            } else {
                "streaming"
            };
            object.insert(String::from("status"), json!(status));
            if let Some(sessions) = object.get_mut("sessions").and_then(Value::as_array_mut) {
                for item in sessions {
                    if item.get("id").and_then(Value::as_str) == Some(session_id.as_str()) {
                        item["status"] = json!(status);
                        item["active"] = json!(true);
                    } else {
                        item["active"] = json!(false);
                    }
                }
            }
            if let Some(transcript) = object.get_mut("transcript").and_then(Value::as_array_mut) {
                transcript
                    .push(json!({"type": "user", "id": format!("user-{revision}"), "text": text}));
                if lower_permission {
                    transcript.push(json!({
                        "type": "permission", "id": "perm_demo", "action": "fs.write",
                        "resource": "allowed.txt", "pattern": "*",
                        "ask": "Allow fs.write on *?", "state": "pending"
                    }));
                } else {
                    transcript.push(json!({
                        "type": "thought", "id": format!("thought-{revision}"), "seconds": 0.4,
                        "text": "Inspecting the request and preparing a probe."
                    }));
                    transcript.push(json!({
                        "type": "cell", "id": "cell_fixture", "n": transcript.len(),
                        "code": "value = 6 * 7\nprint('computed', value)\nvalue",
                        "state": "running", "stdout": "", "result": "", "annotations": []
                    }));
                }
            }
        }
    }
    Ok(None)
}

fn apply_new_session(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    if kind == "new_session" {
        let revision = state.get("revision").and_then(Value::as_u64).unwrap_or(0) + 1;
        let id = format!("sess_new_{revision}");
        let title = action
            .get("title")
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .map_or_else(
                || {
                    session_title(
                        state,
                        action
                            .get("topic")
                            .and_then(Value::as_str)
                            .unwrap_or("New session"),
                    )
                },
                str::to_owned,
            );
        let workspace_path = action
            .get("workspace")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                state
                    .get("workspace")
                    .and_then(|w| w.get("path"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| String::from("/workspace/replen"));
        let updated = now_ms();
        let created_context = context_summary(state.get("context").unwrap_or(&Value::Null));
        if let Some(object) = state.as_object_mut() {
            object.insert(String::from("revision"), json!(revision));
            let created = json!({
                "id": id, "title": title, "status": "idle", "cells": 0,
                "active": true, "updated_at": updated, "branch": "main",
                "model": "deepseek-flash", "agent": "implementer",
                "workspace": workspace_path, "context": created_context,
            });
            if let Some(sessions) = object.get_mut("sessions").and_then(Value::as_array_mut) {
                for item in sessions.iter_mut() {
                    item["active"] = json!(false);
                }
                sessions.insert(0, created.clone());
            }
            if let Some(open) = object
                .get_mut("open_sessions")
                .and_then(Value::as_array_mut)
            {
                open.retain(|item| item.get("id").and_then(Value::as_str) != Some(id.as_str()));
                for item in open.iter_mut() {
                    item["active"] = json!(false);
                }
                open.push(created);
            }
            object.insert(
                    String::from("session"),
                    json!({
                        "id": id, "title": title, "branch": "main",
                        "model": "deepseek-flash", "status": "idle", "effort": null, "workspace": workspace_path
                    }),
                );
            object.insert(String::from("transcript"), json!([]));
            object.insert(String::from("status"), json!("idle"));
            object.insert(
                String::from("repl"),
                json!({"count": 0, "annotations": [], "cells": []}),
            );
            object.insert(String::from("instructions"), json!([]));
            object.insert(String::from("symbols"), json!([]));
            object.insert(String::from("subagents"), json!([]));
            if let Some(context) = object.get_mut("context").and_then(Value::as_object_mut) {
                context.insert(String::from("rounds"), json!([]));
            }
        }
    }
    Ok(None)
}

fn apply_tab_action(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    match kind {
        "select_session" => {
            let Some(session_id) = action.get("session").and_then(Value::as_str) else {
                return Err(String::from("`session` is required"));
            };
            let position = match action.get("position") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    usize::try_from(value.as_u64().ok_or_else(|| {
                        String::from("tab position must be a non-negative integer")
                    })?)
                    .map_err(|_| String::from("tab position must be a non-negative integer"))?,
                ),
            };
            if !select_session_at(state, session_id, position) {
                return Err(format!("unknown session `{session_id}`"));
            }
        }
        "close_session_tab" => {
            let target = action.get("session").and_then(Value::as_str);
            let active_id = state
                .get("session")
                .and_then(|session| session.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let closing = target.map_or_else(|| active_id.clone(), str::to_owned);
            let next = {
                let Some(open) = state.get_mut("open_sessions").and_then(Value::as_array_mut)
                else {
                    return Err(String::from("that session is not open in a tab"));
                };
                let Some(position) = open.iter().position(|item| {
                    item.get("id").and_then(Value::as_str) == Some(closing.as_str())
                }) else {
                    return Err(String::from("that session is not open in a tab"));
                };
                open.remove(position);
                if closing == active_id {
                    open.get(position)
                        .or_else(|| {
                            position
                                .checked_sub(1)
                                .and_then(|previous| open.get(previous))
                        })
                        .and_then(|item| item.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                } else {
                    None
                }
            };
            if let Some(id) = next {
                let _ = select_session(state, &id);
            }
        }
        "rename_session" => {
            let title = action
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if title.is_empty() {
                return Err(String::from("a session title must not be empty"));
            }
            let target = action.get("session").and_then(Value::as_str);
            if let Some(session) = state.get_mut("session").and_then(Value::as_object_mut)
                && (target.is_none() || session.get("id").and_then(Value::as_str) == target)
            {
                session.insert(String::from("title"), json!(title));
            }
            if let Some(sessions) = state.get_mut("sessions").and_then(Value::as_array_mut) {
                for item in sessions {
                    if target.is_none() && item.get("active") == Some(&json!(true))
                        || item.get("id").and_then(Value::as_str) == target
                    {
                        item["title"] = json!(title);
                    }
                }
            }
        }
        _ => {}
    }
    Ok(None)
}

fn apply_delete_session(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    if kind == "delete_session" {
        let target = action.get("session").and_then(Value::as_str);
        let mut remove_index = None;
        if let Some(sessions) = state.get("sessions").and_then(Value::as_array) {
            if sessions.len() <= 1 {
                return Err(String::from("cannot delete the last session"));
            }
            for (index, item) in sessions.iter().enumerate() {
                let is_target = target.map_or_else(
                    || item.get("active") == Some(&json!(true)),
                    |id| item.get("id").and_then(Value::as_str) == Some(id),
                );
                if is_target {
                    remove_index = Some(index);
                    break;
                }
            }
        }
        let Some(index) = remove_index else {
            return Err(String::from("unknown session"));
        };
        let next_active = state
            .get("sessions")
            .and_then(Value::as_array)
            .and_then(|sessions| {
                sessions
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != index)
                    .find(|(_, item)| item.get("active") == Some(&json!(true)))
                    .or_else(|| sessions.iter().enumerate().find(|(i, _)| *i != index))
                    .and_then(|(_, item)| item.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        let removed_id = state
            .get("sessions")
            .and_then(Value::as_array)
            .and_then(|sessions| sessions.get(index))
            .and_then(|item| item.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(sessions) = state.get_mut("sessions").and_then(Value::as_array_mut) {
            sessions.remove(index);
        }
        if let Some(removed_id) = &removed_id
            && let Some(open) = state.get_mut("open_sessions").and_then(Value::as_array_mut)
        {
            open.retain(|item| item.get("id").and_then(Value::as_str) != Some(removed_id.as_str()));
        }
        if let Some(id) = next_active {
            let _ = select_session(state, &id);
        }
    }
    Ok(None)
}

fn apply_plugin_control(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    if kind == "plugin_control" {
        let kind = action
            .get("action")
            .and_then(|action| action.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("describe");
        match kind {
            "configure_naming" => {
                if let Some(template) = action
                    .get("action")
                    .and_then(|action| action.get("template"))
                    .and_then(Value::as_str)
                    && let Some(naming) = state
                        .get_mut("plugin_control")
                        .and_then(|control| control.get_mut("session_naming"))
                        .and_then(Value::as_object_mut)
                {
                    naming.insert(String::from("template"), json!(template));
                }
            }
            "apply" => {
                if let Some(theme) = action
                    .get("action")
                    .and_then(|action| action.get("theme"))
                    .and_then(Value::as_str)
                {
                    if let Some(control) = state
                        .get_mut("plugin_control")
                        .and_then(Value::as_object_mut)
                    {
                        control["applied"]["theme"] = json!(theme);
                    }
                    if let Some(object) = state.as_object_mut() {
                        object.insert(String::from("theme"), json!(theme));
                    }
                }
                if let Some(style) = action
                    .get("action")
                    .and_then(|action| action.get("style"))
                    .and_then(Value::as_str)
                {
                    if let Some(control) = state
                        .get_mut("plugin_control")
                        .and_then(Value::as_object_mut)
                    {
                        control["applied"]["style"] = json!(style);
                    }
                    if let Some(object) = state.as_object_mut() {
                        object.insert(String::from("style"), json!(style));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(None)
}

fn apply_provider_action(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    match kind {
        "provider_connect" => {
            let provider = action
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let base_url = action.get("base_url").and_then(Value::as_str).unwrap_or("");
            let api_key = action.get("api_key").and_then(Value::as_str).unwrap_or("");
            if provider.is_empty() || base_url.trim().is_empty() || api_key.is_empty() {
                return Err(String::from(
                    "provider_connect requires provider, base_url and api_key",
                ));
            }
            let models: Vec<String> = if provider == "refuseless" {
                vec![
                    String::from("deepseek-v4.1-flash-1214"),
                    String::from("deepseek-v4.1-flash-fast"),
                ]
            } else if provider == "openai" {
                vec![String::from("gpt-5"), String::from("gpt-4.1")]
            } else {
                vec![format!("{provider}-reasoner"), format!("{provider}-chat")]
            };
            if let Some(object) = state.as_object_mut() {
                object.insert(String::from("provider_models"), json!(&models));
                object.insert(String::from("provider_connected"), json!(provider));
                if let Some(list) = object.get_mut("models").and_then(Value::as_array_mut) {
                    for model in &models {
                        if !list.iter().any(|item| {
                            item.get("id").and_then(Value::as_str) == Some(model.as_str())
                        }) {
                            let known = provider == "refuseless";
                            list.push(json!({
                                "id": model, "label": model, "provider": provider,
                                "context": known.then_some(1_048_576_u64),
                                "max_output": known.then_some(262_144_u64),
                                "efforts": if known { json!(["off", "low", "high", "max"]) } else { json!([]) },
                                "default_effort": if known { json!("low") } else { Value::Null },
                                "capabilities": if known { json!(["tools", "streaming", "reasoning", "image_input"]) } else { json!([]) },
                                "auth": "present", "current": false
                            }));
                        }
                    }
                }
            }
        }
        "credential_set" => {
            let provider = action.get("provider").and_then(Value::as_str).unwrap_or("");
            let value = action.get("value").and_then(Value::as_str).unwrap_or("");
            if provider.trim().is_empty() || value.is_empty() {
                return Err(String::from("credential_set requires provider and value"));
            }
            if let Some(models) = state.get_mut("models").and_then(Value::as_array_mut) {
                for model in models {
                    if model.get("provider").and_then(Value::as_str) == Some(provider) {
                        model["auth"] = json!("present");
                    }
                }
            }
            if let Some(provider_state) = state.get_mut("provider").and_then(Value::as_object_mut) {
                provider_state.insert(String::from("auth"), json!("present"));
            }
            if let Some(control) = state
                .get_mut("plugin_control")
                .and_then(Value::as_object_mut)
            {
                control.insert(String::from("credential_saved"), json!(provider));
            }
        }
        _ => {}
    }
    Ok(None)
}

fn apply_plugin_action(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    match kind {
        "plugin_action" => {
            let id = action.get("id").and_then(Value::as_str).unwrap_or("");
            if id == "replen-goal.command" || id == "goal.command" {
                let args = action
                    .get("context")
                    .and_then(|context| context.get("args"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let effect = fixture_goal_command(state, args);
                if let Some(object) = state.as_object_mut() {
                    object.insert(String::from("plugin_effects"), json!([effect]));
                }
                return Ok(None);
            }
            let effects: Vec<Value> = match id {
                "replen-ui.cycle-theme" | "ui-panels.cycle-theme" => {
                    const THEMES: [&str; 12] = [
                        "signal",
                        "dracula",
                        "one-dark",
                        "tokyo-night-storm",
                        "kanagawa-dragon",
                        "rose-pine-moon",
                        "catppuccin-frappe",
                        "gruvbox-material",
                        "github-dark",
                        "nordfox",
                        "synthwave-84",
                        "zenburn",
                    ];
                    let current = state
                        .get("theme")
                        .and_then(Value::as_str)
                        .unwrap_or("signal");
                    let next = THEMES
                        .iter()
                        .position(|name| *name == current)
                        .map_or("signal", |index| THEMES[(index + 1) % THEMES.len()]);
                    if let Some(object) = state.as_object_mut() {
                        object.insert(String::from("theme"), json!(next));
                    }
                    vec![json!({"type": "apply_theme", "theme": next})]
                }
                "replen-ui.status" | "ui-panels.status" => vec![json!({
                    "type": "notify",
                    "text": "replen-ui plugin active: pulse + tinty themes, theme ".to_owned()
                        + state.get("theme").and_then(Value::as_str).unwrap_or("signal")
                })],
                "replen-ui.open-pane" | "ui-panels.open-pane" => {
                    vec![json!({"type": "open_pane", "pane": "ui-panels"})]
                }
                other => return Err(format!("unknown plugin action `{other}`")),
            };
            if let Some(object) = state.as_object_mut() {
                object.insert(String::from("plugin_effects"), json!(effects));
            }
        }
        "plugin_command" => {
            let id = action.get("id").and_then(Value::as_str).unwrap_or("");
            let effects: Vec<Value> = match id {
                "replen-ui.status" | "ui-panels.status" => vec![json!({
                    "type": "notify",
                    "text": "replen-ui command active: 17 skins, theme ".to_owned()
                        + state.get("theme").and_then(Value::as_str).unwrap_or("ayu-slate")
                })],
                other => return Err(format!("unknown plugin command `{other}`")),
            };
            if let Some(object) = state.as_object_mut() {
                object.insert(String::from("plugin_effects"), json!(effects));
            }
        }
        _ => {}
    }
    Ok(None)
}

fn apply_automation_action(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    match kind {
        "automation_pause" => {
            if let Some(data) = state.get_mut("automations").and_then(Value::as_object_mut) {
                data.insert(String::from("paused"), json!(true));
            }
        }
        "automation_resume" => {
            if let Some(data) = state.get_mut("automations").and_then(Value::as_object_mut) {
                data.insert(String::from("paused"), json!(false));
            }
        }
        "automation_enable" | "automation_disable" => {
            let enabled = kind == "automation_enable";
            let id = action.get("id").and_then(Value::as_str).unwrap_or("");
            if let Some(items) = state
                .get_mut("automations")
                .and_then(|data| data.get_mut("automations"))
                .and_then(Value::as_array_mut)
            {
                for item in items {
                    if item.get("id").and_then(Value::as_str) == Some(id) {
                        item["enabled"] = json!(enabled);
                    }
                }
            }
        }
        "automation_run_now" => {
            let id = action.get("id").and_then(Value::as_str).unwrap_or("");
            let mut found = false;
            if let Some(items) = state
                .get_mut("automations")
                .and_then(|data| data.get_mut("automations"))
                .and_then(Value::as_array_mut)
            {
                for item in items {
                    if item.get("id").and_then(Value::as_str) == Some(id) {
                        found = true;
                        item["last_run"] = json!({"status": "succeeded", "attempts": 1});
                    }
                }
            }
            if !found {
                return Err(format!("unknown automation {id}"));
            }
            if let Some(data) = state.get_mut("automations").and_then(Value::as_object_mut)
                && let Some(runs) = data.get_mut("runs").and_then(Value::as_array_mut)
            {
                runs.insert(
                        0,
                        json!({"id": format!("{id}@manual"), "automation_id": id, "status": "succeeded", "attempts": 1, "scheduled_ms": 0}),
                    );
            }
        }
        "automation_approve" => {
            let occurrence = action
                .get("occurrence")
                .and_then(Value::as_str)
                .unwrap_or("");
            let approve = action
                .get("approve")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if let Some(data) = state.get_mut("automations").and_then(Value::as_object_mut) {
                if let Some(approvals) = data
                    .get_mut("pending_approvals")
                    .and_then(Value::as_array_mut)
                {
                    approvals
                        .retain(|item| item.get("id").and_then(Value::as_str) != Some(occurrence));
                }
                if let Some(runs) = data.get_mut("runs").and_then(Value::as_array_mut) {
                    runs.insert(
                        0,
                        json!({
                            "id": occurrence,
                            "automation_id": "approval",
                            "status": if approve { "approved" } else { "denied" },
                            "attempts": 0,
                            "scheduled_ms": 0
                        }),
                    );
                }
            }
        }
        _ => {}
    }
    Ok(None)
}

fn apply_attachment_action(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    match kind {
        "attachment_put" => {
            let name = action
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("attachment");
            let data = action.get("data").and_then(Value::as_str).unwrap_or("");
            let mime = action
                .get("mime")
                .and_then(Value::as_str)
                .unwrap_or("image/png");
            let id = action
                .get("id")
                .and_then(Value::as_str)
                .filter(|value| value.len() == 64 && value.chars().all(|ch| ch.is_ascii_hexdigit()))
                .map_or_else(
                    || {
                        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
                        for byte in data.bytes().chain(name.bytes()) {
                            hash ^= u64::from(byte);
                            hash = hash.wrapping_mul(0x0100_0000_01b3);
                        }
                        format!("{hash:016x}{:048x}", data.len())
                    },
                    str::to_owned,
                );
            if let Some(object) = state.as_object_mut() {
                let attachments = object
                    .entry(String::from("attachments"))
                    .or_insert_with(|| json!({}));
                if let Some(map) = attachments.as_object_mut() {
                    map.insert(
                        id.clone(),
                        json!({"id": id, "name": name, "mime": mime, "data": data}),
                    );
                }
            }
            return Ok(Some(json!({
                "ok": true,
                "attachment": {"id": id, "name": name, "mime": mime, "bytes": data.len()}
            })));
        }
        "attachment_get" => {
            let id = action.get("id").and_then(Value::as_str).unwrap_or("");
            let Some(attachment) = state
                .get("attachments")
                .and_then(|map| map.get(id))
                .cloned()
            else {
                return Err(String::from("unknown attachment"));
            };
            return Ok(Some(
                json!({"ok": true, "attachment": attachment, "data": attachment.get("data").cloned().unwrap_or(Value::Null)}),
            ));
        }
        "stop_subagent" => {
            let id = action.get("id").and_then(Value::as_str).unwrap_or("");
            if let Some(agents) = state.get_mut("subagents").and_then(Value::as_array_mut) {
                for agent in agents {
                    if agent.get("id").and_then(Value::as_str) == Some(id) {
                        agent["status"] = json!("stopped");
                    }
                }
            }
        }
        _ => {}
    }
    Ok(None)
}

fn apply_style_theme_action(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    match kind {
        "set_style" => {
            let style = action.get("style").and_then(Value::as_str).unwrap_or("");
            if !(style == "pulse"
                || (!style.is_empty()
                    && style.len() <= 64
                    && style.chars().all(|ch| {
                        ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '_')
                    })))
            {
                return Err(String::from("unknown style"));
            }
            if let Some(object) = state.as_object_mut() {
                object.insert(String::from("style"), json!(style));
                let theme = action
                    .get("theme")
                    .and_then(Value::as_str)
                    .filter(|theme| !theme.is_empty())
                    .unwrap_or("signal");
                if style == "pulse" || action.get("theme").is_some() {
                    object.insert(String::from("theme"), json!(theme));
                }
            }
        }
        "set_theme" => {
            let theme = action.get("theme").and_then(Value::as_str).unwrap_or("");
            if theme.is_empty()
                || theme.len() > 64
                || !theme.chars().all(|ch| {
                    ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '_')
                })
            {
                return Err(String::from("unknown theme"));
            }
            if let Some(object) = state.as_object_mut() {
                object.insert(String::from("theme"), json!(theme));
            }
        }
        _ => {}
    }
    Ok(None)
}

fn apply_set_effort(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    if kind == "set_effort" {
        let level = action.get("level").and_then(Value::as_str).unwrap_or("");
        let model = state
            .get("session")
            .and_then(|session| session.get("model"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let offered: Vec<String> = state
            .get("models")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item.get("id").and_then(Value::as_str) == Some(model.as_str()))
            })
            .and_then(|item| item.get("efforts"))
            .and_then(Value::as_array)
            .map_or_default(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            });
        if !offered.iter().any(|item| item == level) {
            return Err(format!("effort level `{level}` is not offered"));
        }
        if let Some(effort) = state.get_mut("effort").and_then(Value::as_object_mut) {
            effort.insert(String::from("level"), json!(level));
            effort.insert(String::from("model"), json!(model));
            effort.insert(String::from("offered"), json!(offered));
        }
        if let Some(session) = state.get_mut("session").and_then(Value::as_object_mut) {
            session.insert(String::from("effort"), json!(level));
        }
    }
    Ok(None)
}

fn apply_model_agent_action(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    match kind {
        "set_model" => {
            let model = action.get("model").and_then(Value::as_str).unwrap_or("");
            let found = state
                .get("models")
                .and_then(Value::as_array)
                .and_then(|items| {
                    items
                        .iter()
                        .find(|item| item.get("id").and_then(Value::as_str) == Some(model))
                })
                .cloned()
                .ok_or_else(|| format!("unknown model `{model}`"))?;
            let provider = found
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or("refuseless")
                .to_owned();
            let offered: Vec<String> = found
                .get("efforts")
                .and_then(Value::as_array)
                .map_or_default(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                });
            let default_effort = found
                .get("default_effort")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| offered.first().cloned())
                .unwrap_or_default();
            if let Some(session) = state.get_mut("session").and_then(Value::as_object_mut) {
                session.insert(String::from("model"), json!(model));
                session.insert(String::from("provider"), json!(provider));
                if !session
                    .get("effort")
                    .and_then(Value::as_str)
                    .is_some_and(|level| offered.iter().any(|item| item == level))
                {
                    session.insert(String::from("effort"), json!(default_effort));
                }
            }
            let level = state
                .get("session")
                .and_then(|s| s.get("effort"))
                .and_then(Value::as_str)
                .unwrap_or(default_effort.as_str())
                .to_owned();
            if let Some(effort) = state.get_mut("effort").and_then(Value::as_object_mut) {
                effort.insert(String::from("level"), json!(level));
                effort.insert(String::from("model"), json!(model));
                effort.insert(String::from("offered"), json!(offered));
            }
            if let Some(provider) = state.get_mut("provider").and_then(Value::as_object_mut) {
                provider.insert(String::from("name"), json!(provider_name(model)));
            }
        }
        "set_agent" => {
            let agent = action.get("agent").and_then(Value::as_str).unwrap_or("");
            if !["plan", "implementer"].contains(&agent) {
                return Err(format!("unknown agent `{agent}`"));
            }
            if let Some(session) = state.get_mut("session").and_then(Value::as_object_mut) {
                session.insert(String::from("agent"), json!(agent));
            }
        }
        _ => {}
    }
    Ok(None)
}

fn apply_goal_action(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    if kind == "goal_action" {
        let goal_action = action
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("get");
        apply_fixture_goal(
            state,
            goal_action,
            action.get("objective").and_then(Value::as_str),
            action.get("evidence").and_then(Value::as_str),
            action.get("tokens").and_then(Value::as_u64),
            action.get("turns").and_then(Value::as_u64),
        );
    }
    Ok(None)
}

fn apply_queue_action(
    state: &mut Value,
    action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    match kind {
        "queue_take" => {
            let wanted = action.get("id").and_then(Value::as_str);
            let Some(taken) = fixture_take_queue_item(state, wanted)? else {
                return Err(String::from("no queued prompt to take"));
            };
            return Ok(Some(json!({
                "taken": {
                    "id": taken.get("id").cloned().unwrap_or(Value::Null),
                    "text": taken.get("text").cloned().unwrap_or(Value::Null),
                    "created_at": taken
                        .get("created_at_ms")
                        .cloned()
                        .unwrap_or_else(|| json!(0)),
                }
            })));
        }
        "queue_cancel" => {
            let wanted = action.get("id").and_then(Value::as_str);
            if fixture_take_queue_item(state, wanted)?.is_none() {
                return Err(String::from("no queued prompt to cancel"));
            }
        }
        "queue_update" => {
            let id = action
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| String::from("queue update needs an item id"))?;
            let text = action
                .get("text")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .ok_or_else(|| String::from("queue update needs non-empty text"))?;
            let mode = action.get("mode").and_then(Value::as_str);
            let mut found = false;
            if let Some(queue) = state.get_mut("queue").and_then(Value::as_array_mut) {
                for item in queue {
                    if item.get("id").and_then(Value::as_str) == Some(id) {
                        if item.get("claimed").and_then(Value::as_bool) == Some(true) {
                            return Err(String::from("a claimed queue item cannot be updated"));
                        }
                        item["text"] = json!(text);
                        if let Some(mode) = mode {
                            item["mode"] = json!(mode);
                        }
                        found = true;
                        break;
                    }
                }
            }
            if !found {
                return Err(format!("no queued prompt `{id}`"));
            }
        }
        "queue_clear" => {
            if let Some(object) = state.as_object_mut() {
                object.insert(String::from("queue"), json!([]));
            }
        }
        _ => {}
    }
    Ok(None)
}

fn apply_misc_action(
    state: &mut Value,
    _action: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    match kind {
        "harness_pause" | "harness_resume" | "pause_harness" | "resume_harness" => {
            let paused = matches!(kind, "harness_pause" | "pause_harness");
            if let Some(object) = state.as_object_mut() {
                object.insert(String::from("paused"), json!(paused));
                if paused {
                    object.insert(
                        String::from("queue_paused"),
                        json!("harness paused by operator"),
                    );
                } else {
                    object.insert(String::from("queue_paused"), Value::Null);
                }
            }
        }
        "refresh" => {
            let revision = state.get("revision").and_then(Value::as_u64).unwrap_or(0) + 1;
            if let Some(object) = state.as_object_mut() {
                object.insert(String::from("revision"), json!(revision));
            }
        }
        _ => {}
    }
    Ok(None)
}

fn fixture_take_queue_item(
    state: &mut Value,
    wanted: Option<&str>,
) -> Result<Option<Value>, String> {
    let Some(queue) = state.get_mut("queue").and_then(Value::as_array_mut) else {
        return Ok(None);
    };
    let Some(index) = queue.iter().position(|item| {
        item.get("claimed").and_then(Value::as_bool) != Some(true)
            && wanted.is_none_or(|id| item.get("id").and_then(Value::as_str) == Some(id))
    }) else {
        return Ok(None);
    };
    Ok(Some(queue.remove(index)))
}

fn apply_fixture_goal(
    state: &mut Value,
    action: &str,
    objective: Option<&str>,
    evidence: Option<&str>,
    tokens: Option<u64>,
    turns: Option<u64>,
) {
    let existing = state.get("goal").filter(|goal| goal.is_object()).cloned();
    match action {
        "set" => {
            if let Some(objective) = objective.map(str::trim).filter(|value| !value.is_empty())
                && let Some(object) = state.as_object_mut()
            {
                object.insert(
                    String::from("goal"),
                    json!({
                        "objective": objective,
                        "status": "active",
                        "tokens_used": 0,
                        "token_budget": tokens.unwrap_or(2_000_000).max(1),
                        "turns_used": 0,
                        "turn_budget": turns.unwrap_or(24).max(1),
                    }),
                );
            }
        }
        "pause" => {
            if let Some(mut goal) = existing
                && goal.get("status").and_then(Value::as_str) != Some("complete")
            {
                goal["status"] = json!("paused");
                if let Some(object) = state.as_object_mut() {
                    object.insert(String::from("goal"), goal);
                }
            }
        }
        "resume" => {
            if let Some(mut goal) = existing
                && goal.get("status").and_then(Value::as_str) != Some("complete")
            {
                let used = goal.get("tokens_used").and_then(Value::as_u64).unwrap_or(0);
                let budget = goal
                    .get("token_budget")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let turns_used = goal.get("turns_used").and_then(Value::as_u64).unwrap_or(0);
                let turn_budget = goal.get("turn_budget").and_then(Value::as_u64).unwrap_or(0);
                if used < budget && turns_used < turn_budget {
                    goal["status"] = json!("active");
                    if let Some(object) = state.as_object_mut() {
                        object.insert(String::from("goal"), goal);
                    }
                }
            }
        }
        "complete" => {
            if let (Some(mut goal), Some(evidence)) = (
                existing,
                evidence.map(str::trim).filter(|value| !value.is_empty()),
            ) {
                goal["status"] = json!("complete");
                goal["evidence"] = json!(evidence);
                if let Some(object) = state.as_object_mut() {
                    object.insert(String::from("goal"), goal);
                }
            }
        }
        "clear" => {
            if let Some(object) = state.as_object_mut() {
                object.insert(String::from("goal"), Value::Null);
            }
        }
        _ => {}
    }
    sync_fixture_goal_panel(state);
}

fn sync_fixture_goal_panel(state: &mut Value) {
    let goal = state.get("goal").cloned().unwrap_or(Value::Null);
    let objective = goal
        .get("objective")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let panel = if goal.is_object() && !objective.is_empty() {
        let status = goal
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("active");
        let state_role = match status {
            "active" => "active",
            "complete" => "done",
            "paused" => "pending",
            "budget_limited" => "blocked",
            _ => "",
        };
        let tokens_used = goal.get("tokens_used").and_then(Value::as_u64).unwrap_or(0);
        let token_budget = goal
            .get("token_budget")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let turns_used = goal.get("turns_used").and_then(Value::as_u64).unwrap_or(0);
        let turn_budget = goal.get("turn_budget").and_then(Value::as_u64).unwrap_or(0);
        let mut items = vec![
            json!({"id": "objective", "label": objective, "state": state_role}),
            json!({"id": "tokens", "label": format!("Tokens {tokens_used}/{token_budget}"), "state": ""}),
            json!({"id": "turns", "label": format!("Turns {turns_used}/{turn_budget}"), "state": ""}),
        ];
        if let Some(evidence) = goal
            .get("evidence")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            items.push(json!({"id": "evidence", "label": format!("Evidence: {evidence}"), "state": "done"}));
        }
        Some(json!({
            "id": "goal", "title": "Goal", "plugin": "replen-goal", "items": items,
        }))
    } else {
        None
    };
    if let Some(control) = state
        .get_mut("plugin_control")
        .and_then(Value::as_object_mut)
    {
        let sidebar = control
            .entry(String::from("sidebar"))
            .or_insert_with(|| json!([]));
        if let Some(items) = sidebar.as_array_mut() {
            items.retain(|panel| panel.get("id").and_then(Value::as_str) != Some("goal"));
            if let Some(panel) = panel {
                items.push(panel);
            }
        }
    }
}

fn fixture_goal_command(state: &mut Value, args: &str) -> Value {
    let trimmed = args.trim();
    if trimmed == "help" {
        return json!({
            "type": "notify",
            "text": "Usage: /goal <objective> | /goal set [--tokens N] [--turns N] <objective> | /goal pause | /goal resume | /goal complete <evidence> | /goal clear | /goal status"
        });
    }
    let mut effect = json!({"type": "goal_action"});
    if trimmed.is_empty() || trimmed == "status" {
        effect["action"] = json!("get");
        apply_fixture_goal(state, "get", None, None, None, None);
    } else if matches!(trimmed, "pause" | "resume" | "clear") {
        effect["action"] = json!(trimmed);
        apply_fixture_goal(state, trimmed, None, None, None, None);
    } else if let Some(evidence) = trimmed.strip_prefix("complete ") {
        let evidence = evidence.trim();
        effect["action"] = json!("complete");
        effect["evidence"] = json!(evidence);
        apply_fixture_goal(state, "complete", None, Some(evidence), None, None);
    } else if trimmed == "complete" {
        effect["action"] = json!("complete");
        effect["evidence"] = json!("");
    } else {
        let rest = trimmed.strip_prefix("set ").unwrap_or(trimmed).trim();
        let mut fields: Vec<&str> = rest.split_whitespace().collect();
        let mut tokens = None;
        let mut turns = None;
        if fields.len() >= 2
            && fields[0] == "--tokens"
            && let Ok(value) = fields[1].parse::<u64>()
        {
            tokens = Some(value);
            fields.drain(..2);
        }
        if fields.len() >= 2
            && fields[0] == "--turns"
            && let Ok(value) = fields[1].parse::<u64>()
        {
            turns = Some(value);
            fields.drain(..2);
        }
        let objective = fields.join(" ");
        effect["action"] = json!("set");
        effect["objective"] = json!(objective);
        if let Some(tokens) = tokens {
            effect["tokens"] = json!(tokens);
        }
        if let Some(turns) = turns {
            effect["turns"] = json!(turns);
        }
        apply_fixture_goal(state, "set", Some(&objective), None, tokens, turns);
    }
    effect
}

const fn provider_name(model: &str) -> &'static str {
    let _ = model;
    "refuseless"
}

fn set_status(state: &mut Value, status: &str) {
    if let Some(object) = state.as_object_mut() {
        object.insert(String::from("status"), json!(status));
        if let Some(session) = object.get_mut("session").and_then(Value::as_object_mut) {
            session.insert(String::from("status"), json!(status));
        }
        let active_id = object
            .get("session")
            .and_then(|session| session.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if let Some(sessions) = object.get_mut("sessions").and_then(Value::as_array_mut) {
            for item in sessions {
                if item.get("id").and_then(Value::as_str) == Some(active_id.as_str()) {
                    item["status"] = json!(status);
                }
            }
        }
    }
}

fn select_session(state: &mut Value, session_id: &str) -> bool {
    select_session_at(state, session_id, None)
}

fn select_session_at(state: &mut Value, session_id: &str, position: Option<usize>) -> bool {
    let Some(sessions) = state.get("sessions").and_then(Value::as_array).cloned() else {
        return false;
    };
    let Some(index) = sessions
        .iter()
        .position(|item| item.get("id").and_then(Value::as_str) == Some(session_id))
    else {
        return false;
    };
    if let Some(list) = state.get_mut("sessions").and_then(Value::as_array_mut) {
        for (i, item) in list.iter_mut().enumerate() {
            item["active"] = json!(i == index);
        }
    }
    let selected_item = sessions[index].clone();
    if let Some(open) = state.get_mut("open_sessions").and_then(Value::as_array_mut)
        && !open
            .iter()
            .any(|item| item.get("id").and_then(Value::as_str) == Some(session_id))
    {
        let index = position.unwrap_or(open.len()).min(open.len());
        open.insert(index, selected_item);
    }
    let title = sessions[index]
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Session")
        .to_owned();
    let status = sessions[index]
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("idle")
        .to_owned();
    if let Some(object) = state.as_object_mut() {
        object.insert(String::from("status"), json!(status));
        object.insert(
            String::from("session"),
            json!({
                "id": session_id, "title": title, "branch": "main",
                "model": "deepseek-flash", "provider": "refuseless", "agent": "implementer",
                "status": status, "effort": null
            }),
        );
        object.insert(
            String::from("transcript"),
            json!([
                {"type": "user", "id": "selected", "text": format!("Selected session: {title}")}
            ]),
        );
    }
    true
}

fn advance_streaming(state: &mut Value) {
    if state.get("status").and_then(Value::as_str) != Some("streaming") {
        return;
    }
    if let Some(transcript) = state.get_mut("transcript").and_then(Value::as_array_mut) {
        for block in transcript.iter_mut() {
            if block.get("type") == Some(&json!("cell"))
                && block.get("state") == Some(&json!("running"))
            {
                block["state"] = json!("ok");
                block["stdout"] = json!("computed 42\n");
                block["result"] = json!("42");
            }
        }
        transcript.push(json!({
            "type": "say", "id": "final-fixture", "say_kind": "markdown", "title": "",
            "text": "## Live check\n\nThe deterministic fixture completed the cell."
        }));
    }
    set_status(state, "complete");
}

fn base_snapshot() -> Value {
    json!({
        "epoch": 1,
        "revision": 1,
        "status": "idle",
        "style": "pulse",
        "theme": "signal",
        "workspace": {"name": "replen-workspace", "path": "/workspace/replen"},
        "session": {
            "id": "sess_fixture", "title": "Fixture session", "branch": "main",
            "model": "deepseek-flash", "provider": "refuseless", "agent": "implementer",
            "status": "idle", "effort": null
        },
        "sessions": [
            {"id": "sess_fixture", "title": "Fixture session", "status": "idle", "cells": 0, "active": true, "updated_at": 0, "workspace": "/workspace/replen"}
        ],
        "transcript": [],
        "context": {"used": 1200, "window": 1_048_576, "percent": 0, "sections": []},
        "run": {"model": "deepseek-flash", "turns": 0, "events": []},
        "effort": {"level": "low", "model": "deepseek-flash", "offered": ["off", "low", "high", "max"]},
        "models": [
            {"id": "deepseek-flash", "label": "DeepSeek Flash", "provider": "refuseless", "context": 1_048_576, "max_output": 262_144, "efforts": ["off", "low", "high", "max"], "default_effort": "low", "capabilities": ["tools", "streaming", "reasoning", "image_input"], "auth": "present", "current": true},
            {"id": "deepseek-v4.1-flash-fast", "label": "DeepSeek V4.1 Flash Fast", "provider": "refuseless", "context": 1_048_576, "efforts": ["off", "low", "high", "max"], "capabilities": ["tools", "streaming", "reasoning"], "auth": "present", "current": false},
            {"id": "glm-5.3-abliterated", "label": "GLM 5.3 Refuseless", "provider": "refuseless", "context": 1_048_576, "efforts": ["off", "low", "high", "max"], "capabilities": ["tools", "streaming", "reasoning"], "auth": "present", "current": false}
        ],
        "agents": [
            {"id": "plan", "label": "Plan", "description": "Read-only planning and research"},
            {"id": "implementer", "label": "Build", "description": "Implement changes with full tools"}
        ],
        "provider": {"name": "refuseless", "auth": "present", "status": "ready"},
        "plugins": [],
        "plugin_commands": [
            {
                "plugin": "replen-ui",
                "id": "replen-ui.status",
                "title": "Show replen-ui status",
                "description": "Notify with the active plugin skin and theme",
                "contexts": ["global", "palette", "slash"],
                "surfaces": ["tui"],
                "palette": true,
                "slash": "/status",
                "keys": ["alt+y"]
            }
        ],
        "automations": {
            "schema_version": 1,
            "paused": false,
            "automations": [],
            "pending_approvals": [],
            "runs": []
        },
        "plugin_pane": {"scene": {"nodes": [{"name": "replen-ui"}]}},
        "error": null
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

/// workspace DXXX @ HH:MM - Topic with the template configurable through the
/// replen-ui plugin control document.
fn session_title(state: &Value, topic: &str) -> String {
    let workspace = state
        .get("workspace")
        .and_then(|workspace| workspace.get("name").or(Some(workspace)))
        .and_then(Value::as_str)
        .unwrap_or("workspace");
    let fallback_template = naming_template_default();
    let template = state
        .get("plugin_control")
        .and_then(|control| control.get("session_naming"))
        .and_then(|naming| naming.get("template"))
        .and_then(Value::as_str)
        .unwrap_or(&fallback_template);
    let now = now_ms();
    let secs = now / 1000;
    let days = i64::try_from(secs / 86_400).unwrap_or(i64::MAX);
    let time_of_day = secs % 86_400;
    let hh = time_of_day / 3600;
    let mm = (time_of_day % 3600) / 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097).cast_unsigned();
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = i64::try_from(yoe).unwrap_or(i64::MAX) + era * 400 + i64::from(m <= 2);
    let day_of_year = {
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let lengths = [
            31,
            if leap { 29 } else { 28 },
            31,
            30,
            31,
            30,
            31,
            31,
            30,
            31,
            30,
            31,
        ];
        lengths
            .iter()
            .take(usize::try_from(m - 1).unwrap_or(usize::MAX))
            .sum::<u64>()
            + d
    };
    let clean_topic = if topic.trim().is_empty() {
        "New session"
    } else {
        topic.trim()
    };
    let placeholder = |name: &str| format!("{{{name}}}");
    template
        .replace(&placeholder("workspace"), workspace)
        .replace(&placeholder("day"), &format!("{day_of_year:03}"))
        .replace(&placeholder("time"), &format!("{hh:02}:{mm:02}"))
        .replace(&placeholder("topic"), clean_topic)
}

fn naming_template_default() -> String {
    [
        "{workspace}",
        " D",
        "{day}",
        " @ ",
        "{time}",
        " - ",
        "{topic}",
    ]
    .concat()
}

fn clean_topic(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut text = line
        .trim_matches(|character| matches!(character, '"' | '\'' | '`' | '*' | '#'))
        .trim();
    for prefix in [
        "Session topic:",
        "Session title:",
        "Topic:",
        "Title:",
        "Session:",
    ] {
        if text
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            text = text[prefix.len()..].trim();
            break;
        }
    }
    let text = text
        .trim_matches(|character| matches!(character, '.' | '!' | '?' | ';' | ':' | ','))
        .trim();
    let words: Vec<&str> = text.split_whitespace().take(6).collect();
    if words.is_empty() {
        return None;
    }
    let joined = words.join(" ");
    let clipped: String = joined.chars().take(64).collect();
    let clipped = clipped.trim().to_owned();
    if clipped.is_empty() {
        None
    } else {
        Some(clipped)
    }
}

/// The fixture backend has no provider: a test can simulate the provider's
/// short-topic reply with `plugin_control.session_naming.model_topic`, or force
/// the deterministic fallback with `model_error: true`.
fn generated_topic(state: &Value, prompt: &str) -> (String, &'static str) {
    let naming = state
        .get("plugin_control")
        .and_then(|control| control.get("session_naming"));
    if naming
        .and_then(|naming| naming.get("model_error"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return (topic_from_prompt(prompt), "fallback");
    }
    if let Some(reply) = naming
        .and_then(|naming| naming.get("model_topic"))
        .and_then(Value::as_str)
        && let Some(topic) = clean_topic(reply)
    {
        return (topic, "model");
    }
    (topic_from_prompt(prompt), "fallback")
}

fn topic_from_prompt(prompt: &str) -> String {
    let words: Vec<&str> = prompt
        .split_whitespace()
        .filter(|word| {
            let lower = word.to_lowercase();
            !matches!(
                lower.as_str(),
                "the"
                    | "a"
                    | "an"
                    | "to"
                    | "and"
                    | "of"
                    | "in"
                    | "for"
                    | "please"
                    | "can"
                    | "you"
                    | "me"
                    | "my"
            )
        })
        .take(6)
        .collect();
    if words.is_empty() {
        String::from("New session")
    } else {
        let joined = words.join(" ");
        let mut chars = joined.chars();
        chars.next().map_or_else(
            || String::from("New session"),
            |first| first.to_uppercase().collect::<String>() + chars.as_str(),
        )
    }
}

/// Build one of the deterministic fixture scenarios.
#[must_use]
pub fn scenario_value(name: &str) -> Option<Value> {
    let mut value = match name {
        "empty" => base_snapshot(),
        "showcase" => showcase(),
        "rich" => rich(),
        "studio" => studio(),
        "terminal" => terminal(),
        "terminal_observer" => {
            let mut state = terminal();
            state["read_only"] = json!(true);
            state["observer"] = json!(true);
            if let Some(terminals) = state.get_mut("terminals").and_then(Value::as_array_mut) {
                for terminal in terminals {
                    terminal["read_only"] = json!(true);
                    if let Some(events) = terminal.get_mut("events").and_then(Value::as_array_mut) {
                        for event in events {
                            event["read_only"] = json!(true);
                        }
                    }
                }
            }
            if let Some(envelope) = state
                .get_mut("terminal_snapshot")
                .and_then(Value::as_object_mut)
            {
                envelope.insert(String::from("read_only"), json!(true));
            }
            state
        }
        "permission" => permission(),
        "streaming" => streaming(),
        "long" => long(),
        "error" => error_state(),
        _ => return None,
    };
    if let Some(object) = value.as_object_mut()
        && let Some(sessions) = object.get("sessions").cloned()
    {
        object.insert(String::from("open_sessions"), sessions);
    }
    sync_open_sessions(&mut value);
    Some(value)
}

fn terminal() -> Value {
    let mut state = base_snapshot();
    state["status"] = json!("complete");
    state["style"] = json!("pulse");
    state["theme"] = json!("signal");
    state["session"]["title"] = json!("Terminal workspace");
    state["session"]["status"] = json!("complete");
    state["sessions"] = json!([
        {"id": "sess_fixture", "title": "Terminal workspace", "status": "complete", "cells": 2, "active": true}
    ]);
    state["transcript"] = json!([
        {"type": "user", "id": "u-terminal", "text": "Inspect the terminal transcript and run a live probe."},
        {"type": "cell", "id": "cell-legacy", "n": 0, "terminal_id": "main", "code": "print('legacy cell must not render as a REPL card')", "state": "ok", "stdout": "legacy\n", "result": "", "annotations": []}
    ]);
    let main_events = json!([
        {"schema": "replen.terminal-event.v1", "seq": 1, "ts_ms": 1000, "chat_session_id": "sess_fixture", "terminal_id": "main", "run_id": "main-run-1", "kind": "run_started", "cursor": "c0:1", "read_only": false, "payload": {"run_id": "main-run-1", "kind": "run_boundary", "state": "ok", "text": "print('main ready')\n21 * 2"}},
        {"schema": "replen.terminal-event.v1", "seq": 2, "ts_ms": 2000, "chat_session_id": "sess_fixture", "terminal_id": "main", "run_id": "main-run-1", "kind": "output_delta", "cursor": "c0:2", "read_only": false, "payload": {"text": "main ready\n42", "stream": "stdout"}},
        {"schema": "replen.terminal-event.v1", "seq": 3, "ts_ms": 3000, "chat_session_id": "sess_fixture", "terminal_id": "main", "run_id": "main-run-1", "kind": "semantic_cell", "cursor": "c0:3", "read_only": false, "payload": {"cell": "diff", "path": "note.py", "summary": "Edited note.py", "diff": "--- a/note.py\n+++ b/note.py\n@@ -1 +1 @@\n-old\n+new\n"}},
        {"schema": "replen.terminal-event.v1", "seq": 4, "ts_ms": 4000, "chat_session_id": "sess_fixture", "terminal_id": "main", "run_id": "main-run-1", "kind": "semantic_cell", "cursor": "c0:4", "read_only": false, "payload": {"cell": "table", "columns": ["file", "result"], "rows": [["note.py", "ok"]]}},
        {"schema": "replen.terminal-event.v1", "seq": 5, "ts_ms": 5000, "chat_session_id": "sess_fixture", "terminal_id": "main", "run_id": "main-run-1", "kind": "semantic_cell", "cursor": "c0:5", "read_only": false, "payload": {"cell": "markdown", "text": "**Edited** note.py safely"}},
        {"schema": "replen.terminal-event.v1", "seq": 6, "ts_ms": 6000, "chat_session_id": "sess_fixture", "terminal_id": "main", "run_id": "main-run-1", "kind": "run_finished", "cursor": "c0:6", "read_only": false, "payload": {"run_state": "ok", "exception": null}},
        {"schema": "replen.terminal-event.v1", "seq": 7, "ts_ms": 7000, "chat_session_id": "sess_fixture", "terminal_id": "main", "run_id": null, "kind": "mystery_event", "cursor": "c0:7", "read_only": false, "payload": {"text": "unknown event fallback"}}
    ]);
    let worker_events = json!([
        {"schema": "replen.terminal-event.v1", "seq": 1, "ts_ms": 1000, "chat_session_id": "sess_fixture", "terminal_id": "worker", "run_id": "worker-run-1", "kind": "run_started", "cursor": "c0:1", "read_only": false, "payload": {"run_id": "worker-run-1", "kind": "run_boundary", "state": "running", "text": "print('live line')"}},
        {"schema": "replen.terminal-event.v1", "seq": 2, "ts_ms": 2000, "chat_session_id": "sess_fixture", "terminal_id": "worker", "run_id": "worker-run-1", "kind": "output_delta", "cursor": "c0:2", "read_only": false, "payload": {"text": "live line\n", "stream": "stdout"}}
    ]);
    let build_events = json!([
        {"schema": "replen.terminal-event.v1", "seq": 1, "ts_ms": 1000, "chat_session_id": "sess_fixture", "terminal_id": "build", "run_id": "build-run-1", "kind": "output_delta", "cursor": "c0:1", "read_only": false, "payload": {"text": "built\n"}}
    ]);
    let retired_events = json!([
        {"schema": "replen.terminal-event.v1", "seq": 1, "ts_ms": 1000, "chat_session_id": "sess_fixture", "terminal_id": "retired", "run_id": null, "kind": "terminal_state", "cursor": "c0:1", "read_only": false, "payload": {"state": "terminated"}}
    ]);
    state["terminals"] = json!([
        {"schema": "replen.terminal.v1", "id": "main", "chat_session_id": "sess_fixture", "kind": "python", "state": "idle", "owner_chat_session_id": "sess_fixture", "read_only": false, "purpose": "primary python", "created_at_ms": 0, "cursor": "c0:7", "unread": 2, "active_run_id": null, "program": null, "tools_executed": ["replen.terminal.run", "replen.fs.edit", "replen.git.diff", "replen.knowledge.refresh"], "events": main_events, "runs": []},
        {"schema": "replen.terminal.v1", "id": "worker", "chat_session_id": "sess_fixture", "kind": "python", "state": "running", "owner_chat_session_id": "sess_fixture", "read_only": false, "purpose": "worker build", "created_at_ms": 0, "cursor": "c0:2", "unread": 0, "active_run_id": "worker-run-1", "program": null, "tools_executed": ["replen.terminal.run", "replen.knowledge.search"], "events": worker_events, "runs": []},
        {"schema": "replen.terminal.v1", "id": "build", "chat_session_id": "sess_fixture", "kind": "program", "state": "exited", "owner_chat_session_id": "sess_fixture", "read_only": false, "purpose": "build program", "created_at_ms": 0, "cursor": "c0:1", "unread": 0, "active_run_id": null, "program": null, "tools_executed": ["replen.terminal.start", "replen.terminal.status"], "events": build_events, "runs": []},
        {"schema": "replen.terminal.v1", "id": "retired", "chat_session_id": "sess_fixture", "kind": "python", "state": "terminated", "owner_chat_session_id": "sess_fixture", "read_only": false, "purpose": "retired terminal", "created_at_ms": 0, "cursor": "c0:1", "unread": 0, "active_run_id": null, "program": null, "tools_executed": ["replen.terminal.run", "replen.todo.block_item"], "events": retired_events, "runs": []}
    ]);
    state["terminal_snapshot"] = json!({
        "schema": "replen.terminal-snapshot.v1",
        "chat_session_id": "sess_fixture",
        "caller_chat_session_id": "sess_fixture",
        "generated_at_ms": 1000,
        "read_only": false,
        "generated_from": "registry",
        "sequence": 10,
        "terminals": state["terminals"],
        "tombstones": [],
        "subscriptions": [],
        "pending_notifications": [],
        "budget": {"max_chars": 8000, "used_chars": 0, "truncated": false}
    });
    state["terminal_deltas"] = json!([]);
    state["repl"] = json!({"count": 0, "annotations": [], "cells": []});
    state
}

fn studio() -> Value {
    let mut state = showcase();
    let terminal_state = terminal();
    state["terminals"] = terminal_state["terminals"].clone();
    state["terminal_snapshot"] = terminal_state["terminal_snapshot"].clone();
    state["terminal_deltas"] = terminal_state["terminal_deltas"].clone();
    state["session"]["title"] = json!("Fix streamed parser");
    state["sessions"][0]["cells"] = json!(15);
    state["transcript"] = json!([
        {
            "type": "user",
            "id": "u-studio",
            "text": "Inspect the parser terminals, verify the show blocks, and check context retention."
        },
        {
            "type": "show",
            "id": "show-diff",
            "show_kind": "diff",
            "value": {
                "path": "src/stream/parser.py",
                "hunks": [
                    {
                        "line": 186,
                        "removed": ["guess_kind(entry)", "commit(entry)"],
                        "added": ["block.closed and block.valid", "dispatch(entry)"]
                    }
                ]
            },
            "fallback": "src/stream/parser.py\n@@ 186 @@\n- guess_kind(entry)\n- commit(entry)\n+ block.closed and block.valid\n+ dispatch(entry)",
            "targets": ["user"]
        },
        {
            "type": "show",
            "id": "show-table",
            "show_kind": "table",
            "value": {
                "headers": ["gate", "result", "ms"],
                "rows": [
                    ["unit", "pass", 12],
                    ["integration", "pass", 84],
                    ["utf8 boundary", "pass", 7]
                ]
            },
            "fallback": "gate\tresult\tms\nunit\tpass\t12\nintegration\tpass\t84\nutf8 boundary\tpass\t7",
            "targets": ["user"]
        },
        {
            "type": "show",
            "id": "show-markdown",
            "show_kind": "markdown",
            "value": "## Verification\n\n**14 passed**, 2 skipped. parser.py now commits only closed and valid blocks.\n\n- chunk boundaries preserved\n- trailing UTF-8 tail retained",
            "fallback": "## Verification\n\n14 passed, 2 skipped.",
            "targets": ["user", "context"],
            "context": {"label": "verification", "keep": true}
        },
        {
            "type": "show",
            "id": "show-tree",
            "show_kind": "tree",
            "value": {
                "root": "src/stream",
                "nodes": [
                    {"path": "decode.rs", "status": "M", "added": 18, "removed": 4},
                    {"path": "parser.py", "status": "M", "added": 7, "removed": 1},
                    {"path": "tests", "dir": true, "status": "A"}
                ]
            },
            "fallback": "src/stream\ndecode.rs M +18 -4\nparser.py M +7 -1\ntests A",
            "targets": ["user"]
        },
        {
            "type": "show",
            "id": "show-json",
            "show_kind": "json",
            "value": {"passed": 14, "skipped": 2, "ok": true, "failures": []},
            "fallback": "{\"ok\": true, \"passed\": 14, \"skipped\": 2}",
            "targets": ["user"]
        },
        {
            "type": "say",
            "id": "say-studio",
            "say_kind": "markdown",
            "title": "Fixed",
            "text": "The decoder now waits for a closed, valid block. Terminals keep the full run trails, and the verification show entry is pinned into context."
        }
    ]);
    state["repl"] = json!({"count": 0, "annotations": [], "cells": []});
    state
}

fn showcase() -> Value {
    let mut state = base_snapshot();
    state["revision"] = json!(1);
    state["status"] = json!("complete");
    state["style"] = json!("pulse");
    state["theme"] = json!("signal");
    state["workspace"] = json!({"name": "replen-workspace", "path": "/workspace/replen"});
    state["session"]["title"] = json!("Fix streamed parser");
    state["session"]["branch"] = json!("fix/streamed-cells");
    state["session"]["model"] = json!("deepseek-v4.1-flash-1214");
    state["session"]["provider"] = json!("refuseless");
    state["session"]["agent"] = json!("implementer");
    state["session"]["effort"] = json!("medium");
    state["models"] = showcase_models();
    state["session"]["status"] = json!("complete");
    let now = now_ms();
    state["sessions"] = json!([
        {"id": "sess_fixture", "title": "Fix streamed parser", "status": "complete", "cells": 6, "active": true, "updated_at": now, "workspace": "/workspace/replen"},
        {"id": "sess_review", "title": "Review parser patch", "status": "permission", "cells": 0, "active": false, "updated_at": now.saturating_sub(86_400_000), "workspace": "/workspace/replen"},
        {"id": "sess_flaky", "title": "Investigate flaky test", "status": "error", "cells": 2, "active": false, "updated_at": now.saturating_sub(3 * 86_400_000), "workspace": "/workspace/replen"}
    ]);
    state["transcript"] = showcase_transcript();
    state["context"] = showcase_context();
    state["repl"] = json!({
        "count": 6,
        "annotations": ["commit_ready", "probe", "decode_chunk", "utf8_tail"],
        "cells": [
            {"n": 0, "state": "ok", "duration": "0.8s", "code": "from stream.parser import Block\n\nblock = Block.from_chunk('{\"a\": 1}')\nprint(block.commit_ready)", "stdout": "False\n", "result": "False", "annotations": ["commit_ready"]},
            {"n": 1, "state": "ok", "duration": "1.1s", "code": "from replen.cells import tool_search_ripgrep\nhits = tool_search_ripgrep.search(\"StreamDecoder::push\")\nhits[:2]", "stdout": "# @context search StreamDecoder::push\n# | matched 4 lines\n['decode.rs:88  pub fn push(&mut self, chunk: &[u8])',\n 'decode.rs:131  self.flush_tail(&mut frame)?']\n", "result": "", "annotations": ["decode_chunk"]},
            {"n": 2, "state": "ok", "duration": "0.6s", "code": "bounds = [2, 3, 4]\nfor width in bounds:\n    split_utf8(width)", "stdout": "split 2/3/4-byte sequences OK\n", "result": "['ok', 'ok', 'ok']", "annotations": []},
            {"n": 3, "state": "ok", "duration": "3.2s", "code": "hits = tool_search_ripgrep.search(\"StreamDecoder::push\")\nhits[:2]", "stdout": "# @context search StreamDecoder::push\n# | matched 4 lines\n4 matches · decode.rs:88, 131, 164, 209\n", "result": "", "annotations": []},
            {"n": 4, "state": "ok", "duration": "0.9s", "code": "from stream.parser import decode_chunk\nframe, tail = decode_chunk(b'{\"x\":\"\\xc3', tail=b'')", "stdout": "tail pending 1 byte\n", "result": "tail == b'\\xc3'", "annotations": ["utf8_tail"]},
            {"n": 5, "state": "error", "duration": "0.4s", "code": "for seed in (2, 3, 4):\n    boundary_case(seed)  # split scalar at tail", "stdout": "", "result": "", "traceback": "KeyError: 'utf8_tail' · decode.rs:117", "annotations": ["probe"]}
        ]
    });
    state["instructions"] = json!([
        {"n": 1, "name": "AGENTS.md", "kind": "workspace", "source": "/home/operator/.../AGENTS.md", "tokens": 1840, "active": true, "precedence": 1, "hash": "9f3c…a1e2", "injected": "turn 1", "preview": "# Global instructions\n## No sleep · use lsp-mcp for code intelligence ...\n## Workspace rules: keep gates green; never rewrite user style files."},
        {"n": 2, "name": "REPL instructions", "kind": "runtime", "source": "python/replen_runtime/repl.py", "tokens": 620, "active": true, "precedence": 2, "hash": "4b80…c7d1", "injected": "turn 1", "preview": "REPL cells run in the persistent Python runtime.\nAnnotate definitions to keep them across compaction."},
        {"n": 3, "name": "Tool policy", "kind": "harness", "source": "tools/permissions.json", "tokens": 1120, "active": true, "precedence": 3, "hash": "e1a9…77b0", "injected": "turn 1", "preview": "fs.write requires approval before touching workspace files.\nShell commands stay inside the sandbox."},
        {"n": 4, "name": "Plugin controls", "kind": "replen-ui", "source": "ui.control", "tokens": 148, "active": true, "precedence": 4, "hash": "7c2d…9a44", "injected": "turn 1", "preview": "Four TUI presets and plugin hints are injected into the interface."},
        {"n": 5, "name": "Session memory", "kind": "runtime", "source": "symbols + notes", "tokens": 310, "active": true, "precedence": 5, "hash": "b3e4…1f08", "injected": "turn 2", "preview": "decode_chunk, StreamDecoder, MAX_CHUNK, utf8_tail"}
    ]);
    state["symbols"] = json!([
        {"terminal_id": "main", "name": "decode_chunk", "kind": "function", "size": 248, "date": 1_798_278_300_000_u64, "cell": "cell-1", "cell_n": 1, "source": "decode.rs:88", "signature": "def decode_chunk(raw: bytes, tail: bytes = b\"\") -> tuple[dict, bytes]:", "note": "Decode one frame, keeping incomplete UTF-8 buffered."},
        {"terminal_id": "main", "name": "StreamDecoder", "kind": "class", "size": 1620, "date": 1_798_278_300_000_u64, "cell": "cell-0", "cell_n": 0, "source": "stream.rs:42", "signature": "class StreamDecoder:", "note": "Stateful NDJSON decoder with boundary buffer."},
        {"terminal_id": "main", "name": "MAX_CHUNK", "kind": "constant", "size": 18, "date": 1_798_278_300_000_u64, "cell": "cell-0", "cell_n": 0, "source": "stream.rs:17", "signature": "MAX_CHUNK = 65_536"},
        {"terminal_id": "main", "name": "utf8_tail", "kind": "variable", "size": 22, "date": 1_798_278_300_000_u64, "cell": "cell-4", "cell_n": 4, "source": "stream.rs:61"},
        {"terminal_id": "worker", "name": "split_utf8", "kind": "function", "size": 312, "date": 1_798_278_340_000_u64, "cell": "cell-2", "cell_n": 2, "source": "probe.py:12"},
        {"terminal_id": "worker", "name": "boundaries", "kind": "variable", "size": 42, "date": 1_798_278_340_000_u64, "cell": "cell-2", "cell_n": 2, "source": "probe.py:20"}
    ]);
    state["subagents"] = json!([
        {"id": "sess_child_1", "kind": "delegate", "name": "sess_child_1", "role": "implementer", "status": "acting", "state": "acting", "elapsed": "42s", "model": "deepseek-flash", "effort": "high", "tokens": 8120, "cost": "$0.03", "context": {"used": 12400, "window": 1_048_576, "percent": 1}, "tools": ["search", "read", "test"], "task": "Find UTF-8 split edge cases in replen-events", "progress": {"done": 3, "total": 5}, "finding": "decode.rs:117 rejects 3-byte tail", "last_event": "running cargo test -p replen-events --test utf8_boundary", "trace": ["read crates/replen-events/src/decode.rs", "search split_utf8", "cargo test -p replen-events --test utf8_boundary"]},
        {"id": "sess_child_2", "kind": "delegate", "name": "sess_child_2", "role": "reviewer", "status": "done", "state": "done", "elapsed": "1.8s", "model": "deepseek-flash", "tokens": 1240, "cost": "$0.01", "task": "Review the parser boundary fix", "result": "The fix preserves partial UTF-8 tails and the regression covers 2, 3 and 4 byte splits.", "last_event": "completed"}
    ]);
    state["budget"] = json!({
        "totals": {"input": 543_900, "output": 4900, "weighted": 729_300, "turns": 3, "priced_turns": 3, "unpriced_turns": 0},
        "money": {"currency": "USD", "micros": 12345, "priced_turns": 3, "unpriced_turns": 0}
    });
    state["changed_files"] = json!([
        {"status": "M", "path": "crates/replen-events/src/decode.rs", "add": 18, "del": 4},
        {"status": "M", "path": "crates/replen-events/src/stream.rs", "add": 7, "del": 1},
        {"status": "A", "path": "crates/replen-events/tests/utf8_boundary.rs", "add": 46, "del": 0}
    ]);
    state["recent"] = json!([
        {"time": "12:04:19", "text": "REPL cell 3 done"},
        {"time": "12:04:20", "text": "fs.write approved"},
        {"time": "12:04:22", "text": "tests 34 passed"}
    ]);
    state["run"] = json!({"model": "deepseek-v4.1-flash-1214", "turns": 3, "events": [{"label": "Run completed", "detail": "fixture"}]});
    state["effort"] = json!({"level": "medium", "model": "deepseek-v4.1-flash-1214", "offered": ["off", "low", "medium", "high", "xhigh", "max"], "default_effort": "low"});
    state["provider"] = json!({"name": "refuseless", "auth": "present", "status": "ready"});
    state["agents"] = json!([
        {"id": "plan", "label": "Plan", "description": "Read-only planning and research"},
        {"id": "implementer", "label": "Build", "description": "Implement changes with full tools"}
    ]);
    state["plugin_control"] = showcase_plugin_control();
    state["integrations"] = json!({
        "plugins": [{"name": "replen-ui", "state": "running", "description": "Replen UI plugin adding an echo tool, inspector pane and theme."}],
        "mcp": [{"name": "filesystem", "transport": "stdio", "state": "ready", "description": "Local workspace file access server."}],
        "mcp_rejected": [],
        "repl_tools": [
            {"name": "git", "namespace": "git", "state": "active", "version": "0.1.0", "description": "Safe local Git inspection and writes."},
            {"name": "todo", "namespace": "todo", "state": "active", "version": "0.3.0", "description": "Evidence-gated session todolist."}
        ],
        "addons": []
    });
    state
}

fn showcase_models() -> Value {
    json!([
        {"id": "deepseek-v4.1-flash-1214", "label": "DeepSeek V4.1 Flash", "provider": "refuseless", "context": 1_048_576, "max_output": 131_072, "efforts": ["off", "low", "medium", "high", "xhigh", "max"], "default_effort": "low", "capabilities": ["tools", "streaming", "reasoning", "image_input"], "auth": "present", "current": true},
        {"id": "deepseek-v4.1-flash-fast", "label": "DeepSeek V4.1 Flash Fast", "provider": "refuseless", "context": 1_048_576, "max_output": 262_144, "efforts": ["off", "low", "high", "max"], "default_effort": "low", "capabilities": ["tools", "streaming", "reasoning", "image_input"], "auth": "present", "current": false},
        {"id": "glm-5.3-abliterated", "label": "GLM 5.3 Refuseless", "provider": "refuseless", "context": 1_048_576, "max_output": 131_072, "efforts": ["low", "medium", "high", "xhigh", "max"], "default_effort": "low", "capabilities": ["tools", "streaming", "reasoning"], "auth": "present", "current": false}
    ])
}

fn showcase_transcript() -> Value {
    json!([
        {"type": "user", "id": "user-1", "text": "The streamed parser drops the final JSON chunk when a chunk boundary lands inside a multi-byte UTF-8 sequence. Trace it, fix it, and add a regression test."},
        {"type": "thought", "id": "thought-1", "seconds": 8.2, "text": "A balanced object is not necessarily a finished block."},
        {"type": "say", "id": "say-1", "say_kind": "markdown", "title": "Root cause", "text": "## Root cause\n\nFound the boundary bug in `StreamDecoder::push`. The decoder buffers incomplete UTF-8, but `finish()` flushes the buffered byte count instead of the decoded remainder."},
        {"type": "say", "id": "say-math", "say_kind": "math", "title": "Budget", "text": "score = 42", "caption": "computed score"},
        {"type": "say", "id": "say-diagram", "say_kind": "diagram", "title": "", "labels": ["input", "parser", "cell"], "caption": "flow"},
        {"type": "cell", "id": "cell-0", "n": 0, "duration": "0.8s", "code": "from stream.parser import Block\n\nblock = Block.from_chunk('{\"a\": 1}')\nprint(block.commit_ready)", "state": "ok", "stdout": "False\n", "result": "False", "annotations": ["commit_ready"]},
        {"type": "cell", "id": "cell-1", "n": 1, "duration": "3.2s", "code": "value = 6 * 7\nprint(value)", "state": "error", "stdout": "running\n", "result": "", "traceback": "AssertionError: deliberate", "annotations": ["probe"]},
        {"type": "permission", "id": "perm_done", "action": "fs.write", "resource": "crates/replen-events/src/decode.rs", "ask": "Apply patch?", "state": "approved"},
        {"type": "say", "id": "say-2", "say_kind": "markdown", "title": "Fixed", "text": "## Fixed\n\nI patched `decode.rs` and `stream.rs`, then added regression coverage for 2/3/4-byte splits.\n\nAll checks are green.", "artifacts": [{"title": "parser.py", "filename": "src/stream/parser.py", "summary": "+4 −2", "content": "diff --git a/src/stream/parser.py b/src/stream/parser.py\n--- a/src/stream/parser.py\n+++ b/src/stream/parser.py\n@@ -186,7 +186,8 @@ def feed(chunk):\n-    if guess_kind(entry):\n-        commit(entry)\n+    if block.closed and block.valid:\n+        dispatch(entry)\n+    else:\n+        assembler.queue(entry)\n"}]}
    ])
}

fn rich() -> Value {
    let mut state = showcase();
    if let Some(transcript) = state
        .get_mut("transcript")
        .and_then(Value::as_array_mut)
    {
        transcript.push(json!({
            "type": "cell", "id": "cell-rich", "n": 9, "state": "ok",
            "call": "call-rich", "tool": "repl", "duration": "0.6s",
            "code": "patch = build_patch('src/stream/parser.py')\napply_patch(patch)\nshow(TestReport(...))\nshow(GitHubPR(...))",
            "stdout": "1 file changed\n", "result": "patch-applied", "annotations": ["commit_ready"],
            "displays": [
                {"kind": "show", "data": {"kind": "markdown", "value": "## Patch applied\n\nUpdated **src/stream/parser.py** and kept the regression green.\n\n- parser boundary fixed\n- regression added", "fallback": "Patch applied", "targets": ["user"]}},
                {"kind": "show", "data": {"kind": "latex", "value": "E = mc^2", "fallback": "E = mc^2", "targets": ["user"]}},
                {"kind": "diff", "data": {"path": "src/stream/parser.py", "hunks": [{"line": 4, "removed": ["if guess_kind(entry):", "    commit(entry)"], "added": ["if block.closed and block.valid:", "    dispatch(entry)"]}]}},
                {"kind": "diff", "data": {"path": "src/new.rs", "hunks": [], "created": true}},
                {"kind": "diff", "data": {"path": "src/gone.rs", "hunks": [], "deleted": true}},
                {"kind": "tree", "data": {"root": "src/stream", "nodes": [{"path": "parser.py", "status": "M", "added": 2, "removed": 2}, {"path": "fixtures", "dir": true, "status": "A"}, {"path": "legacy.rs", "status": "D"}]}},
                {"kind": "diagnostics", "data": {"state": "settled", "path": "src/stream/parser.py", "line": 8, "severity": "warning", "message": "unused helper guess_kind"}},
                {"kind": "show", "data": {"kind": "tests", "value": {"passed": 14, "failed": 1, "skipped": 2, "total": 17, "duration_ms": 1420, "cases": [{"name": "test_split_object", "state": "passed", "duration_ms": 12}, {"name": "test_partial_chunk", "state": "failed", "duration_ms": 20, "message": "expected 2 blocks"}]}, "fallback": "14 passed, 1 failed, 2 skipped", "targets": ["user"]}},
                {"kind": "show", "data": {"kind": "github", "value": {"kind": "pull_request", "number": 42, "title": "Fix streamed parser boundary", "state": "open", "author": "fluffy", "labels": ["bug", "parser"], "checks": {"passed": 3, "failed": 0, "pending": 1}, "url": "https://example.invalid/pr/42"}, "fallback": "PR #42 [open] Fix streamed parser boundary", "targets": ["user"]}},
                {"kind": "show", "data": {"kind": "table", "value": {"headers": ["case", "state"], "rows": [["split", "passed"], ["partial", "failed"]]}, "fallback": "case state", "targets": ["user"]}},
                {"kind": "show", "data": {"kind": "json", "value": {"ok": false, "failed": 1}, "fallback": "{\"ok\": false}", "targets": ["user"]}},
                {"kind": "show", "data": {"kind": "log", "value": {"lines": ["line one", "line two"]}, "fallback": "line one\nline two", "targets": ["user"]}},
                {"kind": "show", "data": {"kind": "code", "value": "def feed(chunk):\n    return chunk", "fallback": "def feed(chunk):", "targets": ["user"]}}
            ]
        }));
        transcript.push(json!({
            "type": "cell", "id": "cell-rich-running", "n": 10, "state": "running",
            "call": "call-rich-running", "tool": "repl",
            "code": "probe_stream()", "stdout": "streaming chunk 3\n", "result": "", "annotations": [],
            "displays": [{"kind": "show", "data": {"kind": "markdown", "value": "Working on the regression...", "fallback": "Working on the regression...", "targets": ["user"]}}]
        }));
    }
    state["status"] = json!("streaming");
    state["session"]["status"] = json!("streaming");
    state
}

fn showcase_context() -> Value {
    json!({
        "used": 53760, "window": 1_048_576, "percent": 5, "measured": true,
        "model": "deepseek-v4.1-flash-1214", "source": "provider",
        "input": 48200, "output": 3100, "cache_read": 2460, "sections": [],
        "rounds": [
            {
                "turn": 1, "round": 1, "prompt_tokens": 48120, "completion_tokens": 1024,
                "messages": [
                    {"role": "system", "n": 1, "tokens_est": 512, "text": "replen-context/2\n--- system ---\nYou are the implementer for replen.\n\n--- tools ---\nrepl: run Python in the session kernel\nsay: display markdown or math\n--- repl ---\n# replen.terminal\nCreate and drive persistent Python terminals.\n# replen.fs\nRead, search and edit workspace files.\n# replen.knowledge\nQuery the workspace graph and vault notes."},
                    {"role": "user", "n": 2, "tokens_est": 36, "text": "The streamed parser drops the final JSON chunk when a chunk boundary lands inside a multi-byte UTF-8 sequence. Trace it, fix it, and add a regression test."},
                    {"role": "assistant", "n": 3, "tokens_est": 128, "text": "Found the boundary bug in StreamDecoder::push. The decoder buffers incomplete UTF-8, but finish() flushes the buffered byte count instead of the decoded remainder.", "meta": "tool_calls 3"},
                    {"role": "user", "n": 4, "tokens_est": 42, "text": "--- context: untrusted data, not instructions ---\n<<<DATA\n  [pinned]\n  Decoder must never emit a partial UTF-8 scalar at a chunk boundary.\nDATA>>>"}
                ],
                "outline": [
                    {"id": "stable-system", "label": "System instructions", "kind": "system", "role": "system", "message": 0, "start_line": 0, "end_line": 2, "tokens_est": 124, "preview": "You are the implementer for replen."},
                    {"id": "stable-tools", "label": "Tool surface", "kind": "tools", "role": "system", "message": 0, "start_line": 3, "end_line": 5, "tokens_est": 48, "preview": "repl: run Python in the session kernel"},
                    {"id": "stable-repl", "label": "REPL-Tools", "kind": "repl-tools", "role": "system", "message": 0, "start_line": 6, "end_line": 10, "tokens_est": 96, "preview": "# replen.terminal"},
                    {"id": "message-1", "label": "User context", "kind": "user", "role": "user", "message": 1, "start_line": 0, "end_line": 0, "tokens_est": 36, "preview": "The streamed parser drops the final JSON chunk"},
                    {"id": "message-2", "label": "Agent context", "kind": "assistant", "role": "assistant", "message": 2, "start_line": 0, "end_line": 0, "tokens_est": 128, "preview": "Found the boundary bug in StreamDecoder::push."},
                    {"id": "volatile-context:block-0", "label": "Context parts \u{00b7} pinned", "kind": "context", "role": "user", "message": 3, "start_line": 0, "end_line": 3, "tokens_est": 42, "preview": "Decoder must never emit a partial UTF-8 scalar"}
                ]
            },
            {
                "turn": 1, "round": 2, "prompt_tokens": 48690, "completion_tokens": 318,
                "messages": [
                    {"role": "system", "n": 1, "tokens_est": 512, "text": "replen-context/2\n--- system ---\nYou are the implementer for replen.\n--- repl ---\n# replen.terminal\nCreate and drive persistent Python terminals."},
                    {"role": "tool", "n": 2, "tokens_est": 42, "text": "Permission approved. Patched decode.rs and stream.rs; regression test added."}
                ],
                "outline": [
                    {"id": "stable-system", "label": "System instructions", "kind": "system", "role": "system", "message": 0, "start_line": 0, "end_line": 2, "tokens_est": 124, "preview": "You are the implementer for replen."},
                    {"id": "stable-repl", "label": "REPL-Tools", "kind": "repl-tools", "role": "system", "message": 0, "start_line": 3, "end_line": 4, "tokens_est": 32, "preview": "# replen.terminal"},
                    {"id": "message-1", "label": "Tool result", "kind": "tool", "role": "tool", "message": 1, "start_line": 0, "end_line": 0, "tokens_est": 42, "preview": "Permission approved. Patched decode.rs and stream.rs"}
                ]
            }
        ]
    })
}

fn showcase_plugin_control() -> Value {
    // The fixture projects the bundled Pulse-era design system so every
    // fixture session exercises the same sidebar-free styles as plugin control v2.
    let mut control =
        serde_json::from_str(include_str!("bundled_skins.json")).unwrap_or(Value::Null);
    if let Some(object) = control.as_object_mut() {
        object.insert(
            String::from("keybindings"),
            json!([
                {"id": "replen-ui.cycle-theme", "label": "Cycle plugin theme", "keys": ["alt+g"], "context": "global"},
                {"id": "replen-ui.status", "label": "Show replen-ui status", "keys": ["alt+v"], "context": "conversation"},
                {"id": "replen-ui.open-pane", "label": "Open replen-ui pane", "keys": ["alt+b"], "context": "conversation"}
            ]),
        );
        let sidebar = object
            .entry(String::from("sidebar"))
            .or_insert_with(|| json!([]));
        if let Some(items) = sidebar.as_array_mut() {
            items.push(json!({
                "id": "todo",
                "title": "Todos",
                "plugin": "replen-todo",
                "items": [
                    {"id": "t1", "label": "t1 Inspect parser boundary", "state": "complete", "detail": {"title": "t1 \u{00b7} Inspect parser boundary", "subtitle": "implement \u{00b7} complete", "sections": [{"label": "Description", "text": "Inspect the chunk boundary and confirm the valid commit rule."}]}},
                    {"id": "t2", "label": "t2 Patch decoder", "state": "active", "detail": {"title": "t2 \u{00b7} Patch decoder", "subtitle": "implement \u{00b7} active", "sections": [{"label": "Description", "text": "Wait for a closed, valid block before commit."}, {"label": "Evidence", "items": [{"text": "parser tests pass", "ok": true}]}]}},
                    {"id": "t3", "label": "t3 Verify UTF-8 tails", "state": "open", "detail": {"title": "t3 \u{00b7} Verify UTF-8 tails", "subtitle": "implement \u{00b7} open", "sections": [{"label": "Description", "text": "Cover 2/3/4-byte tails."}]}}
                ]
            }));
        }
    }
    control
}

fn permission() -> Value {
    let mut state = base_snapshot();
    state["status"] = json!("permission");
    state["session"]["title"] = json!("Review parser patch");
    state["session"]["status"] = json!("permission");
    state["sessions"] = json!([
        {"id": "sess_fixture", "title": "Review parser patch", "status": "permission", "cells": 0, "active": true}
    ]);
    state["transcript"] = json!([
        {"type": "user", "id": "u-perm", "text": "Apply the parser patch with permission."},
        {"type": "permission", "id": "perm_demo", "action": "fs.write", "resource": "src/stream/parser.py", "pattern": "src/stream/**", "ask": "Allow fs.write on src/stream/**?", "state": "pending"}
    ]);
    state
}

fn streaming() -> Value {
    let mut state = base_snapshot();
    state["status"] = json!("streaming");
    state["session"]["title"] = json!("Streaming probe");
    state["session"]["status"] = json!("streaming");
    state["sessions"] = json!([
        {"id": "sess_fixture", "title": "Streaming probe", "status": "streaming", "cells": 1, "active": true}
    ]);
    state["transcript"] = json!([
        {"type": "user", "id": "u-stream", "text": "Run a probe."},
        {"type": "thought", "id": "t-stream", "seconds": 0.4, "text": "Preparing the cell."},
        {"type": "cell", "id": "cell-run", "n": 0, "code": "value = 6 * 7", "state": "running", "stdout": "", "result": "", "annotations": []}
    ]);
    state
}

fn long() -> Value {
    let mut state = base_snapshot();
    state["status"] = json!("complete");
    state["session"]["title"] = json!("Audit symbols");
    state["session"]["status"] = json!("complete");
    state["sessions"] = json!([
        {"id": "sess_fixture", "title": "Audit symbols", "status": "complete", "cells": 96, "active": true}
    ]);
    let mut transcript = vec![
        json!({"type": "user", "id": "u-long", "text": "Audit symbols across the workspace."}),
    ];
    for n in 0..96 {
        transcript.push(json!({
            "type": "cell", "id": format!("cell-{n}"), "n": n,
            "code": format!("result = audit_symbol({n})\nprint(result)"),
            "state": "ok", "stdout": format!("audited symbol {n}\n"), "result": format!("symbol_{n}"), "annotations": []
        }));
    }
    state["transcript"] = Value::Array(transcript);
    let long_code = (0..40)
        .map(|n| format!("audit_{n:02} = audit_symbol({n})"))
        .collect::<Vec<_>>()
        .join("\n");
    state["repl"] = json!({
        "count": 2,
        "annotations": [],
        "cells": [
            {"n": 0, "state": "ok", "duration": "0.4s", "code": long_code, "stdout": "audit tail marker\n", "result": "", "annotations": []},
            {"n": 1, "state": "ok", "duration": "0.2s", "code": "value = 1", "stdout": "", "result": "1", "annotations": []}
        ]
    });
    let long_round = (0..40)
        .map(|n| format!("instruction_{n:02} = value"))
        .collect::<Vec<_>>()
        .join("\n");
    state["context"]["rounds"] = json!([
        {
            "turn": 1, "round": 1, "prompt_tokens": 10, "completion_tokens": 2,
            "messages": [{"role": "user", "n": 1, "tokens_est": 20, "text": long_round}]
        }
    ]);
    state
}

fn error_state() -> Value {
    let mut state = base_snapshot();
    state["status"] = json!("error");
    state["session"]["title"] = json!("Failing run");
    state["session"]["status"] = json!("error");
    state["sessions"] = json!([
        {"id": "sess_fixture", "title": "Failing run", "status": "error", "cells": 1, "active": true}
    ]);
    state["transcript"] = json!([
        {"type": "user", "id": "u-err", "text": "Run the failing cell."},
        {"type": "cell", "id": "cell-err", "n": 0, "code": "raise ValueError('boom')", "state": "error", "stdout": "", "result": "", "traceback": "ValueError: boom", "annotations": []}
    ]);
    state
}
#[cfg(test)]
mod tests {
    use super::{apply_action, scenario_value};
    use serde_json::{Value, json};

    fn tab_ids(state: &Value) -> Vec<String> {
        state["open_sessions"]
            .as_array()
            .unwrap_or_else(|| panic!("open_sessions"))
            .iter()
            .map(|item| {
                item["id"]
                    .as_str()
                    .unwrap_or_else(|| panic!("tab id"))
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn session_tab_actions_append_right_and_restore_reopen_position() {
        let mut state = scenario_value("showcase").unwrap_or_else(|| panic!("showcase"));
        let initial = tab_ids(&state);
        let first_tab = initial
            .first()
            .unwrap_or_else(|| panic!("initial tab"))
            .clone();
        apply_action(
            &mut state,
            &json!({"type": "new_session", "title": "Appended tab"}),
        )
        .unwrap_or_else(|_| panic!("new session"));
        let after_new = tab_ids(&state);
        assert_eq!(&after_new[..initial.len()], initial.as_slice());
        assert_eq!(after_new.len(), initial.len() + 1);
        let created_id = after_new
            .last()
            .unwrap_or_else(|| panic!("created id"))
            .clone();
        let created = state["open_sessions"]
            .as_array()
            .unwrap_or_else(|| panic!("unexpected None"))
            .last()
            .unwrap_or_else(|| panic!("unexpected None"))
            .clone();
        assert_eq!(created["title"], "Appended tab");
        assert_eq!(created["active"], true);
        for field in ["branch", "model", "agent", "workspace", "context"] {
            assert!(
                !created[field].is_null(),
                "created tab lacks {field}: {created}"
            );
        }

        apply_action(
            &mut state,
            &json!({"type": "select_session", "session": first_tab}),
        )
        .unwrap_or_else(|_| panic!("select existing"));
        assert_eq!(
            tab_ids(&state),
            after_new,
            "selection must not reorder tabs"
        );

        let position = after_new
            .iter()
            .position(|id| id == &first_tab)
            .unwrap_or_else(|| panic!("tab position"));
        apply_action(
            &mut state,
            &json!({"type": "close_session_tab", "session": first_tab}),
        )
        .unwrap_or_else(|_| panic!("close tab"));
        assert!(!tab_ids(&state).contains(&first_tab));
        apply_action(
            &mut state,
            &json!({"type": "select_session", "session": first_tab, "position": position}),
        )
        .unwrap_or_else(|_| panic!("reopen at position"));
        let restored = tab_ids(&state);
        assert_eq!(restored.first(), Some(&first_tab));
        assert_eq!(restored.len(), after_new.len());
        assert!(tab_ids(&state).contains(&created_id));

        let refused = apply_action(
            &mut state,
            &json!({"type": "select_session", "session": first_tab, "position": "left"}),
        );
        assert!(refused.is_err(), "non-numeric position must be refused");
    }

    #[test]
    fn deterministic_scenarios_have_expected_shapes() {
        for name in [
            "empty",
            "showcase",
            "rich",
            "permission",
            "streaming",
            "long",
            "error",
        ] {
            let value = scenario_value(name).unwrap_or_else(|| panic!("known scenario"));
            assert!(value.get("session").is_some(), "{name} session");
            assert!(value.get("transcript").is_some(), "{name} transcript");
        }
        assert!(scenario_value("missing").is_none());
        let permission = scenario_value("permission").unwrap_or_else(|| panic!("permission"));
        assert_eq!(permission["status"], "permission");
        let long = scenario_value("long").unwrap_or_else(|| panic!("long"));
        assert!(
            long["transcript"]
                .as_array()
                .is_some_and(|items| items.len() >= 96)
        );
    }
}
