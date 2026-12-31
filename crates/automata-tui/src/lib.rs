//! Cell-grid Rust TUI for Automata.
//!
//! A retained scene snapshot renders into a 2D cell buffer, then a dirty-cell
//! diff emits minimal ANSI. The renderer is shared by the interactive terminal
//! loop and snapshot/golden-frame tests.

pub mod attachment_preview;
pub mod backend;
pub mod bridge;
pub mod buffer;
pub mod clipboard;
pub mod custom;
pub mod fault;
pub mod highlighter;
pub mod image_protocol;
pub mod input;
pub mod interactive;
pub mod keymap;
pub mod options;
pub mod paint;
pub mod preferences;
pub mod render;
pub mod session_store;
pub mod style;
pub mod tabs;
pub mod transcript_window;
pub mod view_blocks;
pub mod views;

pub use backend::{BackendClient, BackendError};
pub use buffer::{Cell, CellBuffer, Colour, Style};
pub use keymap::{KeyBinding, Keymap};
pub use render::{
    HitMap, Region, TextPoint, TextSelection, ThemeEditorState, ViewState,
    apply_selection_highlight, buffer_token_positions, filtered_palette, filtered_palette_for_view,
    palette_items, palette_items_for_view, render_snapshot, render_snapshot_coloured,
    render_snapshot_themed, render_snapshot_view, render_snapshot_view_frame,
    render_snapshot_with_modal, selected_text, style_theme,
};

/// Advertise the shared UI document intrinsics supported by the TUI.
#[must_use]
pub fn ui_document_capabilities() -> automata_ui::document::CapabilityReport {
    automata_ui::document::SurfaceFeatures::new(automata_ui::document::UiSurface::Tui)
        .capability_report()
}

/// Parse and validate one shared UI document and resolve it for the TUI.
///
/// # Errors
///
/// Returns a named document diagnostic when the document is malformed.
pub fn resolve_ui_document(
    input: &str,
    snapshot: &serde_json::Value,
) -> Result<automata_ui::document::ResolvedDocument, automata_ui::document::DocumentError> {
    let document = automata_ui::document::UiDocument::parse_str(input)?;
    document.resolve(
        snapshot,
        &automata_ui::document::SurfaceFeatures::new(automata_ui::document::UiSurface::Tui),
    )
}
