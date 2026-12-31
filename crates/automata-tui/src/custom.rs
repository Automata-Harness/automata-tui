//! Custom styles, theme-colour overrides and plugin control projection.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use automata_ui::document::UiDocument;
use automata_ui::{SyntaxStyle, SyntaxTokens, Theme, ThemeCatalog, Tokens};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::options::{CopyOnSelect, Transparency};
use crate::preferences::Preferences;
use crate::style::{StyleCatalog, StyleSpec};

/// Theme file entry with base theme and colour overrides.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeSpec {
    name: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    dark: Option<bool>,
    #[serde(default)]
    base: Option<String>,
    #[serde(default)]
    tokens: BTreeMap<String, String>,
    #[serde(default)]
    syntax: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    syntax_styles: BTreeMap<String, SyntaxStyle>,
    #[serde(default)]
    base16: BTreeMap<String, String>,
}

/// Presentation order for session tabs. Only the rendered order changes; the
/// canonical open-session order in daemon state is never mutated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionTabOrder {
    /// Canonical open-session order.
    #[default]
    Canonical,
    /// Reverse of the canonical order.
    Reverse,
    /// Attention-needed sessions first, then canonical order.
    StatusFirst,
}

/// Overflow selection policy for session tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionTabSelection {
    /// Keep the visible window stable and scroll only when the active tab
    /// leaves it (minimal scrolling).
    #[default]
    Preserve,
    /// Keep the active tab centered in the visible window.
    Center,
}

/// Rich hover card configuration for session tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverCardSpec {
    /// Whether hovering a session tab renders the card.
    pub enabled: bool,
    /// Maximum card width including borders, clamped to 24..=80.
    pub max_width: usize,
    /// Closed set of metadata rows shown below the full title.
    pub fields: Vec<String>,
}

impl Default for HoverCardSpec {
    fn default() -> Self {
        Self {
            enabled: true,
            max_width: 60,
            fields: vec![
                String::from("id"),
                String::from("status"),
                String::from("workspace"),
                String::from("branch"),
                String::from("model"),
                String::from("agent"),
                String::from("cells"),
                String::from("context"),
            ],
        }
    }
}

/// Plugin-controlled session-tab presentation policy. Defaults preserve the
/// compact built-in strip; a plugin document may tune fixed width, title
/// template, presentation order and hover-card fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTabsSpec {
    /// Fixed tab cell width, clamped to 12..=32.
    pub width: usize,
    /// Gap between fixed cells, clamped to 0..=2.
    pub gap: usize,
    /// Prefix the one-based tab index.
    pub show_index: bool,
    /// Prefix a semantic status glyph.
    pub show_status: bool,
    /// Tab label template using {index}, {status} and required {title}.
    pub title_template: String,
    /// Presentation order (never changes daemon state).
    pub order: SessionTabOrder,
    /// Overflow selection policy (preserve the window or center the active tab).
    pub selection: SessionTabSelection,
    /// Hover card policy.
    pub hover_card: HoverCardSpec,
}

impl Default for SessionTabsSpec {
    fn default() -> Self {
        Self {
            width: 22,
            gap: 1,
            show_index: false,
            show_status: false,
            title_template: String::from("{title}"),
            order: SessionTabOrder::Canonical,
            selection: SessionTabSelection::Preserve,
            hover_card: HoverCardSpec::default(),
        }
    }
}

pub(crate) const HOVER_CARD_FIELDS: [&str; 8] = [
    "id",
    "status",
    "workspace",
    "branch",
    "model",
    "agent",
    "cells",
    "context",
];

/// Current boolean value used when a JSON field is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CurrentBool {
    True,
    False,
}

impl CurrentBool {
    const fn is_true(self) -> bool {
        matches!(self, Self::True)
    }
}

impl From<bool> for CurrentBool {
    fn from(value: bool) -> Self {
        if value { Self::True } else { Self::False }
    }
}

fn session_tabs_bool(
    object: &serde_json::Map<String, Value>,
    key: &str,
    current: CurrentBool,
) -> Result<bool, String> {
    object.get(key).map_or_else(
        || Ok(current.is_true()),
        |value| {
            value
                .as_bool()
                .ok_or_else(|| format!("session_tabs '{key}' must be a boolean"))
        },
    )
}

fn session_tabs_usize(
    object: &serde_json::Map<String, Value>,
    key: &str,
    current: usize,
    min: usize,
    max: usize,
) -> Result<usize, String> {
    match object.get(key) {
        None => Ok(current),
        Some(value) => {
            let number = value
                .as_u64()
                .ok_or_else(|| format!("session_tabs '{key}' must be a non-negative integer"))?;
            // Values wider than usize clamp to the configured maximum.
            Ok(usize::try_from(number).unwrap_or(max).clamp(min, max))
        }
    }
}

fn validate_title_template(template: &str) -> Result<(), String> {
    if template.len() > 64 || template.chars().any(char::is_control) {
        return Err(String::from(
            "session_tabs 'title_template' must be at most 64 printable characters",
        ));
    }
    let mut rest = template;
    let mut has_title = false;
    while let Some(open) = rest.find('{') {
        rest = &rest[open + 1..];
        let close = rest
            .find('}')
            .ok_or_else(|| String::from("session_tabs 'title_template' has an unclosed token"))?;
        let token = &rest[..close];
        match token {
            "title" => has_title = true,
            "index" | "status" => {}
            other => {
                return Err(format!(
                    "session_tabs 'title_template' has unknown token {{{other}}}"
                ));
            }
        }
        rest = &rest[close + 1..];
    }
    if rest.contains('}') {
        return Err(String::from(
            "session_tabs 'title_template' has an unmatched closing brace",
        ));
    }
    if !has_title {
        return Err(String::from(
            "session_tabs 'title_template' must include {title}",
        ));
    }
    Ok(())
}

fn parse_hover_card(value: &Value, current: &HoverCardSpec) -> Result<HoverCardSpec, String> {
    if let Some(enabled) = value.as_bool() {
        return Ok(HoverCardSpec {
            enabled,
            ..current.clone()
        });
    }
    let object = value
        .as_object()
        .ok_or_else(|| String::from("session_tabs 'hover_card' must be a boolean or object"))?;
    for key in object.keys() {
        if !matches!(key.as_str(), "enabled" | "max_width" | "fields") {
            return Err(format!("unknown session_tabs hover_card field '{key}'"));
        }
    }
    let enabled = session_tabs_bool(object, "enabled", CurrentBool::from(current.enabled))?;
    let max_width = session_tabs_usize(object, "max_width", current.max_width, 24, 80)?;
    let fields = match object.get("fields") {
        None => current.fields.clone(),
        Some(value) => {
            let items = value
                .as_array()
                .ok_or_else(|| String::from("session_tabs hover_card 'fields' must be an array"))?;
            if items.is_empty() {
                return Err(String::from(
                    "session_tabs hover_card 'fields' must not be empty",
                ));
            }
            let mut fields = Vec::new();
            for item in items {
                let field = item.as_str().ok_or_else(|| {
                    String::from("session_tabs hover_card fields must be strings")
                })?;
                if !HOVER_CARD_FIELDS.contains(&field) {
                    return Err(format!("unknown session_tabs hover_card field '{field}'"));
                }
                if fields.iter().any(|existing| existing == field) {
                    return Err(format!("duplicate session_tabs hover_card field '{field}'"));
                }
                fields.push(field.to_owned());
            }
            fields
        }
    };
    Ok(HoverCardSpec {
        enabled,
        max_width,
        fields,
    })
}

