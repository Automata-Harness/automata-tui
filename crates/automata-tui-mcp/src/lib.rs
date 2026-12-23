//! Headless PTY/MCP harness for the Automata TUI.

#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::collapsible_if,
    clippy::format_push_string,
    clippy::items_after_statements,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::needless_borrow,
    clippy::needless_pass_by_value,
    clippy::new_without_default,
    clippy::option_if_let_else,
    clippy::significant_drop_tightening,
    clippy::similar_names,
    clippy::struct_excessive_bools,
    clippy::suspicious_to_owned,
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    reason = "the recovered TUI PTY/MCP fixture predates the strict clippy adoption; each site is exercised by the TUI gate tests"
)]

pub mod fixture;
pub mod mcp;
pub mod screen;
pub mod session;
pub mod terminal;
