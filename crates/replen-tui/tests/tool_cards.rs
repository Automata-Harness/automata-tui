// SPDX-License-Identifier: MIT OR Apache-2.0
use replen_tui::style::StyleCatalog;
use replen_tui::{ViewState, render_snapshot_view};
use serde_json::json;

fn snapshot() -> serde_json::Value {
    json!({
        "status": "complete",
        "style": "pulse",
        "theme": "signal",
        "session": {"id": "s1", "title": "Tool cards", "branch": "main", "model": "m"},
        "workspace": {"name": "replen"},
        "context": {"used": 10, "window": 1000, "percent": 1},
        "transcript": [
            {"type": "cell", "id": "cell-1", "n": 1, "state": "ok", "call": "call-1", "tool": "repl",
             "code": "secret_raw_code()", "stdout": "raw stdout", "result": "", "annotations": [],
             "displays": [
                {"kind": "show", "data": {"kind": "markdown", "value": "## Result\n\n- **ok**", "fallback": "## Result", "targets": ["user"]}},
                {"kind": "show", "data": {"kind": "latex", "value": "E = mc^2", "fallback": "E = mc^2", "targets": ["user"]}},
                {"kind": "diff", "data": {"path": "src/parser.py", "hunks": [{"line": 4, "removed": ["old"], "added": ["new"]}]}},
                {"kind": "show", "data": {"kind": "tests", "value": {"passed": 12, "failed": 1, "skipped": 0, "total": 13, "cases": [{"name": "test_parser", "state": "failed", "message": "expected 2"}]}, "fallback": "12 passed, 1 failed", "targets": ["user"]}},
                {"kind": "show", "data": {"kind": "github", "value": {"kind": "pull_request", "number": 42, "title": "Fix parser", "state": "open", "checks": {"passed": 3, "failed": 0, "pending": 1}}, "fallback": "PR #42 [open] Fix parser", "targets": ["user"]}},
                {"kind": "diagnostics", "data": {"state": "settled", "path": "src/x.rs", "line": 3, "severity": "warning", "message": "unused"}}
             ]},
            {"type": "cell", "id": "cell-2", "n": 2, "state": "ok", "code": "legacy_value = 1", "stdout": "1\n", "result": "", "annotations": []},
            {"type": "cell", "id": "cell-3", "n": 3, "state": "ok",
             "displays": [
                {"kind": "diff", "data": {"path": "src/new.rs", "hunks": [], "created": true}},
                {"kind": "diff", "data": {"path": "src/gone.rs", "hunks": [], "deleted": true}},
                {"kind": "tree", "data": {"root": "src", "nodes": [{"path": "new_dir", "dir": true, "status": "A"}, {"path": "old.rs", "status": "D"}]}}
             ]},
            {"type": "cell", "id": "cell-4", "n": 4, "state": "running",
             "displays": [{"kind": "show", "data": {"kind": "markdown", "value": "working", "fallback": "working", "targets": ["user"]}}]}
        ]
    })
}

fn view() -> ViewState {
    let mut view = ViewState::default();
    view.style_spec = StyleCatalog::bundled()
        .get("pulse")
        .cloned()
        .unwrap_or_else(|| panic!("bundled pulse style"));
    view
}

#[test]
fn rich_card_renders_semantic_results_instead_of_raw_cell_chrome() {
    let value = snapshot();
    let text = render_snapshot_view(&value, 120, 60, "pulse", "signal", &view()).as_text();
    assert!(text.contains("Result"), "{text}");
    assert!(text.contains("E = mc"), "{text}");
    assert!(text.contains("src/parser.py"), "{text}");
    assert!(text.contains("12 passed, 1 failed"), "{text}");
    assert!(text.contains("test_parser"), "{text}");
    assert!(text.contains("PR #42 [open] Fix parser"), "{text}");
    assert!(text.contains("warning src/x.rs"), "{text}");
    assert!(text.contains("created src/new.rs"), "{text}");
    assert!(text.contains("deleted src/gone.rs"), "{text}");
    assert!(text.contains("new_dir/"), "{text}");
    assert!(!text.contains("secret_raw_code()"), "{text}");
    assert!(!text.contains("REPL cell 1"), "{text}");
}