/// Validate and clamp a plugin `session_tabs` policy document.
fn parse_session_tabs(value: &Value) -> Result<SessionTabsSpec, String> {
    let object = value
        .as_object()
        .ok_or_else(|| String::from("plugin control 'session_tabs' must be an object"))?;
    for key in object.keys() {
        if !matches!(
            key.as_str(),
            "width"
                | "gap"
                | "show_index"
                | "show_status"
                | "title_template"
                | "order"
                | "selection"
                | "hover_card"
        ) {
            return Err(format!("unknown session_tabs field '{key}'"));
        }
    }
    let defaults = SessionTabsSpec::default();
    let width = session_tabs_usize(object, "width", defaults.width, 12, 32)?;
    let gap = session_tabs_usize(object, "gap", defaults.gap, 0, 2)?;
    let show_index =
        session_tabs_bool(object, "show_index", CurrentBool::from(defaults.show_index))?;
    let show_status = session_tabs_bool(
        object,
        "show_status",
        CurrentBool::from(defaults.show_status),
    )?;
    let title_template = match object.get("title_template") {
        None => defaults.title_template,
        Some(value) => value
            .as_str()
            .ok_or_else(|| String::from("session_tabs 'title_template' must be a string"))?
            .to_owned(),
    };
    validate_title_template(&title_template)?;
    let order = match object.get("order") {
        None => defaults.order,
        Some(value) => match value.as_str() {
            Some("canonical") => SessionTabOrder::Canonical,
            Some("reverse") => SessionTabOrder::Reverse,
            Some("status-first") => SessionTabOrder::StatusFirst,
            _ => {
                return Err(String::from(
                    "session_tabs 'order' must be canonical, reverse or status-first",
                ));
            }
        },
    };
    let selection = match object.get("selection") {
        None => defaults.selection,
        Some(value) => match value.as_str() {
            Some("preserve") => SessionTabSelection::Preserve,
            Some("center") => SessionTabSelection::Center,
            _ => {
                return Err(String::from(
                    "session_tabs 'selection' must be preserve or center",
                ));
            }
        },
    };
    let hover_card = match object.get("hover_card") {
        None => defaults.hover_card,
        Some(value) => parse_hover_card(value, &defaults.hover_card)?,
    };
    Ok(SessionTabsSpec {
        width,
        gap,
        show_index,
        show_status,
        title_template,
        order,
        selection,
        hover_card,
    })
}

/// The active TUI customisation catalogs.
#[derive(Debug, Clone)]
pub struct UiCatalogs {
    /// Available layout styles.
    pub styles: StyleCatalog,
    /// Built-in plus custom theme colours.
    pub themes: ThemeCatalog,
    /// Plugin-provided ergonomic hints.
    pub plugin_hints: Vec<String>,
    /// Plugin label for status/help surfaces.
    pub plugin_label: Option<String>,
    /// Plugin-suggested default layout style (applied when user did not pass one).
    pub default_style: Option<String>,
    /// Plugin-suggested default theme (applied when user did not pass one).
    pub default_theme: Option<String>,
    /// Style names exposed by the latest plugin control (built-in presets by default).
    pub control_styles: Vec<String>,
    /// Theme names exposed by the latest plugin control (built-in presets by default).
    pub control_themes: Vec<String>,
    /// Plugin-controlled session-tab presentation policy.
    pub session_tabs: SessionTabsSpec,
    /// Validated plugin region overlay document, when one was supplied.
    pub region_overlay: Option<UiDocument>,
    locked_styles: Vec<String>,
    locked_themes: Vec<String>,
    /// Explicit style file source for reloads.
    style_file: Option<PathBuf>,
    /// Explicit theme file source for reloads.
    theme_file: Option<PathBuf>,
    /// User skin directories discovered at startup.
    skin_dirs: Vec<PathBuf>,
    /// Last accepted plugin control document, reapplied on reload.
    applied_control: Option<Value>,
    /// Persistent appearance preferences file, when a config root exists.
    preferences_path: Option<PathBuf>,
}

impl Default for UiCatalogs {
    fn default() -> Self {
        Self::bundled()
    }
}

/// Built-in preset style names shown when no plugin control document is present.
#[must_use]
pub fn preset_style_names() -> Vec<String> {
    crate::style::bundled_skins()
        .into_iter()
        .map(|style| style.name)
        .collect()
}

/// Built-in preset theme names shown when no plugin control document is present.
#[must_use]
pub fn preset_theme_names() -> Vec<String> {
    ThemeCatalog::bundled()
        .themes()
        .iter()
        .map(|theme| theme.name.clone())
        .collect()
}

fn validate_control_defaults(
    object: &serde_json::Map<String, Value>,
    offered_style_names: &[String],
    themes: &ThemeCatalog,
) -> Result<(), String> {
    match object.get("default_style") {
        Some(Value::String(name)) => {
            if !offered_style_names.iter().any(|item| item == name) {
                return Err(format!("plugin default style '{name}' is not defined"));
            }
        }
        Some(Value::Null) | None => {}
        Some(_) => {
            return Err(String::from(
                "plugin control 'default_style' must be a string",
            ));
        }
    }
    match object.get("default_theme") {
        Some(Value::String(name)) => {
            if themes.get(name).is_err() {
                return Err(format!("plugin default theme '{name}' is not defined"));
            }
        }
        Some(Value::Null) | None => {}
        Some(_) => {
            return Err(String::from(
                "plugin control 'default_theme' must be a string",
            ));
        }
    }
    Ok(())
}

