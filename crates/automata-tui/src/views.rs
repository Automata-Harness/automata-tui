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

/// Stable collection key for one REPL cell: transcript id first, then cell n.
pub(crate) fn cell_key(cell: &Value, fallback_index: usize) -> String {
    if let Some(id) = cell
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    {
        return format!("id:{id}");
    }
    if let Some(n) = cell.get("n").and_then(Value::as_u64) {
        return format!("cell:{n}");
    }
    format!("cell-index:{fallback_index}")
}

/// Stable collection key for one terminal run.
pub(crate) fn run_key(terminal_id: &str, run_id: &str) -> String {
    format!("run:{terminal_id}:{run_id}")
}

/// Failed cells open by default; finished and running cells start folded.
pub(crate) fn cell_default_expanded(cell: &Value) -> bool {
    text(cell, "state") == "error"
}

/// Compact output summary for a folded cell header.
pub(crate) fn cell_summary(cell: &Value) -> String {
    let mut parts = Vec::new();
    let stdout_lines = text(cell, "stdout").trim_end().lines().count();
    if stdout_lines > 0 {
        parts.push(format!(
            "{stdout_lines} stdout {}",
            if stdout_lines == 1 { "line" } else { "lines" }
        ));
    }
    if !text(cell, "result").trim().is_empty() {
        parts.push(String::from("result"));
    }
    if !text(cell, "traceback").trim().is_empty() {
        parts.push(String::from("traceback"));
    }
    let annotations = cell
        .get("annotations")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if annotations > 0 {
        parts.push(format!(
            "{annotations} {}",
            if annotations == 1 {
                "annotation"
            } else {
                "annotations"
            }
        ));
    }
    parts.join(" \u{00b7} ")
}

/// Bounded tail preview shown under a folded running cell.
pub(crate) fn live_output_tail(cell: &Value, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for key in ["stdout", "stderr"] {
        for line in text(cell, key).trim_end().lines() {
            if !line.trim().is_empty() {
                lines.push(line.to_owned());
            }
        }
    }
    let start = lines.len().saturating_sub(max_lines);
    lines.split_off(start)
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
/// so a short preview does not highlight the whole prompt fragment.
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
        "running" | "cancelled" | "pending" | "permission" | "acting" | "planning"
        | "reviewing" | "queued" | "waiting" => fg(theme, "warning").bold(),
        "complete" | "ok" | "approved" | "restored" | "done" => fg(theme, "success").bold(),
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
        rule(
            buffer,
            area.x,
            area.y + 2,
            area.w,
            '\u{2500}',
            fg(theme, "border"),
        );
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
        Tab::Context => {
            crate::view_blocks::render_context(buffer, snapshot, theme, view, area, regions)
        }
        Tab::Symbols => render_symbols(buffer, snapshot, theme, view, area, regions),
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

pub(crate) fn symbol_terminals(snapshot: &Value) -> Vec<String> {
    let mut terminals = Vec::new();
    if let Some(symbols) = snapshot.get("symbols").and_then(Value::as_array) {
        for symbol in symbols {
            let id = symbol
                .get("terminal_id")
                .and_then(Value::as_str)
                .unwrap_or("main")
                .to_owned();
            if !terminals.contains(&id) {
                terminals.push(id);
            }
        }
    }
    if terminals.is_empty() {
        terminals.push(String::from("main"));
    }
    terminals
}

pub(crate) fn symbols_for_terminal(snapshot: &Value, terminal: &str) -> Vec<Value> {
    let mut rows: Vec<Value> = snapshot
        .get("symbols")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| {
                    item.get("terminal_id")
                        .and_then(Value::as_str)
                        .unwrap_or("main")
                        == terminal
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    rows.sort_by(|left, right| text(left, "name").cmp(text(right, "name")));
    rows
}

fn symbol_kind_glyph(kind: &str) -> &'static str {
    match kind {
        "function" | "fn" | "method" => "f",
        "class" | "struct" | "enum" | "type" => "C",
        "module" => "M",
        "constant" | "const" => "K",
        "variable" | "var" => "v",
        _ => "?",
    }
}

fn format_symbol_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let (unit, label) = if bytes < 1024 * 1024 {
        (1024u64, "KB")
    } else {
        (1024u64 * 1024, "MB")
    };
    let whole = bytes / unit;
    let tenths = ((bytes % unit) * 10 + unit / 2) / unit;
    if tenths >= 10 {
        format!("{} {label}", whole.saturating_add(1))
    } else if tenths == 0 {
        format!("{whole} {label}")
    } else {
        format!("{whole}.{tenths} {label}")
    }
}

