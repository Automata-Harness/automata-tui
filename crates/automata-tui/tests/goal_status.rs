#![allow(
    clippy::expect_used,
    clippy::field_reassign_with_default,
    clippy::needless_pass_by_value
)]

//! The goal plugin owns both the /goal command and its sidebar rendering.

use automata_tui::{ViewState, render_snapshot_view};

#[test]
fn the_goal_plugin_panel_renders_the_active_goal() {
    let value = serde_json::json!({
        "status": "complete",
        "goal": {"objective": "finish the migration", "status": "active",
                 "tokens_used": 10, "token_budget": 1000,
                 "turns_used": 1, "turn_budget": 24},
        "plugin_control": {
            "label": "TUI controls",
            "sidebar": [{
                "id": "goal",
                "title": "Goal",
                "plugin": "automata-goal",
                "items": [
                    {"id": "objective", "label": "finish the migration", "state": "active"},
                    {"id": "tokens", "label": "Tokens 10/1000 (1%)", "state": ""}
                ]
            }],
            "keybindings": [{
                "id": "automata-goal.command", "label": "Run /goal",
                "keys": ["/goal"], "context": "global"
            }]
        },
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "session": {"id": "s", "title": "Goal", "branch": "main", "model": "m", "status": "complete"},
        "sessions": [],
        "transcript": [],
        "context": {"used": 10, "window": 1000, "percent": 1},
        "repl": {"count": 0, "annotations": []}
    });
    let mut view = ViewState::default();
    view.style_spec = automata_tui::style::StyleSpec::builtin("ayu-slate").expect("style");
    view.theme_override = automata_tui::custom::UiCatalogs::bundled()
        .themes
        .get("ayu-slate")
        .ok()
        .cloned();
    let text = render_snapshot_view(&value, 140, 40, "ayu-slate", "ayu-slate", &view).as_text();
    assert!(text.contains("Goal"), "goal panel title missing: {text}");
    assert!(
        text.contains("finish the migration"),
        "goal objective missing: {text}"
    );
    assert!(
        text.contains("Tokens 10/1000"),
        "goal budget missing: {text}"
    );
}
