// SPDX-License-Identifier: MIT OR Apache-2.0
//! Todo, MCP and plugin-contributed tab rendering.

use automata_tui::{CellBuffer, ViewState, render_snapshot_view, render_snapshot_with_modal};
use automata_web::test_state;
use serde_json::{Value, json};

fn row_text(buffer: &CellBuffer) -> String {
    (0..buffer.height())
        .map(|y| buffer.row_text(y))
        .collect::<Vec<_>>()
        .join("\n")
}

fn snapshot() -> Value {
    let mut snapshot = test_state(0).snapshot();
    snapshot["style"] = json!("pulse");
    snapshot["theme"] = json!("signal");
    snapshot["plugin_control"] = json!({
        "version": 2,
        "label": "Session todolist",
        "sidebar": [{
            "id": "todo", "title": "Todos", "plugin": "automata-todo",
            "items": [
                {
                    "id": "t1", "label": "t1 Write the store", "state": "active",
                    "detail": {
                        "title": "t1 · Write the store",
                        "subtitle": "implement · active · validated by checks",
                        "sections": [
                            {"label": "Description", "text": "Persist the store."},
                            {"label": "Skills", "items": ["rust-strict"]},
                            {"label": "Evidence", "items": [
                                {"text": "c1 the store compiles — passed", "ok": true}
                            ]}
                        ]
                    }
                },
                {
                    "id": "t2", "label": "t2 Panel", "state": "open",
                    "detail": {
                        "title": "t2 · Panel",
                        "subtitle": "implement · open",
                        "sections": [
                            {"label": "Description", "text": "Render the sidebar panel."},
                            {"label": "Depends on", "items": ["t1 (active)"]}
                        ]
                    }
                },
                {
                    "id": "t3", "label": "t3 Complete", "state": "complete",
                    "detail": {
                        "title": "t3 · Complete",
                        "subtitle": "implement · complete",
                        "sections": [{"label": "Description", "text": "Done work."}]
                    }
                }
            ]
        }],
        "tabs": [
            {"id": "review", "title": "Review", "items": []},
            {"id": "notes", "title": "Notes", "text": "Plugin note body."}
        ]
    });
    snapshot
}

fn pulse_view(id: &str) -> ViewState {
    let mut view = ViewState::default();
    view.style_spec = automata_tui::style::StyleCatalog::bundled()
        .get("pulse")
        .cloned()
        .unwrap_or_default();
    view.switch_plugin_tab(id);
    view
}

#[test]
fn todo_panel_migrates_to_a_plugin_tab_with_inspector() {
    let snapshot = snapshot();
    let frame = render_snapshot_view(&snapshot, 120, 36, "pulse", "signal", &ViewState::default());
    let tabs = row_text(&frame);
    assert!(tabs.contains("Todolist"), "todo tab missing:\n{tabs}");
    assert!(tabs.contains("Plugins"), "plugins tab missing:\n{tabs}");
    assert!(tabs.contains("MCP"), "mcp tab missing:\n{tabs}");
    assert!(
        !tabs.contains("Debug raw"),
        "debug raw tab must be gone:\n{tabs}"
    );

    let view = pulse_view("todo");
    let tab = row_text(&render_snapshot_view(
        &snapshot, 120, 36, "pulse", "signal", &view,
    ));
    assert!(tab.contains("Todolist"), "{tab}");
    assert!(tab.contains("t1 Write the store"), "{tab}");
    assert!(tab.contains("t2 Panel"), "{tab}");
    assert!(tab.contains("Persist the store."), "{tab}");
    assert!(tab.contains("rust-strict"), "{tab}");
    assert!(tab.contains("the store compiles"), "{tab}");
    assert!(tab.contains('\u{25cf}'), "active glyph missing:\n{tab}");

    let mut second_view = pulse_view("todo");
    second_view.plugin_selected = 1;
    let second = row_text(&render_snapshot_view(
        &snapshot,
        120,
        36,
        "pulse",
        "signal",
        &second_view,
    ));
    assert!(second.contains("t2 \u{00b7} Panel"), "{second}");
    assert!(second.contains("Render the sidebar panel."), "{second}");
    assert!(second.contains("t1 (active)"), "{second}");

    let opened = render_snapshot_with_modal(&snapshot, 120, 36, "pulse", Some("panel:todo"));
    let modal = row_text(&opened);
    assert!(modal.contains("t1 \u{00b7} Write the store"), "{modal}");
}

#[test]
fn todo_panel_renders_the_plan_header_and_section_markers() {
    let mut snapshot = snapshot();
    snapshot["plugin_control"]["sidebar"][0]["text"] =
        json!("Plan demo \u{00b7} draft\nGoal: Ship the panel");
    let view = pulse_view("todo");
    let tab = row_text(&render_snapshot_view(
        &snapshot, 120, 36, "pulse", "signal", &view,
    ));
    assert!(tab.contains("Plan demo \u{00b7} draft"), "{tab}");
    assert!(tab.contains("Goal: Ship the panel"), "{tab}");
    assert!(tab.contains("\u{2022} rust-strict"), "{tab}");
    assert!(tab.contains("\u{2713} c1 the store compiles"), "{tab}");
}

#[test]
fn empty_todo_tab_is_hidden_but_explicit_plugin_tabs_work() {
    let mut snapshot = snapshot();
    snapshot["plugin_control"]["sidebar"][0]["items"] = json!([]);
    let plain = ViewState::default();
    let text = row_text(&render_snapshot_view(
        &snapshot, 120, 36, "pulse", "signal", &plain,
    ));
    assert!(
        !text.contains("Todolist"),
        "empty todo tab must be hidden:\n{text}"
    );
    assert!(
        text.contains("Notes"),
        "explicit plugin tab missing:\n{text}"
    );
    let tab_strip = text.lines().nth(1).unwrap_or("");
    assert!(
        !tab_strip.contains("Review"),
        "empty explicit tab must be hidden:\n{text}"
    );

    let notes = pulse_view("notes");
    let body = row_text(&render_snapshot_view(
        &snapshot, 120, 36, "pulse", "signal", &notes,
    ));
    assert!(body.contains("Plugin note body."), "{body}");
}

#[test]
fn mcp_and_plugins_tabs_render_integration_rows() {
    let mut snapshot = snapshot();
    snapshot["integrations"] = json!({
        "plugins": [{"name": "automata-ui", "state": "running", "description": "UI plugin"}],
        "mcp": [{"name": "filesystem", "transport": "stdio", "state": "ready", "description": "Local files"}],
        "mcp_rejected": [{"name": "bad-server", "reason": "invalid command"}],
        "repl_tools": [{"name": "git", "state": "active", "version": "0.1.0"}],
        "addons": []
    });
    let plugins = pulse_view("plugins");
    let plugins_text = row_text(&render_snapshot_view(
        &snapshot, 120, 36, "pulse", "signal", &plugins,
    ));
    assert!(plugins_text.contains("automata-ui"), "{plugins_text}");
    assert!(plugins_text.contains("UI plugin"), "{plugins_text}");

    let mcp = pulse_view("mcp");
    let mcp_text = row_text(&render_snapshot_view(
        &snapshot, 120, 36, "pulse", "signal", &mcp,
    ));
    assert!(mcp_text.contains("filesystem"), "{mcp_text}");
    assert!(mcp_text.contains("stdio"), "{mcp_text}");
    assert!(mcp_text.contains("bad-server"), "{mcp_text}");
    assert!(mcp_text.contains("invalid command"), "{mcp_text}");
}
