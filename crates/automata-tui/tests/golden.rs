// Recovered TUI client code predates strict clippy adoption; covered by TUI gate tests.
#![allow(
    clippy::assert_is_empty,
    clippy::assigning_clones,
    clippy::bool_assert_comparison,
    clippy::bool_to_int_with_if,
    clippy::branches_sharing_code,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::collapsible_if,
    clippy::collapsible_match,
    dead_code,
    clippy::derivable_impls,
    clippy::doc_link_with_quotes,
    clippy::doc_markdown,
    clippy::double_must_use,
    clippy::empty_line_after_doc_comments,
    clippy::expect_used,
    clippy::field_reassign_with_default,
    clippy::format_collect,
    clippy::format_push_string,
    clippy::future_not_send,
    clippy::if_not_else,
    clippy::if_same_then_else,
    clippy::items_after_statements,
    clippy::manual_assert_eq,
    clippy::manual_checked_ops,
    clippy::manual_clamp,
    clippy::manual_div_ceil,
    clippy::manual_is_multiple_of,
    clippy::manual_is_variant_and,
    clippy::map_unwrap_or,
    clippy::match_like_matches_macro,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::needless_borrow,
    clippy::needless_continue,
    clippy::needless_pass_by_ref_mut,
    clippy::needless_pass_by_value,
    clippy::nonminimal_bool,
    clippy::option_if_let_else,
    clippy::or_fun_call,
    clippy::redundant_clone,
    clippy::semicolon_if_nothing_returned,
    clippy::significant_drop_in_scrutinee,
    clippy::significant_drop_tightening,
    clippy::single_char_pattern,
    clippy::single_match_else,
    clippy::struct_excessive_bools,
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unnested_or_patterns,
    clippy::unnecessary_join,
    clippy::unreadable_literal,
    clippy::unused_async,
    clippy::unused_async_trait_impl,
    clippy::unwrap_used,
    clippy::useless_format,
    clippy::useless_let_if_seq
)]

use automata_tui::{
    CellBuffer, render_snapshot, render_snapshot_coloured, render_snapshot_themed,
    render_snapshot_with_modal,
};
use automata_web::test_state;

fn showcase() -> serde_json::Value {
    let mut snapshot = test_state(0).snapshot();
    // Pin plugin contributions so golden frames do not depend on whether the
    // sibling Go plugin binary was built in the local checkout.
    if let Some(object) = snapshot.as_object_mut() {
        object.remove("plugin_pane");
        object.insert(
            String::from("plugin_control"),
            serde_json::json!({
                "label": "Automata UI",
                "sidebar": [
                    {
                        "id": "plugin.activity",
                        "title": "Plugins",
                        "items": ["automata-tui-panel"]
                    }
                ]
            }),
        );
    }
    snapshot["workspace"] = serde_json::json!({"name": "automata", "path": "/workspace/automata"});
    snapshot
}

fn assert_width(buffer: &CellBuffer) {
    for y in 0..buffer.height() {
        let row = buffer.row_text(y);
        let width = unicode_width::UnicodeWidthStr::width(row.as_str());
        assert!(
            width <= buffer.width(),
            "row {y} is {width} wide > {}",
            buffer.width()
        );
    }
}

#[test]
fn showcase_frames_fit_at_every_target_size_and_keep_identity() {
    let snapshot = showcase();
    for (width, height) in [(120, 36), (100, 30), (80, 24), (60, 20)] {
        let buffer = render_snapshot(&snapshot, width, height, "pulse");
        assert_width(&buffer);
        let text = buffer.as_text();
        assert!(
            text.contains("automata /"),
            "brand missing at {width}x{height}"
        );
        assert!(
            text.contains("Fix streamed parser"),
            "session missing at {width}x{height}"
        );
        assert!(
            text.contains("Complete"),
            "status missing at {width}x{height}"
        );
        assert!(
            text.contains("System"),
            "System tab missing at {width}x{height}"
        );
        if width >= 100 {
            assert!(
                text.contains("Plugins") && text.contains("MCP"),
                "plugin tabs missing at {width}x{height}"
            );
        }
        assert!(
            !text.contains("Debug raw"),
            "Debug raw tab must be removed at {width}x{height}"
        );
    }
}

