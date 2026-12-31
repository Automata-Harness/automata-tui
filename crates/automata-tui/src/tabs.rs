//! Core TUI views and dynamic plugin-contributed tabs.

use serde_json::Value;

/// One core view in the TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Tab {
    #[default]
    Conversation,
    Repl,
    System,
    Symbols,
    Subagents,
}

/// A resolved tab target: either a core view or a plugin-contributed tab id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabTarget {
    Core(Tab),
    Plugin(String),
}

impl Tab {
    /// All core views in navigation order.
    pub const ALL: [Self; 5] = [
        Self::Conversation,
        Self::Repl,
        Self::System,
        Self::Symbols,
        Self::Subagents,
    ];

    /// Zero-based position in the core tab strip.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Conversation => 0,
            Self::Repl => 1,
            Self::System => 2,
            Self::Symbols => 3,
            Self::Subagents => 4,
        }
    }

    /// Resolve a 1-based core shortcut index.
    #[must_use]
    pub fn from_number(number: usize) -> Option<Self> {
        number
            .checked_sub(1)
            .and_then(|index| Self::ALL.get(index).copied())
    }

    /// Stable label in the tab strip and palette.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Conversation => "Conversation",
            Self::Repl => "Terminals",
            Self::System => "System",
            Self::Symbols => "Symbols",
            Self::Subagents => "Subagents",
        }
    }

    /// Uppercase label for instrument-style headers.
    #[must_use]
    pub const fn upper(self) -> &'static str {
        match self {
            Self::Conversation => "CONVERSATION",
            Self::Repl => "TERMINALS",
            Self::System => "SYSTEM",
            Self::Symbols => "SYMBOLS",
            Self::Subagents => "SUBAGENTS",
        }
    }

    /// Resolve a palette or command name to a core view.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        let normal = name.to_ascii_lowercase().replace(['_', '-', ' '], "");
        if normal == "repl" || normal == "terminals" {
            return Some(Self::Repl);
        }
        if normal == "instructions" || normal == "context" || normal == "system" {
            return Some(Self::System);
        }
        Self::ALL.into_iter().find(|tab| {
            let label = tab
                .label()
                .to_ascii_lowercase()
                .replace(['_', '-', ' '], "");
            normal == label
        })
    }

    /// Next core view wrapping at the end.
    #[must_use]
    pub const fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    /// Previous core view wrapping at the start.
    #[must_use]
    pub const fn previous(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// Live count shown next to the label; `None` hides the counter.
    #[must_use]
    pub fn count(self, snapshot: &Value) -> Option<usize> {
        let count = match self {
            Self::Conversation => return None,
            Self::Repl => terminal_count(snapshot),
            Self::System => crate::view_blocks::system_prompt_count(snapshot),
            Self::Symbols => array_len(snapshot, "symbols"),
            Self::Subagents => array_len(snapshot, "subagents"),
        };
        (count > 0).then_some(count)
    }
}

fn terminal_count(snapshot: &Value) -> usize {
    if let Some(terminals) = snapshot.get("terminals").and_then(Value::as_array)
        && !terminals.is_empty()
    {
        return terminals.len();
    }
    snapshot
        .get("repl")
        .and_then(|repl| repl.get("count"))
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .or_else(|| {
            snapshot
                .get("transcript")
                .and_then(Value::as_array)
                .map(|blocks| {
                    blocks
                        .iter()
                        .filter(|block| block.get("type").and_then(Value::as_str) == Some("cell"))
                        .count()
                })
        })
        .unwrap_or(0)
}

fn array_len(snapshot: &Value, key: &str) -> usize {
    snapshot
        .get(key)
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

/// Content source for a plugin-contributed tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginTabKind {
    /// Merged plugin activity, plugins pane and integration plugin rows.
    Plugins,
    /// MCP servers and rejected MCP entries from integrations.
    Mcp,
    /// REPL-Tool packages from integrations.
    ReplTools,
    /// Addons from integrations.
    Addons,
    /// A plugin sidebar panel or explicit `plugin_control.tabs` entry.
    Panel(Value),
}

