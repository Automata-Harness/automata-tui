//! Renderers for the non-conversation TUI views.

use std::cell::RefCell;
use std::rc::Rc;

use automata_ui::Theme;
use serde_json::Value;

use crate::buffer::{CellBuffer, Style};
use crate::highlighter::Language;
use crate::paint::{
    Rect, clip, fg, fill, highlighted_code_lines_for, highlighted_fence_lines, rule,
    selected_index, solid, thousands, width, wrap, write, write_right, write_spans,
};
use crate::render::ViewState;
use crate::tabs::Tab;

pub(crate) fn cell_language(cell: &Value) -> Language {
    Language::detect(text(cell, "language")).unwrap_or(Language::Python)
}

pub(crate) struct FenceAwareLine {
    pub(crate) text: String,
    pub(crate) spans: Option<Vec<(String, Style)>>,
}

/// Wrap prose and AST-highlight fenced programming-language blocks while
/// keeping the non-code text verbatim.
pub(crate) fn fence_aware_lines(source: &str, theme: &Theme, width: usize) -> Vec<FenceAwareLine> {
    let mut out = Vec::new();
    let mut prose = String::new();
    let mut fence: Option<(String, String)> = None;
    let flush_prose = |out: &mut Vec<FenceAwareLine>, prose: &mut String| {
        let body = prose.trim_end_matches('\n');
        if !body.is_empty() {
            for line in wrap(body, width) {
                out.push(FenceAwareLine {
                    text: line,
                    spans: None,
                });
            }
        }
        prose.clear();
    };
    for line in source.lines() {
        if let Some(rest) = line.trim_start().strip_prefix("```") {
            if let Some((lang, code)) = fence.take() {
                flush_prose(&mut out, &mut prose);
                let code = code.trim_end_matches('\n');
                for spans in highlighted_fence_lines(code, &lang, theme, width) {
                    let text = spans.iter().map(|(chunk, _)| chunk.as_str()).collect();
                    out.push(FenceAwareLine {
                        text,
                        spans: Some(spans),
                    });
                }
            } else {
                flush_prose(&mut out, &mut prose);
                fence = Some((rest.trim().to_owned(), String::new()));
            }
        } else if let Some((_, code)) = fence.as_mut() {
            code.push_str(line);
            code.push('\n');
        } else {
            prose.push_str(line);
            prose.push('\n');
        }
    }
    if let Some((lang, code)) = fence {
        flush_prose(&mut out, &mut prose);
        let code = code.trim_end_matches('\n');
        for spans in highlighted_fence_lines(code, &lang, theme, width) {
            let text = spans.iter().map(|(chunk, _)| chunk.as_str()).collect();
            out.push(FenceAwareLine {
                text,
                spans: Some(spans),
            });
        }
    }
    flush_prose(&mut out, &mut prose);
    out
}

/// Like [`fence_aware_lines`] but stops producing output after `limit` lines,
/// so the Instructions tab's two-line preview does not highlight the whole
/// prompt fragment.
pub(crate) fn fence_aware_lines_limited(
    source: &str,
    theme: &Theme,
    width: usize,
    limit: usize,
) -> Vec<FenceAwareLine> {
    let mut out = Vec::new();
    let mut prose = String::new();
    let mut fence: Option<(String, String)> = None;
    let flush_prose = |out: &mut Vec<FenceAwareLine>, prose: &mut String, limit: usize| {
        let body = prose.trim_end_matches('\n');
        if !body.is_empty() {
            for line in wrap(body, width) {
                if out.len() >= limit {
                    break;
                }
                out.push(FenceAwareLine {
                    text: line,
                    spans: None,
                });
            }
        }
        prose.clear();
    };
    let flush_fence = |out: &mut Vec<FenceAwareLine>, lang: &str, code: &str, limit: usize| {
        if out.len() >= limit {
            return;
        }
        let code = code.trim_end_matches('\n');
        for spans in highlighted_fence_lines(code, lang, theme, width) {
            if out.len() >= limit {
                break;
            }
            let text = spans.iter().map(|(chunk, _)| chunk.as_str()).collect();
            out.push(FenceAwareLine {
                text,
                spans: Some(spans),
            });
        }
    };
    for line in source.lines() {
        if out.len() >= limit {
            break;
        }
        if let Some(rest) = line.trim_start().strip_prefix("```") {
            if let Some((lang, code)) = fence.take() {
                flush_prose(&mut out, &mut prose, limit);
                flush_fence(&mut out, &lang, &code, limit);
            } else {
                flush_prose(&mut out, &mut prose, limit);
                fence = Some((rest.trim().to_owned(), String::new()));
            }
        } else if let Some((_, code)) = fence.as_mut() {
            if out.len() >= limit {
                break;
            }
            code.push_str(line);
            code.push('\n');
        } else {
            prose.push_str(line);
            prose.push('\n');
        }
    }
    if out.len() < limit
        && let Some((lang, code)) = fence
    {
        flush_prose(&mut out, &mut prose, limit);
        flush_fence(&mut out, &lang, &code, limit);
    }
    if out.len() < limit {
        flush_prose(&mut out, &mut prose, limit);
    }
    out
}

