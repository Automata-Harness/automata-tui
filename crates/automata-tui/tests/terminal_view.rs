// SPDX-License-Identifier: MIT OR Apache-2.0
//! T-13 TUI terminal view state/golden tests.

use std::fs;
use std::path::PathBuf;

use automata_tui::style::ReplStyle;
use automata_tui::tabs::Tab;
use automata_tui::{ViewState, render_snapshot, render_snapshot_view, render_snapshot_view_frame};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Observer {
    Owner,
    Observer,
}

fn snapshot(observer: Observer) -> Value {
    let observer = matches!(observer, Observer::Observer);
    let mut value = json!({
        "epoch": 1,
        "revision": 2,
        "status": "complete",
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "read_only": observer,
        "observer": observer,
        "session": {
            "id": "sess_terminal", "title": "Terminal workspace", "branch": "main",
            "model": "deepseek-v4.1-flash-1214", "provider": "refuseless",
            "agent": "implementer", "status": "complete", "effort": "medium"
        },
        "sessions": [
            {"id": "sess_terminal", "title": "Terminal workspace", "status": "complete", "cells": 2, "active": true, "updated_at": 2}
        ],
        "open_sessions": [
            {"id": "sess_terminal", "title": "Terminal workspace", "status": "complete", "cells": 2, "active": true, "updated_at": 2}
        ],
        "workspace": {"name": "workspace", "path": "/tmp/opencode/workspace"},
        "transcript": [
            {"type": "user", "id": "u-terminal", "text": "Inspect the terminal transcript."},
            {"type": "cell", "id": "legacy-cell", "n": 0, "terminal_id": "main", "code": "print('legacy cell must not render as a REPL card')", "state": "ok", "stdout": "legacy\n", "result": "", "annotations": []}
        ],
        "context": {"used": 10, "window": 1000, "percent": 1, "rounds": []},
        "repl": {"count": 0, "annotations": [], "cells": []},
        "instructions": [],
        "symbols": [],
        "subagents": [],
        "models": [],
        "agents": [],
        "provider": {"name": "refuseless", "auth": "present", "status": "ready"},
        "plugins": [],
        "run": {"model": "m", "turns": 0, "events": []},
        "effort": {"level": "medium", "model": "deepseek-v4.1-flash-1214", "offered": ["low", "medium"]}
    });
    let main_events = json!([
        {"schema": "automata.terminal-event.v1", "seq": 1, "ts_ms": 1000, "chat_session_id": "sess_terminal", "terminal_id": "main", "run_id": "main-run-1", "kind": "run_started", "cursor": "c0:1", "read_only": observer, "payload": {"run_id": "main-run-1", "kind": "run_boundary", "state": "ok", "text": "print('main ready')\n21 * 2"}},
        {"schema": "automata.terminal-event.v1", "seq": 2, "ts_ms": 2000, "chat_session_id": "sess_terminal", "terminal_id": "main", "run_id": "main-run-1", "kind": "output_delta", "cursor": "c0:2", "read_only": observer, "payload": {"text": "main ready\n42", "stream": "stdout"}},
        {"schema": "automata.terminal-event.v1", "seq": 3, "ts_ms": 3000, "chat_session_id": "sess_terminal", "terminal_id": "main", "run_id": "main-run-1", "kind": "semantic_cell", "cursor": "c0:3", "read_only": observer, "payload": {"cell": "diff", "path": "note.py", "summary": "Edited note.py", "diff": "--- a/note.py\n+++ b/note.py\n@@ -1 +1 @@\n-old\n+new\n"}},
        {"schema": "automata.terminal-event.v1", "seq": 4, "ts_ms": 4000, "chat_session_id": "sess_terminal", "terminal_id": "main", "run_id": "main-run-1", "kind": "semantic_cell", "cursor": "c0:4", "read_only": observer, "payload": {"cell": "table", "columns": ["file", "result"], "rows": [["note.py", "ok"]]}},
        {"schema": "automata.terminal-event.v1", "seq": 5, "ts_ms": 5000, "chat_session_id": "sess_terminal", "terminal_id": "main", "run_id": "main-run-1", "kind": "semantic_cell", "cursor": "c0:5", "read_only": observer, "payload": {"cell": "markdown", "text": "**Edited** note.py safely"}},
        {"schema": "automata.terminal-event.v1", "seq": 6, "ts_ms": 6000, "chat_session_id": "sess_terminal", "terminal_id": "main", "run_id": "main-run-1", "kind": "run_finished", "cursor": "c0:6", "read_only": observer, "payload": {"run_state": "ok", "exception": null}},
        {"schema": "automata.terminal-event.v1", "seq": 7, "ts_ms": 7000, "chat_session_id": "sess_terminal", "terminal_id": "main", "run_id": null, "kind": "mystery_event", "cursor": "c0:7", "read_only": observer, "payload": {"text": "unknown event fallback"}}
    ]);
    let worker_events = json!([
        {"schema": "automata.terminal-event.v1", "seq": 1, "ts_ms": 1000, "chat_session_id": "sess_terminal", "terminal_id": "worker", "run_id": "worker-run-1", "kind": "run_started", "cursor": "c0:1", "read_only": observer, "payload": {"run_id": "worker-run-1", "kind": "run_boundary", "state": "running", "text": "print('live line')"}},
        {"schema": "automata.terminal-event.v1", "seq": 2, "ts_ms": 2000, "chat_session_id": "sess_terminal", "terminal_id": "worker", "run_id": "worker-run-1", "kind": "output_delta", "cursor": "c0:2", "read_only": observer, "payload": {"text": "live line\n", "stream": "stdout"}}
    ]);
    let build_events = json!([
        {"schema": "automata.terminal-event.v1", "seq": 1, "ts_ms": 1000, "chat_session_id": "sess_terminal", "terminal_id": "build", "run_id": "build-run-1", "kind": "output_delta", "cursor": "c0:1", "read_only": observer, "payload": {"text": "built\n"}}
    ]);
    let retired_events = json!([
        {"schema": "automata.terminal-event.v1", "seq": 1, "ts_ms": 1000, "chat_session_id": "sess_terminal", "terminal_id": "retired", "run_id": null, "kind": "terminal_state", "cursor": "c0:1", "read_only": observer, "payload": {"state": "terminated"}}
    ]);
    value["terminals"] = json!([
        {"schema": "automata.terminal.v1", "id": "main", "chat_session_id": "sess_terminal", "kind": "python", "state": "idle", "owner_chat_session_id": "sess_terminal", "read_only": observer, "purpose": "primary python", "created_at_ms": 0, "cursor": "c0:7", "unread": 2, "active_run_id": null, "program": null, "tools_executed": ["automata.terminal.run", "automata.fs.edit", "automata.git.diff", "automata.knowledge.refresh"], "events": main_events, "runs": []},
        {"schema": "automata.terminal.v1", "id": "worker", "chat_session_id": "sess_terminal", "kind": "python", "state": "running", "owner_chat_session_id": "sess_terminal", "read_only": observer, "purpose": "worker build", "created_at_ms": 0, "cursor": "c0:2", "unread": 0, "active_run_id": "worker-run-1", "program": null, "tools_executed": ["automata.terminal.run", "automata.knowledge.search"], "events": worker_events, "runs": []},
        {"schema": "automata.terminal.v1", "id": "build", "chat_session_id": "sess_terminal", "kind": "program", "state": "exited", "owner_chat_session_id": "sess_terminal", "read_only": observer, "purpose": "build program", "created_at_ms": 0, "cursor": "c0:1", "unread": 0, "active_run_id": null, "program": null, "tools_executed": ["automata.terminal.start", "automata.terminal.status"], "events": build_events, "runs": []},
        {"schema": "automata.terminal.v1", "id": "retired", "chat_session_id": "sess_terminal", "kind": "python", "state": "terminated", "owner_chat_session_id": "sess_terminal", "read_only": observer, "purpose": "retired terminal", "created_at_ms": 0, "cursor": "c0:1", "unread": 0, "active_run_id": null, "program": null, "tools_executed": ["automata.terminal.run", "automata.todo.block_item"], "events": retired_events, "runs": []}
    ]);
    value
}

