// SPDX-License-Identifier: MIT OR Apache-2.0
//! Shared test fixture for TUI rendering tests.
//!
//! The showcase snapshot is a committed capture of the daemon's deterministic
//! `automata_web::test_state(0).snapshot()` payload. Keeping it in-tree means
//! the TUI tests do not depend on a checkout of the daemon workspace.

use serde_json::Value;

/// Parse the committed showcase snapshot fixture.
pub fn showcase_snapshot() -> Value {
    let text = include_str!("../fixtures/showcase.json");
    match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => panic!("parse showcase snapshot fixture: {error}"),
    }
}
