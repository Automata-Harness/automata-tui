//! Test-only fault-injection hooks.
//!
//! Faults are enabled only by the comma-separated `REPLEN_TUI_FAULT`
//! environment variable in debug builds. They exist so the MCP oracle suite
//! can prove it detects specific UI defect classes; production release builds
//! ignore the variable entirely.

/// Whether a named fault is active for this process.
#[must_use]
pub fn active(name: &str) -> bool {
    if !cfg!(debug_assertions) {
        return false;
    }
    std::env::var("REPLEN_TUI_FAULT")
        .is_ok_and(|value| value.split(',').any(|item| item.trim() == name))
}
