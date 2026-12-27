// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::expect_used, clippy::field_reassign_with_default)]

use automata_tui::style::StyleCatalog;
use automata_tui::{ViewState, render_snapshot_view};
use serde_json::json;

fn pulse_view() -> ViewState {
    let mut view = ViewState::default();
    view.style_spec = StyleCatalog::bundled()
        .get("pulse")
        .cloned()
        .expect("pulse style");
    view
}

#[test]
fn pulse_frame_uses_statusline_header_and_cyan_magenta_palette() {
    let snapshot = json!({
        "status": "complete",
        "session": {
            "id": "s1", "title": "Pulse task", "branch": "feat/pulse",
            "model": "deepseek-flash", "status": "complete"
        },
        "workspace": {"name": "automata"},
        "context": {"used": 51200, "window": 1_048_576, "percent": 5},
        "effort": {"level": "high"},
        "subagents": [
            {"id": "a", "status": "running", "task": "Inspect parser"}
        ],
        "transcript": [
            {"type": "user", "id": "u1", "text": "Hello pulse"}
        ]
    });
    let view = pulse_view();
    let buffer = render_snapshot_view(&snapshot, 120, 36, "pulse", "signal", &view);
    let text = buffer.as_text();
    assert!(text.contains("\u{03bb} automata /"), "{text}");
    assert!(text.contains("deepseek-flash"), "{text}");
    assert!(text.contains("ctx 5%"), "{text}");
    assert!(text.contains("1 agents"), "{text}");
    assert!(text.contains("Complete"), "{text}");
    assert!(text.contains("F1 help"), "{text}");
    assert!(
        !text.contains("Subagents ("),
        "pulse hides the sidebar: {text}"
    );
    let coloured = automata_tui::render_snapshot_coloured(&snapshot, 120, 36, "pulse");
    assert!(
        coloured.contains("38;2;90;216;230"),
        "pulse accent truecolor is not applied"
    );
    assert!(
        coloured.contains("38;2;240;104;200"),
        "pulse magenta link truecolor is not applied"
    );
}

#[test]
fn pulse_welcome_card_renders_for_empty_transcript_only_in_pulse() {
    let snapshot = json!({
        "status": "idle",
        "session": {"id": "s1", "title": "New session", "branch": "main", "model": "deepseek-flash"},
        "workspace": {"name": "automata"},
        "context": {"used": 0, "window": 1_048_576, "percent": 0},
        "sessions": [
            {"id": "s1", "title": "New session", "active": true},
            {"id": "s2", "title": "Earlier task", "active": false}
        ],
        "transcript": []
    });
    let view = pulse_view();
    let pulse = render_snapshot_view(&snapshot, 120, 36, "pulse", "signal", &view).as_text();
    assert!(pulse.contains("START HERE"), "{pulse}");
    assert!(pulse.contains("Earlier task"), "{pulse}");
    assert!(pulse.contains("Ctrl-P"), "{pulse}");
    let mut loom = ViewState::default();
    loom.style_spec = StyleCatalog::bundled().get("loom").cloned().expect("loom");
    let other = render_snapshot_view(&snapshot, 120, 36, "loom", "ayu-slate", &loom).as_text();
    assert!(!other.contains("START HERE"), "{other}");
}
