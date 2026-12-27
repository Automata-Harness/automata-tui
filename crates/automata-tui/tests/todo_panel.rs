//! Todo plugin sidebar and panel inspector rendering.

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
        }]
    });
    snapshot
}

#[test]
fn todo_sidebar_rows_and_panel_inspector_render() {
    let snapshot = snapshot();
    let frame = render_snapshot_with_modal(&snapshot, 120, 36, "ayu-slate", None);
    let body = row_text(&frame);
    assert!(body.contains("Todos (3)"), "{body}");
    assert!(body.contains("t1 Write the store"), "{body}");
    assert!(body.contains("t2 Panel"), "{body}");
    assert!(body.contains('●'), "active glyph missing:\n{body}");
    assert!(body.contains('✓'), "complete glyph missing:\n{body}");

    let opened = render_snapshot_with_modal(&snapshot, 120, 36, "ayu-slate", Some("panel:todo"));
    let modal = row_text(&opened);
    assert!(modal.contains("Todolist"), "{modal}");
    assert!(modal.contains("t1 · Write the store"), "{modal}");
    assert!(modal.contains("Persist the store."), "{modal}");
    assert!(modal.contains("rust-strict"), "{modal}");
    assert!(modal.contains("the store compiles"), "{modal}");
    assert!(
        modal.contains("✓"),
        "passed evidence glyph missing:\n{modal}"
    );

    let mut view = ViewState::with_modal(Some("panel:todo"));
    view.panel_selected = 1;
    let second = render_snapshot_view(&snapshot, 120, 36, "ayu-slate", "ayu-slate", &view);
    let second_text = row_text(&second);
    assert!(second_text.contains("t2 · Panel"), "{second_text}");
    assert!(
        second_text.contains("Render the sidebar panel."),
        "{second_text}"
    );
    assert!(second_text.contains("t1 (active)"), "{second_text}");
}