impl UiCatalogs {
    /// Built-in catalogs.
    #[must_use]
    pub fn bundled() -> Self {
        let mut catalogs = Self {
            styles: StyleCatalog::bundled(),
            themes: ThemeCatalog::bundled(),
            plugin_hints: Vec::new(),
            plugin_label: None,
            default_style: Some(String::from("pulse")),
            default_theme: Some(String::from("signal")),
            control_styles: preset_style_names(),
            control_themes: preset_theme_names(),
            session_tabs: SessionTabsSpec::default(),
            region_overlay: None,
            locked_styles: Vec::new(),
            locked_themes: Vec::new(),
            style_file: None,
            theme_file: None,
            skin_dirs: Vec::new(),
            applied_control: None,
            preferences_path: None,
        };
        if let Ok(doc) = serde_json::from_str::<Value>(include_str!("bundled_skins.json")) {
            let mut extra = Vec::new();
            if let Some(themes) = doc.get("themes").and_then(Value::as_array) {
                for item in themes {
                    if let Ok(theme) = build_theme(&catalogs.themes, item) {
                        extra.push(theme);
                    }
                }
            }
            if let Ok(themes) = catalogs.themes.clone().with_extra(extra) {
                catalogs.themes = themes;
            }
            catalogs.control_themes = catalogs
                .themes
                .themes()
                .iter()
                .map(|theme| theme.name.clone())
                .collect();
        }
        catalogs
    }

    /// Load optional style and theme files on top of the bundled catalogs.
    ///
    /// # Errors
    /// Returns a validation message for any unreadable or malformed file.
    pub fn load_files(
        style_file: Option<&Path>,
        theme_file: Option<&Path>,
    ) -> Result<Self, String> {
        let mut catalogs = Self::bundled();
        if let Some(path) = style_file {
            let (styles, defined) = StyleCatalog::load_file_with_defined(path)?;
            catalogs.styles = styles;
            catalogs.locked_styles = defined;
        }
        if let Some(path) = theme_file {
            let (themes, defined) = load_theme_file(&catalogs.themes, path)?;
            catalogs.themes = themes;
            catalogs.locked_themes = defined;
        }
        Ok(catalogs)
    }

    /// Resolve a style definition, falling back to Loom.
    #[must_use]
    pub fn resolve_style(&self, name: &str) -> StyleSpec {
        self.styles
            .get(name)
            .cloned()
            .unwrap_or_else(|| StyleSpec::builtin("pulse").unwrap_or_default())
    }

    /// Resolve a theme, falling back to the catalog default.
    #[must_use]
    pub fn resolve_theme(&self, name: &str) -> Theme {
        self.themes.get(name).cloned().unwrap_or_else(|_| {
            self.themes
                .get(self.themes.default_name())
                .cloned()
                .unwrap_or_else(|_| {
                    ThemeCatalog::bundled()
                        .get("signal")
                        .cloned()
                        .unwrap_or_else(|_| unreachable!())
                })
        })
    }

    /// Apply a plugin control document, validating every entry before commit.
    ///
    /// Accepted shape: a JSON object with `version`, `label`, `styles`,
    /// `themes` and `key_hints` fields. Invalid entries reject the whole
    /// document and leave the previous catalogs active.
    ///
    /// # Errors
    /// Returns a message naming the invalid style, theme token or field.
    pub fn apply_plugin_control(&mut self, control: &Value) -> Result<(), String> {
        let Some(object) = control.as_object() else {
            return Err(String::from("plugin control must be a JSON object"));
        };
        if let Some(version) = object.get("version").and_then(Value::as_u64)
            && version != 1
            && version != 2
        {
            return Err(format!("unsupported plugin control version {version}"));
        }
        let session_tabs = match object.get("session_tabs") {
            None | Some(Value::Null) => self.session_tabs.clone(),
            Some(value) => parse_session_tabs(value)?,
        };
        let region_overlay = match (object.get("regions"), object.get("ui_document")) {
            (Some(_), Some(_)) => {
                return Err(String::from(
                    "plugin control must supply either regions or ui_document, not both",
                ));
            }
            (Some(Value::Null), _) | (_, Some(Value::Null)) | (None, None) => {
                self.region_overlay.clone()
            }
            (Some(nodes), None) => {
                let overlay = automata_ui::regions::overlay_from_nodes(nodes)
                    .map_err(|error| format!("plugin regions: {error}"))?;
                let _ = automata_ui::regions::merge_overlay(&overlay)
                    .map_err(|error| format!("plugin regions: {error}"))?;
                Some(overlay)
            }
            (None, Some(document)) => {
                let overlay = UiDocument::parse_value(document)
                    .map_err(|error| format!("plugin ui_document: {error}"))?;
                let _ = automata_ui::regions::merge_overlay(&overlay)
                    .map_err(|error| format!("plugin ui_document: {error}"))?;
                Some(overlay)
            }
        };
        let (styles, control_styles, offered_style_names) =
            self.control_styles(object, self.styles.clone(), self.control_styles.clone())?;
        let (themes, control_themes) =
            self.control_themes(object, self.themes.clone(), self.control_themes.clone())?;
        let hints = Self::control_hints(object, self.plugin_hints.clone())?;
        let label = object
            .get("label")
            .and_then(Value::as_str)
            .map(str::to_owned);
        validate_control_defaults(object, &offered_style_names, &themes)?;
        // Pulse is the product default; plugin defaults may be listed for
        // validation but never replace the sidebar-free Pulse layout.
        self.styles = styles;
        self.themes = themes;
        self.plugin_hints = hints;
        self.default_style = Some(String::from("pulse"));
        self.default_theme = Some(String::from("signal"));
        self.control_styles = control_styles;
        self.control_themes = control_themes;
        self.session_tabs = session_tabs;
        self.region_overlay = region_overlay;
        if label.is_some() {
            self.plugin_label = label;
        }
        self.applied_control = Some(control.clone());
        Ok(())
    }

    fn control_styles(
        &self,
        object: &serde_json::Map<String, Value>,
        mut styles: StyleCatalog,
        mut control_styles: Vec<String>,
    ) -> Result<(StyleCatalog, Vec<String>, Vec<String>), String> {
        let mut offered_style_names: Vec<String> =
            styles.names().into_iter().map(str::to_owned).collect();
        if let Some(items) = object.get("styles") {
            let items = items
                .as_array()
                .ok_or_else(|| String::from("plugin control 'styles' must be an array"))?;
            let mut names = Vec::new();
            for item in items {
                let spec: StyleSpec = serde_json::from_value(item.clone())
                    .map_err(|error| format!("plugin style: {error}"))?;
                spec.validate()
                    .map_err(|error| format!("plugin style: {error}"))?;
                offered_style_names.push(spec.name.clone());
                if self.locked_styles.iter().any(|name| name == &spec.name) {
                    return Err(format!(
                        "plugin style '{}' conflicts with a user style definition",
                        spec.name
                    ));
                }
                // Sidebar layouts and retired built-in names are filtered
                // silently so old daemon/plugin versions keep working while
                // genuinely custom styles remain available.
                if spec.sidebar.is_on() || automata_ui::is_retired_style_name(&spec.name) {
                    continue;
                }
                names.push(spec.name.clone());
                styles
                    .insert(spec)
                    .map_err(|error| format!("plugin style: {error}"))?;
            }
            control_styles = names;
        }
        Ok((styles, control_styles, offered_style_names))
    }

