// SPDX-License-Identifier: MIT OR Apache-2.0
use replen_tui::render::PaletteSection;
use replen_tui::style::StyleCatalog;
use replen_tui::{
    Keymap, ViewState, filtered_palette_for_view, palette_items, palette_items_for_view,
    render_snapshot_view,
};
use serde_json::json;

fn snapshot() -> serde_json::Value {
    json!({
        "status": "complete",
        "style": "pulse",
        "theme": "signal",
        "session": {
            "id": "sess_parser",
            "title": "Fix streamed parser",
            "branch": "fix/streamed-cells",
            "model": "deepseek-flash",
            "status": "complete"
        },
        "sessions": [
            {"id": "sess_parser", "title": "Fix streamed parser", "status": "complete",
             "branch": "fix/streamed-cells", "active": true, "updated_at": 1000},
            {"id": "sess_new", "title": "New session", "status": "idle",
             "branch": "main", "active": false, "updated_at": 1001},
            {"id": "sess_review", "title": "Review parser patch", "status": "permission",
             "branch": "review/parser-patch", "active": false, "updated_at": 1002}
        ],
        "transcript": [],
        "context": {"used": 10, "window": 1000, "percent": 1},
        "repl": {"count": 0, "annotations": []}
    })
}

fn pulse_view() -> ViewState {
    let mut view = ViewState::default();
    view.style_spec = StyleCatalog::bundled()
        .get("pulse")
        .cloned()
        .unwrap_or_else(|| panic!("bundled pulse style"));
    view
}

#[test]
fn palette_sessions_are_listed_first_and_sections_are_contiguous() {
    let value = snapshot();
    let items = palette_items(&value);
    assert!(
        items.iter().any(|item| item.id == "session:sess_parser"),
        "active session missing"
    );
    assert!(
        items.iter().any(|item| item.id == "session:sess_review"),
        "inactive session missing"
    );
    let parser = items
        .iter()
        .find(|item| item.id == "session:sess_parser")
        .unwrap_or_else(|| panic!("parser session"));
    assert_eq!(parser.section(), PaletteSection::Sessions);
    assert!(parser.label.contains("active"), "{}", parser.label);
    assert!(
        parser.label.contains("Fix streamed parser"),
        "{}",
        parser.label
    );
    let first_item = items
        .first()
        .unwrap_or_else(|| panic!("first palette item"));
    assert_eq!(first_item.section(), PaletteSection::Sessions);
    assert!(
        items
            .windows(2)
            .all(|pair| pair[0].section().order() <= pair[1].section().order()),
        "sections must stay contiguous"
    );
    for id in ["toggle_sidebar", "help", "attachments_clear", "new_session"] {
        assert!(items.iter().any(|item| item.id == id), "missing {id}");
    }
}

#[test]
fn palette_filter_matches_session_title_and_section_name() {
    let value = snapshot();
    let view = pulse_view();
    let items = filtered_palette_for_view(&value, "sess_review", &view);
    assert!(items.iter().any(|item| item.id == "session:sess_review"));
    let group = filtered_palette_for_view(&value, "attachments", &view);
    assert!(
        group
            .iter()
            .all(|item| item.section() == PaletteSection::Attachments)
    );
    assert!(group.iter().any(|item| item.id == "attachments_clear"));
    let sessions = filtered_palette_for_view(&value, "sessions", &view);
    assert!(
        sessions
            .iter()
            .any(|item| item.section() == PaletteSection::Sessions)
    );
    assert_eq!(
        sessions.first().map(|item| item.id.as_str()),
        Some("sessions_menu"),
        "direct label match must rank ahead of section-name matches"
    );
    assert!(
        sessions
            .windows(2)
            .all(|pair| pair[0].section().order() <= pair[1].section().order()),
        "filtered sections must stay contiguous"
    );
}

fn palette_text(
    value: &serde_json::Value,
    query: &str,
    view: &mut ViewState,
    width: usize,
    height: usize,
) -> String {
    view.modal = Some(String::from("palette"));
    view.palette_query = String::from(query);
    view.palette_selected = 0;
    render_snapshot_view(value, width, height, "pulse", "signal", view).as_text()
}

