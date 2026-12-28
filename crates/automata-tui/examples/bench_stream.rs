// SPDX-License-Identifier: MIT OR Apache-2.0
//! Long-run streaming benchmark: repeated updates of one growing transcript
//! block plus steady-state RSS samples.
//!
//! Run from the repository root:
//!
//!     cargo run --release -p automata-tui --example bench_stream

#![allow(
    clippy::cast_precision_loss,
    clippy::field_reassign_with_default,
    clippy::expect_used,
    clippy::unwrap_used
)]

use std::time::Instant;

use automata_tui::custom::UiCatalogs;
use automata_tui::style::StyleSpec;
use automata_tui::tabs::Tab;
use automata_tui::{ViewState, render_snapshot_view};
use serde_json::{Value, json};

fn rss_kib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        line.strip_prefix("VmRSS:")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    })
}

fn snapshot() -> Value {
    let mut transcript = vec![json!({"type": "user", "id": "u", "text": "Long streaming task"})];
    for n in 0..40 {
        transcript.push(json!({
            "type": "cell", "id": format!("cell-{n}"), "n": n,
            "code": format!("value_{n} = compute_{n}({n})\nprint(value_{n})"),
            "state": "ok", "stdout": format!("line {n}\n"), "result": format!("{n}"),
            "annotations": []
        }));
    }
    transcript.push(json!({
        "type": "say", "id": "stream", "say_kind": "markdown", "title": "",
        "text": String::from("## Streaming answer\n\n")
    }));
    json!({
        "epoch": 1, "revision": 1,
        "status": "streaming", "style": "ayu-slate", "theme": "ayu-slate",
        "session": {"id": "s", "title": "Stream", "branch": "main", "model": "m", "provider": "p", "agent": "implementer", "status": "streaming", "effort": "medium"},
        "sessions": [{"id": "s", "title": "Stream", "status": "streaming", "cells": 40, "active": true, "updated_at": 1}],
        "open_sessions": [{"id": "s", "title": "Stream", "status": "streaming", "cells": 40, "active": true, "updated_at": 1}],
        "workspace": {"name": "workspace", "path": "/tmp/opencode/workspace"},
        "transcript": transcript,
        "context": {"used": 1200, "window": 1_048_576, "percent": 1, "rounds": []},
        "repl": {"count": 0, "annotations": [], "cells": []},
        "instructions": [], "symbols": [], "subagents": [],
        "models": [], "agents": [],
        "provider": {"name": "p", "auth": "present", "status": "ready"},
        "plugins": [], "run": {"model": "m", "turns": 0, "events": []},
        "effort": {"level": "medium", "model": "m", "offered": ["low", "medium"]}
    })
}

fn main() {
    let steps: usize = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse().ok())
        .unwrap_or(300);
    let theme = UiCatalogs::bundled()
        .themes
        .get("ayu-slate")
        .expect("theme")
        .clone();
    let mut snapshot = snapshot();
    let mut view = ViewState::default();
    view.tab = Tab::Conversation;
    view.style_spec = StyleSpec::builtin("ayu-slate").expect("style");
    view.theme_override = Some(theme);
    let mut generation = 1u64;
    view.render_generation = Some(generation);
    let _ = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &view);
    let rss_start = rss_kib();
    let mut total_ms = 0.0f64;
    let mut max_ms = 0.0f64;
    let samples = 10usize;
    let step_every = steps.div_ceil(samples).max(1);
    for step in 0..steps {
        let chunk = format!(
            "Paragraph {step}: the streamed answer keeps arriving with some more explanation.\n\n"
        );
        if let Some(blocks) = snapshot.get_mut("transcript").and_then(Value::as_array_mut)
            && let Some(last) = blocks.last_mut()
        {
            let text = last
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            last["text"] = json!(format!("{text}{chunk}"));
        }
        generation = generation.wrapping_add(1);
        view.render_generation = Some(generation);
        let started = Instant::now();
        let _ = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &view);
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        total_ms += elapsed;
        if elapsed > max_ms {
            max_ms = elapsed;
        }
        if (step + 1) % step_every == 0 || step + 1 == steps {
            println!(
                "step {} rss_kib {} step_ms {:.3}",
                step + 1,
                rss_kib().unwrap_or(0),
                elapsed
            );
        }
    }
    let rss_end = rss_kib();
    println!(
        "summary steps={steps} avg_ms={:.3} max_ms={max_ms:.3} rss_start_kib={} rss_end_kib={} rss_delta_kib={}",
        total_ms / steps as f64,
        rss_start.unwrap_or(0),
        rss_end.unwrap_or(0),
        rss_end.unwrap_or(0).saturating_sub(rss_start.unwrap_or(0))
    );
}
