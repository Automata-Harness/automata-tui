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
    assert!(
        text.contains("ctx 51.2k/1.0M (5%)"),
        "context shows used, provider window and percent: {text}"
    );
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
    let mut other_view = ViewState::default();
    other_view.style_spec =
        automata_tui::style::StyleSpec::builtin("paper-editorial").expect("editorial custom style");
    other_view.style_spec.name = String::from("custom-editorial");
    let other = render_snapshot_view(&snapshot, 120, 36, "custom-editorial", "paper", &other_view)
        .as_text();
    assert!(!other.contains("START HERE"), "{other}");
}

#[test]
fn system_tab_shows_only_system_prompts() {
    let snapshot = json!({
        "status": "complete",
        "style": "pulse",
        "theme": "signal",
        "session": {"id": "s1", "title": "System", "branch": "main", "model": "m", "status": "complete"},
        "sessions": [],
        "open_sessions": [{"id": "s1", "title": "System", "status": "complete", "active": true}],
        "transcript": [],
        "context": {
            "used": 100, "window": 1000, "percent": 10,
            "rounds": [{
                "turn": 1, "round": 1, "prompt_tokens": 90, "completion_tokens": 10,
                "messages": [
                    {"role": "system", "n": 1, "tokens_est": 50, "text": "SYSTEM PROMPT BODY\n--- tools ---\ntool list"},
                    {"role": "user", "n": 2, "tokens_est": 10, "text": "USER PROMPT MARKER"},
                    {"role": "assistant", "n": 3, "tokens_est": 10, "text": "PROMPT ANSWER MARKER"},
                    {"role": "tool", "n": 4, "tokens_est": 10, "text": "TOOL RESULT MARKER"},
                    {"role": "user", "n": 5, "tokens_est": 10, "text": "PINNED USER CONTEXT MARKER"}
                ],
                "outline": [
                    {"id": "sys", "label": "System instructions", "kind": "system", "role": "system", "message": 0, "start_line": 0, "end_line": 0, "tokens_est": 25},
                    {"id": "tools", "label": "Tool surface", "kind": "tools", "role": "system", "message": 0, "start_line": 1, "end_line": 2, "tokens_est": 25},
                    {"id": "user", "label": "User context", "kind": "user", "role": "user", "message": 1, "start_line": 0, "end_line": 0, "tokens_est": 10},
                    {"id": "answer", "label": "Agent context", "kind": "assistant", "role": "assistant", "message": 2, "start_line": 0, "end_line": 0, "tokens_est": 10},
                    {"id": "context", "label": "Context parts", "kind": "context", "role": "user", "message": 4, "start_line": 0, "end_line": 0, "tokens_est": 10}
                ]
            }]
        },
        "instructions": [{
            "n": 1, "name": "AGENTS.md", "kind": "workspace", "source": "AGENTS.md",
            "tokens": 20, "active": true, "precedence": 1, "hash": "abc",
            "injected": "every turn", "preview": "INSTRUCTION FRAGMENT BODY"
        }],
        "repl": {"count": 0, "annotations": []}
    });
    let mut view = pulse_view();
    view.tab = automata_tui::tabs::Tab::System;
    let text = render_snapshot_view(&snapshot, 120, 40, "pulse", "signal", &view).as_text();
    assert!(text.contains("SYSTEM PROMPT BODY"), "{text}");
    assert!(text.contains("tool list"), "{text}");
    assert!(text.contains("INSTRUCTION FRAGMENT BODY"), "{text}");
    for hidden in [
        "USER PROMPT MARKER",
        "PROMPT ANSWER MARKER",
        "TOOL RESULT MARKER",
        "PINNED USER CONTEXT MARKER",
    ] {
        assert!(
            !text.contains(hidden),
            "System tab leaked {hidden}:\n{text}"
        );
    }
    assert!(
        !text.contains("Context"),
        "old Context tab label leaked: {text}"
    );
}

#[test]
fn symbols_inspect_value_without_annotate() {
    let snapshot = json!({
        "status": "complete",
        "style": "pulse",
        "theme": "signal",
        "session": {"id": "s1", "title": "Symbols", "branch": "main", "model": "m", "status": "complete"},
        "sessions": [],
        "open_sessions": [{"id": "s1", "title": "Symbols", "status": "complete", "active": true}],
        "transcript": [],
        "context": {"rounds": []},
        "repl": {"count": 1, "annotations": [], "cells": [
            {"n": 0, "state": "ok", "duration": "0.1s", "code": "answer = 42", "stdout": "", "result": "42", "annotations": []}
        ]},
        "symbols": [
            {"terminal_id": "main", "name": "answer", "kind": "variable", "size": 2, "date": 0, "cell_n": 0, "signature": "answer = 42", "note": "the answer"}
        ]
    });
    let mut view = pulse_view();
    view.tab = automata_tui::tabs::Tab::Symbols;
    let collapsed = render_snapshot_view(&snapshot, 120, 36, "pulse", "signal", &view).as_text();
    assert!(collapsed.contains("answer"), "{collapsed}");
    assert!(!collapsed.contains("Annotate"), "{collapsed}");
    assert!(!collapsed.contains("n annotate"), "{collapsed}");
    assert!(!collapsed.contains("value:"), "{collapsed}");
    view.expanded_symbols.insert(String::from("main:answer"));
    let expanded = render_snapshot_view(&snapshot, 120, 36, "pulse", "signal", &view).as_text();
    assert!(expanded.contains("value:"), "{expanded}");
    assert!(expanded.contains("42"), "{expanded}");
    assert!(expanded.contains("answer = 42"), "{expanded}");
    assert!(
        expanded.contains("inspect") && expanded.contains("collapse"),
        "{expanded}"
    );
}

