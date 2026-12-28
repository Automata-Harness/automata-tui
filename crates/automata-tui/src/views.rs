//! Renderers for the non-conversation TUI views.

use automata_ui::Theme;
use serde_json::Value;

use crate::buffer::{CellBuffer, Style};
use crate::highlighter::Language;
use crate::paint::{
    Rect, clip, clip_ellipsis, fg, fill, highlighted_code_lines_for, highlighted_fence_lines, rule,
    selected_index, solid, thousands, width, wrap, write, write_right, write_spans,
};
use crate::render::{ViewState, sidebar_state_glyph};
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
    if view.plugin_tab.is_some() {
        render_plugin_tab(buffer, snapshot, theme, view, area, regions);
        return;
    }
    match view.tab {
        Tab::Conversation => {}
        Tab::Repl => render_repl(buffer, snapshot, theme, view, area, regions),
        Tab::System => {
            crate::view_blocks::render_context(buffer, snapshot, theme, view, area, regions)
        }
        Tab::Symbols => render_symbols(buffer, snapshot, theme, view, area, regions),
        Tab::Subagents => render_subagents(buffer, snapshot, theme, view, area),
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

pub(crate) fn repl_cells(snapshot: &Value) -> Vec<&Value> {
    if let Some(cells) = snapshot
        .get("repl")
        .and_then(|repl| repl.get("cells"))
        .and_then(Value::as_array)
    {
        return cells.iter().collect();
    }
    snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| text(block, "type") == "cell")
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

pub(crate) fn symbols_for_terminal<'a>(snapshot: &'a Value, terminal: &str) -> Vec<&'a Value> {
    let mut rows: Vec<&Value> = snapshot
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

pub(crate) fn symbol_inspect_key(terminal: &str, symbol: &Value) -> String {
    format!("{terminal}:{}", text(symbol, "name"))
}

fn symbol_held_value(snapshot: &Value, symbol: &Value) -> String {
    if let Some(value) = symbol.get("value")
        && !value.is_null()
    {
        return match value {
            Value::String(text) => text.clone(),
            other => serde_json::to_string_pretty(other).unwrap_or_default(),
        };
    }
    let cell_n = symbol.get("cell_n").and_then(Value::as_u64);
    let cell_id = symbol.get("cell").and_then(Value::as_str);
    let matches = |cell: &&Value| {
        cell_n.is_some_and(|n| cell.get("n").and_then(Value::as_u64) == Some(n))
            || cell_id.is_some_and(|id| cell.get("id").and_then(Value::as_str) == Some(id))
    };
    let cell = repl_cells(snapshot).into_iter().find(matches).or_else(|| {
        snapshot
            .get("transcript")
            .and_then(Value::as_array)
            .and_then(|blocks| {
                blocks
                    .iter()
                    .filter(|block| text(block, "type") == "cell")
                    .find(matches)
            })
    });
    if let Some(cell) = cell {
        let result = text(cell, "result").trim();
        if !result.is_empty() {
            return result.to_owned();
        }
        let stdout = text(cell, "stdout").trim_end();
        if !stdout.is_empty() {
            return stdout.to_owned();
        }
    }
    String::from("No value recorded for this symbol.")
}

