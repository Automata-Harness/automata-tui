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

fn view() -> ViewState {
    let mut view = ViewState::default();
    view.style_spec = automata_tui::style::StyleSpec::builtin("ayu-slate").expect("style");
    view.theme_override = automata_tui::custom::UiCatalogs::bundled()
        .themes
        .get("ayu-slate")
        .ok()
        .cloned();
    view
}

fn render(value: &serde_json::Value) -> String {
    render_snapshot_view(value, 120, 72, "ayu-slate", "ayu-slate", &view()).as_text()
}

fn render_view(value: &serde_json::Value, width: usize, height: usize, view: &ViewState) -> String {
    render_snapshot_view(value, width, height, "ayu-slate", "ayu-slate", view).as_text()
}

fn overlay_text(rendered: &str) -> String {
    let mut lines = Vec::new();
    let mut inside = false;
    for line in rendered.lines() {
        if !inside && line.contains("\u{250c} Question") {
            inside = true;
        }
        if inside {
            let trimmed = line.trim_start();
            lines.push(trimmed.to_owned());
            if trimmed.starts_with("\u{2514}") {
                break;
            }
        }
    }
    lines.join("\n")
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

#[test]
fn a_long_question_wraps_inside_the_modal_and_keeps_options_visible() {
    let long = "Cleanup here is destructive and the workspace has no stale todo items in the \
               session store. Everything listed below would be removed permanently, including \
               the durable M1 plan record and the knowledge index, so choose carefully.";
    let value = snapshot(serde_json::json!([
        {"type": "permission", "id": "ask_long", "action": "operator.ask", "resource": "operator",
         "ask": long,
         "options": ["A) keep the durable plan record and leave every stale file alone",
                     "B) drop only the obsolete session artifacts", "C) something else"],
         "state": "pending"}
    ]));
    let mut view = view();
    view.modal = Some(String::from("permission"));
    let modal = overlay_text(&render_view(&value, 80, 30, &view));
    assert!(modal.contains("choose"), "{modal}");
    assert!(modal.contains("carefully."), "{modal}");
    assert!(modal.contains("A) keep the durable plan"), "{modal}");
    assert!(modal.contains("record and leave every"), "{modal}");
    assert!(modal.contains("C) something else"), "{modal}");
    assert!(modal.contains("\u{250c} Question"), "{modal}");
    assert!(!modal.contains("Permission"), "{modal}");
}

#[test]
fn the_modal_shows_only_the_active_question() {
    let value = snapshot(serde_json::json!([
        {"type": "permission", "id": "ask_old", "action": "operator.ask", "resource": "operator",
         "ask": "OLD QUESTION SHOULD NOT SHOW", "options": ["old alpha", "old beta"],
         "state": "answered", "answer": "old alpha"},
        {"type": "permission", "id": "ask_new", "action": "operator.ask", "resource": "operator",
         "ask": "NEW QUESTION", "options": ["new alpha", "new beta"], "state": "pending"}
    ]));
    let mut view = view();
    view.modal = Some(String::from("permission"));
    let modal = overlay_text(&render_view(&value, 100, 30, &view));
    assert!(modal.contains("NEW QUESTION"), "{modal}");
    assert!(modal.contains("new alpha"), "{modal}");
    assert!(!modal.contains("OLD QUESTION"), "{modal}");
    assert!(!modal.contains("old alpha"), "{modal}");
}

#[test]
fn the_modal_marks_the_selected_option_and_keeps_the_free_text_draft() {
    let value = snapshot(serde_json::json!([
        {"type": "permission", "id": "ask_choose", "action": "operator.ask", "resource": "operator",
         "ask": "Pick one", "options": ["first", "second", "third"], "state": "pending"}
    ]));
    let mut view = view();
    view.modal = Some(String::from("permission"));
    view.ask_selected = 1;
    let modal = overlay_text(&render_view(&value, 100, 30, &view));
    assert!(
        modal.contains("\u{25b8} 2. second"),
        "selected line missing from {modal}"
    );
    assert!(
        !modal.contains("\u{25b8} 1. first"),
        "only one option selected in {modal}"
    );
    assert!(modal.contains("Up/Down choose"), "{modal}");

    let free = snapshot(serde_json::json!([
        {"type": "permission", "id": "ask_free", "action": "operator.ask", "resource": "operator",
         "ask": "Type one", "options": [], "state": "pending"}
    ]));
    view.ask_answer = String::from("draft answer");
    let modal = overlay_text(&render_view(&free, 100, 30, &view));
    assert!(modal.contains("Type one"), "{modal}");
    assert!(modal.contains("draft answer"), "{modal}");
    assert!(modal.contains("Enter send"), "{modal}");
}

#[test]
fn an_expired_question_is_labeled_expired_not_pending() {
    let value = snapshot(serde_json::json!([
        {"type": "permission", "id": "ask_old", "action": "operator.ask", "resource": "operator",
         "ask": "Did you answer?", "options": ["yes", "no"], "state": "expired"}
    ]));
    let text = render(&value);
    assert!(text.contains("Question expired"), "{text}");
    assert!(!text.contains("Question pending"), "{text}");
    let mut view = view();
    view.modal = Some(String::from("permission"));
    let modal = overlay_text(&render_view(&value, 100, 30, &view));
    assert!(modal.contains("expired"), "{modal}");
    assert!(!modal.contains("Up/Down choose"), "{modal}");
}

#[test]
fn a_long_question_overlay_scrolls_to_reach_the_end() {
    let long = (0..12)
        .map(|index| format!("paragraph{index} with enough words to wrap across the overlay"))
        .collect::<Vec<_>>()
        .join(" ");
    let value = snapshot(serde_json::json!([
        {"type": "permission", "id": "ask_scroll", "action": "operator.ask", "resource": "operator",
         "ask": long, "options": ["yes", "no"], "state": "pending"}
    ]));
    let mut view = view();
    view.modal = Some(String::from("permission"));
    let top = overlay_text(&render_view(&value, 60, 12, &view));
    assert!(top.contains("paragraph0"), "{top}");
    assert!(top.contains("[1-"), "scroll indicator missing from {top}");
    assert!(
        !top.contains("paragraph11"),
        "top should not show the end yet: {top}"
    );
    view.ask_scroll = usize::MAX;
    let bottom = overlay_text(&render_view(&value, 60, 12, &view));
    assert!(bottom.contains("paragraph11"), "{bottom}");
    assert!(bottom.contains("2. no"), "{bottom}");
}
