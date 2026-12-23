#![allow(
    clippy::expect_used,
    clippy::field_reassign_with_default,
    clippy::needless_pass_by_value
)]

//! A structured closing renders as prose and lists in the transcript.

use automata_tui::{ViewState, render_snapshot_view};

fn snapshot(transcript: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "status": "complete",
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "session": {"id": "s", "title": "Closing", "branch": "main", "model": "m", "status": "complete"},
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
fn a_closing_renders_its_summary_and_both_lists() {
    let value = snapshot(serde_json::json!([
        {"type": "closing", "id": "closing-1",
         "summary": "Fixed the parser and added regression coverage.",
         "suggestions": ["the census should own the dev-dependencies"],
         "questions": ["should the inbox live in the TUI crate?"],
         "prose": "Yes — finished before answering."}
    ]));
    let text = render(&value);
    assert!(
        text.contains("Yes — finished before answering."),
        "prose missing: {text}"
    );
    assert!(text.contains("Closing"), "heading missing: {text}");
    assert!(
        text.contains("Fixed the parser and added regression coverage."),
        "summary missing: {text}"
    );
    assert!(
        text.contains("Suggestions") && text.contains("census should own"),
        "suggestions missing: {text}"
    );
    assert!(
        text.contains("Questions") && text.contains("inbox live"),
        "questions missing: {text}"
    );
    assert!(
        !text.contains("{\"summary\""),
        "the raw JSON must not be rendered: {text}"
    );
}

#[test]
fn an_empty_suggestion_list_does_not_render_a_heading() {
    let value = snapshot(serde_json::json!([
        {"type": "closing", "id": "closing-1", "summary": "Done.",
         "suggestions": [], "questions": []}
    ]));
    let text = render(&value);
    assert!(text.contains("Done."), "{text}");
    assert!(!text.contains("Suggestions"), "{text}");
    assert!(!text.contains("Questions"), "{text}");
}