fn palette_inner(text: &str, width: usize) -> Vec<String> {
    let box_width = width.saturating_sub(4).min(96).max(30.min(width));
    let x = width.saturating_sub(box_width) / 2;
    let start = x + 2;
    let len = box_width.saturating_sub(4);
    text.lines()
        .map(|line| line.chars().skip(start).take(len).collect::<String>())
        .collect()
}

fn palette_row(text: &str, width: usize, needle: &str, suffix: &str) -> String {
    palette_inner(text, width)
        .into_iter()
        .find(|line| line.contains(needle) && line.trim_end().ends_with(suffix))
        .unwrap_or_else(|| {
            panic!("missing row containing {needle:?} ending with {suffix:?} in:\n{text}")
        })
}

#[test]
fn palette_shows_active_keybinding_hints_and_unbound_rows_stay_clean() {
    let value = snapshot();
    let mut view = pulse_view();
    let new_session = palette_text(&value, "new_session", &mut view, 120, 36);
    let row = palette_row(&new_session, 120, "New session", "ctrl+n");
    assert!(row.contains("New session"), "{row:?}");
    let help = palette_text(&value, "keyboard shortcuts", &mut view, 120, 36);
    let row = palette_row(&help, 120, "Keyboard shortcuts", "f1");
    assert!(row.contains("Keyboard shortcuts"), "{row:?}");
    let tabs = palette_text(&value, "tab:conversation", &mut view, 120, 36);
    let row = palette_row(&tabs, 120, "Go to tab: Conversation", "alt+1");
    assert!(row.contains("Go to tab: Conversation"), "{row:?}");
    let unbound = palette_text(&value, "toggle_transparent_background", &mut view, 120, 36);
    let row = palette_row(&unbound, 120, "transparent background (off)", "(off)");
    assert!(!row.contains("ctrl"), "{row:?}");
}

#[test]
fn palette_hints_follow_custom_keymap_and_plugin_overrides() {
    let mut value = snapshot();
    value["plugin_control"] = json!({
        "keybindings": [{
            "id": "replen-ui.cycle-theme",
            "label": "Cycle plugin theme",
            "keys": ["alt+g"],
            "context": "global"
        }]
    });
    value["plugin_commands"] = json!([{
        "id": "replen-ui.status",
        "title": "Show replen-ui status",
        "slash": "/status",
        "palette": true,
        "contexts": ["palette"],
        "keys": ["alt+v"]
    }]);
    let mut view = pulse_view();
    let custom: Keymap = serde_json::from_str(
        r#"{"new_session":"ctrl+shift+n","help":"f2","plugin_bindings":{"replen-ui.cycle-theme":"alt+z"}}"#,
    )
    .unwrap_or_else(|_| panic!("custom keymap"));
    view.keymap = Some(custom);
    let remapped = palette_text(&value, "new_session", &mut view, 120, 36);
    let row = palette_row(&remapped, 120, "New session", "ctrl+shift+n");
    assert!(row.contains("New session"), "{row:?}");
    let plugin_action = palette_text(&value, "cycle plugin theme", &mut view, 120, 36);
    let row = palette_row(&plugin_action, 120, "Plugin: Cycle plugin theme", "alt+z");
    assert!(!row.contains("alt+g"), "{row:?}");
    assert!(!row.contains('['), "{row:?}");
    let plugin_command = palette_text(&value, "show replen-ui status", &mut view, 120, 36);
    let row = palette_row(
        &plugin_command,
        120,
        "Plugin command: Show replen-ui status",
        "alt+v",
    );
    assert!(!row.contains('['), "{row:?}");
}