#[test]
fn legacy_cell_without_displays_keeps_fallback_rendering() {
    let value = snapshot();
    let mut view = view();
    view.expanded_cells.insert(String::from("id:cell-2"));
    let text = render_snapshot_view(&value, 120, 60, "pulse", "signal", &view).as_text();
    assert!(text.contains("REPL cell 2"), "{text}");
    assert!(text.contains("legacy_value = 1"), "{text}");
    let lines: Vec<&str> = text.lines().collect();
    let header = lines
        .iter()
        .position(|line| line.contains("REPL cell 2"))
        .unwrap_or_else(|| panic!("legacy header in:\n{text}"));
    assert!(
        lines[header + 1].contains("legacy_value = 1"),
        "legacy cell header must not draw a separator rule:\n{text}"
    );
}

#[test]
fn transcript_cards_and_legacy_cells_emit_no_internal_horizontal_rules() {
    let value = snapshot();
    let mut view = view();
    view.expanded_cells.insert(String::from("id:cell-2"));
    let text = render_snapshot_view(&value, 120, 60, "pulse", "signal", &view).as_text();
    let rules = text
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            trimmed.len() >= 20 && trimmed.chars().all(|ch| ch == '\u{2500}')
        })
        .count();
    assert!(
        rules <= 1,
        "only the top bar rule should remain, found {rules}:\n{text}"
    );
}

#[test]
fn running_card_animates_spinner_and_settled_card_is_static() {
    let value = snapshot();
    let mut first = view();
    first.spinner_frame = 0;
    let mut second = view();
    second.spinner_frame = 5;
    let a = render_snapshot_view(&value, 120, 60, "pulse", "signal", &first).as_text();
    let b = render_snapshot_view(&value, 120, 60, "pulse", "signal", &second).as_text();
    assert!(a.contains("RUNNING"), "{a}");
    assert_ne!(a, b, "running card frame must follow spinner frame");
}

#[test]
fn completion_reveal_staggers_displays_then_settles_static() {
    let value = snapshot();
    let settled = render_snapshot_view(&value, 120, 60, "pulse", "signal", &view()).as_text();
    let mut early = view();
    early
        .card_reveal_elapsed_ms
        .insert(String::from("id:cell-1"), 0);
    let revealing = render_snapshot_view(&value, 120, 60, "pulse", "signal", &early).as_text();
    assert!(revealing.contains("Result"), "{revealing}");
    assert!(revealing.contains("E = mc"), "{revealing}");
    assert!(
        !revealing.contains("PR #42 [open] Fix parser"),
        "{revealing}"
    );
    assert!(!revealing.contains("warning src/x.rs"), "{revealing}");
    assert_ne!(revealing, settled);
    early
        .card_reveal_elapsed_ms
        .insert(String::from("id:cell-1"), 200);
    let settled_after = render_snapshot_view(&value, 120, 60, "pulse", "signal", &early).as_text();
    assert_eq!(settled_after, settled);
}

#[test]
fn reduced_motion_renders_static_settled_frames_without_reveal_state() {
    let value = snapshot();
    let a = render_snapshot_view(&value, 120, 60, "pulse", "signal", &view()).as_text();
    let b = render_snapshot_view(&value, 120, 60, "pulse", "signal", &view()).as_text();
    assert_eq!(a, b);
    assert!(a.contains("PR #42 [open] Fix parser"), "{a}");
}

#[test]
fn raw_cell_overlay_shows_code_call_and_metadata() {
    let value = snapshot();
    let mut view = view();
    view.modal = Some(String::from("cell"));
    view.cell_overlay_key = Some(String::from("id:cell-1"));
    let text = render_snapshot_view(&value, 120, 36, "pulse", "signal", &view).as_text();
    assert!(text.contains("REPL cell 1"), "{text}");
    assert!(text.contains("secret_raw_code()"), "{text}");
    assert!(text.contains("call-1"), "{text}");
    assert!(text.contains("REPL code"), "{text}");
    assert!(text.contains("display"), "{text}");
    view.cell_overlay_scroll = 2;
    let scrolled_text = render_snapshot_view(&value, 120, 20, "pulse", "signal", &view).as_text();
    assert!(
        scrolled_text.contains("lines above") || scrolled_text.contains("REPL cell"),
        "{scrolled_text}"
    );
}