    fn control_themes(
        &self,
        object: &serde_json::Map<String, Value>,
        mut themes: ThemeCatalog,
        mut control_themes: Vec<String>,
    ) -> Result<(ThemeCatalog, Vec<String>), String> {
        if let Some(items) = object.get("themes") {
            let items = items
                .as_array()
                .ok_or_else(|| String::from("plugin control 'themes' must be an array"))?;
            if !items.is_empty() {
                let mut extra = Vec::new();
                let mut names = Vec::new();
                for item in items {
                    let built = build_theme(&themes, item)
                        .map_err(|error| format!("plugin theme: {error}"))?;
                    if self.locked_themes.iter().any(|name| name == &built.name) {
                        return Err(format!(
                            "plugin theme '{}' conflicts with a user theme definition",
                            built.name
                        ));
                    }
                    names.push(built.name.clone());
                    extra.push(built);
                }
                themes = themes
                    .with_extra(extra)
                    .map_err(|error| format!("plugin theme: {error}"))?;
                control_themes = names;
            }
        }
        Ok((themes, control_themes))
    }

    fn control_hints(
        object: &serde_json::Map<String, Value>,
        mut hints: Vec<String>,
    ) -> Result<Vec<String>, String> {
        if let Some(items) = object.get("key_hints") {
            let items = items
                .as_array()
                .ok_or_else(|| String::from("plugin control 'key_hints' must be an array"))?;
            hints.clear();
            for item in items {
                let hint = item.as_str().ok_or_else(|| {
                    String::from("plugin control 'key_hints' entries must be strings")
                })?;
                if !hint.trim().is_empty() {
                    hints.push(hint.trim().to_owned());
                }
            }
        }
        Ok(hints)
    }

    /// Record the sources used for skin discovery and reloads.
    pub fn set_sources(
        &mut self,
        style_file: Option<PathBuf>,
        theme_file: Option<PathBuf>,
        skin_dirs: Vec<PathBuf>,
    ) {
        self.style_file = style_file;
        self.theme_file = theme_file;
        self.skin_dirs = skin_dirs;
    }

    /// Record the persistent appearance preferences path.
    pub fn set_preferences_path(&mut self, path: Option<PathBuf>) {
        self.preferences_path = path;
    }

    /// Persist the current committed appearance choices when a path is set.
    ///
    /// # Errors
    /// Returns a message when the preferences file cannot be written.
    pub fn save_preferences(
        &self,
        theme: &str,
        style: &str,
        transparency: Transparency,
        copy_on_select: CopyOnSelect,
        currency: Option<&str>,
    ) -> Result<(), String> {
        let Some(path) = self.preferences_path.as_ref() else {
            return Ok(());
        };
        let preferences = Preferences {
            theme: Some(theme.to_owned()),
            style: Some(style.to_owned()),
            transparent_background: transparency.is_transparent(),
            copy_on_select: copy_on_select.is_enabled(),
            currency: currency
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            ..Preferences::default()
        };
        preferences.save(path)
    }

    /// Reload bundled, explicit and discovered user skins from disk.
    ///
    /// # Errors
    /// Returns a validation or I/O message; on failure the previous catalogs
    /// stay active.
    pub fn reload(&mut self) -> Result<(), String> {
        let mut fresh = Self::bundled();
        fresh.style_file.clone_from(&self.style_file);
        fresh.theme_file.clone_from(&self.theme_file);
        fresh.skin_dirs.clone_from(&self.skin_dirs);
        fresh.preferences_path.clone_from(&self.preferences_path);
        if let Some(path) = self.style_file.clone() {
            let (styles, defined) = StyleCatalog::load_file_with_defined(&path)?;
            fresh.styles = styles;
            fresh.locked_styles = defined;
        }
        if let Some(path) = self.theme_file.clone() {
            let (themes, defined) = load_theme_file(&fresh.themes, &path)?;
            fresh.themes = themes;
            fresh.locked_themes = defined;
        }
        for dir in &self.skin_dirs {
            fresh.load_skin_dir(dir)?;
        }
        if let Some(control) = &self.applied_control {
            fresh
                .apply_plugin_control(control)
                .map_err(|error| format!("plugin control: {error}"))?;
        }
        *self = fresh;
        Ok(())
    }

    /// Load one user skin file (combined skin, style wrapper, theme wrapper or
    /// a Base16 YAML palette).
    ///
    /// # Errors
    /// Returns a message naming the file and the invalid field.
    pub fn load_skin_file(&mut self, path: &Path) -> Result<Vec<String>, String> {
        let text =
            fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(extension.as_str(), "yaml" | "yml")
            && let Some((label, dark, slots)) = parse_base16_yaml(&text)
        {
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("skin");
            let name = format!("base16-{}", slugify(stem));
            let mut style = StyleSpec::builtin("pulse").unwrap_or_default();
            style.name.clone_from(&name);
            style.label.clone_from(&label);
            style.description = format!("Base16 pass-through ({stem})");
            self.styles
                .insert(style)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            self.lock_style(&name);
            let theme_value = serde_json::json!({
                "name": name,
                "label": label,
                "description": "Base16 pass-through palette",
                "dark": dark,
                "base16": slots,
            });
            let theme = build_theme(&self.themes, &theme_value)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            self.insert_theme(theme)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            return Ok(vec![name]);
        }
        let value: Value = if extension == "toml" {
            let parsed: toml::Value =
                toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
            serde_json::to_value(parsed).map_err(|error| format!("{}: {error}", path.display()))?
        } else {
            serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?
        };
        self.load_skin_value(&value)
            .map_err(|error| format!("{}: {error}", path.display()))
    }

    fn lock_style(&mut self, name: &str) {
        if !self.locked_styles.iter().any(|item| item == name) {
            self.locked_styles.push(name.to_owned());
        }
        if !self.control_styles.iter().any(|item| item == name) {
            self.control_styles.push(name.to_owned());
        }
    }

    fn lock_theme(&mut self, name: &str) {
        if !self.locked_themes.iter().any(|item| item == name) {
            self.locked_themes.push(name.to_owned());
        }
        if !self.control_themes.iter().any(|item| item == name) {
            self.control_themes.push(name.to_owned());
        }
    }

    fn insert_theme(&mut self, theme: Theme) -> Result<(), String> {
        let name = theme.name.clone();
        self.themes = self
            .themes
            .clone()
            .with_extra(vec![theme])
            .map_err(|error| error.to_string())?;
        self.lock_theme(&name);
        Ok(())
    }