fn view(tab: Tab) -> ViewState {
    let mut view = ViewState::default();
    view.tab = tab;
    view.style_spec = automata_tui::style::StyleSpec::builtin("ayu-slate")
        .unwrap_or_else(|| panic!("bundled ayu-slate style"));
    view.theme_override = automata_tui::custom::UiCatalogs::bundled()
        .themes
        .get("ayu-slate")
        .ok()
        .cloned();
    view
}

#[test]
fn terminal_view_golden_and_states() {
    let owner = snapshot(Observer::Owner);
    let first = render_snapshot(&owner, 120, 48, "ayu-slate");
    let second = render_snapshot(&owner, 120, 48, "ayu-slate");
    let text = first.as_text();
    assert_eq!(
        text,
        second.as_text(),
        "terminal frames must be deterministic"
    );
    let repl = view(Tab::Repl);
    let repl_text =
        render_snapshot_view(&owner, 120, 48, "ayu-slate", "ayu-slate", &repl).as_text();
    for marker in [
        "Terminals",
        "main \u{00b7} idle \u{00b7} 2 unread",
        "worker \u{00b7} running",
        "build \u{00b7} exited",
        "retired \u{00b7} terminated",
        "[main] primary python",
        "REPL-Tools: automata.terminal.run, automata.fs.edit",
        "run 01",
        "2 stdout lines \u{00b7} 3 semantic \u{00b7} 1 note",
    ] {
        assert!(
            repl_text.contains(marker),
            "missing {marker} in:\n{repl_text}"
        );
    }
    assert!(!repl_text.contains("diff note.py"), "{repl_text}");
    assert!(!repl_text.contains("+new"), "{repl_text}");
    let mut expanded_view = view(Tab::Repl);
    expanded_view
        .expanded_cells
        .insert(String::from("run:main:main-run-1"));
    let expanded_text =
        render_snapshot_view(&owner, 120, 48, "ayu-slate", "ayu-slate", &expanded_view).as_text();
    for marker in ["diff note.py", "+new", "table", "unknown event fallback"] {
        assert!(
            expanded_text.contains(marker),
            "missing {marker} in expanded terminal:\n{expanded_text}"
        );
    }
    let mut worker_view = view(Tab::Repl);
    worker_view.repl_selected = 1;
    let worker_text =
        render_snapshot_view(&owner, 120, 48, "ayu-slate", "ayu-slate", &worker_view).as_text();
    assert!(
        worker_text.contains("[worker] worker build"),
        "{worker_text}"
    );
    assert!(
        worker_text.contains("REPL-Tools: automata.terminal.run, automata.knowledge.search"),
        "{worker_text}"
    );
    assert!(
        !worker_text.contains("[main] primary python"),
        "{worker_text}"
    );
    let mut retired_view = view(Tab::Repl);
    retired_view.repl_selected = 3;
    let retired_text =
        render_snapshot_view(&owner, 120, 48, "ayu-slate", "ayu-slate", &retired_view).as_text();
    assert!(
        retired_text.contains("[retired] retired terminal"),
        "{retired_text}"
    );
    assert!(retired_text.contains("terminated"), "{retired_text}");
    assert!(!repl_text.contains("REPL cell"), "{repl_text}");
    assert!(
        !repl_text.contains("legacy cell must not render"),
        "{repl_text}"
    );
    let golden =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/terminal-view-120x48.txt");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        fs::write(&golden, &repl_text).unwrap_or_else(|_| panic!("write terminal golden"));
    }
    let expected = fs::read_to_string(&golden).unwrap_or_else(|_| panic!("read terminal golden"));
    assert_eq!(repl_text, expected);
}