#[test]
fn palette_filter_prefers_strong_fuzzy_command_matches_and_keeps_sections_contiguous() {
    let value = snapshot();
    let view = pulse_view();
    let items = filtered_palette_for_view(&value, "srch", &view);
    assert_eq!(
        items.first().map(|item| item.id.as_str()),
        Some("search"),
        "Search transcript should rank ahead of a weak session fuzzy match"
    );
    let mut seen = Vec::new();
    let mut previous = None;
    for item in &items {
        let section = item.section();
        if previous != Some(section) {
            assert!(
                !seen.contains(&section),
                "section {section:?} must stay contiguous"
            );
            seen.push(section);
            previous = Some(section);
        }
    }
}

#[test]
fn palette_hints_survive_narrow_width_by_clipping_labels() {
    let value = snapshot();
    let mut view = pulse_view();
    let text = palette_text(&value, "queue_toggle_mode", &mut view, 40, 24);
    let row = palette_row(&text, 40, "Queue:", "alt+q");
    assert!(row.contains('\u{2026}'), "{row:?}");
}

#[test]
fn palette_modal_renders_borderless_uppercase_section_headers() {
    let value = snapshot();
    let mut view = pulse_view();
    let text = palette_text(&value, "", &mut view, 120, 36);
    let rows = palette_inner(&text, 120);
    assert!(rows.iter().any(|line| line.trim() == "SESSIONS"), "{text}");
    assert!(
        rows.iter().any(|line| line.trim() == "CONVERSATION"),
        "{text}"
    );
    assert!(
        !rows
            .iter()
            .any(|line| line.trim_start().starts_with("\u{2500}\u{2500} ")),
        "palette section headers must not use box-drawing rules:\n{text}"
    );
}

#[test]
fn palette_modal_renders_group_headers_sessions_and_scroll_hints() {
    let value = snapshot();
    let mut view = pulse_view();
    view.modal = Some(String::from("palette"));
    let text = render_snapshot_view(&value, 120, 36, "pulse", "signal", &view).as_text();
    assert!(text.contains("Command palette"), "{text}");
    assert!(text.contains("SESSIONS"), "{text}");
    assert!(text.contains("Fix streamed parser"), "{text}");
    assert!(text.contains("CONVERSATION"), "{text}");
    assert!(text.contains("more below"), "{text}");

    let items = palette_items_for_view(&value, &view);
    view.palette_selected = items.len().saturating_sub(1);
    let bottom = render_snapshot_view(&value, 120, 36, "pulse", "signal", &view).as_text();
    assert!(bottom.contains("SYSTEM"), "{bottom}");
    assert!(bottom.contains("more above"), "{bottom}");
}

#[test]
fn default_chat_fills_wide_terminal_width() {
    let long = "x".repeat(150);
    let value = json!({
        "status": "complete",
        "style": "pulse",
        "theme": "signal",
        "session": {"id": "s1", "title": "Wide", "branch": "main", "model": "m"},
        "workspace": {"name": "replen"},
        "context": {"used": 10, "window": 1000, "percent": 1},
        "transcript": [{"type": "user", "id": "u1", "text": long}]
    });
    let view = pulse_view();
    let text = render_snapshot_view(&value, 200, 50, "pulse", "signal", &view).as_text();
    assert!(
        text.lines().any(|line| line.contains(&"x".repeat(120))),
        "150-column message should not wrap inside a 112-column cap"
    );
}

#[test]
fn explicit_content_width_still_caps_and_centers() {
    let long = "x".repeat(150);
    let value = json!({
        "status": "complete",
        "style": "pulse",
        "theme": "signal",
        "session": {"id": "s1", "title": "Wide", "branch": "main", "model": "m"},
        "workspace": {"name": "replen"},
        "context": {"used": 10, "window": 1000, "percent": 1},
        "transcript": [{"type": "user", "id": "u1", "text": long}]
    });
    let mut view = pulse_view();
    view.style_spec.content_width = 100;
    let text = render_snapshot_view(&value, 200, 50, "pulse", "signal", &view).as_text();
    assert!(
        !text.lines().any(|line| line.contains(&"x".repeat(120))),
        "explicit content_width must still cap wrapping"
    );
}
