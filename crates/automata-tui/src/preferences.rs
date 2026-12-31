//! Persistent user preferences for the Automata TUI.
//!
//! Theme, skin and transparent-background choices are visual preferences of the
//! person running the TUI, not policy settings of a workspace. They live in a
//! dedicated file under the XDG config directory:
//!
//! ```text
//! $XDG_CONFIG_HOME/automata/tui/preferences.toml
//! ```
//!
//! The `tui/` subdirectory is deliberate: the automata-config layer resolver
//! reads every top-level `*.toml` in `$XDG_CONFIG_HOME/automata` as a settings
//! document and refuses unknown keys, so a top-level preferences file would
//! collide with that contract. This module owns its file and never reads or
//! writes a config layer.
//!
//! Loading is fail-soft: an absent file means defaults, and a malformed or
//! unsupported file is reported to the caller instead of aborting the TUI.
//! Saving is atomic: the new bytes go to a sibling temporary file, are flushed
//! and are renamed over the target.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

/// The preferences schema version this build reads and writes.
pub const SCHEMA_VERSION: u32 = 1;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// User appearance preferences persisted between TUI runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    /// Schema version, always written as 1.
    #[serde(default = "default_schema")]
    pub schema: u32,
    /// Selected theme name, when one has been committed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// Selected skin/style name, when one has been committed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// Whether the canvas renders without the theme background.
    #[serde(default)]
    pub transparent_background: bool,
    /// Whether releasing a mouse drag copies the selected text immediately.
    #[serde(default = "default_true")]
    pub copy_on_select: bool,
    /// Optional display currency code for token spend and prices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
}

const fn default_true() -> bool {
    true
}

const fn default_schema() -> u32 {
    SCHEMA_VERSION
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            schema: SCHEMA_VERSION,
            theme: None,
            style: None,
            transparent_background: false,
            copy_on_select: true,
            currency: None,
        }
    }
}

/// The preferences file path under a config root directory.
#[must_use]
pub fn path_in_config_root(config_root: &Path) -> PathBuf {
    config_root
        .join("automata")
        .join("tui")
        .join("preferences.toml")
}

/// The default preferences path from the environment, when a home is known.
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(path_in_config_root(&root))
}

impl Preferences {
    fn validate(&self) -> Result<(), String> {
        if self.schema != SCHEMA_VERSION {
            return Err(format!(
                "unsupported preferences schema {} (expected {SCHEMA_VERSION})",
                self.schema
            ));
        }
        for (name, value) in [
            ("theme", &self.theme),
            ("style", &self.style),
            ("currency", &self.currency),
        ] {
            if let Some(value) = value
                && value.trim().is_empty()
            {
                return Err(format!("preferences `{name}` must not be empty"));
            }
        }
        Ok(())
    }