pub(crate) fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn number(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn array<'a>(snapshot: &'a Value, key: &str) -> &'a [Value] {
    snapshot
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(crate) fn state_style(theme: &Theme, state: &str) -> Style {
    match state {
        "error" | "failed" | "denied" => fg(theme, "danger").bold(),
        "running" | "cancelled" | "pending" | "permission" => fg(theme, "warning").bold(),
        "complete" | "ok" | "approved" | "restored" => fg(theme, "success").bold(),
        _ => fg(theme, "muted"),
    }
}

pub(crate) fn heading(
    buffer: &mut CellBuffer,
    theme: &Theme,
    area: Rect,
    title: &str,
    subtitle: &str,
    action: Option<&str>,
) -> usize {
    if area.h < 2 {
        return area.y;
    }
    write(
        buffer,
        area.x,
        area.y,
        title,
        area.w,
        fg(theme, "text").bold(),
    );
    if let Some(action) = action {
        write_right(
            buffer,
            area.x,
            area.y,
            area.w,
            action,
            solid(theme, "surface", "accent").bold(),
        );
    }
    write(
        buffer,
        area.x,
        area.y + 1,
        subtitle,
        area.w,
        fg(theme, "muted"),
    );
    if area.h > 3 {
        rule(buffer, area.x, area.y + 2, area.w, '─', fg(theme, "border"));
        area.y + 3
    } else {
        area.y + 2
    }
}

/// Dispatch one non-conversation tab renderer into `area`.
pub fn render_tab_view(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
    regions: &mut crate::render::HitMap,
) {
    if area.is_empty() {
        return;
    }
    match view.tab {
        Tab::Conversation => {}
        Tab::Repl => render_repl(buffer, snapshot, theme, view, area, regions),
        Tab::Context => render_context(buffer, snapshot, theme, view, area),
        Tab::Instructions => render_instructions(buffer, snapshot, theme, view, area),
        Tab::Symbols => render_symbols(buffer, snapshot, theme, view, area),
        Tab::Subagents => render_subagents(buffer, snapshot, theme, view, area),
        Tab::DebugRaw => render_debug_raw(buffer, snapshot, theme, view, area),
    }
}

pub(crate) fn repl_cells_len(snapshot: &Value) -> usize {
    if let Some(cells) = snapshot
        .get("repl")
        .and_then(|repl| repl.get("cells"))
        .and_then(Value::as_array)
    {
        return cells.len();
    }
    if let Some(blocks) = snapshot.get("transcript").and_then(Value::as_array) {
        let count = blocks
            .iter()
            .filter(|block| text(block, "type") == "cell")
            .count();
        if count > 0
            || snapshot
                .get("repl")
                .and_then(|repl| repl.get("cells"))
                .is_none()
        {
            return count;
        }
    }
    snapshot
        .get("repl")
        .and_then(|repl| repl.get("count"))
        .and_then(Value::as_u64)
        .map_or(0, |value| value as usize)
}