#[test]
fn terminal_repl_styles_render_distinct_chrome() {
    let owner = snapshot(Observer::Owner);
    let render = |style| {
        let mut view_state = view(Tab::Repl);
        view_state.repl_style_override = Some(style);
        view_state
            .expanded_cells
            .insert(String::from("run:main:main-run-1"));
        render_snapshot_view(&owner, 120, 48, "ayu-slate", "ayu-slate", &view_state).as_text()
    };
    let notebook = render(ReplStyle::Notebook);
    let ledger = render(ReplStyle::Ledger);
    let instrument = render(ReplStyle::Instrument);
    assert_ne!(notebook, ledger, "notebook and ledger must differ");
    assert_ne!(notebook, instrument, "notebook and instrument must differ");
    assert_ne!(ledger, instrument, "ledger and instrument must differ");
    for text in [&notebook, &ledger, &instrument] {
        assert!(text.contains("main-run-1"), "replay browser missing");
        assert!(text.contains("diff note.py"), "diff cell missing");
        assert!(text.contains("REPLAY & JOURNAL"), "replay header missing");
    }
}

#[test]
fn observer_has_no_input_affordance_and_repl_tab_uses_terminal_view() {
    let observer = snapshot(Observer::Observer);
    let view_state = view(Tab::Conversation);
    let (buffer, hitmap) =
        render_snapshot_view_frame(&observer, 120, 48, "ayu-slate", "ayu-slate", &view_state);
    let text = buffer.as_text();
    assert!(
        text.contains("OBSERVER · READ-ONLY") || text.contains("READ-ONLY"),
        "{text}"
    );
    assert!(text.contains("READ-ONLY"), "{text}");
    assert!(
        text.contains("unknown event fallback") || text.contains("Terminals"),
        "{text}"
    );
    assert!(
        hitmap
            .regions()
            .iter()
            .all(|region| !region.id.starts_with("composer.")),
        "observer must not expose composer/input regions"
    );
    let repl = view(Tab::Repl);
    let repl_text =
        render_snapshot_view(&observer, 120, 48, "ayu-slate", "ayu-slate", &repl).as_text();
    assert!(repl_text.contains("Terminals"), "{repl_text}");
    assert!(repl_text.contains("OBSERVER"), "{repl_text}");
    assert!(repl_text.contains("[main]"), "{repl_text}");
    assert!(!repl_text.contains("REPL cell"), "{repl_text}");
    assert!(
        !repl_text.contains("legacy cell must not render"),
        "{repl_text}"
    );
}

