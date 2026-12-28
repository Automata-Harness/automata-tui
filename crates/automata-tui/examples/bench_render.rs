//! Synthetic TUI render benchmark across every tab with cache hit and miss.
//!
//! Run from the repository root:
//!
//!     cargo run --release -p automata-tui --example bench_render

#![allow(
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

fn snapshot(blocks: usize) -> Value {
    let mut transcript = vec![json!({"type": "user", "id": "u", "text": "Audit the harness"})];
    for n in 0..blocks {
        if n % 2 == 0 {
            transcript.push(json!({
                "type": "cell", "id": format!("cell-{n}"), "n": n,
                "code": format!("value_{n} = compute_{n}({n})\nprint(value_{n})"),
                "state": "ok", "stdout": format!("line {n}\n"), "result": format!("{n}"),
                "annotations": []
            }));
        } else {
            transcript.push(json!({
                "type": "say", "id": format!("say-{n}"), "say_kind": "markdown", "title": "",
                "text": format!("Paragraph {n} with `inline` text and a short explanation.\n\n```python\ndef f_{n}(x):\n    return x + {n}\n```")
            }));
        }
    }
    let rounds: Vec<Value> = (0..40)
        .map(|round| {
            let messages: Vec<Value> = (0..30)
                .map(|message| {
                    json!({
                        "role": if message % 2 == 0 { "user" } else { "assistant" },
                        "n": message + 1,
                        "tokens_est": 80,
                        "text": format!("round {round} message {message}: {}", "context payload text ".repeat(12))
                    })
                })
                .collect();
            json!({
                "turn": round / 2 + 1, "round": round + 1,
                "prompt_tokens": 1200, "completion_tokens": 120,
                "messages": messages
            })
        })
        .collect();
    let cells: Vec<Value> = (0..80)
        .map(|n| {
            json!({
                "n": n, "state": "ok", "duration": "0.1s",
                "code": format!("value_{n} = {n}\nprint(value_{n})"),
                "stdout": format!("{n}\n"), "result": "", "annotations": []
            })
        })
        .collect();
    json!({
        "epoch": 1, "revision": 1,
        "status": "complete", "style": "ayu-slate", "theme": "ayu-slate",
        "session": {"id": "s", "title": "Bench", "branch": "main", "model": "m", "provider": "p", "agent": "implementer", "status": "complete", "effort": "medium"},
        "sessions": [{"id": "s", "title": "Bench", "status": "complete", "cells": blocks, "active": true, "updated_at": 1}],
        "open_sessions": [{"id": "s", "title": "Bench", "status": "complete", "cells": 80, "active": true, "updated_at": 1}],
        "workspace": {"name": "workspace", "path": "/tmp/opencode/workspace"},
        "transcript": transcript,
        "context": {"used": 53760, "window": 1_048_576, "percent": 5, "rounds": rounds},
        "repl": {"count": 80, "annotations": [], "cells": cells},
        "instructions": [{"n": 1, "name": "AGENTS.md", "kind": "workspace", "source": "AGENTS.md", "tokens": 1840, "active": true, "precedence": 1, "hash": "abc", "injected": "turn 1", "preview": "# Instructions\n\n```python\ndef demo():\n    pass\n```"}],
        "symbols": [{"n": 1, "kind": "fn", "name": "decode_chunk", "source": "src/lib.rs", "range": "1-20", "tokens": 80, "note": "core", "signature": "fn decode_chunk(input: &[u8]) -> Result<Vec<u8>>", "language": "rust", "replay": "restored"}],
        "subagents": [],
        "models": [], "agents": [],
        "provider": {"name": "p", "auth": "present", "status": "ready"},
        "plugins": [], "run": {"model": "m", "turns": 0, "events": []},
        "effort": {"level": "medium", "model": "m", "offered": ["low", "medium"]}
    })
}

fn view(tab: Tab, theme: automata_ui::Theme) -> ViewState {
    let mut view = ViewState::default();
    view.tab = tab;
    view.style_spec = StyleSpec::builtin("ayu-slate").expect("style");
    view.theme_override = Some(theme);
    view.render_generation = Some(1);
    view
}

fn main() {
    let sizes: Vec<usize> = std::env::args()
        .skip(1)
        .map(|arg| arg.parse().expect("block count"))
        .collect();
    let sizes = if sizes.is_empty() { vec![160] } else { sizes };
    let theme = UiCatalogs::bundled()
        .themes
        .get("ayu-slate")
        .expect("theme")
        .clone();
    for blocks in sizes {
        let mut snapshot = snapshot(blocks);
        println!("\n## blocks={blocks}");
        println!("| tab | cold_ms | cache_hit_ms | invalidated_ms | streaming_ms |");
        println!("|---|---:|---:|---:|---:|");
        for tab in Tab::ALL {
            let mut view = view(tab, theme.clone());
            let started = Instant::now();
            let first = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &view);
            let cold = started.elapsed().as_secs_f64() * 1000.0;
            let started = Instant::now();
            let second = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &view);
            let hit = started.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(first.as_text(), second.as_text(), "{tab:?} cache drift");
            view.render_generation = Some(2);
            let started = Instant::now();
            let third = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &view);
            let miss = started.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(
                first.as_text(),
                third.as_text(),
                "{tab:?} invalidation drift"
            );
            // A streaming chunk changes the last transcript block and bumps
            // the generation just like the interactive loop. Everything before
            // that block is unchanged and should stay cached.
            let mut streamed = snapshot.clone();
            if let Some(transcript) = streamed.get_mut("transcript").and_then(Value::as_array_mut)
                && let Some(last) = transcript.last_mut()
            {
                let text = last.get("text").and_then(Value::as_str).unwrap_or("");
                last["text"] = json!(format!("{text} more"));
            }
            view.render_generation = Some(3);
            let started = Instant::now();
            let fourth = render_snapshot_view(&streamed, 120, 40, "ayu-slate", "ayu-slate", &view);
            let streaming = started.elapsed().as_secs_f64() * 1000.0;
            if tab == Tab::Conversation {
                assert_ne!(first.as_text(), fourth.as_text(), "{tab:?} streaming drift");
            }
            println!("| {tab:?} | {cold:.3} | {hit:.3} | {miss:.3} | {streaming:.3} |");
        }
        let mut live = view(Tab::Conversation, theme.clone());
        live.render_generation = Some(64);
        let _ = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &live);
        let started = Instant::now();
        for _ in 0..50 {
            let _ = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &live);
        }
        let idle = started.elapsed().as_secs_f64() * 1000.0 / 50.0;
        live.search = Some(String::from("Paragraph"));
        let started = Instant::now();
        let _ = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &live);
        let search = started.elapsed().as_secs_f64() * 1000.0;
        live.search = None;
        live.follow_live = false;
        live.detached_top = Some(10);
        let started = Instant::now();
        let _ = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &live);
        let scroll = started.elapsed().as_secs_f64() * 1000.0;
        snapshot["session"]["id"] = json!("other");
        snapshot["session"]["title"] = json!("Other session");
        snapshot["transcript"][0]["text"] = json!("Other session prompt");
        let mut switched = view(Tab::Conversation, theme.clone());
        switched.render_generation = Some(65);
        let started = Instant::now();
        let _ = render_snapshot_view(&snapshot, 120, 40, "ayu-slate", "ayu-slate", &switched);
        let switch = started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "interaction: idle_avg_ms={idle:.3} search_ms={search:.3} scroll_ms={scroll:.3} switch_ms={switch:.3}"
        );
    }
}
