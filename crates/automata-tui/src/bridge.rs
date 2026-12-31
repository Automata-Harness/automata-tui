//! Line-delimited JSON automation bridge for the TUI.
//!
//! `automata-tui --bridge` reads one JSON request per line on stdin and writes
//! one JSON response per line on stdout. It drives the same renderer and
//! backend action contract as the interactive TUI, giving automation a
//! semantic frame surface (open/snapshot/act/close) without raw escape bytes.

use std::io::{BufRead, Write};

use crate::{BackendClient, render_snapshot_themed, style_theme};
use serde_json::{Value, json};

struct SessionState {
    client: BackendClient,
    width: usize,
    height: usize,
    style: String,
    theme: String,
    modal: Option<String>,
}

/// Run the TUI automation bridge until EOF or `close`.
///
/// # Errors
///
/// Returns a message when stdin/stdout IO fails.
pub fn run() -> Result<(), String> {
    let stdin = std::io::stdin();
    let mut state: Option<SessionState> = None;
    for line in stdin.lock().lines() {
        let line = line.map_err(|error| error.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(error) => {
                print(&json!({"error": format!("invalid JSON: {error}")}))?;
                continue;
            }
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "open" => match open(&params) {
                Ok((session, response)) => {
                    state = Some(session);
                    Ok(response)
                }
                Err(error) => Err(error),
            },
            "snapshot" => state.as_ref().map_or_else(
                || Err(String::from("open a backend first")),
                |session| snapshot(session, &params),
            ),
            "act" => state.as_mut().map_or_else(
                || Err(String::from("open a backend first")),
                |session| act(session, &params),
            ),
            "close" => {
                print(&json!({"id": id, "result": {"ok": true}}))?;
                break;
            }
            other => Err(format!("unknown method `{other}`")),
        };
        match result {
            Ok(value) => print(&json!({"id": id, "result": value}))?,
            Err(error) => print(&json!({"id": id, "error": error}))?,
        }
    }
    Ok(())
}

fn print(value: &Value) -> Result<(), String> {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{value}").map_err(|error| error.to_string())?;
    stdout.flush().map_err(|error| error.to_string())
}

fn open(params: &Value) -> Result<(SessionState, Value), String> {
    let client = if let Some(backend) = params.get("backend").and_then(Value::as_str) {
        BackendClient::parse(backend)
            .map_err(|error| error.to_string())?
            .with_surface("tui")
    } else {
        automata_ui::server::ensure_backend(&automata_ui::server::BackendOptions {
            backend: None,
            port: params
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|value| u16::try_from(value).ok()),
            workspace: params
                .get("workspace")
                .and_then(Value::as_str)
                .map(std::path::PathBuf::from),
            state_dir: params
                .get("state_dir")
                .and_then(Value::as_str)
                .map(std::path::PathBuf::from),
            no_start: params
                .get("no_start")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            daemon_binary: None,
        })?
        .with_surface("tui")
    };
    let state = client.state().map_err(|error| error.to_string())?;
    let session = SessionState {
        client,
        width: params
            .get("width")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(120),
        height: params
            .get("height")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(36),
        style: params
            .get("style")
            .and_then(Value::as_str)
            .unwrap_or("pulse")
            .to_owned(),
        theme: params.get("theme").and_then(Value::as_str).map_or_else(
            || {
                state.get("theme").and_then(Value::as_str).map_or_else(
                    || {
                        style_theme(
                            params
                                .get("style")
                                .and_then(Value::as_str)
                                .unwrap_or("pulse"),
                        )
                        .to_owned()
                    },
                    str::to_owned,
                )
            },
            str::to_owned,
        ),
        modal: params
            .get("modal")
            .and_then(Value::as_str)
            .map(str::to_owned),
    };
    let text = render_snapshot_themed(
        &state,
        session.width,
        session.height,
        &session.style,
        &session.theme,
        session.modal.as_deref(),
    )
    .as_text();
    let response = json!({
        "ok": true,
        "session": state.get("session").and_then(|s| s.get("id")).cloned().unwrap_or(Value::Null),
        "status": state.get("status").cloned().unwrap_or(Value::Null),
        "text": text,
    });
    Ok((session, response))
}

fn snapshot(session: &SessionState, params: &Value) -> Result<Value, String> {
    let state = session.client.state().map_err(|error| error.to_string())?;
    let modal = params
        .get("modal")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| session.modal.clone());
    let theme = params
        .get("theme")
        .and_then(Value::as_str)
        .unwrap_or(&session.theme);
    let text = render_snapshot_themed(
        &state,
        session.width,
        session.height,
        &session.style,
        theme,
        modal.as_deref(),
    )
    .as_text();
    Ok(json!({
        "ok": true,
        "status": state.get("status").cloned().unwrap_or(Value::Null),
        "session": state.get("session").and_then(|s| s.get("id")).cloned().unwrap_or(Value::Null),
        "text": text,
    }))
}

fn act(session: &SessionState, params: &Value) -> Result<Value, String> {
    let action = params.get("action").ok_or("`action` is required")?;
    let _ = session
        .client
        .action(action)
        .map_err(|error| error.to_string())?;
    snapshot(session, &json!({}))
}
