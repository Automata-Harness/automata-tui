// SPDX-License-Identifier: MIT OR Apache-2.0
use replen_tui::render::PaletteSection;
use replen_tui::style::StyleCatalog;
use replen_tui::{
    ViewState, filtered_palette_for_view, palette_items, palette_items_for_view,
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

#[test]
fn palette_modal_renders_group_headers_sessions_and_scroll_hints() {
    let value = snapshot();
    let mut view = pulse_view();
    view.modal = Some(String::from("palette"));
    let text = render_snapshot_view(&value, 120, 36, "pulse", "signal", &view).as_text();
    assert!(text.contains("Command palette"), "{text}");
    assert!(text.contains("Sessions"), "{text}");
    assert!(text.contains("Fix streamed parser"), "{text}");
    assert!(text.contains("Conversation"), "{text}");
    assert!(text.contains("more below"), "{text}");

    let items = palette_items_for_view(&value, &view);
    view.palette_selected = items.len().saturating_sub(1);
    let bottom = render_snapshot_view(&value, 120, 36, "pulse", "signal", &view).as_text();
    assert!(bottom.contains("System"), "{bottom}");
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