    fn load_skin_value(&mut self, value: &Value) -> Result<Vec<String>, String> {
        let object = value
            .as_object()
            .ok_or_else(|| String::from("skin file must be a JSON/TOML object"))?;
        let mut names = Vec::new();
        if let (Some(style), Some(theme)) = (object.get("style"), object.get("theme")) {
            if let Some(schema) = object.get("schema").and_then(Value::as_u64)
                && schema != 1
            {
                return Err(format!("unsupported skin schema {schema}"));
            }
            let style: StyleSpec =
                serde_json::from_value(style.clone()).map_err(|error| format!("style: {error}"))?;
            let name = style.name.clone();
            self.styles.insert(style)?;
            self.lock_style(&name);
            let theme = build_theme(&self.themes, theme)?;
            let theme_name = theme.name.clone();
            self.insert_theme(theme)?;
            if theme_name != name {
                self.lock_theme(&theme_name);
            }
            names.push(name);
            return Ok(names);
        }
        if let Some(styles) = object.get("styles") {
            let items: Vec<StyleSpec> = serde_json::from_value(styles.clone())
                .map_err(|error| format!("styles: {error}"))?;
            for style in items {
                let name = style.name.clone();
                self.styles.insert(style)?;
                self.lock_style(&name);
                names.push(name);
            }
        }
        if let Some(themes) = object.get("themes") {
            let items: Vec<Value> = serde_json::from_value(themes.clone())
                .map_err(|error| format!("themes: {error}"))?;
            for item in items {
                let theme = build_theme(&self.themes, &item)?;
                let name = theme.name.clone();
                self.insert_theme(theme)?;
                names.push(name);
            }
        }
        if names.is_empty() {
            if object.contains_key("tokens")
                || object.contains_key("syntax")
                || object.contains_key("base16")
                || object.contains_key("base")
            {
                let theme = build_theme(&self.themes, value)?;
                let name = theme.name.clone();
                self.insert_theme(theme)?;
                names.push(name);
            } else {
                let style: StyleSpec =
                    serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
                let name = style.name.clone();
                self.styles.insert(style)?;
                self.lock_style(&name);
                names.push(name);
            }
        }
        Ok(names)
    }

    /// Load every skin file in a directory in deterministic name order.
    ///
    /// # Errors
    /// Returns a message naming the invalid file.
    pub fn load_skin_dir(&mut self, dir: &Path) -> Result<Vec<String>, String> {
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut paths: Vec<PathBuf> = fs::read_dir(dir)
            .map_err(|error| format!("{}: {error}", dir.display()))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "json" | "toml" | "yaml" | "yml"
                        )
                    })
            })
            .collect();
        paths.sort();
        let mut names = Vec::new();
        for path in paths {
            names.extend(self.load_skin_file(&path)?);
        }
        Ok(names)
    }

    /// Export one skin as a self-contained TOML document that
    /// `load_skin_file` accepts back.
    ///
    /// # Errors
    /// Returns a message when the skin or its theme does not exist.
    pub fn export_skin(&self, name: &str) -> Result<String, String> {
        let style = self
            .styles
            .get(name)
            .cloned()
            .ok_or_else(|| format!("unknown skin '{name}'"))?;
        let theme = self
            .themes
            .get(crate::render::style_theme(name))
            .cloned()
            .map_err(|_| format!("skin '{name}' has no theme"))?;
        let tokens = serde_json::to_value(&theme.tokens)
            .map_err(|error| error.to_string())?
            .as_object()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(key, value)| value.as_str().map(|text| (key, text.to_owned())))
            .collect();
        let syntax = serde_json::to_value(&theme.syntax)
            .map_err(|error| error.to_string())?
            .as_object()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(key, value)| value.as_str().map(|text| (key, text.to_owned())))
            .collect();
        let syntax_styles = theme
            .syntax_styles
            .iter()
            .map(|(role, style)| (role.clone(), style.clone()))
            .collect();
        let file = SkinFile {
            schema: Some(1),
            style,
            theme: ThemeSpec {
                name: theme.name,
                label: Some(theme.label),
                description: Some(theme.description),
                dark: Some(theme.dark),
                base: None,
                tokens,
                syntax,
                syntax_styles,
                base16: BTreeMap::new(),
            },
        };
        toml::to_string_pretty(&file).map_err(|error| error.to_string())
    }
}

impl UiCatalogs {
    /// Write a theme as a user theme TOML in the first discovery directory.
    ///
    /// # Errors
    /// Returns a message when no directory is writable or the theme is invalid.
    pub fn save_theme(&self, theme: &Theme) -> Result<PathBuf, String> {
        let dir = self
            .skin_dirs
            .first()
            .cloned()
            .unwrap_or_else(|| PathBuf::from(".automata/skins"));
        fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        let tokens = serde_json::to_value(&theme.tokens)
            .map_err(|error| error.to_string())?
            .as_object()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(key, value)| value.as_str().map(|text| (key, text.to_owned())))
            .collect();
        let syntax = serde_json::to_value(&theme.syntax)
            .map_err(|error| error.to_string())?
            .as_object()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(key, value)| value.as_str().map(|text| (key, text.to_owned())))
            .collect();
        let spec = ThemeSpec {
            name: theme.name.clone(),
            label: Some(theme.label.clone()),
            description: Some(theme.description.clone()),
            dark: Some(theme.dark),
            base: None,
            tokens,
            syntax,
            syntax_styles: theme.syntax_styles.clone(),
            base16: BTreeMap::new(),
        };
        let text = toml::to_string_pretty(&spec).map_err(|error| error.to_string())?;
        let path = dir.join(format!("{}.toml", slugify(&theme.name)));
        fs::write(&path, text).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(path)
    }
}

/// A combined user skin document: layout style plus palette.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkinFile {
    #[serde(default)]
    schema: Option<u32>,
    style: StyleSpec,
    theme: ThemeSpec,
}

fn slugify(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Parse a Base16 scheme YAML (the tinted-theming flat format).
fn parse_base16_yaml(text: &str) -> Option<(String, bool, BTreeMap<String, String>)> {
    if !text.contains("system:") || !text.contains("palette:") {
        return None;
    }
    let mut label = String::new();
    let mut dark = true;
    let mut slots = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("name:") {
            rest.trim()
                .trim_matches('"')
                .trim_matches('\'')
                .clone_into(&mut label);
        } else if let Some(rest) = line.strip_prefix("variant:") {
            dark = !rest.contains("light");
        } else if let Some((key, rest)) = line.split_once(':') {
            let key = key.trim();
            if key.len() == 6
                && key.starts_with("base")
                && let Some(pos) = rest.find('#')
            {
                let hex = &rest[pos..];
                if hex.len() >= 7 && hex[1..7].chars().all(|ch| ch.is_ascii_hexdigit()) {
                    slots.insert(key.to_owned(), hex[..7].to_ascii_lowercase());
                }
            }
        }
    }
    let required = [
        "base00", "base01", "base02", "base03", "base04", "base05", "base06", "base07", "base08",
        "base09", "base0A", "base0B", "base0C", "base0D", "base0E", "base0F",
    ];
    if required.iter().all(|key| slots.contains_key(*key)) {
        if label.is_empty() {
            label = String::from("Base16");
        }
        Some((label, dark, slots))
    } else {
        None
    }
}

