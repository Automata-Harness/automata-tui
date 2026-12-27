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

use std::collections::BTreeSet;

use automata_tui::buffer::Colour;
use automata_tui::custom::UiCatalogs;
use automata_tui::style::bundled_skins;
use automata_tui::{ThemeEditorState, ViewState, render_snapshot_view};
use automata_ui::ColourProfile;
use automata_web::test_state;

fn showcase() -> serde_json::Value {
    test_state(0).snapshot()
}

fn palette_of(theme: &automata_ui::Theme) -> BTreeSet<(u8, u8, u8)> {
    let mut set = BTreeSet::new();
    for role in [
        "bg",
        "surface",
        "text",
        "muted",
        "faint",
        "accent",
        "success",
        "warning",
        "danger",
        "border",
        "diff-add",
        "diff-remove",
        "selection",
        "surface-raised",
        "focus",
        "link",
    ] {
        if let Some(value) = theme.tokens.role(role) {
            let colour = Colour::hex(value);
            set.insert((colour.r, colour.g, colour.b));
        }
    }
    for value in [
        &theme.syntax.keyword,
        &theme.syntax.string,
        &theme.syntax.comment,
        &theme.syntax.number,
        &theme.syntax.function,
        &theme.syntax.type_name,
        &theme.syntax.operator,
        &theme.syntax.constant,
        &theme.syntax.variable,
        &theme.syntax.punctuation,
    ] {
        let colour = Colour::hex(value);
        set.insert((colour.r, colour.g, colour.b));
    }
    for role in automata_ui::SYNTAX_ROLE_NAMES {
        let style = theme.syntax_style(role);
        let colour = Colour::hex(&style.fg);
        set.insert((colour.r, colour.g, colour.b));
    }
    for (left, right, amount) in [
        (&theme.tokens.bg, &theme.tokens.diff_add, 0.16),
        (&theme.tokens.bg, &theme.tokens.diff_remove, 0.16),
    ] {
        let (lr, lg, lb) = automata_ui::colour::rgb_from_hex(left).unwrap_or((0, 0, 0));
        let (rr, rg, rb) = automata_ui::colour::rgb_from_hex(right).unwrap_or((0, 0, 0));
        let mixed = automata_ui::colour::mix((lr, lg, lb), (rr, rg, rb), amount);
        set.insert(mixed);
    }
    set
}

#[test]
fn every_theme_resolves_distinct_rich_syntax_styles() {
    let catalogs = UiCatalogs::bundled();
    for theme in catalogs.themes.themes() {
        let mut seen = std::collections::BTreeSet::new();
        for role in automata_ui::SYNTAX_ROLE_NAMES {
            let style = theme.syntax_style(role);
            let key = (
                style.fg.to_ascii_lowercase(),
                style.bold,
                style.italic,
                style.underline,
                style.dim,
                style.reverse,
            );
            assert!(
                seen.insert(key.clone()),
                "theme {} gives role {role} a duplicate style: {key:?}",
                theme.name
            );
        }
    }
}