fn symbol_detail_lines(
    snapshot: &Value,
    symbol: &Value,
    theme: &Theme,
    width_cols: usize,
) -> Vec<(String, Style)> {
    let mut lines = Vec::new();
    let signature = text(symbol, "signature");
    if !signature.is_empty() {
        lines.push((signature.to_owned(), fg(theme, "text")));
    }
    let source = text(symbol, "source");
    if !source.is_empty() {
        lines.push((format!("source: {source}"), fg(theme, "muted")));
    }
    let value = symbol_held_value(snapshot, symbol);
    lines.push((String::from("value:"), fg(theme, "accent").bold()));
    for raw in value.lines() {
        for wrapped in wrap(raw, width_cols.saturating_sub(4).max(8)) {
            lines.push((format!("  {wrapped}"), fg(theme, "text")));
        }
    }
    let note = text(symbol, "note");
    if !note.is_empty() {
        lines.push((format!("# {note}"), fg(theme, "muted")));
    }
    lines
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
        "Symbols from REPL cells. Enter or v inspects the held value; ^ collapses it.",
        None,
    );
    let status_y = area.bottom().saturating_sub(1);
    let terminals = symbol_terminals(snapshot);
    let terminal_idx = view
        .symbols_terminal_selected
        .min(terminals.len().saturating_sub(1));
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
    let selected_symbol = symbols[selected];
    let selected_key = symbol_inspect_key(terminal, selected_symbol);
    let selected_expanded = view.expanded_symbols.contains(&selected_key);
    let detail_lines = if selected_expanded {
        symbol_detail_lines(snapshot, selected_symbol, theme, area.w)
    } else {
        Vec::new()
    };
    let detail_h = if detail_lines.is_empty() {
        0
    } else {
        (detail_lines.len() + 2).min(area.h / 2)
    };
    let list_h = status_y.saturating_sub(y).saturating_sub(detail_h).max(1);
    let offset = selected
        .saturating_sub(list_h.saturating_sub(1))
        .min(symbols.len().saturating_sub(list_h));
    for (index, symbol) in symbols
        .iter()
        .copied()
        .enumerate()
        .skip(offset)
        .take(list_h)
    {
        if y >= status_y {
            break;
        }
        let is_selected = index == selected;
        let key = symbol_inspect_key(terminal, symbol);
        let expanded = view.expanded_symbols.contains(&key);
        let row_bg = if is_selected {
            solid(theme, "selection", "text")
        } else {
            solid(theme, "surface", "text")
        };
        fill(buffer, Rect::new(area.x, y, area.w, 1), row_bg);
        let marker = if expanded {
            if is_selected {
                "\u{25be} "
            } else {
                "\u{25be} "
            }
        } else if is_selected {
            "\u{25b8} "
        } else {
            "  "
        };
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
        let max_lines = status_y.saturating_sub(y);
        let signature = text(selected_symbol, "signature");
        for (line_index, (line, style)) in detail_lines.into_iter().take(max_lines).enumerate() {
            if y >= status_y {
                break;
            }
            if line_index == 0 && !signature.is_empty() && line == signature {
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
                        &line,
                        area.w.saturating_sub(4),
                        style,
                    );
                }
            } else {
                write(
                    buffer,
                    area.x + 2,
                    y,
                    &line,
                    area.w.saturating_sub(4),
                    style,
                );
            }
            y += 1;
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
            "Live roster: state, model, tokens, finding and trace. Enter opens trace; s stops a running child."
        } else {
            "Delegated child runs with live state, model, tokens and summary. Enter opens the trace, s cancels a running child."
        },
        None,
    );
    let body = Rect::new(area.x, body_y, area.w, area.bottom().saturating_sub(body_y));
    if subagents.is_empty() {
        empty_state(
            buffer,
            theme,
            body,
            "No subagents in this session",
            "Subagent runs appear here when the agent delegates work.",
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
            let cost_label = crate::render::subagent_cost_label(agent, view.currency.as_deref());
            let model_hint = (model != "-").then_some(model);
            let context = agent.get("context").or_else(|| {
                (agent.get("used").is_some() || agent.get("context_window").is_some())
                    .then_some(agent)
            });
            let context_summary = context.and_then(|context| {
                crate::render::context_usage_summary(snapshot, context, model_hint)
            });
            let mut meta = format!("model  {model} \u{00b7} tokens {}", subagent_tokens(agent));
            if let Some(summary) = context_summary {
                meta.push_str(&format!(" \u{00b7} ctx {summary}"));
            }
            meta.push_str(&format!(" \u{00b7} cost {cost_label}"));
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

fn draw_scrolling_lines(
    buffer: &mut CellBuffer,
    theme: &Theme,
    area: Rect,
    scroll: usize,
    lines: &[(String, Style)],
) -> usize {
    let max_scroll = lines.len().saturating_sub(area.h);
    let start = scroll.min(max_scroll);
    for (row, (line, style)) in lines.iter().skip(start).take(area.h).enumerate() {
        let y = area.y + row;
        fill(
            buffer,
            Rect::new(area.x, y, area.w, 1),
            solid(theme, "bg", "text"),
        );
        write(
            buffer,
            area.x + 1,
            y,
            line,
            area.w.saturating_sub(2),
            *style,
        );
    }
    max_scroll
}

fn plugin_tab_lines(
    tab: &crate::tabs::PluginTab,
    panel: &Value,
    theme: &Theme,
    width_cols: usize,
) -> Vec<(String, Style)> {
    let _ = tab;
    let text_style = fg(theme, "text");
    let muted = fg(theme, "muted");
    let accent = fg(theme, "accent").bold();
    let mut lines = Vec::new();
    let body = text(panel, "text");
    if !body.trim().is_empty() {
        for raw in body.lines() {
            for wrapped in wrap(raw, width_cols.saturating_sub(2).max(8)) {
                lines.push((wrapped, text_style));
            }
        }
    }
    let items = panel
        .get("items")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    for item in items {
        let selected_detail = item.get("detail");
        let (label, state) = match item {
            Value::String(label) => (label.as_str(), ""),
            _ => (
                item.get("label").and_then(Value::as_str).unwrap_or(""),
                item.get("state").and_then(Value::as_str).unwrap_or(""),
            ),
        };
        if label.is_empty() {
            continue;
        }
        let glyph = if state.is_empty() {
            String::from(" ")
        } else {
            String::from(sidebar_state_glyph(state))
        };
        let line = format!("{glyph} {label}");
        for wrapped in wrap(&line, width_cols.saturating_sub(2).max(8)) {
            lines.push((
                wrapped,
                if state == "active" {
                    accent
                } else {
                    text_style
                },
            ));
        }
        if let Some(detail) = selected_detail {
            let note = text(detail, "subtitle");
            if !note.is_empty() {
                for wrapped in wrap(&format!("  {note}"), width_cols.saturating_sub(4).max(8)) {
                    lines.push((wrapped, muted));
                }
            }
        }
    }
    if lines.is_empty() {
        lines.push((String::from("No items."), muted));
    }
    lines
}

fn panel_header_lines(panel: &Value, theme: &Theme, width: usize) -> Vec<(String, Style)> {
    let body = text(panel, "text");
    let mut lines = Vec::new();
    for raw in body.lines() {
        for wrapped in wrap(raw, width.max(8)) {
            lines.push((wrapped, fg(theme, "muted")));
        }
    }
    lines
}

fn integration_lines(snapshot: &Value, section: &str, theme: &Theme) -> Vec<(String, Style)> {
    let items = snapshot
        .get("integrations")
        .and_then(|integrations| integrations.get(section))
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let mut lines = Vec::new();
    for item in items {
        let name = item
            .get("name")
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("unnamed");
        let state = text(item, "state");
        let transport = text(item, "transport");
        let version = text(item, "version");
        let mut meta = Vec::new();
        if !state.is_empty() {
            meta.push(state.to_owned());
        }
        if !transport.is_empty() {
            meta.push(transport.to_owned());
        }
        if !version.is_empty() {
            meta.push(format!("v{version}"));
        }
        let suffix = if meta.is_empty() {
            String::new()
        } else {
            format!(" \u{00b7} {}", meta.join(" \u{00b7} "))
        };
        lines.push((format!("{name}{suffix}"), fg(theme, "text").bold()));
        let description = text(item, "description");
        if !description.is_empty() {
            lines.push((format!("  {description}"), fg(theme, "muted")));
        }
    }
    if section == "mcp" {
        if let Some(rejected) = snapshot
            .get("integrations")
            .and_then(|integrations| integrations.get("mcp_rejected"))
            .and_then(Value::as_array)
        {
            for item in rejected {
                let name = item
                    .get("name")
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("mcp");
                let reason = item
                    .get("reason")
                    .or_else(|| item.get("error"))
                    .and_then(Value::as_str)
                    .unwrap_or("rejected");
                lines.push((format!("! {name} \u{00b7} {reason}"), fg(theme, "warning")));
            }
        }
    }
    lines
}

#[allow(clippy::too_many_arguments)]
fn render_panel_tab(
    buffer: &mut CellBuffer,
    _snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    tab: &crate::tabs::PluginTab,
    panel: &Value,
    area: Rect,
    regions: &mut crate::render::HitMap,
) {
    let plugin = text(panel, "plugin");
    let subtitle = if plugin.is_empty() {
        String::from("Session panel contributed by a plugin. Up/Down selects an entry.")
    } else {
        format!("Session panel from plugin {plugin}. Up/Down selects an entry.")
    };
    let body_y = heading(buffer, theme, area, &tab.label, &subtitle, None);
    let status_y = area.bottom().saturating_sub(1);
    let items = panel
        .get("items")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if items.is_empty() {
        let lines = plugin_tab_lines(tab, panel, theme, area.w.saturating_sub(2));
        draw_scrolling_lines(
            buffer,
            theme,
            Rect::new(area.x, body_y, area.w, status_y.saturating_sub(body_y)),
            view.scroll,
            &lines,
        );
        return;
    }
    let header_lines = panel_header_lines(panel, theme, area.w.saturating_sub(2));
    let header_h = header_lines.len().min(4);
    for (index, (line, style)) in header_lines.iter().take(header_h).enumerate() {
        if body_y + index >= status_y {
            break;
        }
        write(
            buffer,
            area.x + 1,
            body_y + index,
            line,
            area.w.saturating_sub(2),
            *style,
        );
    }
    let selected = view.plugin_selected.min(items.len().saturating_sub(1));
    let detail = items[selected].get("detail");
    let mut detail_lines: Vec<(String, Style)> = Vec::new();
    if let Some(detail) = detail {
        let title = text(detail, "title");
        if !title.is_empty() {
            detail_lines.push((title.to_owned(), fg(theme, "text").bold()));
        }
        let subtitle = text(detail, "subtitle");
        if !subtitle.is_empty() {
            detail_lines.push((subtitle.to_owned(), fg(theme, "muted")));
        }
        if let Some(sections) = detail.get("sections").and_then(Value::as_array) {
            for section in sections {
                let label = text(section, "label");
                if !label.is_empty() {
                    detail_lines.push((format!("{label}:"), fg(theme, "accent").bold()));
                }
                let body = text(section, "text");
                if !body.is_empty() {
                    for raw in body.lines() {
                        for wrapped in wrap(raw, area.w.saturating_sub(6).max(8)) {
                            detail_lines.push((format!("  {wrapped}"), fg(theme, "text")));
                        }
                    }
                }
                if let Some(entries) = section.get("items").and_then(Value::as_array) {
                    for entry in entries {
                        let entry_text = match entry {
                            Value::String(text) => text.clone(),
                            _ => text(entry, "text").to_owned(),
                        };
                        if entry_text.is_empty() {
                            continue;
                        }
                        let ok = entry.get("ok").and_then(Value::as_bool);
                        let marker = if label.eq_ignore_ascii_case("Evidence") {
                            match ok {
                                Some(true) => "\u{2713}",
                                Some(false) => "\u{2717}",
                                None => "\u{2022}",
                            }
                        } else {
                            "\u{2022}"
                        };
                        for wrapped in wrap(
                            &format!("  {marker} {entry_text}"),
                            area.w.saturating_sub(6).max(8),
                        ) {
                            detail_lines.push((
                                wrapped,
                                if marker == "\u{2717}" {
                                    fg(theme, "danger")
                                } else {
                                    fg(theme, "text")
                                },
                            ));
                        }
                    }
                }
            }
        }
    }
    if detail_lines.is_empty() {
        detail_lines.push((
            String::from("No detail recorded for this entry."),
            fg(theme, "muted"),
        ));
    }
    let list_top = body_y + header_h;
    let available = status_y.saturating_sub(list_top);
    let detail_h = (detail_lines.len() + 2)
        .min(available.saturating_sub(2))
        .max(2);
    let list_h = items.len().min(available.saturating_sub(detail_h)).max(1);
    let offset = selected
        .saturating_sub(list_h.saturating_sub(1))
        .min(items.len().saturating_sub(list_h));
    for (index, item) in items.iter().enumerate().skip(offset).take(list_h) {
        let y = list_top + (index - offset);
        let is_selected = index == selected;
        if is_selected {
            fill(
                buffer,
                Rect::new(area.x, y, area.w, 1),
                solid(theme, "selection", "text"),
            );
        }
        let label = match item {
            Value::String(label) => label.as_str(),
            _ => text(item, "label"),
        };
        let state = item.get("state").and_then(Value::as_str).unwrap_or("");
        let marker = if is_selected { "\u{25b8}" } else { " " };
        let glyph = if state.is_empty() {
            String::new()
        } else {
            format!("{} ", sidebar_state_glyph(state))
        };
        let line = format!("{marker} {glyph}{label}");
        write(
            buffer,
            area.x + 1,
            y,
            &clip_ellipsis(&line, area.w.saturating_sub(2)),
            area.w.saturating_sub(2),
            if is_selected {
                fg(theme, "text").bold()
            } else {
                fg(theme, "text")
            },
        );
        regions.push(
            format!("plugin:item:{index}"),
            Rect::new(area.x, y, area.w, 1),
        );
    }
    let mut y = list_top + list_h;
    if y < status_y {
        rule(buffer, area.x, y, area.w, '\u{2500}', fg(theme, "border"));
        y += 1;
    }
    for (line, style) in detail_lines {
        if y >= status_y {
            break;
        }
        write(
            buffer,
            area.x + 2,
            y,
            &line,
            area.w.saturating_sub(4),
            style,
        );
        y += 1;
    }
    let indicator = format!("{}/{} entries ", selected + 1, items.len());
    write_right(
        buffer,
        area.x,
        status_y,
        area.w,
        &indicator,
        fg(theme, "muted"),
    );
}

fn render_plugins_tab(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    tab: &crate::tabs::PluginTab,
    area: Rect,
) {
    let body_y = heading(
        buffer,
        theme,
        area,
        &tab.label,
        "Plugin activity, registered plugins, integration rows and UI panes.",
        None,
    );
    let status_y = area.bottom().saturating_sub(1);
    let width_cols = area.w.saturating_sub(4).max(12);
    let mut lines: Vec<(String, Style)> = Vec::new();
    if let Some(label) = snapshot
        .get("plugin_control")
        .and_then(|control| control.get("label"))
        .and_then(Value::as_str)
    {
        lines.push((format!("plugin control: {label}"), fg(theme, "muted")));
    }
    if let Some(panels) = snapshot
        .get("plugin_control")
        .and_then(|control| control.get("sidebar"))
        .and_then(Value::as_array)
    {
        for panel in panels {
            if text(panel, "id") != "plugin.activity" {
                continue;
            }
            if let Some(items) = panel.get("items").and_then(Value::as_array) {
                for item in items {
                    let label = match item {
                        Value::String(label) => label.clone(),
                        _ => text(item, "label").to_owned(),
                    };
                    if !label.is_empty() {
                        lines.push((format!("\u{25b8} {label}"), fg(theme, "accent").bold()));
                    }
                }
            }
        }
    }
    let mut seen: Vec<String> = Vec::new();
    for (source, key) in [("integrations", "plugins"), ("snapshot", "plugins")] {
        let items = if source == "integrations" {
            snapshot
                .get("integrations")
                .and_then(|integrations| integrations.get(key))
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice)
        } else {
            snapshot
                .get(key)
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice)
        };
        for item in items {
            let name = text(item, "name");
            if name.is_empty() || seen.iter().any(|seen| seen == name) {
                continue;
            }
            seen.push(name.to_owned());
            let state = text(item, "state");
            let suffix = if state.is_empty() {
                String::new()
            } else {
                format!(" \u{00b7} {state}")
            };
            lines.push((format!("{name}{suffix}"), fg(theme, "text").bold()));
            let description = text(item, "description");
            if !description.is_empty() {
                for wrapped in wrap(&format!("  {description}"), width_cols) {
                    lines.push((wrapped, fg(theme, "muted")));
                }
            }
        }
    }
    if let Some(nodes) = snapshot
        .get("plugin_pane")
        .and_then(|pane| pane.get("scene"))
        .and_then(|scene| scene.get("nodes"))
        .and_then(Value::as_array)
    {
        for node in nodes {
            let name = text(node, "name");
            let body = text(node, "text");
            if name.is_empty() && body.is_empty() {
                continue;
            }
            lines.push((format!("pane: {name}"), fg(theme, "accent").bold()));
            for raw in body.lines() {
                for wrapped in wrap(&format!("  {raw}"), width_cols) {
                    lines.push((wrapped, fg(theme, "muted")));
                }
            }
        }
    }
    if let Some(raw) = snapshot
        .get("plugin_pane")
        .and_then(|pane| pane.get("custom_pane"))
    {
        match automata_ui::custom_pane::parse_custom_pane(raw) {
            Ok(spec) => {
                lines.push((spec.title.clone(), fg(theme, "accent").bold()));
                match &spec.render {
                    automata_ui::custom_pane::PaneRender::Canvas(canvas) => {
                        for row in &canvas.rows {
                            lines.push((row.clone(), fg(theme, "text")));
                        }
                    }
                    automata_ui::custom_pane::PaneRender::Scene(scene) => {
                        let width = usize::from(spec.max_width).min(width_cols).max(1);
                        let height = usize::from(spec.max_height).max(1);
                        let mut rows = vec![vec![' '; width]; height];
                        for primitive in &scene.primitives {
                            if let automata_ui::custom_pane::PanePrimitive::Text { x, y, text } =
                                primitive
                            {
                                let tx = usize::from(*x);
                                let ty = usize::from(*y);
                                if ty < height {
                                    for (offset, ch) in text.chars().enumerate() {
                                        if tx + offset < width {
                                            rows[ty][tx + offset] = ch;
                                        }
                                    }
                                }
                            }
                        }
                        for row in rows {
                            let line: String = row.into_iter().collect();
                            if !line.trim().is_empty() {
                                lines.push((line.trim_end().to_owned(), fg(theme, "text")));
                            }
                        }
                    }
                    automata_ui::custom_pane::PaneRender::Html(_) => {
                        lines.push((spec.fallback_text().to_owned(), fg(theme, "muted")));
                    }
                }
            }
            Err(_) => lines.push((String::from("Custom pane unavailable"), fg(theme, "muted"))),
        }
    }
    if lines.is_empty() {
        lines.push((
            String::from("No plugins reported for this session."),
            fg(theme, "muted"),
        ));
    }
    let max_scroll = draw_scrolling_lines(
        buffer,
        theme,
        Rect::new(area.x, body_y, area.w, status_y.saturating_sub(body_y)),
        view.scroll,
        &lines,
    );
    let indicator = format!(
        "line {}/{} ",
        view.scroll.min(max_scroll) + 1,
        lines.len().max(1)
    );
    write_right(
        buffer,
        area.x,
        status_y,
        area.w,
        &indicator,
        fg(theme, "muted"),
    );
}