fn load_theme_file(
    base: &ThemeCatalog,
    path: &Path,
) -> Result<(ThemeCatalog, Vec<String>), String> {
    let text = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    let value: Value = match extension {
        "toml" => {
            let toml_value: toml::Value =
                toml::from_str(&text).map_err(|error| error.to_string())?;
            serde_json::to_value(toml_value).map_err(|error| error.to_string())?
        }
        _ => serde_json::from_str(&text).map_err(|error| error.to_string())?,
    };
    let items = if let Some(list) = value.get("themes") {
        list.as_array()
            .ok_or_else(|| String::from("'themes' must be an array"))?
            .clone()
    } else if value.is_array() {
        value.as_array().cloned().unwrap_or_default()
    } else {
        vec![value]
    };
    let mut extra = Vec::new();
    let mut defined = Vec::new();
    for item in items {
        let theme =
            build_theme(base, &item).map_err(|error| format!("{}: {error}", path.display()))?;
        defined.push(theme.name.clone());
        extra.push(theme);
    }
    let catalog = base
        .clone()
        .with_extra(extra)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok((catalog, defined))
}

/// Build a validated Theme from a plain JSON theme definition.
///
/// # Errors
/// Returns a message for unknown roles, invalid colours or low contrast.
pub fn build_theme(base: &ThemeCatalog, value: &Value) -> Result<Theme, String> {
    let spec: ThemeSpec =
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
    let name = spec.name.trim();
    if name.is_empty()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(format!(
            "theme name '{}' must contain only letters, digits, '-' or '_'",
            spec.name
        ));
    }
    let label = spec
        .label
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| name.to_owned());
    let existing_same_name = base.get(name).ok().cloned();
    let mut theme = if spec.base16.is_empty() {
        let base_name = spec.base.as_deref().unwrap_or_else(|| {
            if existing_same_name.is_some() {
                name
            } else {
                base.default_name()
            }
        });
        let base_theme = base
            .get(base_name)
            .map_err(|_| format!("unknown base theme '{base_name}'"))?;
        let mut theme = base_theme.clone();
        name.clone_into(&mut theme.name);
        theme.label = label;
        if let Some(description) = spec.description.clone() {
            theme.description = description;
        }
        if let Some(dark) = spec.dark {
            theme.dark = dark;
        }
        theme
    } else {
        let mode = if spec.dark.unwrap_or(true) {
            automata_ui::theme::ThemeMode::Dark
        } else {
            automata_ui::theme::ThemeMode::Light
        };
        automata_ui::colour::theme_from_base16(
            name,
            &label,
            spec.description.as_deref().unwrap_or(""),
            mode,
            &spec.base16,
        )
        .map_err(|error| format!("theme '{name}': {error}"))?
    };
    for (role, value) in &spec.tokens {
        set_token(&mut theme.tokens, role, value)
            .map_err(|error| format!("theme '{name}': {error}"))?;
    }
    theme
        .tokens
        .validate()
        .map_err(|error| format!("theme '{name}': {error}"))?;
    let same_tokens = existing_same_name
        .as_ref()
        .is_some_and(|existing| existing.tokens == theme.tokens);
    let mut syntax = if spec.tokens.is_empty() || same_tokens {
        theme.syntax.clone()
    } else {
        SyntaxTokens::from_tokens(&theme.tokens)
    };
    for (role, value) in &spec.syntax {
        set_syntax(&mut syntax, role, value).map_err(|error| format!("theme '{name}': {error}"))?;
    }
    syntax
        .validate()
        .map_err(|error| format!("theme '{name}': {error}"))?;
    theme.syntax = syntax;
    for (role, style) in &spec.syntax_styles {
        let normalized = role.replace('_', "-");
        automata_ui::colour::rgb_from_hex(&style.fg)
            .map_err(|reason| format!("theme '{name}': syntax style '{normalized}': {reason}"))?;
        theme.syntax_styles.insert(normalized, style.clone());
    }
    // Validate contrast by extending a single-theme catalog.
    let single = ThemeCatalog::bundled()
        .with_extra(vec![theme.clone()])
        .map_err(|error| format!("theme '{name}': {error}"))?;
    single
        .get(name)
        .cloned()
        .map_err(|error| format!("theme '{name}': {error}"))
}

fn set_token(tokens: &mut Tokens, role: &str, value: &str) -> Result<(), String> {
    let normal = role.replace('_', "-");
    match normal.as_str() {
        "bg" => value.clone_into(&mut tokens.bg),
        "surface" => value.clone_into(&mut tokens.surface),
        "text" => value.clone_into(&mut tokens.text),
        "muted" => value.clone_into(&mut tokens.muted),
        "faint" => value.clone_into(&mut tokens.faint),
        "accent" => value.clone_into(&mut tokens.accent),
        "success" => value.clone_into(&mut tokens.success),
        "warning" => value.clone_into(&mut tokens.warning),
        "danger" => value.clone_into(&mut tokens.danger),
        "border" => value.clone_into(&mut tokens.border),
        "diff-add" => value.clone_into(&mut tokens.diff_add),
        "diff-remove" => value.clone_into(&mut tokens.diff_remove),
        "selection" => value.clone_into(&mut tokens.selection),
        "surface-raised" => value.clone_into(&mut tokens.surface_raised),
        "focus" => value.clone_into(&mut tokens.focus),
        "link" => value.clone_into(&mut tokens.link),
        other => return Err(format!("unknown theme role '{other}'")),
    }
    Ok(())
}