    /// Load preferences from `path`.
    ///
    /// Returns `Ok(None)` when the file does not exist, and `Err` when it
    /// exists but cannot be read, parsed or validated.
    ///
    /// # Errors
    /// Returns a message naming the path and the parse or validation problem.
    pub fn load(path: &Path) -> Result<Option<Self>, String> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let preferences: Self =
            toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        preferences
            .validate()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(Some(preferences))
    }

    /// Atomically save these preferences to `path`.
    ///
    /// # Errors
    /// Returns a message naming the path when validation, directory creation,
    /// writing, flushing or the rename fails.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let parent = path
            .parent()
            .ok_or_else(|| format!("{}: preferences path has no parent", path.display()))?;
        fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
        let text =
            toml::to_string_pretty(self).map_err(|error| format!("{}: {error}", path.display()))?;
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("preferences.toml");
        let temporary = parent.join(format!(
            ".{file_name}.tmp-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| -> Result<(), String> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .map_err(|error| format!("{}: {error}", temporary.display()))?;
            file.write_all(text.as_bytes())
                .map_err(|error| format!("{}: {error}", temporary.display()))?;
            file.sync_all()
                .map_err(|error| format!("{}: {error}", temporary.display()))?;
            fs::rename(&temporary, path).map_err(|error| format!("{}: {error}", path.display()))?;
            Ok(())
        })();
        if let Err(error) = result {
            if let Err(cleanup) = fs::remove_file(&temporary)
                && cleanup.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!(
                    "{error}; removing {}: {cleanup}",
                    temporary.display()
                ));
            }
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Preferences, SCHEMA_VERSION, path_in_config_root};
    use std::fs;
    use std::path::{Path, PathBuf};

    fn temp_dir(label: &str) -> PathBuf {
        let dir = PathBuf::from("/tmp/opencode").join(format!(
            "automata-tui-preferences-{label}-{}-{}",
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
    fn path_lives_under_the_tui_subdirectory() {
        let path = path_in_config_root(Path::new("/home/u/.config"));
        assert_eq!(
            path,
            PathBuf::from("/home/u/.config/automata/tui/preferences.toml")
        );
    }

    #[test]
    fn missing_file_loads_as_none() {
        let dir = temp_dir("missing");
        let path = dir.join("preferences.toml");
        assert_eq!(
            Preferences::load(&path).unwrap_or_else(|_| panic!("missing is not an error")),
            None
        );
        cleanup(&dir);
    }

    #[test]
    fn save_then_load_round_trips_all_fields() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("nested").join("preferences.toml");
        let preferences = Preferences {
            theme: Some(String::from("paper-editorial")),
            style: Some(String::from("folio")),
            transparent_background: true,
            currency: Some(String::from("EUR")),
            ..Preferences::default()
        };
        preferences
            .save(&path)
            .unwrap_or_else(|_| panic!("save preferences"));
        let loaded = Preferences::load(&path).unwrap_or_else(|_| panic!("load preferences"));
        assert_eq!(loaded, Some(preferences.clone()));
        let text = fs::read_to_string(&path).unwrap_or_else(|_| panic!("read preferences file"));
        assert!(text.contains("schema = 1"), "schema written: {text}");
        assert!(
            text.contains("theme = \"paper-editorial\""),
            "theme written: {text}"
        );
        assert!(text.contains("style = \"folio\""), "style written: {text}");
        assert!(
            text.contains("transparent_background = true"),
            "transparency written: {text}"
        );
        assert!(
            text.contains("currency = \"EUR\""),
            "currency written: {text}"
        );
        preferences
            .save(&path)
            .unwrap_or_else(|_| panic!("overwrite preferences"));
        let entries: Vec<_> = fs::read_dir(path.parent().unwrap_or_else(|| panic!("parent")))
            .unwrap_or_else(|_| panic!("list temp parent"))
            .map(|entry| entry.unwrap_or_else(|_| panic!("entry")).file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("preferences.toml")]);
        cleanup(&dir);
    }

    #[test]
    fn invalid_preferences_are_reported_not_panicked() {
        let dir = temp_dir("invalid");
        let path = dir.join("preferences.toml");
        fs::write(&path, "theme = \"ayu-slate\"\nunknown = true\n")
            .unwrap_or_else(|_| panic!("write bad file"));
        let error = Preferences::load(&path)
            .err()
            .unwrap_or_else(|| panic!("unknown field must fail"));
        assert!(error.contains("unknown field"), "error: {error}");

        fs::write(&path, "schema = 2\ntransparent_background = true\n")
            .unwrap_or_else(|_| panic!("write bad schema"));
        let error = Preferences::load(&path)
            .err()
            .unwrap_or_else(|| panic!("future schema must fail"));
        assert!(
            error.contains("unsupported preferences schema 2"),
            "error: {error}"
        );

        fs::write(&path, "style = \"   \"\n").unwrap_or_else(|_| panic!("write empty style"));
        let error = Preferences::load(&path)
            .err()
            .unwrap_or_else(|| panic!("empty style must fail"));
        assert!(error.contains("must not be empty"), "error: {error}");
        cleanup(&dir);
    }

    #[test]
    fn defaults_for_a_new_preferences_value_are_stable() {
        let preferences = Preferences::default();
        assert_eq!(preferences.schema, SCHEMA_VERSION);
        assert_eq!(preferences.theme, None);
        assert_eq!(preferences.style, None);
        assert!(!preferences.transparent_background);
        assert_eq!(preferences.currency, None);
        let text =
            toml::to_string_pretty(&preferences).unwrap_or_else(|_| panic!("serialize defaults"));
        assert!(!text.contains("theme ="), "unset theme omitted: {text}");
        assert!(!text.contains("style ="), "unset style omitted: {text}");
        assert!(
            !text.contains("currency ="),
            "unset currency omitted: {text}"
        );
    }
}