fn render_integration_tab(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    tab: &crate::tabs::PluginTab,
    section: &str,
    area: Rect,
    regions: &mut crate::render::HitMap,
) {
    let subtitle = match section {
        "mcp" => "MCP servers available to this session. Up/Down scrolls the list.",
        "repl_tools" => "REPL-Tool packages active in this workspace.",
        "addons" => "Addons configured for this workspace.",
        _ => "Plugin-provided integration entries.",
    };
    let body_y = heading(buffer, theme, area, &tab.label, subtitle, None);
    let status_y = area.bottom().saturating_sub(1);
    let body = Rect::new(area.x, body_y, area.w, status_y.saturating_sub(body_y));
    let items = snapshot
        .get("integrations")
        .and_then(|integrations| integrations.get(section))
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let rejected = if section == "mcp" {
        snapshot
            .get("integrations")
            .and_then(|integrations| integrations.get("mcp_rejected"))
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
    } else {
        &[]
    };
    let lines = integration_lines(snapshot, section, theme);
    if items.is_empty() && rejected.is_empty() {
        let message = match section {
            "mcp" => "No MCP servers configured",
            "repl_tools" => "No REPL-Tools reported",
            "addons" => "No addons configured",
            _ => "Nothing configured",
        };
        let hint = match section {
            "mcp" => "Configure MCP servers to see their transport and status here.",
            "repl_tools" => "Active REPL-Tool packages appear here.",
            "addons" => "Configured addons appear here.",
            _ => "",
        };
        empty_state(buffer, theme, body, message, hint);
        return;
    }
    let max_scroll = draw_scrolling_lines(buffer, theme, body, view.scroll, &lines);
    let indicator = format!(
        "line {}/{} ",
        view.scroll.min(max_scroll) + 1,
        lines.len().max(1)
    );
    write_right(
        buffer,
        area.x,
        status_y,
        area.w,
        &indicator,
        fg(theme, "muted"),
    );
    let _ = regions;
}