fn set_syntax(syntax: &mut SyntaxTokens, role: &str, value: &str) -> Result<(), String> {
    let normal = role.replace('_', "-");
    match normal.as_str() {
        "keyword" => value.clone_into(&mut syntax.keyword),
        "string" => value.clone_into(&mut syntax.string),
        "comment" => value.clone_into(&mut syntax.comment),
        "number" => value.clone_into(&mut syntax.number),
        "function" => value.clone_into(&mut syntax.function),
        "type-name" => value.clone_into(&mut syntax.type_name),
        "operator" => value.clone_into(&mut syntax.operator),
        "constant" => value.clone_into(&mut syntax.constant),
        "variable" => value.clone_into(&mut syntax.variable),
        "punctuation" => value.clone_into(&mut syntax.punctuation),
        other => return Err(format!("unknown syntax role '{other}'")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{UiCatalogs, build_theme};
    use automata_ui::ThemeCatalog;
    use serde_json::json;

    #[test]
    fn custom_theme_overrides_base_colours_and_rejects_bad_roles() {
        let base = ThemeCatalog::bundled();
        let theme = build_theme(
            &base,
            &json!({
                "name": "custom-night",
                "label": "Custom Night",
                "base": "ayu-dark",
                "tokens": {"accent": "#ffb454", "bg": "#101418"},
                "syntax": {"keyword": "#ffb454"}
            }),
        )
        .unwrap_or_else(|_| panic!("valid custom theme"));
        assert_eq!(theme.name, "custom-night");
        assert_eq!(theme.tokens.accent, "#ffb454");
        assert_eq!(theme.syntax.keyword, "#ffb454");
        assert!(
            build_theme(
                &base,
                &json!({"name": "bad", "tokens": {"nope": "#ffffff"}})
            )
            .is_err()
        );
        assert!(
            build_theme(
                &base,
                &json!({"name": "bad", "tokens": {"bg": "not-a-colour"}})
            )
            .is_err()
        );
    }

    #[test]
    fn token_only_same_name_theme_keeps_designed_syntax_palette() {
        let base = ThemeCatalog::bundled();
        let existing = UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .unwrap_or_else(|_| panic!("bundled ayu-slate"))
            .clone();
        let tokens =
            serde_json::to_value(&existing.tokens).unwrap_or_else(|_| panic!("tokens json"));
        let rebuilt = build_theme(
            &base,
            &json!({"name": "ayu-slate", "dark": true, "tokens": tokens}),
        )
        .unwrap_or_else(|_| panic!("token-only overlay"));
        assert_eq!(rebuilt.syntax.keyword, "#ff8f70");
        assert_eq!(rebuilt.syntax.string, "#a5e075");
    }

    #[test]
    fn load_files_reads_json_and_toml_and_locks_user_definitions() {
        let dir = std::path::PathBuf::from("/tmp/opencode").join(format!(
            "automata-tui-custom-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |time| time.as_nanos())
        ));
        std::fs::create_dir_all(&dir).unwrap_or_else(|_| panic!("temp dir"));
        let style_path = dir.join("styles.json");
        std::fs::write(
            &style_path,
            r#"{"styles":[{"name":"file-compact","label":"File Compact","sidebar":false,"sidebar_width":20,"sidebar_min_width":100,"footer_hints":false}]}"#,
        )
        .unwrap_or_else(|_| panic!("write style"));
        let theme_path = dir.join("themes.toml");
        std::fs::write(
            &theme_path,
            r##"name = "file-night"
label = "File Night"
base = "ayu-dark"
[tokens]
accent = "#ff00aa"
[syntax]
keyword = "#ff00aa"
"##,
        )
        .unwrap_or_else(|_| panic!("write theme"));
        let mut catalogs = UiCatalogs::load_files(Some(&style_path), Some(&theme_path))
            .unwrap_or_else(|_| panic!("load files"));
        assert!(!catalogs.resolve_style("file-compact").sidebar.is_on());
        assert_eq!(catalogs.resolve_style("missing-style").name, "pulse");
        assert_eq!(
            catalogs.resolve_theme("file-night").tokens.accent,
            "#ff00aa"
        );
        assert_eq!(catalogs.resolve_theme("missing-theme").name, "signal");
        assert!(
            catalogs
                .locked_styles
                .contains(&String::from("file-compact"))
        );
        assert!(catalogs.locked_themes.contains(&String::from("file-night")));
        let style_conflict = catalogs.apply_plugin_control(&json!({
            "styles": [{"name": "file-compact", "sidebar": true, "sidebar_width": 22, "sidebar_min_width": 90}]
        }));
        assert!(style_conflict.is_err());
        let theme_conflict = catalogs.apply_plugin_control(&json!({
            "themes": [{"name": "file-night", "base": "ayu-dark", "tokens": {"accent": "#ffffff"}}]
        }));
        assert!(theme_conflict.is_err());
        catalogs
            .apply_plugin_control(&json!({
                "styles": [{"name": "plugin-new", "sidebar": false, "sidebar_width": 24, "sidebar_min_width": 90}],
                "themes": [{"name": "plugin-new-theme", "base": "ayu-dark", "tokens": {"accent": "#00ffaa"}}]
            }))
            .unwrap_or_else(|_| panic!("non-conflicting plugin definitions still apply"));
        assert!(catalogs.styles.get("plugin-new").is_some());
        assert_eq!(
            catalogs
                .themes
                .get("plugin-new-theme")
                .unwrap_or_else(|_| panic!("theme"))
                .tokens
                .accent,
            "#00ffaa"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn control_shape_and_syntax_errors_are_rejected() {
        let base = ThemeCatalog::bundled();
        assert!(build_theme(&base, &json!({"name": "", "base": "ayu-dark"})).is_err());
        assert!(build_theme(&base, &json!({"name": "bad name", "base": "ayu-dark"})).is_err());
        assert!(build_theme(&base, &json!({"name": "ok", "base": "nope"})).is_err());
        assert!(build_theme(&base, &json!({"name": "ok", "syntax": {"nope": "#ffffff"}})).is_err());
        assert!(build_theme(&base, &json!({"name": "ok", "syntax": {"keyword": "bad"}})).is_err());
        let ok = build_theme(
            &base,
            &json!({"name": "ok", "label": "  ", "syntax": {"keyword": "#ffb454"}}),
        )
        .unwrap_or_else(|_| panic!("theme"));
        assert_eq!(ok.label, "ok");
        let mut catalogs = UiCatalogs::bundled();
        assert!(catalogs.apply_plugin_control(&json!(null)).is_err());
        assert!(
            catalogs
                .apply_plugin_control(&json!({"version": 3}))
                .is_err()
        );
        assert!(
            catalogs
                .apply_plugin_control(&json!({"styles": {}}))
                .is_err()
        );
        assert!(
            catalogs
                .apply_plugin_control(&json!({"themes": {}}))
                .is_err()
        );
        assert!(
            catalogs
                .apply_plugin_control(&json!({"key_hints": "x"}))
                .is_err()
        );
        assert!(
            catalogs
                .apply_plugin_control(&json!({"key_hints": [1]}))
                .is_err()
        );
        assert!(
            catalogs
                .apply_plugin_control(&json!({"default_style": "missing"}))
                .is_err()
        );
        assert!(
            catalogs
                .apply_plugin_control(&json!({"default_theme": "missing"}))
                .is_err()
        );
        catalogs
            .apply_plugin_control(&json!({
                "label": "Plugin", "key_hints": ["  Alt-C controls  ", ""],
                "styles": [{"name": "p", "sidebar": true, "sidebar_width": 22, "sidebar_min_width": 90}],
                "themes": [{"name": "pt", "base": "ayu-dark", "tokens": {"accent": "#ffb454"}}]
            }))
            .unwrap_or_else(|_| panic!("valid control"));
        assert_eq!(catalogs.plugin_hints, vec!["Alt-C controls"]);
        assert_eq!(catalogs.plugin_label.as_deref(), Some("Plugin"));
    }

    #[test]
    fn plugin_control_adds_style_theme_and_hints_atomically() {
        let mut catalogs = UiCatalogs::bundled();
        catalogs
            .apply_plugin_control(&json!({
                "version": 1,
                "label": "Test plugin",
                "default_style": "compact",
                "default_theme": "plugin-theme",
                "styles": [{"name": "compact", "label": "Compact", "sidebar": false, "sidebar_width": 22, "sidebar_min_width": 90}],
                "themes": [{"name": "plugin-theme", "base": "ayu-dark", "tokens": {"accent": "#ffb454"}}],
                "key_hints": ["Alt-C controls"]
            }))
            .unwrap_or_else(|_| panic!("control applies"));
        assert_eq!(catalogs.default_style.as_deref(), Some("pulse"));
        assert_eq!(catalogs.default_theme.as_deref(), Some("signal"));
        assert!(catalogs.styles.get("compact").is_some());
        assert_eq!(
            catalogs
                .themes
                .get("plugin-theme")
                .unwrap_or_else(|_| panic!("theme"))
                .tokens
                .accent,
            "#ffb454"
        );
        assert_eq!(catalogs.plugin_hints, vec!["Alt-C controls"]);
        let before = catalogs.clone();
        assert!(
            catalogs
                .apply_plugin_control(&json!({"styles": [{"name": "bad name"}]}))
                .is_err()
        );
        assert_eq!(
            catalogs.styles, before.styles,
            "invalid control must not partially commit"
        );
    }

    #[test]
    fn saved_user_theme_roundtrips_with_syntax_styles() {
        let dir = std::path::PathBuf::from("/tmp/opencode").join(format!(
            "automata-tui-save-theme-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |time| time.as_nanos())
        ));
        std::fs::create_dir_all(&dir).unwrap_or_else(|_| panic!("temp dir"));
        let mut catalogs = UiCatalogs::bundled();
        catalogs.set_sources(None, None, vec![dir.clone()]);
        let mut theme = catalogs
            .themes
            .get("ayu-slate")
            .unwrap_or_else(|_| panic!("base theme"))
            .clone();
        theme.name = String::from("my-exact-theme");
        theme.label = String::from("My Exact Theme");
        theme.tokens.bg = String::from("#112233");
        let mut keyword = theme.syntax_style("keyword");
        keyword.fg = String::from("#ff00aa");
        keyword.bg = Some(String::from("#221133"));
        keyword.bold = true;
        keyword.italic = true;
        keyword.underline = false;
        keyword.dim = false;
        keyword.reverse = false;
        theme.syntax_styles.insert(String::from("keyword"), keyword);
        let path = catalogs
            .save_theme(&theme)
            .unwrap_or_else(|_| panic!("save theme"));
        assert!(path.is_file());
        let names = catalogs
            .load_skin_file(&path)
            .unwrap_or_else(|_| panic!("load saved theme"));
        assert_eq!(names, vec![String::from("my-exact-theme")]);
        let loaded = catalogs
            .themes
            .get("my-exact-theme")
            .unwrap_or_else(|_| panic!("loaded theme"));
        assert_eq!(loaded.tokens.bg, "#112233");
        let style = loaded.syntax_style("keyword");
        assert_eq!(style.bg.as_deref(), Some("#221133"));
        assert_eq!(style.fg, "#ff00aa");
        assert!(style.bold && style.italic);
        assert_ne!(loaded.syntax_style("function.method").fg, style.fg);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plugin_session_tabs_policy_clamps_and_rejects_atomically() {
        let mut catalogs = UiCatalogs::bundled();
        catalogs
            .apply_plugin_control(&json!({
                "session_tabs": {
                    "width": 999,
                    "gap": 9,
                    "show_index": true,
                    "show_status": true,
                    "title_template": "{index} {status} {title}",
                    "order": "reverse",
                    "selection": "center",
                    "hover_card": {"max_width": 10, "fields": ["id", "context"]}
                }
            }))
            .unwrap_or_else(|_| panic!("valid policy"));
        assert_eq!(catalogs.session_tabs.width, 32);
        assert_eq!(catalogs.session_tabs.gap, 2);
        assert!(catalogs.session_tabs.show_index);
        assert!(catalogs.session_tabs.show_status);
        assert_eq!(catalogs.session_tabs.order, super::SessionTabOrder::Reverse);
        assert_eq!(
            catalogs.session_tabs.selection,
            super::SessionTabSelection::Center
        );
        assert_eq!(catalogs.session_tabs.hover_card.max_width, 24);
        assert_eq!(catalogs.session_tabs.hover_card.fields, ["id", "context"]);

        let before = catalogs.session_tabs.clone();
        for bad in [
            json!({"unknown": true}),
            json!({"order": "random"}),
            json!({"selection": "jump"}),
            json!({"title_template": "{index}"}),
            json!({"title_template": "{title"}),
            json!({"width": "wide"}),
            json!({"show_index": 1}),
            json!({"hover_card": {"fields": ["id", "id"]}}),
            json!({"hover_card": {"fields": ["secret"]}}),
            json!({"hover_card": {"fields": []}}),
            json!({"hover_card": {"unknown": true}}),
        ] {
            assert!(
                catalogs
                    .apply_plugin_control(&json!({"session_tabs": bad}))
                    .is_err(),
                "bad policy must be refused: {bad}"
            );
            assert_eq!(
                catalogs.session_tabs, before,
                "a refused policy must leave the previous policy active"
            );
        }
        catalogs
            .apply_plugin_control(&json!({"session_tabs": {"hover_card": false}}))
            .unwrap_or_else(|_| panic!("hover card can be hidden"));
        assert!(!catalogs.session_tabs.hover_card.enabled);
    }
    #[test]
    fn bundled_catalog_is_pulse_only_with_large_tinty_theme_catalog() {
        let catalogs = UiCatalogs::bundled();
        assert_eq!(catalogs.styles.names(), vec!["pulse"]);
        assert!(catalogs.themes.themes().len() >= 45);
        assert_eq!(catalogs.default_style.as_deref(), Some("pulse"));
        assert_eq!(catalogs.default_theme.as_deref(), Some("signal"));
        assert!(catalogs.control_themes.iter().any(|name| name == "dracula"));
        assert!(
            catalogs
                .control_themes
                .iter()
                .any(|name| name == "rose-pine-moon")
        );
        assert!(
            catalogs
                .control_themes
                .iter()
                .any(|name| name == "tokyo-night-storm")
        );
        let dracula = catalogs
            .themes
            .get("dracula")
            .unwrap_or_else(|_| panic!("dracula"));
        assert!(dracula.syntax_style("constant.builtin").bg.is_some());
        assert_ne!(
            dracula.syntax_style("function.call").fg,
            dracula.syntax_style("function.definition").fg
        );
    }
}
