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
    render_snapshot_view(value, 120, 150, "ayu-slate", "ayu-slate", &view).as_text()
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
         "value": "def f(): return 1", "fallback": "def f(): return 1", "targets": ["user"]},
        {"type": "show", "id": "s10", "show_kind": "image",
         "value": {"path": "assets/chart.png", "alt": "Parser chart", "width": 320, "height": 180},
         "fallback": "image fallback", "targets": ["user"]},
        {"type": "show", "id": "s11", "show_kind": "video",
         "value": {"attachment": "att-video", "mime": "video/mp4", "duration_ms": 1500,
                   "poster": {"path": "media/poster.png"}, "caption": "Walkthrough"},
         "fallback": "video fallback", "targets": ["user"]}
    ]));
    let text = render(&value);
    assert!(text.contains("Title"), "markdown missing: {text}");
    assert!(
        !text.contains("## Title"),
        "markdown heading marker leaked: {text}"
    );
    assert!(text.contains("value = 1"), "markdown code missing: {text}");
    assert!(!text.contains("```"), "markdown fence leaked: {text}");
    assert!(text.contains("E = mc\u{00b2}"), "latex missing: {text}");
    let latex_text = render(&snapshot(serde_json::json!([
        {"type": "show", "id": "latex-frac", "show_kind": "latex",
         "value": r"\frac{1}{3} + \sqrt{x^2}", "fallback": "", "targets": ["user"]}
    ])));
    assert!(
        latex_text.contains("1/3 + \u{221a}(x\u{00b2})"),
        "latex conversion missing: {latex_text}"
    );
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
    assert!(text.contains("Parser chart"), "image alt missing: {text}");
    assert!(
        text.contains("path:assets/chart.png (image/png)"),
        "image metadata missing: {text}"
    );
    assert!(
        text.contains("size: 320x180"),
        "image dimensions missing: {text}"
    );
    assert!(
        text.contains("[image preview unavailable in terminal]"),
        "{text}"
    );
    assert!(
        text.contains("attachment:att-video (video/mp4)"),
        "video metadata missing: {text}"
    );
    assert!(
        text.contains("duration: 1500 ms"),
        "video duration missing: {text}"
    );
    assert!(
        text.contains("poster: path:media/poster.png"),
        "video poster missing: {text}"
    );
    assert!(
        text.contains("Walkthrough"),
        "video caption missing: {text}"
    );
    assert!(
        text.contains("[video playback unavailable in terminal]"),
        "{text}"
    );
}

#[test]
fn every_show_header_and_body_share_base_indent() {
    let value = snapshot(serde_json::json!([
        {"type": "show", "id": "plain", "show_kind": "plain", "value": "plain body", "fallback": "plain body", "targets": ["user"]},
        {"type": "show", "id": "md", "show_kind": "markdown", "value": "## Heading

Body

- item", "fallback": "Heading", "targets": ["user"]},
        {"type": "show", "id": "tex", "show_kind": "latex", "value": r"\frac{1}{2}", "fallback": "", "targets": ["user"]},
        {"type": "show", "id": "diff", "show_kind": "diff", "value": {"path": "a.rs", "hunks": [{"line": 1, "removed": ["old"], "added": ["new"]}]}, "fallback": "", "targets": ["user"]},
        {"type": "show", "id": "tbl", "show_kind": "table", "value": {"headers": ["a", "b"], "rows": [["1", "2"]]}, "fallback": "", "targets": ["user"]},
        {"type": "show", "id": "tree", "show_kind": "tree", "value": {"root": "src", "nodes": [{"path": "a.rs", "status": "M"}]}, "fallback": "", "targets": ["user"]},
        {"type": "show", "id": "json", "show_kind": "json", "value": {"ok": true}, "fallback": "", "targets": ["user"]},
        {"type": "show", "id": "log", "show_kind": "log", "value": {"lines": ["line one", "line two"]}, "fallback": "", "targets": ["user"]},
        {"type": "show", "id": "code", "show_kind": "code", "value": "x = 1
    y = 2", "fallback": "", "targets": ["user"]},
        {"type": "show", "id": "img", "show_kind": "image", "value": {"path": "x.png"}, "fallback": "", "targets": ["user"]},
        {"type": "show", "id": "vid", "show_kind": "video", "value": {"path": "x.mp4"}, "fallback": "", "targets": ["user"]},
        {"type": "show", "id": "unknown", "show_kind": "custom-kind", "value": null, "fallback": "fallback body", "targets": ["user"]}
    ]));
    let text = render(&value);
    let mut header_indents = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let body = line.split_once('\u{2502}').map_or(line, |(_, right)| right);
        let trimmed = body.trim_start();
        if !trimmed.starts_with("show \u{00b7} ") {
            continue;
        }
        let indent = body.len() - trimmed.len();
        header_indents.push(indent);
        let mut body_indents = Vec::new();
        while let Some(next) = lines.peek() {
            let next_body = next
                .split_once('\u{2502}')
                .map_or(*next, |(_, right)| right);
            let next_trimmed = next_body.trim_start();
            if next_trimmed.starts_with("show \u{00b7} ") {
                break;
            }
            if next_trimmed.is_empty() {
                break;
            }
            body_indents.push(next_body.len() - next_trimmed.len());
            lines.next();
        }
        if let Some(min) = body_indents.into_iter().min() {
            assert_eq!(min, indent, "body indent drifted under header: {line}");
        }
    }
    assert_eq!(header_indents.len(), 12, "missing show headers: {text}");
    assert!(
        header_indents.windows(2).all(|pair| pair[0] == pair[1]),
        "show headers have divergent indentation: {header_indents:?}"
    );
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