pub(crate) fn repl_cells(snapshot: &Value) -> Vec<Value> {
    if let Some(cells) = snapshot
        .get("repl")
        .and_then(|repl| repl.get("cells"))
        .and_then(Value::as_array)
    {
        return cells.clone();
    }
    snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| text(block, "type") == "cell")
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn render_repl(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
    regions: &mut crate::render::HitMap,
) {
    crate::view_blocks::render_repl(buffer, snapshot, theme, view, area, regions);
}

pub(crate) fn empty_state(
    buffer: &mut CellBuffer,
    theme: &Theme,
    area: Rect,
    title: &str,
    hint: &str,
) {
    if area.h == 0 || area.w == 0 {
        return;
    }
    let y = area.y + area.h / 2;
    let x = area.x + area.w.saturating_sub(width(title)) / 2;
    write(buffer, x, y, title, area.w, fg(theme, "text").bold());
    if y + 1 < area.bottom() {
        let hint_x = area.x + area.w.saturating_sub(width(hint)) / 2;
        write(buffer, hint_x, y + 1, hint, area.w, fg(theme, "muted"));
    }
}

fn render_context(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
) {
    crate::view_blocks::render_context(buffer, snapshot, theme, view, area);
}

fn render_instructions(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
) {
    let fragments = array(snapshot, "instructions");
    let body_y = heading(
        buffer,
        theme,
        area,
        "Instructions",
        "Prompt fragments injected into this session, in precedence order. Open one to inspect source, hash and rendered text.",
        Some("[ Raw prompt ]"),
    );
    let body = Rect::new(area.x, body_y, area.w, area.bottom().saturating_sub(body_y));
    if fragments.is_empty() {
        empty_state(
            buffer,
            theme,
            body,
            "No injected instructions",
            "Harness, workspace and runtime fragments appear here.",
        );
        return;
    }
    let selected = selected_index(view.instructions_selected, fragments.len());
    let list_rows = fragments.len().min(body.h.saturating_sub(7).max(3));
    let offset = selected
        .saturating_sub(list_rows.saturating_sub(1))
        .min(fragments.len().saturating_sub(list_rows));
    let mut y = body.y;
    for (index, fragment) in fragments.iter().enumerate().skip(offset).take(list_rows) {
        if y >= body.bottom() {
            break;
        }
        let is_selected = index == selected;
        let row_style = if is_selected {
            solid(theme, "selection", "text")
        } else {
            solid(theme, "surface", "text")
        };
        fill(buffer, Rect::new(body.x, y, body.w, 1), row_style);
        let n = fragment
            .get("n")
            .and_then(Value::as_u64)
            .unwrap_or((index + 1) as u64);
        let name = text(fragment, "name");
        let kind = text(fragment, "kind");
        let tokens = number(fragment, "tokens");
        let marker = if is_selected { "▸" } else { " " };
        let left = format!("{marker} {n:02}  {name}  [{kind}]");
        let right = format!("{} tok ", thousands(tokens));
        write(
            buffer,
            body.x + 1,
            y,
            &left,
            body.w.saturating_sub(2),
            row_style.bold(),
        );
        write_right(
            buffer,
            body.x + 1,
            y,
            body.w.saturating_sub(2),
            &right,
            fg(theme, "muted"),
        );
        y += 1;
    }
    y += 1;
    if y < body.bottom() {
        let fragment = &fragments[selected];
        let detail = Rect::new(body.x, y, body.w, 6.min(body.bottom().saturating_sub(y)));
        fill(buffer, detail, solid(theme, "surface", "text"));
        rule(buffer, body.x, y, body.w, '─', fg(theme, "border"));
        let head = format!(
            " {} · precedence {} · sha256 {} · {} tok est. · {}",
            text(fragment, "name"),
            fragment
                .get("precedence")
                .and_then(Value::as_u64)
                .unwrap_or((selected + 1) as u64),
            text(fragment, "hash"),
            thousands(number(fragment, "tokens")),
            if fragment
                .get("active")
                .and_then(Value::as_bool)
                .unwrap_or(true)
            {
                "active"
            } else {
                "shadowed"
            }
        );
        write(
            buffer,
            body.x + 1,
            y + 1,
            &head,
            body.w.saturating_sub(2),
            fg(theme, "accent").bold(),
        );
        let meta = format!(
            " source: {} · injected {}",
            text(fragment, "source"),
            text(fragment, "injected")
        );
        write(
            buffer,
            body.x + 1,
            y + 2,
            &meta,
            body.w.saturating_sub(2),
            fg(theme, "muted"),
        );
        let preview = text(fragment, "preview");
        let preview_lines = fence_aware_lines_limited(preview, theme, body.w.saturating_sub(4), 2);
        for (index, line) in preview_lines.iter().enumerate() {
            let row = y + 3 + index;
            if row >= detail.bottom() {
                break;
            }
            if let Some(spans) = &line.spans {
                write_spans(buffer, body.x + 2, row, spans, body.w.saturating_sub(4));
            } else {
                write(
                    buffer,
                    body.x + 2,
                    row,
                    &line.text,
                    body.w.saturating_sub(4),
                    fg(theme, "text"),
                );
            }
        }
    }
}