#[test]
fn every_block_kind_reaches_the_frame_at_120x36() {
    let mut snapshot = showcase();
    if let Some(object) = snapshot.as_object_mut() {
        object.remove("terminals");
        object.remove("terminal_snapshot");
    }
    let buffer = render_snapshot(&snapshot, 140, 120, "pulse");
    let text = buffer.as_text();
    for needle in ["You", "Thinking summary", "REPL cell", "patch"] {
        assert!(
            text.contains(needle),
            "missing `{needle}` in frame:\n{text}"
        );
    }
    assert!(
        !text.contains("Permission approved"),
        "an answered permission is not displayed:\n{text}"
    );
}

#[test]
fn floor_reports_terminal_too_small_with_minimum() {
    let snapshot = showcase();
    let buffer = render_snapshot(&snapshot, 40, 10, "pulse");
    let text = buffer.as_text();
    assert!(text.contains("terminal too small"));
    assert!(text.contains("60x16"));
}

#[test]
fn coloured_frame_uses_ansi_and_respects_theme() {
    let snapshot = showcase();
    let coloured = render_snapshot_coloured(&snapshot, 100, 30, "pulse");
    assert!(coloured.contains("\x1b[38;2;"));
    let plain = render_snapshot(&snapshot, 100, 30, "pulse").as_text();
    assert!(!plain.contains("\x1b["));
    assert!(plain.contains("automata /"));
}

#[test]
fn dirty_diff_only_reaches_changed_cells() {
    let snapshot = showcase();
    let before = render_snapshot(&snapshot, 100, 30, "pulse");
    let mut after = before.clone();
    after.set(2, 2, 'X', automata_tui::Style::default());
    let diff = after.ansi_diff(&before);
    assert!(diff.contains("X"));
    assert!(diff.len() < 64, "diff should be tiny, got {diff:?}");
    assert_eq!(after.diff(&before), vec![(2, 2)]);
}

#[test]
fn frame_render_meets_16ms_budget() {
    let snapshot = showcase();
    let start = std::time::Instant::now();
    for _ in 0..30 {
        let frame = render_snapshot(&snapshot, 120, 36, "pulse");
        std::hint::black_box(frame);
    }
    let average_ms = start.elapsed().as_secs_f64() * 1000.0 / 30.0;
    assert!(
        average_ms < 16.0,
        "average frame render {average_ms:.2}ms exceeds 16ms"
    );
}

#[test]
fn ast_syntax_roles_emit_theme_colours_and_themes_differ() {
    let snapshot = showcase();
    let tokyo = render_snapshot_themed(&snapshot, 120, 40, "paper-editorial", "tokyo-night", None)
        .ansi_full();
    // tokyo-night keyword colour is #7aa2f7 = 122;162;247
    assert!(
        tokyo.contains("38;2;122;162;247"),
        "missing tokyo keyword colour"
    );
    let mocha = render_snapshot_themed(
        &snapshot,
        120,
        40,
        "paper-editorial",
        "catppuccin-mocha",
        None,
    )
    .ansi_full();
    // catppuccin-mocha keyword colour is #89b4fa = 137;180;250
    assert!(
        mocha.contains("38;2;137;180;250"),
        "missing mocha keyword colour"
    );
    assert_ne!(tokyo, mocha);
}

#[test]
fn layout_styles_are_distinct_and_fit() {
    let snapshot = showcase();
    let pulse = render_snapshot(&snapshot, 120, 36, "pulse");
    assert_width(&pulse);
    assert!(pulse.as_text().contains("Plugins"));
    assert!(pulse.as_text().contains("MCP"));
    // Retired built-in names fall back to Pulse rather than rendering a sidebar.
    for retired in ["nocturne", "paper-editorial", "ayu-slate"] {
        let text = render_snapshot(&snapshot, 120, 36, retired).as_text();
        assert_eq!(
            text,
            pulse.as_text(),
            "retired style {retired} must fall back"
        );
        assert!(!text.contains("Subagents ("));
    }
    // Fully custom StyleSpec definitions still change the layout.
    let mut custom_view = automata_tui::ViewState::default();
    custom_view.style_spec =
        automata_tui::style::StyleSpec::builtin("paper-editorial").expect("editorial layout");
    custom_view.style_spec.name = String::from("custom-reading");
    let custom =
        automata_tui::render_snapshot_view(&snapshot, 120, 36, "pulse", "signal", &custom_view);
    assert_width(&custom);
    assert_ne!(pulse.as_text(), custom.as_text());
    assert!(!custom.as_text().contains("Subagents ("));
}

