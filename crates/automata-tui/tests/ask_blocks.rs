#![allow(
    clippy::expect_used,
    clippy::field_reassign_with_default,
    clippy::needless_pass_by_value
)]

//! Operator questions render their options, free-text input, and state.

use automata_tui::{ViewState, render_snapshot_view, render_snapshot_with_modal};

fn snapshot(transcript: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "status": "permission",
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "session": {"id": "s", "title": "Ask", "branch": "main", "model": "m", "status": "permission"},
        "sessions": [],
        "transcript": transcript,
        "context": {"used": 10, "window": 1000, "percent": 1},
        "repl": {"count": 0, "annotations": []}
    })
}

fn render(value: &serde_json::Value) -> String {
    let mut view = ViewState::default();
    view.style_spec = automata_tui::style::StyleSpec::builtin("ayu-slate").expect("style");
    view.theme_override = automata_tui::custom::UiCatalogs::bundled()
        .themes
        .get("ayu-slate")
        .ok()
        .cloned();
    render_snapshot_view(value, 120, 72, "ayu-slate", "ayu-slate", &view).as_text()
}

#[test]
fn a_pending_question_renders_options_and_the_modal_chooser() {
    let value = snapshot(serde_json::json!([
        {"type": "permission", "id": "ask_1", "action": "operator.ask", "resource": "operator",
         "ask": "Which board is live?", "options": [".automata/todo", ".automata/plan"],
         "state": "pending", "answer": null}
    ]));
    let text = render(&value);
    assert!(text.contains("Which board is live?"), "{text}");
    assert!(text.contains("1. .automata/todo"), "{text}");
    assert!(text.contains("2. .automata/plan"), "{text}");
    let modal =
        render_snapshot_with_modal(&value, 120, 72, "ayu-slate", Some("permission")).as_text();
    assert!(modal.contains("Which board is live?"), "{modal}");
    assert!(modal.contains("Up/Down choose"), "{modal}");
}

#[test]
fn an_open_question_renders_free_text_and_recorded_answers() {
    let value = snapshot(serde_json::json!([
        {"type": "permission", "id": "ask_2", "action": "operator.ask", "resource": "operator",
         "ask": "What should I call it?", "options": [], "state": "pending"},
        {"type": "permission", "id": "ask_3", "action": "operator.ask", "resource": "operator",
         "ask": "Done?", "options": [], "state": "answered", "answer": "yes"}
    ]));
    let text = render(&value);
    assert!(text.contains("What should I call it?"), "{text}");
    assert!(text.contains("Alt-P to answer"), "{text}");
    assert!(text.contains("Question answered"), "{text}");
    assert!(text.contains("answer: yes"), "{text}");
}