#[test]
fn terminal_rework_switcher_replay_resize_themes_and_observer() {
    let owner = snapshot(Observer::Owner);
    for (width, height, style, theme) in [
        (120, 48, "ayu-slate", "ayu-slate"),
        (120, 48, "loom", "ayu-light"),
        (80, 24, "loom", "ayu-dark"),
        (60, 16, "loom", "tokyo-night"),
    ] {
        let mut view_state = view(Tab::Repl);
        view_state.theme_override = Some(
            automata_tui::custom::UiCatalogs::bundled()
                .themes
                .get(theme)
                .unwrap_or_else(|_| panic!("theme"))
                .clone(),
        );
        view_state
            .expanded_cells
            .insert(String::from("run:main:main-run-1"));
        let first =
            render_snapshot_view(&owner, width, height, style, theme, &view_state).as_text();
        let second =
            render_snapshot_view(&owner, width, height, style, theme, &view_state).as_text();
        assert_eq!(first, second, "deterministic {width}x{height} {theme}");
        assert!(first.contains("Terminals"), "switcher missing:\n{first}");
        assert!(
            first.contains("main \u{00b7} idle"),
            "terminal tabs missing:\n{first}"
        );
        assert!(first.contains("[main]"), "main terminal missing:\n{first}");
        if width >= 120 && height >= 48 {
            assert!(
                first.contains("REPLAY & JOURNAL"),
                "replay browser missing:\n{first}"
            );
            assert!(
                first.contains("main-run-1"),
                "journal run missing:\n{first}"
            );
            assert!(
                !first.contains("snapshot-rev-"),
                "unrecorded generation must not invent a snapshot revision:\n{first}"
            );
            assert!(
                first.contains("re-execution can diverge"),
                "divergence note missing:\n{first}"
            );
        }
        if width >= 120 && height >= 48 {
            assert!(
                first.contains("diff note.py"),
                "semantic diff missing:\n{first}"
            );
        }
        assert!(!first.contains('\u{1b}'), "ANSI leaked into plain frame");
        for row in first.lines() {
            assert!(
                unicode_width::UnicodeWidthStr::width(row) <= width,
                "row overflow at {width}x{height}: {row}"
            );
        }
    }
    let mut observer_view = view(Tab::Repl);
    let observer = snapshot(Observer::Observer);
    let (buffer, hitmap) =
        render_snapshot_view_frame(&observer, 120, 48, "ayu-slate", "ayu-slate", &observer_view);
    let text = buffer.as_text();
    assert!(text.contains("OBSERVER · READ-ONLY"), "{text}");
    assert!(text.contains("fork disabled"), "{text}");
    assert!(text.contains("REPLAY & JOURNAL"), "{text}");
    assert!(!text.contains("fork branches session"), "{text}");
    assert!(
        hitmap
            .regions()
            .iter()
            .all(|region| !region.id.starts_with("composer.")),
        "observer has no composer/input regions"
    );
    observer_view.tab = Tab::Conversation;
    let conversation =
        render_snapshot_view(&observer, 120, 48, "ayu-slate", "ayu-slate", &observer_view);
    assert!(conversation.as_text().contains("READ-ONLY"));
    let small = render_snapshot(&owner, 40, 10, "loom").as_text();
    assert!(small.contains("terminal too small"), "{small}");
    assert!(small.contains("60x16"), "{small}");
}