fn format_symbol_date(ms: u64) -> String {
    if ms == 0 {
        return String::from("-");
    }
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe as i64 + era * 400 + i64::from(month <= 2);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

fn render_symbols(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
    regions: &mut crate::render::HitMap,
) {
    let body_y = heading(
        buffer,
        theme,
        area,
        "Symbols",
        "Symbols register automatically from REPL cells, per terminal. Left/Right terminal, Up/Down symbol, Enter open cell.",
        Some("[ + Annotate ]"),
    );
    let status_y = area.bottom().saturating_sub(1);
    let terminals = symbol_terminals(snapshot);
    let terminal_idx = view.symbols_terminal_selected.min(terminals.len() - 1);
    let terminal = &terminals[terminal_idx];
    let all_symbols = snapshot
        .get("symbols")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let mut x = 0usize;
    let mut row = 0usize;
    let max_w = area.w.saturating_sub(2).max(12);
    let chip_y = body_y;
    for (index, id) in terminals.iter().enumerate() {
        let count = all_symbols
            .iter()
            .filter(|item| {
                item.get("terminal_id")
                    .and_then(Value::as_str)
                    .unwrap_or("main")
                    == id.as_str()
            })
            .count();
        let raw = format!(" {id} {count} ");
        let chip = clip(&raw, max_w.min(24));
        let chip_w = width(&chip).max(4).min(max_w);
        if x > 0 && x + chip_w > max_w {
            row += 1;
            x = 0;
        }
        let active = index == terminal_idx;
        let bg = if active {
            solid(theme, "selection", "text")
        } else {
            solid(theme, "surface", "text")
        };
        fill(
            buffer,
            Rect::new(area.x + 2 + x, chip_y + row, chip_w, 1),
            bg,
        );
        write(
            buffer,
            area.x + 2 + x,
            chip_y + row,
            &chip,
            chip_w,
            if active {
                fg(theme, "accent").bold()
            } else {
                fg(theme, "muted")
            },
        );
        regions.push(
            format!("symbols:terminal:{index}"),
            Rect::new(area.x + 2 + x, chip_y + row, chip_w, 1),
        );
        x += chip_w + 1;
    }
    let outline_h = row + 1;
    let mut y = chip_y + outline_h + 1;
    if y < status_y {
        rule(buffer, area.x, y, area.w, '\u{2500}', fg(theme, "border"));
        y += 1;
    }
    let symbols = symbols_for_terminal(snapshot, terminal);
    if symbols.is_empty() {
        empty_state(
            buffer,
            theme,
            Rect::new(area.x, y, area.w, status_y.saturating_sub(y)),
            &format!("No symbols in terminal {terminal} yet"),
            "Names, functions and classes appear automatically after a REPL cell binds them.",
        );
        return;
    }
    let selected = selected_index(view.symbols_selected, symbols.len());
    let inner_w = area.w.saturating_sub(2).max(24);
    let name_w = (inner_w * 32 / 100).clamp(12, 34);
    let kind_w = 10usize;
    let size_w = 10usize;
    let date_w = 16usize;
    let fixed = 2 + kind_w + size_w + date_w + 3;
    let shown_name = name_w.min(inner_w.saturating_sub(fixed).max(8));
    let head = format!(
        "  {:<shown_name$}  {:<kind_w$}  {:>size_w$}  {:<date_w$}  {}",
        "NAME",
        "KIND",
        "SIZE",
        "DATE (UTC)",
        "CELL",
        shown_name = shown_name,
        kind_w = kind_w,
        size_w = size_w,
        date_w = date_w
    );
    write(
        buffer,
        area.x + 1,
        y,
        &head,
        area.w.saturating_sub(2),
        fg(theme, "muted").bold(),
    );
    y += 1;
    if y < status_y {
        rule(buffer, area.x, y, area.w, '\u{2500}', fg(theme, "border"));
        y += 1;
    }
    let selected_symbol = &symbols[selected];
    let signature = text(selected_symbol, "signature");
    let note = text(selected_symbol, "note");
    let detail_h = if signature.is_empty() {
        0
    } else if note.is_empty() {
        2
    } else {
        3
    };
    let list_h = status_y.saturating_sub(y).saturating_sub(detail_h).max(1);
    let offset = selected
        .saturating_sub(list_h.saturating_sub(1))
        .min(symbols.len().saturating_sub(list_h));
    for (index, symbol) in symbols.iter().enumerate().skip(offset).take(list_h) {
        if y >= status_y {
            break;
        }
        let is_selected = index == selected;
        let row_bg = if is_selected {
            solid(theme, "selection", "text")
        } else {
            solid(theme, "surface", "text")
        };
        fill(buffer, Rect::new(area.x, y, area.w, 1), row_bg);
        let marker = if is_selected { "> " } else { "  " };
        let name = text(symbol, "name");
        let kind = text(symbol, "kind");
        let glyph = symbol_kind_glyph(kind);
        let size = format_symbol_size(symbol.get("size").and_then(Value::as_u64).unwrap_or(0));
        let date = format_symbol_date(symbol.get("date").and_then(Value::as_u64).unwrap_or(0));
        let cell = symbol
            .get("cell_n")
            .and_then(Value::as_u64)
            .map(|n| format!("cell {n}"))
            .or_else(|| {
                symbol
                    .get("cell")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| String::from("-"));
        let name_text = clip(name, shown_name);
        let row_text = format!(
            "{marker}{name_text:<shown_name$}  {glyph} {kind:<kind_w$}  {size:>size_w$}  {date:<date_w$}  {cell}",
            glyph = glyph,
            kind = clip(kind, kind_w.saturating_sub(2)),
            name_text = name_text,
            shown_name = shown_name,
            kind_w = kind_w,
            size_w = size_w,
            date_w = date_w,
        );
        write(
            buffer,
            area.x + 1,
            y,
            &row_text,
            area.w.saturating_sub(2),
            if is_selected {
                fg(theme, "text").bold()
            } else {
                fg(theme, "text")
            },
        );
        regions.push(
            format!("symbols:row:{index}"),
            Rect::new(area.x, y, area.w, 1),
        );
        y += 1;
    }
    if detail_h > 0 && y < status_y {
        rule(buffer, area.x, y, area.w, '\u{2500}', fg(theme, "border"));
        y += 1;
        if !signature.is_empty() && y < status_y {
            let spans = highlighted_code_lines_for(
                signature,
                Language::Python,
                theme,
                area.w.saturating_sub(4),
            );
            if let Some(spans) = spans.first() {
                write_spans(buffer, area.x + 2, y, spans, area.w.saturating_sub(4));
            } else {
                write(
                    buffer,
                    area.x + 2,
                    y,
                    signature,
                    area.w.saturating_sub(4),
                    fg(theme, "text"),
                );
            }
            y += 1;
        }
        if !note.is_empty() && y < status_y {
            write(
                buffer,
                area.x + 2,
                y,
                &format!("# {note}"),
                area.w.saturating_sub(4),
                fg(theme, "muted"),
            );
        }
    }
    let indicator = format!(
        "terminal {}/{} \u{00b7} {}/{} symbols \u{00b7} {} total ",
        terminal_idx + 1,
        terminals.len(),
        selected + 1,
        symbols.len(),
        format_symbol_size(
            symbols
                .iter()
                .filter_map(|symbol| symbol.get("size").and_then(Value::as_u64))
                .sum()
        )
    );
    if status_y < area.bottom() {
        write_right(
            buffer,
            area.x,
            status_y,
            area.w,
            &indicator,
            fg(theme, "muted"),
        );
    }
}

fn subagent_tokens(agent: &Value) -> String {
    match agent.get("tokens") {
        Some(Value::Number(value)) => thousands(value.as_u64().unwrap_or(0)),
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        _ => String::from("0"),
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
    let pulse = view.style_spec.name == "pulse";
    let body_y = heading(
        buffer,
        theme,
        area,
        if pulse { "Agent Hub" } else { "Subagents" },
        if pulse {
            "Live subagent roster with state, model, tokens, finding and trace. Enter opens the trace, s cancels a running child."
        } else {
            "Delegated child runs with live state, model, tokens and summary. Enter opens the trace, s cancels a running child."
        },
        Some("[ Delegate via ai.agents ]"),
    );
    let body = Rect::new(area.x, body_y, area.w, area.bottom().saturating_sub(body_y));
    if subagents.is_empty() {
        empty_state(
            buffer,
            theme,
            body,
            "No subagents in this session",
            "Ask the assistant to delegate work with ai.agents.spawn; child runs appear here live.",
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
        let status = if !text(agent, "status").is_empty() {
            text(agent, "status")
        } else {
            text(agent, "state")
        };
        let status = if status.is_empty() { "unknown" } else { status };
        let trace_open = is_selected && view.subagent_trace;
        let card_h = if trace_open {
            (bottom - y).min(16)
        } else {
            (bottom - y).min(8)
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
        let marker = if is_selected { "\u{25b8}" } else { " " };
        let role = if text(agent, "role").is_empty() {
            "implementer"
        } else {
            text(agent, "role")
        };
        let name = if !text(agent, "name").is_empty() {
            text(agent, "name")
        } else if !text(agent, "id").is_empty() {
            text(agent, "id")
        } else {
            "child"
        };
        let head = format!("{marker} {role} \u{00b7} {}", clip(name, 28));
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
            format!("[ \u{25cf} {status} ]")
        } else {
            format!("[ \u{25cf} {status} \u{00b7} {elapsed} ]")
        };
        write_right(
            buffer,
            body.x + 2,
            y,
            body.w.saturating_sub(4),
            &status_label,
            state_style(theme, status),
        );
        rule(buffer, body.x, y + 1, body.w, '\u{2500}', border);
        let mut row = y + 2;
        let inner_w = body.w.saturating_sub(4);
        let task = if text(agent, "task").is_empty() {
            "(no task recorded)"
        } else {
            text(agent, "task")
        };
        for line in wrap(task, inner_w) {
            if row >= y + card_h {
                break;
            }
            write(
                buffer,
                body.x + 2,
                row,
                &format!("task   {line}"),
                inner_w,
                fg(theme, "text"),
            );
            row += 1;
        }
        if row < y + card_h {
            let model = if text(agent, "model").is_empty() {
                "-"
            } else {
                text(agent, "model")
            };
            let effort = text(agent, "effort");
            let mut meta = format!("model  {model} \u{00b7} tokens {}", subagent_tokens(agent));
            if !effort.is_empty() {
                meta.push_str(&format!(" \u{00b7} effort {effort}"));
            }
            if let Some(tools) = agent.get("tools").and_then(Value::as_array)
                && !tools.is_empty()
            {
                let names = tools
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                meta.push_str(&format!(" \u{00b7} tools {names}"));
            }
            write(
                buffer,
                body.x + 2,
                row,
                &clip(&meta, inner_w),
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
                    let text_line = format!("  \u{00b7} {entry}");
                    write(
                        buffer,
                        body.x + 2,
                        row,
                        &clip(&text_line, inner_w),
                        inner_w,
                        fg(theme, "text"),
                    );
                    row += 1;
                }
            } else {
                let fallback = format!("  \u{00b7} {}", text(agent, "last_event"));
                write(
                    buffer,
                    body.x + 2,
                    row,
                    &clip(&fallback, inner_w),
                    inner_w,
                    fg(theme, "muted"),
                );
                row += 1;
            }
            let summary = text(agent, "result");
            if !summary.is_empty() && row < y + card_h {
                for line in wrap(summary, inner_w) {
                    if row >= y + card_h {
                        break;
                    }
                    write(
                        buffer,
                        body.x + 2,
                        row,
                        &format!("  {line}"),
                        inner_w,
                        fg(theme, "success"),
                    );
                    row += 1;
                }
            }
        } else {
            if let Some(progress) = agent.get("progress") {
                let done = number(progress, "done");
                let total = number(progress, "total");
                let pct = if total > 0 { done * 100 / total } else { 0 };
                let filled = (pct as usize * 24 / 100).min(24);
                let bar = format!(
                    "  {}{}  {done} of {total} probes",
                    "\u{2588}".repeat(filled),
                    "\u{2591}".repeat(24 - filled)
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
                    &format!("finding {}", clip(finding, inner_w.saturating_sub(8))),
                    inner_w,
                    fg(theme, "warning"),
                );
                row += 1;
            }
            let result = if !text(agent, "result").is_empty() {
                text(agent, "result")
            } else {
                text(agent, "last_event")
            };
            if !result.is_empty() && row < y + card_h {
                for line in wrap(&format!("result  {result}"), inner_w) {
                    if row >= y + card_h {
                        break;
                    }
                    let style_color = if status == "failed" || status == "error" {
                        fg(theme, "danger")
                    } else {
                        fg(theme, "success")
                    };
                    write(buffer, body.x + 2, row, &line, inner_w, style_color);
                    row += 1;
                }
            }
            if is_selected && row < y + card_h {
                write_right(
                    buffer,
                    body.x + 2,
                    row,
                    body.w.saturating_sub(4),
                    "[ Open trace ]  [ Stop ]",
                    fg(theme, "accent").bold(),
                );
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
        DebugRawDoc {
            plain_lines,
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
            if let Some(line) = plain_lines.get(*line_index) {
                // Highlight only the visible viewport rows: previously a cold
                // DebugRaw frame parsed and coloured the entire snapshot even
                // though at most a few dozen rows can be shown.
                let spans = debug_raw_json_line_spans(line, theme);
                write_spans(buffer, x, y, &spans, width);
            }
        }
    }
    // Status / search line at the bottom of the body.
    let status_y = body.bottom().saturating_sub(1);
    rule(
        buffer,
        body.x,
        status_y,
        body.w,
        '\u{2500}',
        fg(theme, "border"),
    );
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
            "JSON \u{00b7} UTF-8 \u{00b7} read-only \u{00b7} {}/{} lines \u{00b7} j/k scroll \u{00b7} g/G top/bottom",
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

/// Syntax-style one pretty-printed JSON line without invoking the whole-document
/// tree-sitter pass. Keys are classified as variables, values as strings,
/// numbers and constants, matching the highlighter's JSON roles.
fn debug_raw_json_line_spans(line: &str, theme: &Theme) -> Vec<(String, crate::buffer::Style)> {
    use crate::highlighter::SyntaxRole;
    use crate::paint::syntax_style;
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let start = index;
        let byte = bytes[index];
        let role = if byte == b'"' {
            index += 1;
            while index < bytes.len() {
                match bytes[index] {
                    b'\\' => index = (index + 2).min(bytes.len()),
                    b'"' => {
                        index += 1;
                        break;
                    }
                    _ => index += 1,
                }
            }
            let mut probe = index;
            while probe < bytes.len() && bytes[probe].is_ascii_whitespace() {
                probe += 1;
            }
            if probe < bytes.len() && bytes[probe] == b':' {
                SyntaxRole::Variable
            } else {
                SyntaxRole::String
            }
        } else if byte.is_ascii_digit()
            || (byte == b'-' && index + 1 < bytes.len() && bytes[index + 1].is_ascii_digit())
        {
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_digit()
                    || matches!(bytes[index], b'.' | b'e' | b'E' | b'+' | b'-'))
            {
                index += 1;
            }
            SyntaxRole::Number
        } else if byte.is_ascii_alphabetic() {
            index += 1;
            while index < bytes.len() && bytes[index].is_ascii_alphabetic() {
                index += 1;
            }
            let word = &line[start..index];
            if matches!(word, "true" | "false" | "null") {
                SyntaxRole::Constant
            } else {
                SyntaxRole::Punctuation
            }
        } else {
            index += 1;
            SyntaxRole::Punctuation
        };
        spans.push((line[start..index].to_owned(), syntax_style(theme, role)));
    }
    spans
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
            "\u{2191}\u{2193}/[] terminal   o output   r rerun   f fork   t raw   Alt-1..6 tabs"
        }
        Tab::Context => {
            "\u{2191}\u{2193} jump label   \u{2190}\u{2192} round   wheel/PgUp/PgDn scroll   Alt-1..6 tabs"
        }
        Tab::Symbols => {
            "\u{2191}\u{2193} symbol   \u{2190}\u{2192} terminal   Enter cell   n annotate   Alt-1..6 tabs"
        }
        Tab::Subagents => {
            "\u{2191}\u{2193} subagent   Enter trace   s stop   Ctrl-F search   Alt-1..6 tabs"
        }
        Tab::DebugRaw => "j/k scroll   g/G top/bottom   Ctrl-F find   y copy   Alt-1..6 tabs",
    }
}