#[test]
fn every_skin_renders_with_only_its_palette_colours() {
    let snapshot = showcase();
    let catalogs = UiCatalogs::bundled();
    for style in bundled_skins() {
        let theme_name = automata_tui::style_theme(&style.name);
        let theme = catalogs
            .themes
            .get(theme_name)
            .unwrap_or_else(|_| panic!("skin {} has no bundled theme {theme_name}", style.name));
        let rendered_theme = automata_tui::render::resolved_style_theme(&style.name, &theme);
        let allowed = palette_of(&rendered_theme);
        for (width, height) in [(160, 44), (80, 24)] {
            let mut view = ViewState::default();
            view.style_spec = style.clone();
            view.theme_override = Some(theme.clone());
            let buffer =
                render_snapshot_view(&snapshot, width, height, &style.name, &style.name, &view);
            for y in 0..buffer.height() {
                for x in 0..buffer.width() {
                    let cell = buffer.cell(x, y).expect("cell");
                    if let Some(fg) = cell.style.fg {
                        assert!(
                            allowed.contains(&(fg.r, fg.g, fg.b)),
                            "skin {} painted fg #{:02x}{:02x}{:02x} at {x},{y} not in palette",
                            style.name,
                            fg.r,
                            fg.g,
                            fg.b
                        );
                    }
                    if let Some(bg) = cell.style.bg {
                        assert!(
                            allowed.contains(&(bg.r, bg.g, bg.b)),
                            "skin {} painted bg #{:02x}{:02x}{:02x} at {x},{y} not in palette",
                            style.name,
                            bg.r,
                            bg.g,
                            bg.b
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn every_skin_keeps_tabs_dock_and_width_inside_the_viewport() {
    let snapshot = showcase();
    let catalogs = UiCatalogs::bundled();
    for style in bundled_skins() {
        let theme_name = automata_tui::style_theme(&style.name);
        let theme = catalogs
            .themes
            .get(theme_name)
            .unwrap_or_else(|_| panic!("skin {} has no bundled theme {theme_name}", style.name));
        for (width, height) in [(160, 44), (120, 36), (80, 24)] {
            let mut view = ViewState::default();
            view.style_spec = style.clone();
            view.theme_override = Some(theme.clone());
            let buffer =
                render_snapshot_view(&snapshot, width, height, &style.name, &style.name, &view);
            let text = buffer.as_text();
            assert!(
                !text.contains("terminal too small"),
                "skin {} fell back to the floor at {width}x{height}",
                style.name
            );
            for y in 0..buffer.height() {
                let row = buffer.row_text(y);
                let row_width = unicode_width::UnicodeWidthStr::width(row.as_str());
                assert!(
                    row_width <= buffer.width(),
                    "skin {} row {y} is {row_width} wide > {width}",
                    style.name
                );
            }
            let active = if style.tabs == automata_tui::style::TabStyle::Numbered {
                "CONVERSATION"
            } else {
                "Conversation"
            };
            assert!(
                text.contains(active),
                "skin {} missing active tab at {width}x{height}",
                style.name
            );
            let footer = buffer.row_text(height - 1);
            assert!(
                footer.contains("F1 help") || footer.contains("ctx "),
                "skin {} footer missing at {width}x{height}: {footer:?}",
                style.name
            );
            // The composer bottom border (row height-2) must sit above the
            // footer; a box/rule composer closes its frame on that row.
            let border_row = buffer.row_text(height - 2);
            match style.composer {
                automata_tui::style::ComposerStyle::Box => assert!(
                    border_row.contains('└')
                        || border_row.contains('─')
                        || border_row.contains('═')
                        || border_row.contains('=')
                        || border_row.contains('-'),
                    "skin {} composer has no bottom border at {width}x{height}: {border_row:?}",
                    style.name
                ),
                automata_tui::style::ComposerStyle::Rule => assert!(
                    border_row.contains('─')
                        || border_row.contains('┄')
                        || border_row.contains('═')
                        || border_row.contains('=')
                        || border_row.contains('-'),
                    "skin {} composer rule missing at {width}x{height}: {border_row:?}",
                    style.name
                ),
                automata_tui::style::ComposerStyle::Plain => {}
            }
        }
    }
}

#[test]
fn colour_profiles_quantize_and_mono_keeps_reverse_selection() {
    let snapshot = showcase();
    let catalogs = UiCatalogs::bundled();
    let style = bundled_skins()
        .into_iter()
        .find(|style| style.name == "ayu-slate")
        .expect("ayu-slate");
    let theme = catalogs.themes.get("ayu-slate").expect("ayu-slate theme");
    let mut view = ViewState::default();
    view.style_spec = style;
    view.theme_override = Some(theme.clone());
    let buffer = render_snapshot_view(&snapshot, 120, 36, "ayu-slate", "ayu-slate", &view);
    let base_bg = Colour::hex(&theme.tokens.bg);
    let ansi256 = buffer.ansi_full_profile(ColourProfile::Ansi256, Some(base_bg));
    assert!(ansi256.contains("38;5;"), "256 profile missing colour");
    assert!(!ansi256.contains("38;2;"), "256 profile leaked truecolor");
    let ansi16 = buffer.ansi_full_profile(ColourProfile::Ansi16, Some(base_bg));
    assert!(
        ansi16.contains("\x1b[3") || ansi16.contains("\x1b[9"),
        "16 profile missing SGR colour"
    );
    assert!(!ansi16.contains("38;2;") && !ansi16.contains("38;5;"));
    let mono = buffer.ansi_full_profile(ColourProfile::Mono, Some(base_bg));
    assert!(!mono.contains("38;") && !mono.contains("48;"));
    assert!(mono.contains("\x1b[7m"), "mono profile lost selection cue");
}

#[test]
fn user_skins_roundtrip_through_print_and_discovery() {
    let dir = std::path::PathBuf::from("/tmp/opencode").join(format!(
        "automata-tui-skins-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos())
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let mut catalogs = UiCatalogs::bundled();
    let exported = catalogs
        .export_skin("nord-fjord")
        .expect("export nord-fjord");
    assert!(exported.contains("schema = 1"));
    let skin = exported
        .replace("name = \"nord-fjord\"", "name = \"user-skin\"")
        .replace("#88c0d0", "#ff00aa");
    let skin_path = dir.join("user-skin.toml");
    std::fs::write(&skin_path, skin).expect("write skin");
    let names = catalogs.load_skin_file(&skin_path).expect("load skin");
    assert_eq!(names, vec![String::from("user-skin")]);
    assert_eq!(
        catalogs
            .themes
            .get("user-skin")
            .expect("user theme")
            .tokens
            .accent,
        "#ff00aa"
    );
    assert!(
        catalogs
            .apply_plugin_control(&serde_json::json!({
                "version": 2,
                "styles": [{"name": "user-skin"}]
            }))
            .is_err(),
        "plugin must not overwrite a user skin"
    );

    let yaml = "system: \"base16\"\nname: \"Gruvbox test\"\nvariant: \"dark\"\npalette:\n  base00: \"#282828\"\n  base01: \"#3c3836\"\n  base02: \"#504945\"\n  base03: \"#928374\"\n  base04: \"#bdae93\"\n  base05: \"#ebdbb2\"\n  base06: \"#ebdbb2\"\n  base07: \"#fbf1c7\"\n  base08: \"#fb4934\"\n  base09: \"#fe8019\"\n  base0A: \"#fabd2f\"\n  base0B: \"#b8bb26\"\n  base0C: \"#8ec07c\"\n  base0D: \"#83a598\"\n  base0E: \"#d3869b\"\n  base0F: \"#d65d0e\"\n";
    let yaml_path = dir.join("gruvbox.yaml");
    std::fs::write(&yaml_path, yaml).expect("write yaml");
    let names = catalogs
        .load_skin_file(&yaml_path)
        .expect("load base16 yaml");
    assert_eq!(names, vec![String::from("base16-gruvbox")]);
    assert_eq!(
        catalogs
            .themes
            .get("base16-gruvbox")
            .expect("imported theme")
            .tokens
            .bg,
        "#282828"
    );

    let bad_path = dir.join("bad.toml");
    std::fs::write(&bad_path, "schema = 1\n[style]\nname = \"bad name\"\n").expect("write bad");
    assert!(catalogs.load_skin_file(&bad_path).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn diff_lines_keep_gutters_backgrounds_and_syntax_styles() {
    let catalogs = UiCatalogs::bundled();
    let theme = catalogs.themes.get("ayu-slate").expect("ayu-slate theme");
    let diff = "diff --git a/src/stream/parser.py b/src/stream/parser.py\n--- a/src/stream/parser.py\n+++ b/src/stream/parser.py\n@@ -186,7 +186,8 @@ def feed(chunk):\n-    if guess_kind(entry):\n-        commit(entry)\n+    if block.closed and block.valid:\n+        dispatch(entry)\n+    else:\n+        assembler.queue(entry)\n";
    let lines = automata_tui::paint::highlighted_diff_lines(diff, &theme, None, 80);
    assert!(
        lines.iter().any(|line| line.gutter == '@'),
        "hunk header present"
    );
    let added = lines
        .iter()
        .find(|line| line.gutter == '+')
        .expect("added line");
    let removed = lines
        .iter()
        .find(|line| line.gutter == '-')
        .expect("removed line");
    assert!(
        added.background.is_some(),
        "added line has a tinted background"
    );
    assert!(
        removed.background.is_some(),
        "removed line has a tinted background"
    );
    let added_keyword = lines
        .iter()
        .filter(|line| line.gutter == '+')
        .flat_map(|line| line.spans.iter())
        .find(|(text, _)| text == "if")
        .expect("keyword token span");
    let keyword_style = theme.syntax_style("keyword.control");
    assert_eq!(added_keyword.1.fg, Some(Colour::hex(&keyword_style.fg)));
    assert!(added_keyword.1.bold, "keyword keeps its bold attribute");
    assert!(
        added_keyword.1.bg.is_some(),
        "token keeps the diff background"
    );
    let function_span = lines
        .iter()
        .filter(|line| line.gutter == '+')
        .flat_map(|line| line.spans.iter())
        .find(|(text, _)| text == "dispatch")
        .expect("function token span");
    let function_style = theme.syntax_style("function");
    assert_ne!(
        function_span.1.fg, added_keyword.1.fg,
        "different AST symbols do not collapse to one colour"
    );
    assert_eq!(function_span.1.fg, Some(Colour::hex(&function_style.fg)));
    let plain: Vec<String> = lines
        .iter()
        .map(|line| line.spans.iter().map(|(text, _)| text.as_str()).collect())
        .collect();
    assert!(
        plain
            .iter()
            .any(|line| line.contains("assembler.queue(entry)"))
    );
    assert!(plain.iter().any(|line| line.contains("guess_kind(entry)")));
}

#[test]
fn theme_editor_edits_semantic_and_syntax_styles() {
    let catalogs = UiCatalogs::bundled();
    let theme = catalogs.themes.get("ayu-slate").expect("ayu-slate theme");
    let mut editor = ThemeEditorState {
        theme: theme.clone(),
        original: String::from("ayu-slate"),
        role_index: 0,
        editing: false,
        input: String::from("#112233"),
        message: String::new(),
    };
    editor.apply_input().expect("semantic role applies");
    assert_eq!(editor.theme.tokens.bg, "#112233");
    // Select a syntax role and override its colour + attributes.
    let roles = ThemeEditorState::roles();
    let syntax_index = roles
        .iter()
        .position(|role| role == "syntax.keyword")
        .expect("keyword role");
    editor.role_index = syntax_index;
    editor.input = String::from("#ff00aa BIU");
    editor.apply_input().expect("syntax role applies");
    let style = editor.theme.syntax_style("keyword");
    assert_eq!(style.fg, "#ff00aa");
    assert!(style.bold && style.italic && style.underline);
    assert!(!style.dim);
    editor.input = String::from("not-a-colour");
    assert!(editor.apply_input().is_err());
}

fn cell_at(buffer: &automata_tui::CellBuffer, needle: &str, sub: &str) -> automata_tui::Cell {
    let row = (0..buffer.height())
        .find(|y| buffer.row_text(*y).contains(needle))
        .unwrap_or_else(|| panic!("missing row containing {needle:?}:\n{}", buffer.as_text()));
    let row_text = buffer.row_text(row);
    let byte = row_text.find(sub).expect("substring column");
    let col = row_text[..byte].chars().count();
    buffer.cell(col, row).expect("cell").clone()
}

#[test]
fn bundled_themes_keep_designed_syntax_palettes() {
    let catalogs = UiCatalogs::bundled();
    let builtin = automata_ui::ThemeCatalog::bundled();
    for name in [
        "ayu-slate",
        "paper-editorial",
        "phosphor-lab",
        "orchid-blueprint",
    ] {
        let bundled = catalogs.themes.get(name).expect("bundled theme");
        let designed = builtin.get(name).expect("builtin theme");
        assert_eq!(
            bundled.syntax, designed.syntax,
            "syntax palette drift for {name}"
        );
    }
    assert_eq!(
        catalogs
            .themes
            .get("ayu-slate")
            .expect("ayu-slate")
            .syntax
            .keyword,
        "#ff8f70"
    );
}

#[test]
fn debug_raw_json_uses_theme_syntax_colours() {
    let snapshot = serde_json::json!({
        "status": "complete",
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "session": {"id": "s", "title": "Debug", "branch": "main", "model": "m", "status": "complete"},
        "sessions": [],
        "debug_raw": {"key": "value", "count": 42, "ready": true},
        "context": {"used": 10, "window": 1000, "percent": 1},
        "repl": {"count": 0, "annotations": []}
    });
    let theme = UiCatalogs::bundled()
        .themes
        .get("ayu-slate")
        .expect("theme")
        .clone();
    let mut view = ViewState::default();
    view.tab = automata_tui::tabs::Tab::DebugRaw;
    view.style_spec = automata_tui::style::StyleSpec::builtin("ayu-slate").expect("style");
    view.theme_override = Some(theme.clone());
    let buffer = render_snapshot_view(&snapshot, 120, 36, "ayu-slate", "ayu-slate", &view);
    let key = cell_at(&buffer, "\"key\"", "\"key\"");
    assert_eq!(
        key.style.fg,
        Some(Colour::hex(&theme.syntax_style("variable").fg))
    );
    let value = cell_at(&buffer, "\"key\"", "value");
    assert_eq!(
        value.style.fg,
        Some(Colour::hex(&theme.syntax_style("string").fg))
    );
    let number = cell_at(&buffer, "42", "42");
    assert_eq!(
        number.style.fg,
        Some(Colour::hex(&theme.syntax_style("number").fg))
    );
    let constant = cell_at(&buffer, "true", "true");
    assert_eq!(
        constant.style.fg,
        Some(Colour::hex(&theme.syntax_style("constant").fg))
    );
    assert!(constant.style.bold);
    let punctuation = cell_at(&buffer, "{", "{");
    assert_eq!(
        punctuation.style.fg,
        Some(Colour::hex(&theme.syntax_style("punctuation").fg))
    );
    assert!(punctuation.style.dim);
}

#[test]
fn repl_raw_json_and_symbol_signature_use_theme_syntax() {
    let snapshot = serde_json::json!({
        "status": "complete",
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "session": {"id": "s", "title": "Raw", "branch": "main", "model": "m", "status": "complete"},
        "sessions": [],
        "repl": {"count": 1, "annotations": [], "cells": [{
            "n": 0, "state": "ok", "duration": "0.1s", "code": "x = 1",
            "stdout": "", "result": "", "annotations": []
        }]},
        "symbols": [{
            "kind": "fn", "name": "demo", "language": "python", "source": "a.rs:1",
            "range": "a.rs:1", "note": "demo", "tokens": 5,
            "signature": "def demo(x: int) -> int:", "annotation": "t", "replay": "restored"
        }],
        "context": {"used": 10, "window": 1000, "percent": 1}
    });
    let theme = UiCatalogs::bundled()
        .themes
        .get("ayu-slate")
        .expect("theme")
        .clone();
    let mut view = ViewState::default();
    view.tab = automata_tui::tabs::Tab::Repl;
    view.repl_raw = true;
    view.toggle_cell("cell:0", false);
    view.style_spec = automata_tui::style::StyleSpec::builtin("ayu-slate").expect("style");
    view.theme_override = Some(theme.clone());
    let buffer = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &view);
    let key = cell_at(&buffer, "\"state\"", "\"state\"");
    assert_eq!(
        key.style.fg,
        Some(Colour::hex(&theme.syntax_style("variable").fg))
    );
    let value = cell_at(&buffer, "\"state\"", "ok");
    assert_eq!(
        value.style.fg,
        Some(Colour::hex(&theme.syntax_style("string").fg))
    );

    view.tab = automata_tui::tabs::Tab::Symbols;
    view.repl_raw = false;
    let buffer = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &view);
    let keyword = cell_at(&buffer, "def demo", "def");
    assert_eq!(
        keyword.style.fg,
        Some(Colour::hex(&theme.syntax_style("keyword").fg))
    );
    assert!(keyword.style.bold);
}

#[test]
fn user_prompt_and_context_fences_use_ast_syntax() {
    let snapshot = serde_json::json!({
        "status": "complete",
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "session": {"id": "s", "title": "Fences", "branch": "main", "model": "m", "status": "complete"},
        "sessions": [],
        "transcript": [
            {"type": "user", "id": "u1", "text": "```python\ndef demo():\n    pass\n```"},
            {"type": "say", "id": "s1", "say_kind": "markdown", "title": "",
             "text": "```toml\ncolor = \"red\"\n```"}
        ],
        "context": {"used": 10, "window": 1000, "percent": 1, "rounds": [{
            "turn": 1, "round": 1, "prompt_tokens": 1, "completion_tokens": 1,
            "messages": [{"role": "assistant", "n": 1, "tokens_est": 5,
                "text": "```rust\nfn context_demo() {}\n```"}]
        }]},
        "repl": {"count": 0, "annotations": []}
    });
    let theme = UiCatalogs::bundled()
        .themes
        .get("ayu-slate")
        .expect("theme")
        .clone();
    let mut view = ViewState::default();
    view.style_spec = automata_tui::style::StyleSpec::builtin("ayu-slate").expect("style");
    view.theme_override = Some(theme.clone());
    let buffer = render_snapshot_view(&snapshot, 120, 44, "ayu-slate", "ayu-slate", &view);
    let user_keyword = cell_at(&buffer, "def demo", "def");
    assert_eq!(
        user_keyword.style.fg,
        Some(Colour::hex(&theme.syntax_style("keyword").fg))
    );
    let fallback_string = cell_at(&buffer, "\"red\"", "\"red\"");
    assert_eq!(
        fallback_string.style.fg,
        Some(Colour::hex(&theme.syntax_style("string").fg))
    );

    view.tab = automata_tui::tabs::Tab::Context;
    let buffer = render_snapshot_view(&snapshot, 120, 44, "ayu-slate", "ayu-slate", &view);
    let context_keyword = cell_at(&buffer, "fn context_demo", "fn");
    assert_eq!(
        context_keyword.style.fg,
        Some(Colour::hex(&theme.syntax_style("keyword").fg))
    );
    assert!(context_keyword.style.bold);
}

#[test]
fn markdown_code_fences_render_with_ast_styles() {
    let snapshot = serde_json::json!({
        "status": "complete",
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "session": {"id": "s", "title": "Fence", "branch": "main", "model": "m", "status": "complete"},
        "sessions": [],
        "transcript": [
            {"type": "say", "id": "s1", "say_kind": "markdown", "title": "Code",
             "text": "```rust\nfn demo(x: i32) -> i32 { x + 1 }\n```"}
        ],
        "context": {"used": 10, "window": 1000, "percent": 1},
        "repl": {"count": 0, "annotations": []}
    });
    let mut view = ViewState::default();
    view.style_spec = automata_tui::style::StyleSpec::builtin("ayu-slate").expect("style");
    view.theme_override = UiCatalogs::bundled().themes.get("ayu-slate").ok().cloned();
    let buffer = render_snapshot_view(&snapshot, 120, 36, "ayu-slate", "ayu-slate", &view);
    let text = buffer.as_text();
    assert!(
        text.contains("fn demo(x: i32)"),
        "fenced code missing: {text}"
    );
    let row = (0..buffer.height())
        .find(|y| buffer.row_text(*y).contains("fn demo"))
        .expect("code row");
    let row_text = buffer.row_text(row);
    let byte_index = row_text.find("fn demo").expect("fn column");
    let col = row_text[..byte_index].chars().count();
    let cell = buffer.cell(col, row).expect("cell");
    let keyword = view
        .theme_override
        .as_ref()
        .expect("theme")
        .syntax_style("keyword");
    assert_eq!(cell.style.fg, Some(Colour::hex(&keyword.fg)));
    assert!(
        cell.style.bold,
        "AST keyword keeps bold style inside a fence"
    );
}