#[test]
fn terminal_view_bounds_events_and_plugin_region_overlay() {
    let mut events = Vec::new();
    for index in 0..600u64 {
        events.push(json!({
            "seq": index + 1,
            "cursor": format!("c0:{}", index + 1),
            "run_id": format!("run-{}", index / 3),
            "kind": if index % 3 == 0 { "run_started" } else { "output_delta" },
            "payload": {"run_id": format!("run-{}", index / 3), "text": "x", "state": "ok"}
        }));
    }
    let bounded = json!({
        "epoch": 1,
        "revision": 1,
        "style": "loom",
        "theme": "ayu-dark",
        "session": {"id": "chat", "title": "Bounded"},
        "terminals": [{
            "id": "main", "purpose": "bounded", "state": "idle", "unread": 0,
            "events": events
        }]
    });
    let mut view_state = view(Tab::Repl);
    view_state.theme_override = Some(
        automata_tui::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-dark")
            .unwrap_or_else(|_| panic!("ayu-dark"))
            .clone(),
    );
    let bounded_text =
        render_snapshot_view(&bounded, 120, 48, "loom", "ayu-dark", &view_state).as_text();
    assert!(
        bounded_text.contains("earlier event(s) omitted"),
        "bounded rendering notice missing:\n{bounded_text}"
    );

    let owner = snapshot(Observer::Owner);
    let overlay = automata_ui::regions::overlay_from_nodes(&json!([{
        "id": "transcript",
        "kind": "text",
        "title": "Overlay transcript",
        "text": "T33 overlay text",
        "hints": {"tui.token.bg": "surface", "tui.aria-label": "Transcript"}
    }]))
    .unwrap_or_else(|_| panic!("valid region overlay"));
    let merged =
        automata_ui::regions::merge_overlay(&overlay).unwrap_or_else(|_| panic!("merged overlay"));
    assert!(merged.replaced.contains(&String::from("transcript")));
    view_state.region_overlay = Some(overlay);
    let overlay_text =
        render_snapshot_view(&owner, 120, 48, "ayu-slate", "ayu-slate", &view_state).as_text();
    assert!(
        overlay_text.contains("T33 overlay text"),
        "plugin region overlay missing:\n{overlay_text}"
    );
    let protected = automata_ui::regions::overlay_from_nodes(&json!([{
        "id": "permission.prompt",
        "kind": "modal",
        "text": "claimed"
    }]))
    .err()
    .unwrap_or_else(|| panic!("protected region overlay must fail closed"));
    assert_eq!(protected.code(), "document.protected_region");
    let invalid = automata_ui::regions::overlay_from_nodes(&json!([{
        "id": "transcript",
        "kind": "text",
        "text": "bad",
        "hints": {"tui.token.bg": "#ff0000"}
    }]))
    .err()
    .unwrap_or_else(|| panic!("raw colour token override must fail closed"));
    assert_eq!(invalid.code(), "document.invalid_field");
}