fn render_plugin_tab(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
    regions: &mut crate::render::HitMap,
) {
    let Some(id) = view.plugin_tab.as_deref() else {
        return;
    };
    let Some(tab) = crate::tabs::plugin_tab_by_id(snapshot, id) else {
        empty_state(
            buffer,
            theme,
            area,
            "Plugin tab unavailable",
            "This plugin tab is not present in the current session snapshot.",
        );
        return;
    };
    match &tab.kind {
        crate::tabs::PluginTabKind::Plugins => {
            render_plugins_tab(buffer, snapshot, theme, view, &tab, area);
        }
        crate::tabs::PluginTabKind::Mcp => {
            render_integration_tab(buffer, snapshot, theme, view, &tab, "mcp", area, regions);
        }
        crate::tabs::PluginTabKind::ReplTools => {
            render_integration_tab(
                buffer,
                snapshot,
                theme,
                view,
                &tab,
                "repl_tools",
                area,
                regions,
            );
        }
        crate::tabs::PluginTabKind::Addons => {
            render_integration_tab(buffer, snapshot, theme, view, &tab, "addons", area, regions);
        }
        crate::tabs::PluginTabKind::Panel(panel) => {
            render_panel_tab(buffer, snapshot, theme, view, &tab, panel, area, regions);
        }
    }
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
            "\u{2191}\u{2193}/[] terminal   o output   r rerun   f fork   t raw   Alt-1..9 tabs"
        }
        Tab::System => {
            "\u{2191}\u{2193} jump prompt   \u{2190}\u{2192} round   PgUp/PgDn scroll   Alt-1..9 tabs"
        }
        Tab::Symbols => {
            "\u{2191}\u{2193} symbol   \u{2190}\u{2192} terminal   Enter/v inspect   ^ collapse   Alt-1..9 tabs"
        }
        Tab::Subagents => {
            "\u{2191}\u{2193} subagent   Enter trace   s stop   Ctrl-F search   Alt-1..9 tabs"
        }
    }
}
