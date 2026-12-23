#![allow(
    clippy::expect_used,
    clippy::field_reassign_with_default,
    clippy::needless_pass_by_value
)]

//! `show` display facts render in the transcript through the TUI renderer.

use automata_tui::{ViewState, render_snapshot_view};

fn snapshot(transcript: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "status": "complete",
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "session": {"id": "s", "title": "Show", "branch": "main", "model": "m", "status": "complete"},
        "sessions": [],
        "transcript": transcript,
        "context": {"used": 10, "window": 1000, "percent": 1},
        "repl": {"count": 0, "annotations": []}
    })
}

fn render_with(value: &serde_json::Value, expanded: &[&str]) -> String {
    let mut view = ViewState::default();
    view.style_spec = automata_tui::style::StyleSpec::builtin("ayu-slate").expect("style");
    view.theme_override = automata_tui::custom::UiCatalogs::bundled()
        .themes
        .get("ayu-slate")
        .ok()
        .cloned();
    for id in expanded {
        view.expanded_shows.insert((*id).to_owned());
    }
    render_snapshot_view(value, 120, 72, "ayu-slate", "ayu-slate", &view).as_text()
}

fn render(value: &serde_json::Value) -> String {
    render_with(value, &[])
}

#[test]
fn every_inert_show_kind_renders_its_value() {
    let value = snapshot(serde_json::json!([
        {"type": "show", "id": "s1", "show_kind": "markdown",
         "value": "## Title\n\nbody **word**\n\n```python\nvalue = 1\n```",
         "fallback": "## Title\n\nbody **word**\n\n```python\nvalue = 1\n```",
         "targets": ["user"]},
        {"type": "show", "id": "s2", "show_kind": "latex",
         "value": "E = mc^2", "fallback": "E = mc^2", "targets": ["user"]},
        {"type": "show", "id": "s3", "show_kind": "diff",
         "value": {"path": "src/lib.rs", "hunks": [{"line": 4, "removed": ["old"], "added": ["new"]}]},
         "fallback": "src/lib.rs\n@@ 4 @@\n- old\n+ new", "targets": ["user"]},
        {"type": "show", "id": "s4", "show_kind": "table",
         "value": {"headers": ["item", "state"], "rows": [["P1", "open"]]},
         "fallback": "item\tstate\nP1\topen", "targets": ["user"]},
        {"type": "show", "id": "s5", "show_kind": "tree",
         "value": {"root": "src", "nodes": [{"path": "a.rs", "status": "M", "added": 2}]},
         "fallback": "src\na.rs M +2", "targets": ["user"]},
        {"type": "show", "id": "s6", "show_kind": "json",
         "value": {"ok": true}, "fallback": "{\"ok\": true}", "targets": ["user"]},
        {"type": "show", "id": "s7", "show_kind": "log",
         "value": {"lines": ["error: boom", "ok: 14 steps"]},
         "fallback": "error: boom\nok: 14 steps", "targets": ["user"]},
        {"type": "show", "id": "s8", "show_kind": "plain",
         "value": "plain words", "fallback": "plain words", "targets": ["user"]},
        {"type": "show", "id": "s9", "show_kind": "code",
         "value": "def f(): return 1", "fallback": "def f(): return 1", "targets": ["user"]}
    ]));
    let text = render(&value);
    assert!(text.contains("Title"), "markdown missing: {text}");
    assert!(
        !text.contains("## Title"),
        "markdown heading marker leaked: {text}"
    );
    assert!(text.contains("value = 1"), "markdown code missing: {text}");
    assert!(!text.contains("```"), "markdown fence leaked: {text}");
    assert!(text.contains("E = mc^2"), "latex missing: {text}");
    assert!(
        text.contains("diff src/lib.rs"),
        "diff header missing: {text}"
    );
    assert!(
        text.contains("- old") && text.contains("+ new"),
        "diff lines missing: {text}"
    );
    assert!(
        text.contains("P1") && text.contains("open"),
        "table missing: {text}"
    );
    assert!(text.contains("a.rs M +2"), "tree missing: {text}");
    assert!(text.contains("\"ok\": true"), "json missing: {text}");
    assert!(text.contains("error: boom"), "log missing: {text}");
    assert!(text.contains("plain words"), "plain missing: {text}");
    assert!(text.contains("def f(): return 1"), "code missing: {text}");
}

#[test]
fn context_target_renders_one_collapsed_chip() {
    let value = snapshot(serde_json::json!([
        {"type": "show", "id": "s1", "show_kind": "plain",
         "value": "alpha = 1", "fallback": "alpha = 1", "targets": ["context"],
         "context": {"label": "vars", "keep": true}}
    ]));
    let text = render(&value);
    assert!(
        text.contains("▸ context [vars]") && text.contains("9 chars") && text.contains("keep"),
        "collapsed context chip missing: {text}"
    );
    assert!(
        !text.contains("alpha = 1"),
        "collapsed context leaked its body: {text}"
    );
}

#[test]
fn expanded_context_renders_body_under_chip() {
    let value = snapshot(serde_json::json!([
        {"type": "show", "id": "s1", "show_kind": "plain",
         "value": "alpha = 1", "fallback": "alpha = 1", "targets": ["context"],
         "context": {"label": "vars", "keep": true}}
    ]));
    let text = render_with(&value, &["s1"]);
    assert!(
        text.contains("▾ context [vars]"),
        "expanded chip missing: {text}"
    );
    assert!(text.contains("alpha = 1"), "expanded body missing: {text}");
    assert!(
        !text.contains("▸ context [vars]"),
        "stale collapsed chip: {text}"
    );
}

#[test]
fn palette_lists_context_toggles() {
    let value = snapshot(serde_json::json!([
        {"type": "show", "id": "s1", "show_kind": "plain",
         "value": "user only", "fallback": "user only", "targets": ["user"]},
        {"type": "show", "id": "s2", "show_kind": "plain",
         "value": "alpha = 1", "fallback": "alpha = 1", "targets": ["context"],
         "context": {"label": "vars", "keep": false}}
    ]));
    let entries = automata_tui::render::show_context_entries(&value);
    assert_eq!(entries, vec![(String::from("s2"), String::from("vars"))]);
    let items = automata_tui::palette_items(&value);
    assert!(items.iter().any(|item| item.id == "show:toggle_all"));
    assert!(items.iter().any(|item| item.id == "show:toggle:s2"));
    assert!(!items.iter().any(|item| item.id == "show:toggle:s1"));
}

#[test]
fn both_targets_render_content_and_the_context_chip() {
    let value = snapshot(serde_json::json!([
        {"type": "show", "id": "s1", "show_kind": "plain",
         "value": "beta = 2", "fallback": "beta = 2", "targets": ["user", "context"],
         "context": {"label": "vars", "keep": false}}
    ]));
    let text = render(&value);
    assert!(text.contains("beta = 2"), "user content missing: {text}");
    assert!(
        text.contains("▸ context [vars]"),
        "context chip missing: {text}"
    );
    let expanded = render_with(&value, &["s1"]);
    assert!(
        expanded.contains("▾ context [vars]"),
        "expanded context chip missing: {expanded}"
    );
}
