// SPDX-License-Identifier: MIT OR Apache-2.0
//! Per-TUI selected-session store inside a workspace.
//!
//! The file is runtime state under `.automata/state/`, which the workspace
//! bootstrap already gitignores. One record per TUI instance lets several TUIs
//! on the same workspace share the session list while remembering their own
//! selected session.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Schema version of the view store.
const SCHEMA: u64 = 1;

/// One TUI's selected-session store for one workspace.
#[derive(Debug, Clone)]
pub struct SessionStore {
    path: PathBuf,
    instance: String,
}

impl SessionStore {
    /// Open the store for `workspace` and `instance`.
    #[must_use]
    pub fn open(workspace: &Path, instance: &str) -> Self {
        Self {
            path: workspace
                .join(".automata")
                .join("state")
                .join("tui-sessions.json"),
            instance: instance.to_owned(),
        }
    }

    /// Read this instance's stored session id, if the file is valid.
    #[must_use]
    pub fn load(&self) -> Option<String> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        value
            .get("views")
            .and_then(|views| views.get(&self.instance))
            .and_then(|view| view.get("session"))
            .and_then(Value::as_str)
            .filter(|session| !session.is_empty())
            .map(str::to_owned)
    }

    /// Store `session` for this instance without disturbing other instances.
    ///
    /// # Errors
    ///
    /// Returns the filesystem or encoding error that prevented the write.
    pub fn save(&self, session: &str) -> Result<(), String> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| String::from("session store has no parent directory"))?;
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
        let lock_path = self.path.with_extension("json.lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|error| format!("cannot open {}: {error}", lock_path.display()))?;
        lock.lock()
            .map_err(|error| format!("cannot lock {}: {error}", lock_path.display()))?;
        let mut views = self.read_views();
        views.insert(
            self.instance.clone(),
            json!({
                "session": session,
                "updated_at": now_ms(),
            }),
        );
        let value = json!({"schema": SCHEMA, "views": views});
        let text = serde_json::to_string_pretty(&value)
            .map_err(|error| format!("cannot encode the session store: {error}"))?;
        let temporary = self
            .path
            .with_extension(format!("json.tmp-{}", std::process::id()));
        {
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temporary)
                .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
            file.write_all(text.as_bytes())
                .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&temporary, &self.path)
            .map_err(|error| format!("cannot publish {}: {error}", self.path.display()))?;
        Ok(())
    }

    fn read_views(&self) -> serde_json::Map<String, Value> {
        let Ok(mut file) = File::open(&self.path) else {
            return serde_json::Map::new();
        };
        let mut text = String::new();
        if file.read_to_string(&mut text).is_err() {
            return serde_json::Map::new();
        }
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            return serde_json::Map::new();
        };
        if value.get("schema").and_then(Value::as_u64) != Some(SCHEMA) {
            return serde_json::Map::new();
        }
        value
            .get("views")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }
}

/// A stable instance key for this TUI process.
///
/// Explicit `--instance` / `AUTOMATA_TUI_INSTANCE` wins. Otherwise the terminal
/// means a TUI restarted in the same pane resumes its view, while two panes get
/// distinct keys.
#[must_use]
pub fn instance_key(explicit: Option<&str>) -> String {
    if let Some(explicit) = explicit.map(str::trim).filter(|value| !value.is_empty()) {
        return sanitize(explicit);
    }
    if let Some(value) = std::env::var_os("AUTOMATA_TUI_INSTANCE")
        .and_then(|value| value.into_string().ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        return sanitize(&value);
    }
    if std::io::IsTerminal::is_terminal(&std::io::stdin())
        && let Ok(link) = std::fs::read_link("/proc/self/fd/0")
        && let Some(name) = link.file_name().and_then(|name| name.to_str())
        && !name.is_empty()
    {
        return sanitize(&format!("tty-{name}"));
    }
    for (name, prefix) in [
        ("TMUX_PANE", "tmux"),
        ("WT_SESSION", "wt"),
        ("TERM_SESSION_ID", "term"),
        ("KITTY_WINDOW_ID", "kitty"),
    ] {
        if let Some(value) = std::env::var_os(name)
            .and_then(|value| value.into_string().ok())
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        {
            return sanitize(&format!("{prefix}-{value}"));
        }
    }
    String::from("default")
}

fn sanitize(value: &str) -> String {
    let mut out = String::with_capacity(value.len().min(64));
    for ch in value.chars() {
        if out.len() >= 64 {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        String::from("default")
    } else {
        trimmed
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::{SessionStore, instance_key};
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let directory = std::path::PathBuf::from("/tmp/opencode").join(format!(
            "automata-tui-session-store-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        std::fs::create_dir_all(&directory).unwrap_or_else(|_| panic!("scratch directory"));
        directory
    }

    #[test]
    fn instances_keep_their_own_selected_session() {
        let workspace = scratch("instances");
        SessionStore::open(&workspace, "one")
            .save("sess_one")
            .unwrap_or_else(|_| panic!("one"));
        SessionStore::open(&workspace, "two")
            .save("sess_two")
            .unwrap_or_else(|_| panic!("two"));
        assert_eq!(
            SessionStore::open(&workspace, "one").load().as_deref(),
            Some("sess_one")
        );
        assert_eq!(
            SessionStore::open(&workspace, "two").load().as_deref(),
            Some("sess_two")
        );
        let text = std::fs::read_to_string(workspace.join(".automata/state/tui-sessions.json"))
            .unwrap_or_else(|_| panic!("store file"));
        assert!(text.contains("sess_one") && text.contains("sess_two"));
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn concurrent_writers_keep_every_record() {
        let workspace = scratch("concurrent");
        std::thread::scope(|scope| {
            for index in 0..8 {
                let workspace = workspace.clone();
                scope.spawn(move || {
                    SessionStore::open(&workspace, &format!("client-{index}"))
                        .save(&format!("sess_{index}"))
                        .unwrap_or_else(|_| panic!("save"));
                });
            }
        });
        for index in 0..8 {
            assert_eq!(
                SessionStore::open(&workspace, &format!("client-{index}"))
                    .load()
                    .as_deref(),
                Some(format!("sess_{index}").as_str())
            );
        }
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn a_malformed_store_is_ignored_and_replaced() {
        let workspace = scratch("malformed");
        let path = workspace.join(".automata/state/tui-sessions.json");
        std::fs::create_dir_all(path.parent().unwrap_or_else(|| panic!("parent")))
            .unwrap_or_else(|_| panic!("state dir"));
        std::fs::write(&path, "{not json").unwrap_or_else(|_| panic!("malformed file"));
        assert_eq!(SessionStore::open(&workspace, "one").load(), None);
        SessionStore::open(&workspace, "one")
            .save("sess_fresh")
            .unwrap_or_else(|_| panic!("replace"));
        assert_eq!(
            SessionStore::open(&workspace, "one").load().as_deref(),
            Some("sess_fresh")
        );
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn an_explicit_instance_name_is_sanitized() {
        assert_eq!(instance_key(Some("work pane/1")), "work-pane-1");
    }
}