/// One resolved plugin-contributed tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginTab {
    pub id: String,
    pub label: String,
    pub count: Option<usize>,
    pub kind: PluginTabKind,
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn integration_items<'a>(snapshot: &'a Value, section: &str) -> &'a [Value] {
    snapshot
        .get("integrations")
        .and_then(|integrations| integrations.get(section))
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn normalize_panel_label(id: &str, title: &str) -> String {
    let lower_id = id.to_ascii_lowercase();
    let lower_title = title.to_ascii_lowercase();
    if lower_id == "todo"
        || lower_title == "todo"
        || lower_title == "todos"
        || lower_title == "todolist"
    {
        String::from("Todolist")
    } else if lower_id == "goal" || lower_title == "goal" {
        String::from("Goal")
    } else if title.trim().is_empty() {
        id.to_owned()
    } else {
        title.trim().to_owned()
    }
}

fn plugin_tab_id(raw: &str) -> String {
    let clean = raw.trim().to_ascii_lowercase().replace(' ', "-");
    let reserved = [
        "conversation",
        "terminals",
        "repl",
        "system",
        "context",
        "symbols",
        "subagents",
        "plugins",
        "mcp",
        "repl-tools",
        "addons",
    ];
    if clean.is_empty() {
        return String::from("plugin-tab");
    }
    if reserved.contains(&clean.as_str()) {
        format!("plugin-{clean}")
    } else {
        clean
    }
}

