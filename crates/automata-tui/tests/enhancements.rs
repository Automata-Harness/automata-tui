use automata_tui::options::CellDefault;
use automata_tui::tabs::Tab;
use automata_tui::{ViewState, render_snapshot_view};
use serde_json::json;

fn base_snapshot() -> serde_json::Value {
    json!({
        "status": "complete",
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "session": {"id": "s1", "title": "Session one", "branch": "main", "model": "deepseek-v4.1-flash-1214", "provider": "refuseless", "agent": "implementer", "status": "complete", "effort": "medium"},
        "sessions": [
            {"id": "s1", "title": "Session one", "status": "complete", "cells": 0, "active": true, "updated_at": 3},
            {"id": "s2", "title": "Session two", "status": "idle", "cells": 0, "active": false, "updated_at": 2}
        ],
        "open_sessions": [
            {"id": "s1", "title": "Session one", "status": "complete", "cells": 0, "active": true, "updated_at": 3},
            {"id": "s2", "title": "Session two", "status": "idle", "cells": 0, "active": false, "updated_at": 2}
        ],
        "workspace": {"name": "workspace", "path": "/tmp/opencode/workspace"},
        "transcript": [],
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
    })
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

fn render(snapshot: &serde_json::Value, view: &ViewState) -> String {
    render_snapshot_view(snapshot, 100, 30, "ayu-slate", "ayu-slate", view).as_text()
}

#[test]
fn composer_no_longer_shows_skin_or_theme_chips() {
    let snapshot = base_snapshot();
    let text = render(&snapshot, &view(Tab::Conversation));
    assert!(!text.contains("theme ayu-slate"), "{text}");
    assert!(!text.contains("ayu-slate ▾"), "{text}");
    assert!(text.contains("deepseek-v4.1-flash-1214 ▾"), "{text}");
    assert!(text.contains("effort medium ▾"), "{text}");
    assert!(text.contains("build ▾"), "{text}");
}

#[test]
fn repl_cell_collapses_whole_body_and_expands() {
    let mut snapshot = base_snapshot();
    let code = (0..45)
        .map(|n| format!("line_{n:02} = {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    snapshot["repl"] = json!({
        "count": 1,
        "annotations": [],
        "cells": [{"n": 0, "state": "ok", "duration": "0.1s", "code": code, "stdout": "tail output marker\n", "result": "", "annotations": []}]
    });
    let mut view = view(Tab::Repl);
    let collapsed = render(&snapshot, &view);
    assert!(collapsed.contains("REPL cell 0"), "{collapsed}");
    assert!(collapsed.contains("1 stdout line"), "{collapsed}");
    assert!(!collapsed.contains("line_00"), "{collapsed}");
    assert!(!collapsed.contains("tail output marker"), "{collapsed}");
    // Expanding the cell reveals its code and output.
    view.toggle_cell("cell:0", CellDefault::Closed);
    let expanded = render(&snapshot, &view);
    assert!(expanded.contains("line_00"), "{expanded}");
    view.scroll = 999;
    let bottom = render(&snapshot, &view);
    assert!(bottom.contains("line_44"), "{bottom}");
    assert!(bottom.contains("tail output marker"), "{bottom}");
}

#[test]
fn failed_repl_cells_default_expanded_and_running_cells_show_tail() {
    let mut snapshot = base_snapshot();
    snapshot["repl"] = json!({
        "count": 2,
        "annotations": [],
        "cells": [
            {"n": 0, "state": "error", "duration": "0.1s", "code": "boom()",
             "stdout": "", "result": "", "traceback": "Traceback: boom", "annotations": []},
            {"n": 1, "state": "running", "duration": "0.1s", "code": "work()",
             "stdout": "first\nsecond\nthird\nfourth\n", "result": "", "annotations": []}
        ]
    });
    let view = view(Tab::Repl);
    let rendered = render(&snapshot, &view);
    assert!(rendered.contains("boom()"), "{rendered}");
    assert!(rendered.contains("Traceback: boom"), "{rendered}");
    assert!(!rendered.contains("work()"), "{rendered}");
    assert!(!rendered.contains("first"), "{rendered}");
    assert!(rendered.contains("fourth"), "{rendered}");
}

#[test]
fn context_round_scrolls_to_the_bottom_of_long_messages() {
    let mut snapshot = base_snapshot();
    let body = (0..50)
        .map(|n| format!("instruction_{n:02} = value"))
        .collect::<Vec<_>>()
        .join("\n");
    snapshot["context"]["rounds"] = json!([{
        "turn": 1, "round": 1, "prompt_tokens": 10, "completion_tokens": 2,
        "messages": [{"role": "system", "n": 1, "tokens_est": 20, "text": body}]
    }]);
    let mut view = view(Tab::System);
    let top = render(&snapshot, &view);
    assert!(top.contains("instruction_00"), "{top}");
    assert!(!top.contains("instruction_49"), "{top}");
    view.scroll = 999;
    let bottom = render(&snapshot, &view);
    assert!(bottom.contains("instruction_49"), "{bottom}");
    assert!(bottom.contains("round 1/1"), "{bottom}");
}

#[test]
fn cached_tab_documents_match_uncached_and_invalidate_on_generation() {
    let mut snapshot = base_snapshot();
    snapshot["repl"] = json!({
        "count": 1,
        "annotations": [],
        "cells": [{"n": 0, "state": "ok", "duration": "0.1s", "code": "value = 1", "stdout": "line\n", "result": "", "annotations": []}]
    });
    snapshot["context"]["rounds"] = json!([{
        "turn": 1, "round": 1, "prompt_tokens": 1, "completion_tokens": 1,
        "messages": [{"role": "system", "n": 1, "tokens_est": 2, "text": "hello context"}]
    }]);
    for tab in [Tab::Conversation, Tab::Repl, Tab::System] {
        let mut fresh = view(tab);
        let mut cached = view(tab);
        cached.render_generation = Some(1);
        if tab == Tab::Repl {
            fresh.toggle_cell("cell:0", CellDefault::Closed);
            cached.toggle_cell("cell:0", CellDefault::Closed);
        }
        let first = render(&snapshot, &cached);
        let second = render(&snapshot, &cached);
        let reference = render(&snapshot, &fresh);
        assert_eq!(first, second, "{tab:?} cache reuse changed the frame");
        assert_eq!(first, reference, "{tab:?} cache differs from uncached");
        if tab == Tab::Repl {
            snapshot["repl"]["cells"][0]["code"] = json!("value = 2");
        }
        if tab == Tab::System {
            snapshot["context"]["rounds"][0]["messages"][0]["text"] = json!("new context");
        }
        if tab == Tab::Conversation {
            snapshot["transcript"] = json!([{"type": "user", "id": "u1", "text": "changed"}]);
        }
        cached.render_generation = Some(2);
        let changed = render(&snapshot, &cached);
        assert_ne!(first, changed, "{tab:?} stale after generation bump");
        snapshot = base_snapshot();
        snapshot["repl"] = json!({
            "count": 1,
            "annotations": [],
            "cells": [{"n": 0, "state": "ok", "duration": "0.1s", "code": "line_0 = 0\nline_1 = 1\nline_2 = 2", "stdout": "line\n", "result": "", "annotations": []}]
        });
        snapshot["context"]["rounds"] = json!([{
            "turn": 1, "round": 1, "prompt_tokens": 1, "completion_tokens": 1,
            "messages": [{"role": "system", "n": 1, "tokens_est": 2, "text": "hello context"}]
        }]);
    }
}

#[test]
fn closed_tabs_are_separate_from_living_sessions_and_empty_state_exists() {
    let mut snapshot = base_snapshot();
    snapshot["open_sessions"] = json!([
        {"id": "s2", "title": "Session two", "status": "idle", "cells": 0, "active": true, "updated_at": 2}
    ]);
    snapshot["session"]["id"] = json!("s2");
    let text = render(&snapshot, &view(Tab::Conversation));
    assert!(text.contains("Session two"), "{text}");
    assert!(
        !text.lines().nth(2).unwrap_or("").contains("Session one"),
        "{text}"
    );
    snapshot["open_sessions"] = json!([]);
    let empty = render(&snapshot, &view(Tab::Conversation));
    assert!(empty.contains("No open session tab"), "{empty}");
    assert!(empty.contains("Ctrl-P"), "{empty}");
}

#[test]
fn session_tab_marquee_reveals_the_suffix_and_close_mark_on_hover() {
    let mut snapshot = base_snapshot();
    let long = "Very long active session title that should reveal its suffix";
    snapshot["sessions"][0]["title"] = json!(long);
    snapshot["open_sessions"][0]["title"] = json!(long);
    let mut view = view(Tab::Conversation);
    let cycle = automata_tui::render::session_tab_marquee_cycle(&snapshot, &view, 80)
        .unwrap_or_else(|| panic!("overflow"));
    assert!(cycle > 20);
    let static_text = render(&snapshot, &view);
    assert!(static_text.contains("Very long active"), "{static_text}");
    view.marquee_tick = 30;
    let moved = render(&snapshot, &view);
    assert_ne!(static_text, moved);
    view.hovered = Some(String::from("session:s1"));
    let hovered = render(&snapshot, &view);
    assert!(hovered.contains('✕'), "{hovered}");
}

#[test]
fn sessions_modal_has_filter_mode_wrapped_title_and_delete_warning() {
    let mut snapshot = base_snapshot();
    let long = "A session title that is long enough to require wrapping inside the modal";
    snapshot["sessions"][0]["title"] = json!(long);
    let mut view = view(Tab::Conversation);
    view.modal = Some(String::from("sessions"));
    view.flow.sessions_filter_mode = true;
    view.sessions_query = String::from("session");
    let filtered = render(&snapshot, &view);
    assert!(filtered.contains("Filter: session"), "{filtered}");
    view.flow.sessions_filter_mode = false;
    view.sessions_selected_id = Some(String::from("s1"));
    view.sessions_delete_armed = Some(String::from("s1"));
    view.sessions_delete_armed_at = Some(std::time::Instant::now());
    let armed = render(&snapshot, &view);
    assert!(armed.contains("Press d again to delete"), "{armed}");
    assert!(armed.contains("require wrapping"), "{armed}");
}
