use automata_tui::buffer::Colour;
use automata_tui::custom::UiCatalogs;
use automata_tui::options::{CopyOnSelect, Transparency};
use automata_tui::preferences::Preferences;
use automata_tui::style::StyleSpec;
use automata_tui::{ViewState, filtered_palette_for_view, palette_items, render_snapshot_view};
use automata_ui::ColourProfile;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

mod common;

fn showcase() -> serde_json::Value {
    common::showcase_snapshot()
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = PathBuf::from("/tmp/opencode").join(format!(
        "automata-tui-transparent-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos())
    ));
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("create temp dir: {error}"));
    dir
}

fn cleanup(dir: &Path) {
    fs::remove_dir_all(dir).unwrap_or_else(|error| panic!("remove temp dir: {error}"));
}

fn view_for(style_name: &str, theme_name: &str, transparency: Transparency) -> ViewState {
    let catalogs = UiCatalogs::bundled();
    let mut view = ViewState::default();
    view.style_spec = catalogs.resolve_style(style_name);
    view.theme_override = catalogs.themes.get(theme_name).ok().cloned();
    view.display.transparent_background = transparency.is_transparent();
    view
}

fn row_with(buffer: &automata_tui::CellBuffer, needle: &str) -> Option<usize> {
    (0..buffer.height()).find(|row| buffer.row_text(*row).contains(needle))
}

fn row_all_transparent(buffer: &automata_tui::CellBuffer, row: usize) -> bool {
    (0..buffer.width()).all(|col| {
        buffer
            .cell(col, row)
            .is_some_and(|cell| cell.style.bg.is_none())
    })
}

fn row_all_opaque(buffer: &automata_tui::CellBuffer, row: usize) -> bool {
    (0..buffer.width()).all(|col| {
        buffer
            .cell(col, row)
            .is_some_and(|cell| cell.style.bg.is_some())
    })
}

#[test]
fn transparent_background_follows_per_widget_rules_for_every_theme() {
    let snapshot = showcase();
    let catalogs = UiCatalogs::bundled();
    for theme in catalogs.themes.themes() {
        let style = StyleSpec::builtin("ayu-slate").unwrap_or_else(|| panic!("ayu-slate style"));
        let mut view = ViewState::default();
        view.style_spec = style;
        view.theme_override = Some(theme.clone());
        view.display.transparent_background = true;
        let buffer = render_snapshot_view(&snapshot, 120, 36, "ayu-slate", &theme.name, &view);
        assert!(
            buffer
                .cell(0, 0)
                .is_some_and(|cell| cell.style.bg.is_none()),
            "theme {} kept the title bar background",
            theme.name
        );
        let tabs_row = row_with(&buffer, "Fix streamed parser")
            .unwrap_or_else(|| panic!("theme {} missing session tab row", theme.name));
        assert!(
            row_all_opaque(&buffer, tabs_row),
            "theme {} made the session tab row transparent",
            theme.name
        );
        let composer_row = row_with(&buffer, "Message the agent")
            .unwrap_or_else(|| panic!("theme {} missing composer input", theme.name));
        assert!(
            row_all_transparent(&buffer, composer_row),
            "theme {} kept the composer input background",
            theme.name
        );
        assert!(
            buffer
                .cell(1, tabs_row + 1)
                .is_some_and(|cell| cell.style.bg.is_none()),
            "theme {} kept the sidebar/panel background",
            theme.name
        );
    }
}

#[test]
fn transparent_background_applies_to_all_four_header_styles() {
    let snapshot = showcase();
    for style_name in [
        "ayu-slate",
        "paper-editorial",
        "phosphor-lab",
        "orchid-blueprint",
    ] {
        let theme_name = if style_name == "paper-editorial" {
            "paper-editorial"
        } else if style_name == "phosphor-lab" {
            "phosphor-lab"
        } else if style_name == "orchid-blueprint" {
            "orchid-blueprint"
        } else {
            "ayu-slate"
        };
        let view = view_for(style_name, theme_name, Transparency::Transparent);
        let buffer = render_snapshot_view(&snapshot, 120, 36, style_name, theme_name, &view);
        assert!(
            buffer
                .cell(0, 0)
                .is_some_and(|cell| cell.style.bg.is_none()),
            "{style_name} header kept a background"
        );
    }
}

#[test]
fn transparent_background_clears_repl_and_context_collapsible_boxes() {
    let mut snapshot = showcase();
    if let Some(object) = snapshot.as_object_mut() {
        object.remove("terminals");
        object.remove("terminal_snapshot");
    }
    let mut view = view_for("ayu-slate", "ayu-slate", Transparency::Transparent);
    view.tab = automata_tui::tabs::Tab::Repl;
    let repl = render_snapshot_view(&snapshot, 120, 36, "ayu-slate", "ayu-slate", &view);
    let cell_row =
        row_with(&repl, "REPL cell").unwrap_or_else(|| panic!("REPL cell row in showcase"));
    assert!(
        row_all_transparent(&repl, cell_row),
        "REPL cell background survived transparency"
    );

    let context_only = json!({
        "status": "complete",
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "session": {"id": "s", "title": "Show", "branch": "main", "model": "m", "status": "complete"},
        "sessions": [],
        "transcript": [
            {"type": "show", "id": "s1", "show_kind": "plain",
             "value": "visible context body", "fallback": "visible context body",
             "targets": ["context"], "context": {"label": "log", "keep": true}}
        ],
        "context": {"used": 10, "window": 1000, "percent": 1},
        "repl": {"count": 0, "annotations": []}
    });
    let show_view = view_for("ayu-slate", "ayu-slate", Transparency::Transparent);
    let rendered =
        render_snapshot_view(&context_only, 120, 36, "ayu-slate", "ayu-slate", &show_view);
    let body_row =
        row_with(&rendered, "visible context body").unwrap_or_else(|| panic!("context body row"));
    assert!(
        row_all_transparent(&rendered, body_row),
        "context collapsible body kept a background"
    );
}