/// Resolve the dynamic tab strip for one snapshot: the five core views plus
/// plugin-contributed tabs.
///
/// Plugin tabs come from (in order):
/// 1. the merged Plugins tab and the MCP tab (always present, with empty states);
/// 2. non-empty `plugin_control.sidebar` panels with ids other than
///    `subagents`/`plugin.activity` (for example `todo` and `goal`);
/// 3. non-empty `integrations.repl_tools` and `integrations.addons` sections;
/// 4. explicit `plugin_control.tabs` entries. Entries with an empty `items`
///    array are hidden unless they set `"always": true`; this keeps an unused
///    todolist or another session-scoped tab out of the strip.
#[must_use]
pub fn plugin_tabs(snapshot: &Value) -> Vec<PluginTab> {
    let mut tabs = Vec::new();
    let plugin_rows = integration_items(snapshot, "plugins");
    let activity_items = snapshot
        .get("plugin_control")
        .and_then(|control| control.get("sidebar"))
        .and_then(Value::as_array)
        .and_then(|panels| {
            panels
                .iter()
                .find(|panel| text(panel, "id") == "plugin.activity")
        })
        .and_then(|panel| panel.get("items"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let plugin_count = plugin_rows
        .len()
        .max(activity_items)
        .max(array_len(snapshot, "plugins"));
    tabs.push(PluginTab {
        id: String::from("plugins"),
        label: String::from("Plugins"),
        count: (plugin_count > 0).then_some(plugin_count),
        kind: PluginTabKind::Plugins,
    });
    let mcp_count = integration_items(snapshot, "mcp").len()
        + integration_items(snapshot, "mcp_rejected").len();
    tabs.push(PluginTab {
        id: String::from("mcp"),
        label: String::from("MCP"),
        count: (mcp_count > 0).then_some(mcp_count),
        kind: PluginTabKind::Mcp,
    });

    let mut seen: Vec<String> = tabs.iter().map(|tab| tab.id.clone()).collect();
    push_sidebar_panel_tabs(&mut tabs, &mut seen, snapshot);
    push_integration_tabs(&mut tabs, &mut seen, snapshot);
    push_custom_plugin_tabs(&mut tabs, &mut seen, snapshot);
    tabs
}

fn push_sidebar_panel_tabs(tabs: &mut Vec<PluginTab>, seen: &mut Vec<String>, snapshot: &Value) {
    if let Some(panels) = snapshot
        .get("plugin_control")
        .and_then(|control| control.get("sidebar"))
        .and_then(Value::as_array)
    {
        for panel in panels {
            let raw_id = text(panel, "id");
            if raw_id.is_empty()
                || raw_id == "subagents"
                || raw_id == "plugin.activity"
                || raw_id == "plugins"
                || raw_id == "mcp"
            {
                continue;
            }
            let items = panel
                .get("items")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let always = panel
                .get("always")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if items == 0 && !always {
                continue;
            }
            let id = plugin_tab_id(raw_id);
            if seen.iter().any(|existing| existing == &id) {
                continue;
            }
            seen.push(id.clone());
            let label = normalize_panel_label(raw_id, text(panel, "title"));
            tabs.push(PluginTab {
                id,
                label,
                count: (items > 0).then_some(items),
                kind: PluginTabKind::Panel(panel.clone()),
            });
        }
    }
}

fn push_integration_tabs(tabs: &mut Vec<PluginTab>, seen: &mut Vec<String>, snapshot: &Value) {
    for (section, id, label, kind) in [
        (
            "repl_tools",
            "repl-tools",
            "REPL-Tools",
            PluginTabKind::ReplTools,
        ),
        ("addons", "addons", "Addons", PluginTabKind::Addons),
    ] {
        let items = integration_items(snapshot, section);
        if items.is_empty() || seen.iter().any(|existing| existing == id) {
            continue;
        }
        seen.push(id.to_owned());
        tabs.push(PluginTab {
            id: id.to_owned(),
            label: label.to_owned(),
            count: Some(items.len()),
            kind,
        });
    }
}

fn push_custom_plugin_tabs(tabs: &mut Vec<PluginTab>, seen: &mut Vec<String>, snapshot: &Value) {
    if let Some(custom) = snapshot
        .get("plugin_control")
        .and_then(|control| control.get("tabs"))
        .and_then(Value::as_array)
    {
        for entry in custom {
            if !entry.is_object() {
                continue;
            }
            let raw_id = {
                let value = text(entry, "id");
                if value.is_empty() {
                    text(entry, "name")
                } else {
                    value
                }
            };
            if raw_id.is_empty() {
                continue;
            }
            let items = entry
                .get("items")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let body = text(entry, "text");
            let always = entry
                .get("always")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if items == 0 && body.trim().is_empty() && !always {
                continue;
            }
            let id = plugin_tab_id(raw_id);
            if seen.iter().any(|existing| existing == &id) {
                continue;
            }
            seen.push(id.clone());
            let title = {
                let value = text(entry, "title");
                if value.is_empty() {
                    text(entry, "label")
                } else {
                    value
                }
            };
            let label = normalize_panel_label(raw_id, title);
            tabs.push(PluginTab {
                id,
                label,
                count: (items > 0).then_some(items),
                kind: PluginTabKind::Panel(entry.clone()),
            });
        }
    }
}

/// One rendered tab in the dynamic strip: five core views plus plugin tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StripTab {
    pub target: TabTarget,
    pub label: String,
    pub upper: String,
    pub count: Option<usize>,
    pub core_index: Option<usize>,
}

/// Resolve the full dynamic tab strip in display order.
#[must_use]
pub fn strip_tabs(snapshot: &Value) -> Vec<StripTab> {
    let mut tabs: Vec<StripTab> = Tab::ALL
        .into_iter()
        .map(|tab| StripTab {
            target: TabTarget::Core(tab),
            label: tab.label().to_owned(),
            upper: tab.upper().to_owned(),
            count: tab.count(snapshot),
            core_index: Some(tab.index()),
        })
        .collect();
    for plugin in plugin_tabs(snapshot) {
        tabs.push(StripTab {
            target: TabTarget::Plugin(plugin.id),
            label: plugin.label.clone(),
            upper: plugin.label.to_ascii_uppercase(),
            count: plugin.count,
            core_index: None,
        });
    }
    tabs
}

/// Resolve the strip targets only.
#[must_use]
pub fn strip_targets(snapshot: &Value) -> Vec<TabTarget> {
    strip_tabs(snapshot)
        .into_iter()
        .map(|tab| tab.target)
        .collect()
}

/// Find one dynamic plugin tab by id.
#[must_use]
pub fn plugin_tab_by_id(snapshot: &Value, id: &str) -> Option<PluginTab> {
    plugin_tabs(snapshot).into_iter().find(|tab| tab.id == id)
}

/// Resolve a name or 1-based shortcut number against the full dynamic strip.
#[must_use]
pub fn resolve_tab_target(snapshot: &Value, name: &str) -> Option<TabTarget> {
    if let Ok(number) = name.parse::<usize>() {
        let mut targets: Vec<TabTarget> = Tab::ALL.into_iter().map(TabTarget::Core).collect();
        targets.extend(
            plugin_tabs(snapshot)
                .into_iter()
                .map(|tab| TabTarget::Plugin(tab.id)),
        );
        return number
            .checked_sub(1)
            .and_then(|index| targets.get(index).cloned());
    }
    if let Some(core) = Tab::from_name(name) {
        return Some(TabTarget::Core(core));
    }
    let normal = name.to_ascii_lowercase().replace(['_', '-', ' '], "");
    if let Some(plugin) = plugin_tabs(snapshot).into_iter().find(|tab| {
        tab.id.to_ascii_lowercase().replace(['_', '-', ' '], "") == normal
            || tab.label.to_ascii_lowercase().replace(['_', '-', ' '], "") == normal
    }) {
        return Some(TabTarget::Plugin(plugin.id));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{PluginTabKind, Tab, TabTarget, plugin_tabs, resolve_tab_target};
    use serde_json::json;

    #[test]
    fn tabs_round_trip_and_count_from_snapshot() {
        assert_eq!(Tab::ALL.len(), 5);
        assert_eq!(Tab::from_number(1), Some(Tab::Conversation));
        assert_eq!(Tab::from_number(4), Some(Tab::Symbols));
        assert_eq!(Tab::from_number(6), None);
        assert_eq!(Tab::from_name("context"), Some(Tab::System));
        assert_eq!(Tab::from_name("instructions"), Some(Tab::System));
        assert_eq!(Tab::from_name("debug raw"), None);
        assert_eq!(Tab::Conversation.next(), Tab::Repl);
        assert_eq!(Tab::Conversation.previous(), Tab::Subagents);
        let snapshot = json!({
            "transcript": [{"type": "cell"}, {"type": "cell"}],
            "context": {"rounds": [{"messages": [{"role": "system", "text": "sys"}]}]},
            "instructions": [{}, {}, {}, {}, {}],
            "symbols": [{}, {}, {}, {}],
            "subagents": [{}],
            "integrations": {"plugins": [{"name": "p"}], "mcp": [], "repl_tools": [], "addons": []}
        });
        assert_eq!(Tab::Repl.count(&snapshot), Some(2));
        assert_eq!(Tab::System.count(&snapshot), Some(6));
        assert_eq!(Tab::Symbols.count(&snapshot), Some(4));
        assert_eq!(Tab::Subagents.count(&snapshot), Some(1));
        assert_eq!(Tab::Symbols.count(&json!({})), None);
    }

    #[test]
    fn plugin_tabs_include_plugins_mcp_and_hide_empty_todo() {
        let base = json!({
            "integrations": {"plugins": [{"name": "p"}], "mcp": [], "repl_tools": [{"name": "git"}], "addons": []},
            "plugin_control": {
                "sidebar": [
                    {"id": "plugin.activity", "title": "Plugins", "items": ["automata-tui-panel"]},
                    {"id": "todo", "title": "Todos", "items": []},
                    {"id": "goal", "title": "Goal", "items": [{"id": "g", "label": "Ship", "state": "active"}]}
                ],
                "tabs": [
                    {"id": "review", "title": "Review", "items": []},
                    {"id": "notes", "title": "Notes", "items": [{"label": "A note"}]}
                ]
            }
        });
        let tabs = plugin_tabs(&base);
        let ids: Vec<&str> = tabs.iter().map(|tab| tab.id.as_str()).collect();
        assert_eq!(ids, vec!["plugins", "mcp", "goal", "repl-tools", "notes"]);
        assert!(matches!(tabs[0].kind, PluginTabKind::Plugins));
        assert!(matches!(tabs[1].kind, PluginTabKind::Mcp));
        assert_eq!(tabs[2].label, "Goal");
        assert_eq!(tabs[4].label, "Notes");
        let mut with_todo = base;
        with_todo["plugin_control"]["sidebar"][1]["items"] =
            json!([{"id": "t1", "label": "Do it", "state": "active"}]);
        let tabs = plugin_tabs(&with_todo);
        let todo = tabs
            .iter()
            .find(|tab| tab.id == "todo")
            .unwrap_or_else(|| panic!("todo tab"));
        assert_eq!(todo.label, "Todolist");
        assert_eq!(todo.count, Some(1));
        assert_eq!(
            resolve_tab_target(&with_todo, "todolist"),
            Some(TabTarget::Plugin(String::from("todo")))
        );
        assert_eq!(
            resolve_tab_target(&with_todo, "8"),
            Some(TabTarget::Plugin(String::from("todo")))
        );
    }
}
