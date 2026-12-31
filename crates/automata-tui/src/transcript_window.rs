// SPDX-License-Identifier: MIT OR Apache-2.0
//! Windowed transcript helpers for the TUI poll loop.
//!
//! The daemon ships only a bounded tail window in `/api/tui/state`. The TUI
//! keeps loaded older pages in the snapshot's `transcript` array and tracks the
//! global index of the first loaded block in `transcript_start`. All block
//! action ids use global indices, so loading an older page never rewrites the
//! identity of a loaded block.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::{Value, json};

fn field_usize(value: &Value, key: &str) -> Option<usize> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
}

/// Whether `snapshot` carries the bounded transcript window fields.
#[must_use]
pub(crate) fn transcript_windowed(snapshot: &Value) -> bool {
    snapshot
        .get("transcript_windowed")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Global index of the first block in the loaded transcript array.
#[must_use]
pub(crate) fn transcript_start(snapshot: &Value) -> usize {
    field_usize(snapshot, "transcript_start").unwrap_or(0)
}

/// Full transcript block count, even when only a window is loaded.
#[must_use]
pub(crate) fn transcript_total(snapshot: &Value) -> usize {
    field_usize(snapshot, "transcript_total").unwrap_or_else(|| {
        snapshot
            .get("transcript")
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    })
}

/// Whether an older page can be requested before the loaded window.
#[must_use]
pub(crate) fn has_older_transcript(snapshot: &Value) -> bool {
    transcript_windowed(snapshot) && transcript_start(snapshot) > 0
}

/// Number of transcript blocks currently materialized in the snapshot.
#[must_use]
pub(crate) fn loaded_blocks(snapshot: &Value) -> usize {
    snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

/// Whether an older page should be requested.
///
/// Paging stops once the loaded scrollback reaches `max_loaded` blocks so a
/// long session stays bounded in memory and in render cost; the window still
/// pages up to that cap.
#[must_use]
pub(crate) fn may_load_older(snapshot: &Value, max_loaded: usize) -> bool {
    has_older_transcript(snapshot) && loaded_blocks(snapshot) < max_loaded
}

fn session_id(snapshot: &Value) -> &str {
    match snapshot.get("session") {
        Some(Value::String(id)) => id.as_str(),
        Some(session) => session.get("id").and_then(Value::as_str).unwrap_or(""),
        None => "",
    }
}

fn take_array(snapshot: &mut Value, key: &str) -> Vec<Value> {
    let Some(object) = snapshot.as_object_mut() else {
        return Vec::new();
    };
    let Some(value) = object.remove(key) else {
        return Vec::new();
    };
    match value {
        Value::Array(items) => items,
        other => vec![other],
    }
}

fn take_transcript(snapshot: &mut Value) -> Vec<Value> {
    take_array(snapshot, "transcript")
}

/// Merge a freshly fetched windowed state into the older pages already loaded.
///
/// A matching session, non-decreasing total and overlapping window keep the
/// loaded prefix and overlay the new tail. A session switch, rewind or missing
/// overlap resets the loaded transcript to the fresh tail window. A non-windowed
/// (legacy or fixture) snapshot is left untouched.
pub(crate) fn merge_state_transcript(previous: &mut Value, next: &mut Value) {
    if !transcript_windowed(next) {
        return;
    }
    let Some(server_start) = field_usize(next, "transcript_start") else {
        return;
    };
    let Some(server_total) = field_usize(next, "transcript_total") else {
        return;
    };
    let window_blocks = take_transcript(next);
    if window_blocks.len() != server_total.saturating_sub(server_start) {
        next["transcript"] = Value::Array(window_blocks);
        return;
    }
    let old_start = field_usize(previous, "transcript_start");
    let old_total = field_usize(previous, "transcript_total");
    let compatible = transcript_windowed(previous)
        && session_id(previous) == session_id(next)
        && old_start.is_some_and(|start| server_start >= start)
        && old_total.is_some_and(|total| server_total >= total && total >= server_start);
    if compatible {
        let old_start = old_start.unwrap_or(0);
        let old_total = old_total.unwrap_or(0);
        let old_blocks = take_transcript(previous);
        let keep = server_start.saturating_sub(old_start);
        if old_blocks.len() == old_total.saturating_sub(old_start) && keep <= old_blocks.len() {
            let mut merged = old_blocks;
            merged.truncate(keep);
            merged.extend(window_blocks);
            next["transcript"] = Value::Array(merged);
            next["transcript_start"] = json!(old_start);
            return;
        }
    }
    next["transcript"] = Value::Array(window_blocks);
}

/// Prepend one older page to the loaded transcript window.
///
/// Returns the number of blocks added when the page belongs to the same
/// session and total and ends exactly at the current loaded start.
pub(crate) fn prepend_transcript_page(state: &mut Value, mut page: Value) -> Option<usize> {
    if !transcript_windowed(state) {
        return None;
    }
    let page_session = session_id(&page).to_owned();
    if page_session.is_empty() || page_session != session_id(state) {
        return None;
    }
    let page_total = field_usize(&page, "total")?;
    let current_total = field_usize(state, "transcript_total")?;
    if page_total != current_total {
        return None;
    }
    let page_start = field_usize(&page, "start")?;
    let page_blocks = take_array(&mut page, "blocks");
    let current_start = field_usize(state, "transcript_start")?;
    if page_start.saturating_add(page_blocks.len()) != current_start {
        return None;
    }
    let added = page_blocks.len();
    let mut current = take_transcript(state);
    let mut merged = page_blocks;
    merged.append(&mut current);
    state["transcript"] = Value::Array(merged);
    state["transcript_start"] = json!(page_start);
    Some(added)
}

/// Drop the oldest loaded blocks, keeping the newest `keep_blocks` blocks.
///
/// Used at the live edge to keep the loaded window bounded after the user
/// scrolled through older pages and returned to following live output.
pub(crate) fn trim_transcript_head(state: &mut Value, keep_blocks: usize) -> bool {
    if !transcript_windowed(state) || keep_blocks == 0 {
        return false;
    }
    let Some(current_start) = field_usize(state, "transcript_start") else {
        return false;
    };
    let drop_count = {
        let Some(blocks) = state.get_mut("transcript").and_then(Value::as_array_mut) else {
            return false;
        };
        if blocks.len() <= keep_blocks {
            return false;
        }
        let drop_count = blocks.len() - keep_blocks;
        blocks.drain(..drop_count);
        drop_count
    };
    state["transcript_start"] = json!(current_start.saturating_add(drop_count));
    true
}

/// Look up a block by its global transcript index.
#[must_use]
pub(crate) fn block_at_index(snapshot: &Value, global_index: usize) -> Option<&Value> {
    let local = global_index.checked_sub(transcript_start(snapshot))?;
    snapshot
        .get("transcript")
        .and_then(Value::as_array)?
        .get(local)
}

/// Fetch one older transcript page from the loopback backend.
///
/// `before` is the exclusive upper block index of the loaded window.
pub(crate) fn fetch_page(
    client: &crate::BackendClient,
    before: Option<usize>,
    limit: usize,
) -> Result<Value, String> {
    let url = client.url();
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| format!("unsupported backend URL `{url}`"))?;
    let (host, port) = rest
        .split_once(':')
        .ok_or_else(|| format!("backend URL `{url}` needs a port"))?;
    let port: u16 = port
        .trim_end_matches('/')
        .parse()
        .map_err(|_| format!("invalid backend port in `{url}`"))?;
    let path = before.map_or_else(
        || format!("/api/tui/transcript?limit={limit}"),
        |before| format!("/api/tui/transcript?before={before}&limit={limit}"),
    );
    let mut stream = TcpStream::connect((host, port))
        .map_err(|error| format!("transcript page connect: {error}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\nAccept: application/json\r\nX-Automata-Surface: tui\r\n"
    );
    if let Some(focus) = client.focus_workspace() {
        request.push_str("X-Automata-Focus-Workspace: ");
        request.push_str(&focus);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("transcript page write: {error}"))?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|error| format!("transcript page read: {error}"))?;
    let (head, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| String::from("malformed transcript page response"))?;
    let status = head.lines().next().unwrap_or("");
    if !status.contains(" 200 ") {
        return Err(format!("transcript page answered `{status}`"));
    }
    serde_json::from_str(body).map_err(|error| format!("transcript page JSON: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(index: usize, text: &str) -> Value {
        json!({"type": "say", "id": format!("b-{index}"), "text": text})
    }

    fn state(
        session: &str,
        start: usize,
        total: usize,
        blocks: impl IntoIterator<Item = Value>,
    ) -> Value {
        let blocks: Vec<Value> = blocks.into_iter().collect();
        json!({
            "transcript_windowed": true,
            "transcript_start": start,
            "transcript_total": total,
            "session": {"id": session},
            "transcript": blocks,
        })
    }

    #[test]
    fn merge_keeps_older_pages_and_overlays_the_new_tail() {
        let mut previous = state("s1", 0, 6, (0..6).map(|i| block(i, "old")));
        let mut next = state("s1", 4, 8, (4..8).map(|i| block(i, "new")));
        merge_state_transcript(&mut previous, &mut next);
        let blocks = next["transcript"]
            .as_array()
            .unwrap_or_else(|| panic!("blocks"));
        assert_eq!(transcript_start(&next), 0);
        assert_eq!(transcript_total(&next), 8);
        assert_eq!(blocks.len(), 8);
        assert_eq!(blocks[4]["text"], "new");
        assert_eq!(blocks[7]["text"], "new");
    }

    #[test]
    fn merge_resets_after_a_rewind_or_session_switch() {
        let mut previous = state("s1", 0, 6, (0..6).map(|i| block(i, "old")));
        let mut rewound = state("s1", 2, 4, (2..4).map(|i| block(i, "new")));
        merge_state_transcript(&mut previous, &mut rewound);
        assert_eq!(
            rewound["transcript"]
                .as_array()
                .unwrap_or_else(|| panic!("blocks"))
                .len(),
            2
        );
        assert_eq!(transcript_start(&rewound), 2);
        let mut other = state("s2", 1, 3, (1..3).map(|i| block(i, "new")));
        merge_state_transcript(&mut previous, &mut other);
        assert_eq!(
            other["transcript"]
                .as_array()
                .unwrap_or_else(|| panic!("blocks"))
                .len(),
            2
        );
    }

    #[test]
    fn prepend_page_extends_the_loaded_window_and_block_lookup_uses_global_index() {
        let mut current = state("s1", 4, 8, (4..8).map(|i| block(i, "tail")));
        let page = json!({
            "session": "s1",
            "start": 0,
            "end": 4,
            "total": 8,
            "blocks": (0..4).map(|i| block(i, "older")).collect::<Vec<_>>(),
        });
        assert_eq!(prepend_transcript_page(&mut current, page), Some(4));
        assert_eq!(transcript_start(&current), 0);
        assert_eq!(
            current["transcript"]
                .as_array()
                .unwrap_or_else(|| panic!("blocks"))
                .len(),
            8
        );
        assert_eq!(
            block_at_index(&current, 2).unwrap_or_else(|| panic!("block"))["text"],
            "older"
        );
        assert_eq!(
            block_at_index(&current, 6).unwrap_or_else(|| panic!("block"))["text"],
            "tail"
        );
        assert!(block_at_index(&current, 8).is_none());
    }

    #[test]
    fn scrolling_pages_stop_at_the_loaded_block_cap() {
        let current = state("s1", 2, 8, (2..8).map(|i| block(i, "old")));
        assert_eq!(loaded_blocks(&current), 6);
        assert!(!may_load_older(&current, 6));
        assert!(may_load_older(&current, 8));
        assert!(!may_load_older(&current, 5));
        let at_start = state("s1", 0, 6, (0..6).map(|i| block(i, "old")));
        assert!(!may_load_older(&at_start, 8));
    }

    #[test]
    fn prepend_rejects_a_page_from_another_total() {
        let mut current = state("s1", 4, 8, (4..8).map(|i| block(i, "tail")));
        let page = json!({
            "session": "s1",
            "start": 0,
            "end": 4,
            "total": 9,
            "blocks": (0..4).map(|i| block(i, "older")).collect::<Vec<_>>(),
        });
        assert_eq!(prepend_transcript_page(&mut current, page), None);
        assert_eq!(
            current["transcript"]
                .as_array()
                .unwrap_or_else(|| panic!("blocks"))
                .len(),
            4
        );
    }

    #[test]
    fn trim_head_drops_only_old_blocks_and_advances_start() {
        let mut current = state("s1", 0, 6, (0..6).map(|i| block(i, "x")));
        assert!(trim_transcript_head(&mut current, 3));
        assert_eq!(transcript_start(&current), 3);
        let blocks = current["transcript"]
            .as_array()
            .unwrap_or_else(|| panic!("blocks"));
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0]["id"], "b-3");
        assert!(!trim_transcript_head(&mut current, 3));
    }
}