#[test]
fn modal_overlays_render_and_keep_width() {
    let mut snapshot = showcase();
    if let Some(transcript) = snapshot
        .get_mut("transcript")
        .and_then(serde_json::Value::as_array_mut)
    {
        transcript.push(serde_json::json!({
            "type": "permission",
            "id": "perm_modal",
            "action": "fs.write",
            "resource": "src/stream/parser.py",
            "ask": "Allow fs.write on src/stream/**?",
            "state": "pending"
        }));
    }
    for (modal, expected) in [
        ("help", "Keyboard shortcuts"),
        ("palette", "Command palette"),
        ("artifact", "patch.diff"),
        ("permission", "fs.write"),
    ] {
        let buffer = render_snapshot_with_modal(&snapshot, 100, 30, "pulse", Some(modal));
        assert_width(&buffer);
        let text = buffer.as_text();
        assert!(
            text.contains(expected),
            "modal {modal} missing `{expected}`: {text}"
        );
        assert!(text.contains("Esc close"), "modal {modal} close hint");
    }
}

#[test]
fn backend_client_parses_loopback_only() {
    assert!(automata_tui::BackendClient::parse("http://127.0.0.1:8792").is_ok());
    assert!(automata_tui::BackendClient::parse("http://10.0.0.1:8792").is_err());
}

#[test]
fn bundled_skins_match_golden_frames() {
    let snapshot = showcase();
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    std::fs::create_dir_all(&dir).ok();
    let skin = "pulse";
    let buffer = render_snapshot(&snapshot, 120, 36, skin);
    let text = format!("{}\n", buffer.as_text());
    let path = dir.join(format!("{skin}-120x36.ansi"));
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &text).expect("write golden");
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing golden frame {}", path.display()));
    assert_eq!(text, expected, "golden frame mismatch for {skin}");
}

#[test]
fn conversation_ergonomics_fixtures_fit_at_60x16_80x24_and_120x36() {
    let mut snapshot = showcase();
    if let Some(object) = snapshot.as_object_mut() {
        object.remove("terminals");
        object.remove("terminal_snapshot");
    }
    snapshot["status"] = serde_json::json!("streaming");
    snapshot["transcript"] = serde_json::json!([
        {"type": "user", "id": "u1", "text": "Investigate the failing stream"},
        {"type": "thought", "id": "thought-run-1", "seconds": 1.4, "text": "checking parser state\nlooking at chunks"},
        {"type": "say", "id": "s1", "say_kind": "markdown", "title": "", "text": "## Findings\n\n- **bold** item\n- code item\n\n| Name | Value |\n|---|---|\n| chunk | missing |\n\n```rust\nfn main() { let x = 1; }\n```"},
        {"type": "say", "id": "s2", "say_kind": "markdown", "title": "", "text": format!("long streaming output: {}", "word ".repeat(80))}
    ]);
    snapshot["queue"] = serde_json::json!([
        {"id": "q1", "text": "follow up", "mode": "queue", "attachments": ["abc"]},
        {"id": "q2", "text": "interject", "mode": "next_round", "attachments": []}
    ]);
    snapshot["queue_paused"] = serde_json::Value::Null;
    let mut view = automata_tui::ViewState::default();
    view.queue_next_round = true;
    view.follow_live = false;
    view.detached_top = Some(2);
    view.detached_baseline = 10;
    for (width, height) in [(60, 16), (80, 24), (120, 36)] {
        let (buffer, regions) = automata_tui::render_snapshot_view_frame(
            &snapshot,
            width,
            height,
            "loom",
            "ayu-slate",
            &view,
        );
        assert_width(&buffer);
        let text = buffer.as_text();
        assert!(
            text.contains("Thinking summary"),
            "{width}x{height}: {text}"
        );
        assert!(
            text.contains("Jump to current"),
            "{width}x{height}: detached jump control missing: {text}"
        );
        assert!(
            regions.regions().iter().any(|region| {
                region.id == "conversation.jump_current" || region.id.starts_with("tab:")
            }),
            "hit targets must remain addressable at {width}x{height}"
        );
    }
}