fn render_symbols(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
) {
    let symbols = array(snapshot, "symbols");
    let body_y = heading(
        buffer,
        theme,
        area,
        "Symbols",
        "Annotated definitions persist with the session and replay into a fresh worker after compaction or restart.",
        Some("[ + Annotate ]"),
    );
    let body = Rect::new(area.x, body_y, area.w, area.bottom().saturating_sub(body_y));
    if symbols.is_empty() {
        empty_state(
            buffer,
            theme,
            body,
            "No annotated symbol yet",
            "Symbols registered by the assistant appear here after the next cell.",
        );
        return;
    }
    let selected = selected_index(view.symbols_selected, symbols.len());
    let mut y = body.y;
    let counts = format!(
        "{} symbols   {} functions · {} classes · {} constants · {} variables",
        symbols.len(),
        count_kind(symbols, "fn"),
        count_kind(symbols, "class"),
        count_kind(symbols, "const"),
        count_kind(symbols, "var"),
    );
    write(
        buffer,
        body.x,
        y,
        &counts,
        body.w.saturating_sub(20),
        fg(theme, "muted"),
    );
    write_right(
        buffer,
        body.x,
        y,
        body.w,
        "replay restored",
        fg(theme, "success").bold(),
    );
    y += 2;
    let list_h = symbols.len().min(body.h.saturating_sub(10).max(3));
    let offset = selected
        .saturating_sub(list_h.saturating_sub(1))
        .min(symbols.len().saturating_sub(list_h));
    for (index, symbol) in symbols.iter().enumerate().skip(offset).take(list_h) {
        if y >= body.bottom() {
            break;
        }
        let is_selected = index == selected;
        let row_style = if is_selected {
            solid(theme, "selection", "text")
        } else {
            solid(theme, "surface", "text")
        };
        fill(buffer, Rect::new(body.x, y, body.w, 1), row_style);
        let marker = if is_selected { "▸" } else { " " };
        let kind = text(symbol, "kind");
        let name = text(symbol, "name");
        let source = text(symbol, "source");
        let note = text(symbol, "note");
        let left = format!("{marker} {}  {:<6} {name}  {source}", kind_icon(kind), kind);
        let left = clip(&left, body.w.saturating_sub(22));
        write(
            buffer,
            body.x + 1,
            y,
            &left,
            body.w.saturating_sub(2),
            row_style.bold(),
        );
        let note_clip = clip(note, body.w.saturating_sub(width(&left) + 14));
        let note_x = body.x + 2 + width(&left);
        if note_x + 2 < body.x + body.w {
            write(
                buffer,
                note_x + 2,
                y,
                &note_clip,
                body.w.saturating_sub(width(&left) + 10),
                fg(theme, "muted"),
            );
        }
        let tokens = format!("{} tok ", thousands(number(symbol, "tokens")));
        write_right(
            buffer,
            body.x + 1,
            y,
            body.w.saturating_sub(2),
            &tokens,
            fg(theme, "faint"),
        );
        y += 1;
    }
    y += 1;
    if y + 3 < body.bottom() {
        let symbol = &symbols[selected];
        let detail_h = (body.bottom() - y).min(5);
        fill(
            buffer,
            Rect::new(body.x, y, body.w, detail_h),
            solid(theme, "surface", "text"),
        );
        rule(buffer, body.x, y, body.w, '─', fg(theme, "border"));
        let title = format!(
            " {} {} · selected · {} · {} · replay {}",
            kind_icon(text(symbol, "kind")),
            text(symbol, "name"),
            text(symbol, "source"),
            text(symbol, "range"),
            if text(symbol, "replay").is_empty() {
                "restored"
            } else {
                text(symbol, "replay")
            }
        );
        write(
            buffer,
            body.x + 1,
            y + 1,
            &title,
            body.w.saturating_sub(2),
            fg(theme, "accent").bold(),
        );
        let signature = text(symbol, "signature");
        if y + 2 < body.bottom() && !signature.is_empty() {
            let language = Language::detect(text(symbol, "language"))
                .or_else(|| Language::detect(text(symbol, "source")))
                .unwrap_or(Language::Python);
            let spans =
                highlighted_code_lines_for(signature, language, theme, body.w.saturating_sub(4));
            if let Some(spans) = spans.first() {
                write_spans(buffer, body.x + 2, y + 2, spans, body.w.saturating_sub(4));
            } else {
                write(
                    buffer,
                    body.x + 2,
                    y + 2,
                    signature,
                    body.w.saturating_sub(4),
                    fg(theme, "text"),
                );
            }
        }
        let note = text(symbol, "note");
        if y + 3 < body.bottom() && !note.is_empty() {
            write(
                buffer,
                body.x + 2,
                y + 3,
                &format!("# {note}"),
                body.w.saturating_sub(4),
                fg(theme, "muted"),
            );
        }
    }
}

