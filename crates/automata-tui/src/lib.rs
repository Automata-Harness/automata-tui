//! Cell-grid Rust TUI for Automata.
//!
//! A retained scene snapshot renders into a 2D cell buffer, then a dirty-cell
//! diff emits minimal ANSI. The renderer is shared by the interactive terminal
//! loop and snapshot/golden-frame tests.

// Recovered TUI/web/gui/lsp clients predate strict clippy adoption; their
// behaviour is covered by the TUI and web gate tests.
#![allow(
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
    clippy::assert_is_empty,
    clippy::manual_assert_eq,
    clippy::needless_borrow,
    clippy::single_char_pattern,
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