#[test]
fn transparent_background_keeps_modals_opaque_and_drops_canvas_sgr() {
    let mut snapshot = showcase();
    snapshot["sessions"] = json!([]);
    snapshot["open_sessions"] = json!([]);
    let catalogs = UiCatalogs::bundled();
    let theme = catalogs
        .themes
        .get("ayu-slate")
        .unwrap_or_else(|_| panic!("bundled ayu-slate"));
    let canvas = Colour::hex(&theme.tokens.bg);
    let raised = Colour::hex(&theme.tokens.surface_raised);
    let mut view = ViewState::with_modal(Some("help"));
    view.style_spec = StyleSpec::builtin("ayu-slate").unwrap_or_else(|| panic!("ayu-slate"));
    view.theme_override = Some(theme.clone());
    view.display.transparent_background = true;
    let buffer = render_snapshot_view(&snapshot, 120, 36, "ayu-slate", "ayu-slate", &view);
    assert!(
        !buffer
            .cells()
            .iter()
            .any(|cell| cell.style.bg == Some(canvas)),
        "canvas background survived on a transparent frame"
    );
    assert!(
        buffer
            .cells()
            .iter()
            .any(|cell| cell.style.bg == Some(raised)),
        "modal surface-raised background was stripped"
    );
    let ansi = buffer.ansi_full_profile(ColourProfile::Truecolor, None);
    let canvas_sgr = format!("\x1b[48;2;{};{};{}m", canvas.r, canvas.g, canvas.b);
    let raised_sgr = format!("\x1b[48;2;{};{};{}m", raised.r, raised.g, raised.b);
    assert!(
        !ansi.contains(&canvas_sgr),
        "canvas background SGR was emitted in transparent mode"
    );
    assert!(
        ansi.contains(&raised_sgr),
        "modal surface background SGR is missing"
    );
}

#[test]
fn palette_toggle_label_reflects_transparency_state() {
    let snapshot = showcase();
    let mut view = ViewState::default();
    let off = filtered_palette_for_view(&snapshot, "transparent", &view);
    let item = off
        .iter()
        .find(|item| item.id == "toggle_transparent_background")
        .unwrap_or_else(|| panic!("transparent-background palette command"));
    assert!(item.label.contains("(off)"), "off label: {}", item.label);
    assert!(
        !palette_items(&snapshot)
            .iter()
            .any(|item| item.id == "toggle_transparent_background" && item.label.contains("(on)")),
        "default palette must report transparency off"
    );
    view.display.transparent_background = true;
    let on = filtered_palette_for_view(&snapshot, "transparent", &view);
    let item = on
        .iter()
        .find(|item| item.id == "toggle_transparent_background")
        .unwrap_or_else(|| panic!("transparent-background palette command"));
    assert!(item.label.contains("(on)"), "on label: {}", item.label);
}

#[test]
fn catalogs_persist_committed_preferences_when_configured() {
    let dir = temp_dir("save");
    let path = dir.join("preferences.toml");
    let mut catalogs = UiCatalogs::bundled();
    catalogs.set_preferences_path(Some(path.clone()));
    catalogs
        .save_preferences(
            "paper-editorial",
            "folio",
            Transparency::Transparent,
            CopyOnSelect::Enabled,
            None,
        )
        .unwrap_or_else(|_| panic!("save preferences"));
    let loaded = Preferences::load(&path)
        .unwrap_or_else(|_| panic!("load saved preferences"))
        .unwrap_or_else(|| panic!("preferences file exists"));
    assert_eq!(loaded.theme.as_deref(), Some("paper-editorial"));
    assert_eq!(loaded.style.as_deref(), Some("folio"));
    assert!(loaded.transparent_background);
    catalogs
        .reload()
        .unwrap_or_else(|_| panic!("reload preserves preferences path"));
    catalogs
        .save_preferences(
            "ayu-slate",
            "loom",
            Transparency::Opaque,
            CopyOnSelect::Enabled,
            None,
        )
        .unwrap_or_else(|_| panic!("save after reload"));
    let loaded = Preferences::load(&path)
        .unwrap_or_else(|_| panic!("load reloaded preferences"))
        .unwrap_or_else(|| panic!("preferences file exists"));
    assert_eq!(loaded.theme.as_deref(), Some("ayu-slate"));
    assert!(!loaded.transparent_background);
    cleanup(&dir);
}