fn count_kind(symbols: &[Value], kind: &str) -> usize {
    symbols
        .iter()
        .filter(|symbol| text(symbol, "kind") == kind)
        .count()
}

fn kind_icon(kind: &str) -> &'static str {
    match kind {
        "fn" => "ƒ",
        "class" => "◆",
        "const" => "#",
        "var" => "_",
        _ => "·",
    }
}

fn render_subagents(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
) {
    let subagents = array(snapshot, "subagents");
    let body_y = heading(
        buffer,
        theme,
        area,
        "Subagents",
        "Delegated runs spawned in this session. Open one to inspect its trace, token usage and result.",
        Some("[ + Spawn ]"),
    );
    let body = Rect::new(area.x, body_y, area.w, area.bottom().saturating_sub(body_y));
    if subagents.is_empty() {
        empty_state(
            buffer,
            theme,
            body,
            "No subagents in this session",
            "Delegated runs spawned by the assistant appear here.",
        );
        return;
    }
    let selected = selected_index(view.subagents_selected, subagents.len());
    let mut y = body.y;
    let bottom = body.bottom();
    for (index, agent) in subagents.iter().enumerate() {
        if y >= bottom {
            break;
        }
        let is_selected = index == selected;
        let status = text(agent, "status");
        let trace_open = is_selected && view.subagent_trace;
        let card_h = if trace_open {
            (bottom - y).min(16)
        } else {
            (bottom - y).min(7)
        };
        fill(
            buffer,
            Rect::new(body.x, y, body.w, card_h),
            solid(theme, "surface", "text"),
        );
        let border = if is_selected {
            fg(theme, "accent")
        } else {
            fg(theme, "border")
        };
        let marker = if is_selected { "▸" } else { " " };
        let head = format!(
            "{marker} {} · {}  [{}]",
            text(agent, "kind"),
            text(agent, "name"),
            text(agent, "role")
        );
        write(
            buffer,
            body.x + 1,
            y,
            &head,
            body.w.saturating_sub(28),
            fg(theme, "text").bold(),
        );
        let elapsed = text(agent, "elapsed");
        let status_label = if elapsed.is_empty() {
            format!("[ ● {status} ]")
        } else {
            format!("[ ● {status} · {elapsed} ]")
        };
        write_right(
            buffer,
            body.x + 2,
            y,
            body.w.saturating_sub(4),
            &status_label,
            state_style(theme, status),
        );
        rule(buffer, body.x, y + 1, body.w, '─', border);
        let mut row = y + 2;
        let inner_w = body.w.saturating_sub(4);
        write(
            buffer,
            body.x + 2,
            row,
            &format!("task   {}", text(agent, "task")),
            inner_w,
            fg(theme, "text"),
        );
        row += 1;
        let model_line = format!(
            "model  {} · effort {} · tokens {} · tools {}",
            text(agent, "model"),
            text(agent, "effort"),
            thousands(number(agent, "tokens")),
            agent
                .get("tools")
                .and_then(Value::as_array)
                .map(|tools| {
                    tools
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default()
        );
        if row < y + card_h {
            write(
                buffer,
                body.x + 2,
                row,
                &model_line,
                inner_w,
                fg(theme, "muted"),
            );
            row += 1;
        }
        if trace_open {
            if row < y + card_h {
                write(
                    buffer,
                    body.x + 2,
                    row,
                    "trace:",
                    inner_w,
                    fg(theme, "accent").bold(),
                );
                row += 1;
            }
            let trace = agent.get("trace").and_then(Value::as_array);
            if let Some(trace) = trace {
                for entry in trace {
                    if row + 1 >= y + card_h {
                        break;
                    }
                    let text_line = format!("  · {entry}");
                    write(
                        buffer,
                        body.x + 2,
                        row,
                        &text_line,
                        inner_w,
                        fg(theme, "text"),
                    );
                    row += 1;
                }
            } else {
                let fallback = format!("  · {}", text(agent, "last_event"));
                write(
                    buffer,
                    body.x + 2,
                    row,
                    &fallback,
                    inner_w,
                    fg(theme, "muted"),
                );
            }
        } else {
            if let Some(progress) = agent.get("progress") {
                let done = number(progress, "done");
                let total = number(progress, "total");
                let pct = if total > 0 { done * 100 / total } else { 0 };
                let filled = (pct as usize * 24 / 100).min(24);
                let bar = format!(
                    "  {}{}  {done} of {total} probes",
                    "█".repeat(filled),
                    "░".repeat(24 - filled)
                );
                if row < y + card_h {
                    write(buffer, body.x + 2, row, &bar, inner_w, fg(theme, "accent"));
                    row += 1;
                }
            }
            let finding = text(agent, "finding");
            if !finding.is_empty() && row < y + card_h {
                write(
                    buffer,
                    body.x + 2,
                    row,
                    &format!("finding {finding}"),
                    inner_w,
                    fg(theme, "warning"),
                );
                row += 1;
            }
            let result = text(agent, "result");
            if !result.is_empty() && row < y + card_h {
                write(
                    buffer,
                    body.x + 2,
                    row,
                    &format!("result  {result}"),
                    inner_w,
                    fg(theme, "success"),
                );
                row += 1;
            }
            let last = text(agent, "last_event");
            if !last.is_empty() && row < y + card_h {
                let action = if is_selected {
                    "[ Open trace ]  [ Stop ]"
                } else {
                    ""
                };
                write(
                    buffer,
                    body.x + 2,
                    row,
                    &format!("last event: {last}"),
                    inner_w.saturating_sub(26),
                    fg(theme, "muted"),
                );
                if !action.is_empty() {
                    write_right(
                        buffer,
                        body.x + 2,
                        row,
                        body.w.saturating_sub(4),
                        action,
                        fg(theme, "accent").bold(),
                    );
                }
            }
        }
        y += card_h;
        if y < bottom {
            y += 1;
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct DebugRawKey {
    generation: u64,
    width: usize,
    theme: String,
    searching: bool,
}

struct DebugRawDoc {
    plain_lines: Vec<String>,
    highlighted: Vec<Vec<(String, Style)>>,
    line_no_width: usize,
    show_line_numbers: bool,
    text_w: usize,
    prefix_w: usize,
}

thread_local! {
    static DEBUG_RAW_CACHE: RefCell<Option<(DebugRawKey, Rc<DebugRawDoc>)>> =
        const { RefCell::new(None) };
}

fn debug_raw_document(
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    body_width: usize,
    searching: bool,
) -> Rc<DebugRawDoc> {
    let key = view.render_generation.and_then(|generation| {
        if view.theme_editor.is_some() || view.picker.as_deref() == Some("theme") {
            return None;
        }
        Some(DebugRawKey {
            generation,
            width: body_width,
            theme: theme.name.clone(),
            searching,
        })
    });
    let build = || {
        let pretty = debug_raw_pretty(snapshot);
        let plain_lines: Vec<String> = pretty.lines().map(str::to_owned).collect();
        let line_no_width = plain_lines.len().max(1).to_string().len().max(2);
        let show_line_numbers = !searching;
        let gutter = line_no_width + 2;
        let text_w = body_width.saturating_sub(if show_line_numbers { gutter + 1 } else { 0 });
        let prefix_w = if searching { 2 } else { 0 };
        let code_width = text_w.saturating_sub(prefix_w).max(1);
        let highlighted = highlighted_code_lines_for(&pretty, Language::Json, theme, code_width);
        DebugRawDoc {
            plain_lines,
            highlighted,
            line_no_width,
            show_line_numbers,
            text_w,
            prefix_w,
        }
    };
    if let Some(key) = key {
        DEBUG_RAW_CACHE.with(|cell| {
            let mut slot = cell.borrow_mut();
            if let Some((existing, document)) = slot.as_ref()
                && existing == &key
            {
                return Rc::clone(document);
            }
            let document = Rc::new(build());
            *slot = Some((key, Rc::clone(&document)));
            document
        })
    } else {
        Rc::new(build())
    }
}

fn render_debug_raw(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
) {
    let body_y = heading(
        buffer,
        theme,
        area,
        "Debug raw",
        "Raw session snapshot and event stream. Read-only; use fixtures or replay to reproduce a state.",
        Some("[ Snapshot  JSON  Events  Log ]"),
    );
    let body = Rect::new(
        area.x,
        body_y,
        area.w,
        area.h.saturating_sub(body_y - area.y),
    );
    if body.h < 3 {
        return;
    }
    let search = view
        .search
        .as_deref()
        .filter(|term| !term.is_empty() && view.tab == Tab::DebugRaw);
    let document = debug_raw_document(snapshot, theme, view, body.w, search.is_some());
    let plain_lines = &document.plain_lines;
    let line_no_width = document.line_no_width;
    let show_line_numbers = document.show_line_numbers;
    let gutter = line_no_width + 2;
    let text_x = body.x + if show_line_numbers { gutter + 1 } else { 0 };
    let text_w = document.text_w;
    let prefix_w = document.prefix_w;
    let highlighted = &document.highlighted;
    let visible: Vec<usize> = if let Some(term) = search {
        let needle = term.to_lowercase();
        plain_lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.to_lowercase().contains(&needle))
            .map(|(index, _)| index)
            .collect()
    } else {
        (0..plain_lines.len()).collect()
    };
    let matches = visible.len();
    let content_h = body.h.saturating_sub(1);
    let max_scroll = visible.len().saturating_sub(content_h);
    let scroll = view.scroll.min(max_scroll);
    let start = scroll.min(max_scroll);
    fill(
        buffer,
        Rect::new(body.x, body.y, body.w, content_h),
        solid(theme, "surface", "text"),
    );
    if visible.is_empty() {
        write(
            buffer,
            body.x + 2,
            body.y + 1,
            "No matching lines",
            body.w.saturating_sub(4),
            fg(theme, "muted"),
        );
    } else {
        for (display_row, line_index) in visible.iter().skip(start).take(content_h).enumerate() {
            let y = body.y + display_row;
            if show_line_numbers {
                let n = line_index + 1;
                write_right(
                    buffer,
                    body.x + 1,
                    y,
                    line_no_width,
                    &n.to_string(),
                    fg(theme, "faint"),
                );
                write(
                    buffer,
                    body.x + line_no_width + 1,
                    y,
                    "│",
                    1,
                    fg(theme, "border"),
                );
            }
            if search.is_some() {
                write(buffer, text_x, y, "› ", 2, fg(theme, "text").bold());
            }
            let x = text_x + prefix_w;
            let width = text_w.saturating_sub(prefix_w);
            if let Some(spans) = highlighted.get(*line_index) {
                write_spans(buffer, x, y, spans, width);
            } else if let Some(line) = plain_lines.get(*line_index) {
                write(buffer, x, y, line, width, fg(theme, "text"));
            }
        }
    }
    // Status / search line at the bottom of the body.
    let status_y = body.bottom().saturating_sub(1);
    rule(buffer, body.x, status_y, body.w, '─', fg(theme, "border"));
    let status = if let Some(term) = search {
        let selected = if matches == 0 {
            0
        } else {
            view.search_selected.min(matches - 1) + 1
        };
        format!("Search: {term}   {selected}/{matches}   n/N next/prev   Ctrl-F edit   Esc clear")
    } else {
        let line = if plain_lines.is_empty() {
            0
        } else {
            scroll.min(max_scroll) + 1
        };
        format!(
            "JSON · UTF-8 · read-only · {}/{} lines · j/k scroll · g/G top/bottom",
            line,
            plain_lines.len()
        )
    };
    write(
        buffer,
        body.x + 1,
        status_y,
        &status,
        body.w.saturating_sub(2),
        fg(theme, "muted"),
    );
}

pub(crate) fn debug_raw_pretty(snapshot: &Value) -> String {
    if let Some(value) = snapshot.get("debug_raw") {
        return serde_json::to_string_pretty(value).unwrap_or_else(|_| String::from("{}"));
    }
    let Some(object) = snapshot.as_object() else {
        return serde_json::to_string_pretty(snapshot).unwrap_or_else(|_| String::from("{}"));
    };
    const PREFERRED: &[&str] = &[
        "session",
        "status",
        "style",
        "theme",
        "workspace",
        "context",
        "repl",
        "instructions",
        "symbols",
        "subagents",
        "transcript",
        "sessions",
        "plugin_control",
        "changed_files",
        "recent",
        "run",
        "effort",
        "plugins",
        "plugin_pane",
        "error",
        "epoch",
        "revision",
    ];
    let mut keys: Vec<&str> = Vec::new();
    for key in PREFERRED {
        if object.contains_key(*key) {
            keys.push(key);
        }
    }
    for key in object.keys() {
        if !PREFERRED.contains(&key.as_str()) {
            keys.push(key.as_str());
        }
    }
    let mut out = String::from("{\n");
    for (index, key) in keys.iter().enumerate() {
        let value = &object[*key];
        let pretty = serde_json::to_string_pretty(value).unwrap_or_default();
        out.push_str("  \"");
        out.push_str(key);
        out.push_str("\": ");
        for (line_index, line) in pretty.lines().enumerate() {
            if line_index > 0 {
                out.push('\n');
                out.push_str("  ");
            }
            out.push_str(line);
        }
        if index + 1 < keys.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push('}');
    out
}

/// Footer key hints for each non-conversation view.
pub fn tab_footer_hint(tab: Tab) -> &'static str {
    match tab {
        Tab::Conversation => "F1 help   Ctrl-P commands   Enter send",
        Tab::Repl => {
            "\u{2191}\u{2193}/[] terminal   o output   r rerun   f fork   t raw   Alt-1..7 tabs"
        }
        Tab::Context => {
            "↑↓ round   wheel/PgUp/PgDn scroll   Ctrl/Shift-wheel round   Alt-1..7 tabs"
        }
        Tab::Instructions => "↑↓ fragment   Enter inspect   Ctrl-F search   Alt-1..7 tabs",
        Tab::Symbols => "↑↓ symbol   Enter open   n annotate   Ctrl-F search   Alt-1..7 tabs",
        Tab::Subagents => "↑↓ subagent   Enter trace   s stop   Ctrl-F search   Alt-1..7 tabs",
        Tab::DebugRaw => "j/k scroll   g/G top/bottom   Ctrl-F find   y copy   Alt-1..7 tabs",
    }
}