#[test]
fn terminals_and_subagents_have_no_system_or_delegate_prompts() {
    let snapshot = json!({
        "status": "complete",
        "style": "pulse",
        "theme": "signal",
        "session": {"id": "s1", "title": "Views", "branch": "main", "model": "m", "status": "complete"},
        "sessions": [],
        "open_sessions": [{"id": "s1", "title": "Views", "status": "complete", "active": true}],
        "transcript": [],
        "context": {"rounds": []},
        "instructions": [{"name": "role", "preview": "SYSTEM INSTRUCTION LEAK"}],
        "terminals": [{"id": "main", "purpose": "python", "state": "idle", "events": [], "runs": []}],
        "subagents": [{"id": "sub1", "status": "running", "task": "Check parser", "model": "m", "tokens": 10}],
        "repl": {"count": 0, "annotations": []}
    });
    let mut view = pulse_view();
    view.tab = automata_tui::tabs::Tab::Repl;
    let terminals = render_snapshot_view(&snapshot, 120, 36, "pulse", "signal", &view).as_text();
    assert!(
        !terminals.contains("SYSTEM INSTRUCTION LEAK"),
        "{terminals}"
    );
    assert!(!terminals.contains("LLM-created terminals"), "{terminals}");
    assert!(!terminals.contains("select one to inspect"), "{terminals}");
    view.tab = automata_tui::tabs::Tab::Subagents;
    let subagents = render_snapshot_view(&snapshot, 120, 36, "pulse", "signal", &view).as_text();
    assert!(!subagents.contains("Delegate via ai.agents"), "{subagents}");
    assert!(subagents.contains("Check parser"), "{subagents}");
}

#[test]
fn pulse_is_default_and_sidebar_styles_are_retired() {
    let catalogs = automata_tui::custom::UiCatalogs::bundled();
    assert_eq!(catalogs.default_style.as_deref(), Some("pulse"));
    assert_eq!(catalogs.default_theme.as_deref(), Some("signal"));
    assert_eq!(catalogs.styles.names().first().copied(), Some("pulse"));
    for style in catalogs.styles.styles() {
        assert!(
            !style.sidebar.is_on(),
            "sidebar style available: {}",
            style.name
        );
    }
    for retired in [
        "ayu-slate",
        "loom",
        "signal",
        "atrium",
        "foundry",
        "orchid-blueprint",
    ] {
        assert!(
            catalogs.styles.get(retired).is_none(),
            "retired style still listed: {retired}"
        );
    }
}

#[test]
fn plugin_control_cannot_restore_sidebar_styles_or_replace_pulse_default() {
    let mut catalogs = automata_tui::custom::UiCatalogs::bundled();
    catalogs
        .apply_plugin_control(&serde_json::json!({
            "version": 2,
            "default_style": "ayu-slate",
            "default_theme": "ayu-slate",
            "styles": [
                {"name": "ayu-slate", "label": "Ayu Slate", "sidebar": true, "sidebar_width": 28, "sidebar_min_width": 100},
                {"name": "compact", "label": "Compact", "sidebar": false, "sidebar_width": 22, "sidebar_min_width": 90}
            ],
            "themes": [{"name": "plugin-theme", "base": "signal", "tokens": {"accent": "#ffb454"}}]
        }))
        .expect("plugin control applies while filtering retired sidebar styles");
    assert_eq!(catalogs.default_style.as_deref(), Some("pulse"));
    assert_eq!(catalogs.default_theme.as_deref(), Some("signal"));
    assert!(catalogs.styles.get("ayu-slate").is_none());
    assert!(catalogs.styles.get("compact").is_some());
    assert_eq!(catalogs.control_styles, vec![String::from("compact")]);
    for style in catalogs.styles.styles() {
        assert!(
            !style.sidebar.is_on(),
            "sidebar style leaked: {}",
            style.name
        );
    }
}

#[test]
fn permission_statusline_shows_approval_hint() {
    let snapshot = json!({
        "status": "permission",
        "style": "pulse",
        "theme": "signal",
        "session": {"id": "s1", "title": "Perm", "branch": "main", "model": "m", "status": "permission"},
        "sessions": [],
        "open_sessions": [{"id": "s1", "title": "Perm", "status": "permission", "active": true}],
        "transcript": [{"type": "user", "id": "u1", "text": "Apply the patch"}],
        "context": {"rounds": []},
        "repl": {"count": 0, "annotations": []}
    });
    let text = render_snapshot_view(&snapshot, 120, 36, "pulse", "signal", &ViewState::default())
        .as_text();
    assert!(text.contains("Alt-A/D permission"), "{text}");
}
