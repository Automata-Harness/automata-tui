//! Virtualised line-document renderers for REPL and Context views.

use std::cell::RefCell;
use std::rc::Rc;

use automata_ui::Theme;
use serde_json::Value;

use crate::buffer::{CellBuffer, Style};
use crate::paint::{
    Rect, fg, fill, highlighted_code_lines_for, solid, thousands, width, wrap, write, write_right,
    write_spans,
};
use crate::render::ViewState;
use crate::views::{
    cell_language, empty_state, fence_aware_lines, heading, number, repl_cells, repl_cells_len,
    state_style, text,
};

struct Document {
    lines: Vec<BlockLine>,
    ranges: Vec<(usize, usize)>,
    /// (line index, cell number) for each REPL output toggle button.
    toggles: Vec<(usize, usize)>,
}

#[derive(Clone, PartialEq, Eq)]
struct DocumentKey {
    generation: u64,
    kind: u8,
    width: usize,
    selected: usize,
    raw: bool,
    expanded: Vec<usize>,
    transparent: bool,
    theme: String,
}

#[derive(Default)]
struct DocumentCache {
    repl: Option<(DocumentKey, Rc<Document>)>,
    context: Option<(DocumentKey, Rc<Document>)>,
}

thread_local! {
    static DOCUMENT_CACHE: RefCell<DocumentCache> = RefCell::new(DocumentCache::default());
}

fn document_cache_key(
    view: &ViewState,
    kind: u8,
    width: usize,
    selected: usize,
    raw: bool,
    transparent: bool,
    theme: &Theme,
) -> Option<DocumentKey> {
    let generation = view.render_generation?;
    if view.theme_editor.is_some() || view.picker.as_deref() == Some("theme") {
        return None;
    }
    Some(DocumentKey {
        generation,
        kind,
        width,
        selected,
        raw,
        expanded: if kind == 1 {
            view.repl_expanded.iter().copied().collect()
        } else {
            Vec::new()
        },
        transparent,
        theme: theme.name.clone(),
    })
}

fn cached_document(
    key: Option<DocumentKey>,
    build: impl FnOnce() -> (Vec<BlockLine>, Vec<(usize, usize)>, Vec<(usize, usize)>),
) -> Rc<Document> {
    let Some(key) = key else {
        let (lines, ranges, toggles) = build();
        return Rc::new(Document {
            lines,
            ranges,
            toggles,
        });
    };
    DOCUMENT_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let slot = if key.kind == 1 {
            &mut cache.repl
        } else {
            &mut cache.context
        };
        if let Some((existing, document)) = slot.as_ref()
            && existing == &key
        {
            return Rc::clone(document);
        }
        let (lines, ranges, toggles) = build();
        let document = Rc::new(Document {
            lines,
            ranges,
            toggles,
        });
        *slot = Some((key, Rc::clone(&document)));
        document
    })
}

#[derive(Clone)]
struct BlockLine {
    text: String,
    spans: Option<Vec<(String, Style)>>,
    style: Style,
    bg: Option<Style>,
    x_off: usize,
    right: Option<(String, Style)>,
}

impl BlockLine {
    fn text(text: impl Into<String>, style: Style, bg: Style, x_off: usize) -> Self {
        Self {
            text: text.into(),
            spans: None,
            style,
            bg: Some(bg),
            x_off,
            right: None,
        }
    }

    fn spans(spans: Vec<(String, Style)>, style: Style, bg: Style, x_off: usize) -> Self {
        Self {
            text: spans.iter().map(|(chunk, _)| chunk.as_str()).collect(),
            spans: Some(spans),
            style,
            bg: Some(bg),
            x_off,
            right: None,
        }
    }

    fn split(
        left: impl Into<String>,
        left_style: Style,
        right: impl Into<String>,
        right_style: Style,
        bg: Style,
    ) -> Self {
        Self {
            text: left.into(),
            spans: None,
            style: left_style,
            bg: Some(bg),
            x_off: 1,
            right: Some((right.into(), right_style)),
        }
    }

    fn rule(width_cols: usize, style: Style, bg: Style) -> Self {
        Self {
            text: "─".repeat(width_cols),
            spans: None,
            style,
            bg: Some(bg),
            x_off: 0,
            right: None,
        }
    }
}

fn blank_line(theme: &Theme) -> BlockLine {
    BlockLine {
        text: String::new(),
        spans: None,
        style: fg(theme, "text"),
        bg: None,
        x_off: 0,
        right: None,
    }
}

fn combine_blocks(
    blocks: Vec<Vec<BlockLine>>,
    theme: &Theme,
) -> (Vec<BlockLine>, Vec<(usize, usize)>) {
    let mut lines = Vec::new();
    let mut ranges = Vec::with_capacity(blocks.len());
    for block in blocks {
        let start = lines.len();
        lines.extend(block);
        ranges.push((start, lines.len()));
        lines.push(blank_line(theme));
    }
    (lines, ranges)
}

fn repl_document(
    snapshot: &Value,
    theme: &Theme,
    raw: bool,
    selected: usize,
    width_cols: usize,
    transparent: bool,
    expanded: &std::collections::BTreeSet<usize>,
    key: Option<DocumentKey>,
) -> Rc<Document> {
    cached_document(key, || {
        let cells = repl_cells(snapshot);
        let mut blocks: Vec<Vec<BlockLine>> = Vec::with_capacity(cells.len());
        let mut toggles = Vec::new();
        let mut offset = 0usize;
        for (index, cell) in cells.iter().enumerate() {
            let n = number(cell, "n") as usize;
            let (lines, toggle_offset) = repl_lines(
                cell,
                theme,
                width_cols,
                ReplLineOptions {
                    raw,
                    selected: index == selected,
                    transparent,
                    expanded: expanded.contains(&n),
                },
            );
            if let Some(toggle_offset) = toggle_offset {
                toggles.push((offset + toggle_offset, n));
            }
            offset += lines.len() + 1;
            blocks.push(lines);
        }
        let (lines, ranges) = combine_blocks(blocks, theme);
        (lines, ranges, toggles)
    })
}

fn context_document(
    snapshot: &Value,
    theme: &Theme,
    selected: usize,
    width_cols: usize,
    transparent: bool,
    key: Option<DocumentKey>,
) -> Rc<Document> {
    cached_document(key, || {
        let rounds = snapshot
            .get("context")
            .and_then(|context| context.get("rounds"))
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let blocks = rounds
            .iter()
            .enumerate()
            .map(|(index, round)| {
                context_lines(round, theme, width_cols, index == selected, transparent)
            })
            .collect();
        let (lines, ranges) = combine_blocks(blocks, theme);
        (lines, ranges, Vec::new())
    })
}

fn draw_lines(
    buffer: &mut CellBuffer,
    lines: &[BlockLine],
    area: Rect,
    scroll: usize,
    default_bg: Style,
) -> usize {
    if area.is_empty() {
        return 0;
    }
    let max_scroll = lines.len().saturating_sub(area.h);
    let start = scroll.min(max_scroll);
    for (row, line) in lines.iter().skip(start).take(area.h).enumerate() {
        let y = area.y + row;
        fill(
            buffer,
            Rect::new(area.x, y, area.w, 1),
            line.bg.unwrap_or(default_bg),
        );
        let draw_width = area.w.saturating_sub(line.x_off);
        if let Some((right_text, right_style)) = &line.right {
            let reserve = width(right_text) + 1;
            let left_width = draw_width.saturating_sub(reserve);
            write(
                buffer,
                area.x + line.x_off,
                y,
                &line.text,
                left_width,
                line.style,
            );
            write_right(
                buffer,
                area.x + line.x_off,
                y,
                draw_width,
                right_text.as_str(),
                *right_style,
            );
        } else if let Some(spans) = &line.spans {
            write_spans(buffer, area.x + line.x_off, y, spans, draw_width);
        } else {
            write(
                buffer,
                area.x + line.x_off,
                y,
                &line.text,
                draw_width,
                line.style,
            );
        }
    }
    max_scroll
}

struct ReplLineOptions {
    raw: bool,
    selected: bool,
    transparent: bool,
    expanded: bool,
}

fn repl_lines(
    cell: &Value,
    theme: &Theme,
    width_cols: usize,
    options: ReplLineOptions,
) -> (Vec<BlockLine>, Option<usize>) {
    let ReplLineOptions {
        raw,
        selected,
        transparent,
        expanded,
    } = options;
    let bg = if transparent {
        fg(theme, "text")
    } else {
        solid(theme, "surface", "text")
    };
    let border = if selected {
        fg(theme, "accent")
    } else {
        fg(theme, "border")
    };
    let inner_w = width_cols.saturating_sub(4);
    let n = number(cell, "n");
    let state = text(cell, "state");
    let title = format!(" REPL cell {n} · {} ", cell_state_label(state));
    let badge = format!(
        "{} · {}",
        if state == "ok" { "ok" } else { state },
        text(cell, "duration")
    );
    let badge = badge.trim_end_matches(" · ");
    let mut lines = vec![
        BlockLine::split(
            title,
            state_style(theme, state).bold(),
            format!("[ {badge} ]"),
            state_style(theme, state),
            bg,
        ),
        BlockLine::rule(width_cols, border, bg),
    ];
    let mut toggle_offset = None;
    if raw {
        let pretty = serde_json::to_string_pretty(cell).unwrap_or_default();
        for spans in
            highlighted_code_lines_for(&pretty, crate::highlighter::Language::Json, theme, inner_w)
        {
            lines.push(BlockLine::spans(spans, fg(theme, "text"), bg, 2));
        }
    } else {
        let code_lines =
            highlighted_code_lines_for(text(cell, "code"), cell_language(cell), theme, inner_w);
        for spans in code_lines {
            lines.push(BlockLine::spans(spans, fg(theme, "text"), bg, 2));
        }
        let stdout = text(cell, "stdout").trim_end();
        let result = text(cell, "result");
        let traceback = text(cell, "traceback");
        let annotations: Vec<&str> = cell
            .get("annotations")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let has_output = !stdout.is_empty()
            || !result.trim().is_empty()
            || !traceback.is_empty()
            || !annotations.is_empty();
        if has_output {
            toggle_offset = Some(lines.len());
            let label = if expanded {
                "[ Hide output ]"
            } else {
                "[ Show output ]"
            };
            lines.push(BlockLine::text(
                label.to_owned(),
                fg(theme, "accent").bold(),
                bg,
                2,
            ));
        }
        if expanded {
            if !stdout.is_empty() {
                for line in wrap(stdout, inner_w) {
                    lines.push(BlockLine::text(
                        format!("  {line}"),
                        fg(theme, "muted"),
                        bg,
                        2,
                    ));
                }
            }
            if !result.trim().is_empty() {
                for (index, line) in result.lines().enumerate() {
                    let prefix = if index == 0 { "  => " } else { "     " };
                    lines.push(BlockLine::text(
                        format!("{prefix}{line}"),
                        fg(theme, "accent"),
                        bg,
                        2,
                    ));
                }
            }
            if !traceback.is_empty() {
                for (index, line) in traceback.lines().enumerate() {
                    let prefix = if index == 0 {
                        "  ▸ Traceback: "
                    } else {
                        "    "
                    };
                    lines.push(BlockLine::text(
                        format!("{prefix}{line}"),
                        fg(theme, "danger"),
                        bg,
                        2,
                    ));
                }
            }
            if !annotations.is_empty() {
                lines.push(BlockLine::text(
                    format!("  annotations: {}", annotations.join(", ")),
                    fg(theme, "faint"),
                    bg,
                    2,
                ));
            }
        }
    }
    lines.push(BlockLine::rule(width_cols, border, bg));
    (lines, toggle_offset)
}

fn cell_state_label(state: &str) -> &'static str {
    match state {
        "error" => "FAILED",
        "running" => "RUNNING",
        "cancelled" => "CANCELLED",
        "skipped" => "SKIPPED",
        _ => "DONE",
    }
}

fn render_terminal_repl(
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
        "Terminals",
        "LLM-created terminals as separate tabs; select one to inspect its run transcript.",
        None,
    );
    let status_y = area.bottom().saturating_sub(1);
    let terminal_count = snapshot
        .get("terminals")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let selected = view.repl_selected.min(terminal_count.saturating_sub(1));
    let numbered = view.style_spec.tabs == crate::style::TabStyle::Numbered;
    let (tabs, tab_rows) = crate::render::terminal_tab_layout(snapshot, area.w, numbered);
    if let Some(terminals) = snapshot.get("terminals").and_then(Value::as_array) {
        for (index, row, x, w) in tabs {
            let y = body_y.saturating_add(row);
            if y >= status_y {
                break;
            }
            let Some(terminal) = terminals.get(index) else {
                continue;
            };
            let id = terminal.get("id").and_then(Value::as_str).unwrap_or("main");
            let state = terminal
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("idle");
            let unread = terminal.get("unread").and_then(Value::as_u64).unwrap_or(0);
            let label = crate::render::terminal_tab_label(index, id, state, unread, numbered);
            let active = index == selected;
            let (background, foreground) = if active {
                (solid(theme, "accent", "bg"), "bg")
            } else {
                (solid(theme, "surface-raised", "text"), "muted")
            };
            fill(buffer, Rect::new(area.x + x, y, w, 1), background);
            let mut style = solid(
                theme,
                if active { "accent" } else { "surface-raised" },
                foreground,
            );
            if active {
                style = style.bold();
            }
            write(buffer, area.x + x, y, &label, w, style);
            regions.push(
                format!("repl:terminal:{index}"),
                Rect::new(area.x + x, y, w, 1),
            );
        }
    }
    let pane_y = body_y.saturating_add(tab_rows).saturating_add(1);
    let pane = Rect::new(area.x, pane_y, area.w, status_y.saturating_sub(pane_y));
    let bg = if view.transparent_background {
        fg(theme, "text")
    } else {
        solid(theme, "bg", "text")
    };
    let lines: Vec<BlockLine> =
        crate::render::terminal_view_lines_selected(snapshot, theme, area.w, Some(selected))
            .into_iter()
            .map(|(text, style)| BlockLine::text(text, style, bg, 0))
            .collect();
    let max_scroll = draw_lines(buffer, &lines, pane, view.scroll, bg);
    let top = view.scroll.min(max_scroll);
    let indicator = format!(
        "terminal {}/{} · line {}/{} ",
        if terminal_count == 0 { 0 } else { selected + 1 },
        terminal_count,
        if lines.is_empty() { 0 } else { top + 1 },
        lines.len()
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

pub(crate) fn render_repl(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
    regions: &mut crate::render::HitMap,
) {
    if snapshot
        .get("terminals")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
    {
        render_terminal_repl(buffer, snapshot, theme, view, area, regions);
        return;
    }
    let cells_len = repl_cells_len(snapshot);
    let action = if view.repl_raw {
        "[ Rendered ]"
    } else {
        "[ Raw file ]"
    };
    let body_y = heading(
        buffer,
        theme,
        area,
        "REPL",
        "Live repl.py cells for this session; every cell runs in the persistent runtime.",
        Some(action),
    );
    if cells_len == 0 {
        empty_state(
            buffer,
            theme,
            Rect::new(area.x, area.y + 3, area.w, area.h.saturating_sub(3)),
            "No REPL cells yet",
            "Cells submitted through the conversation appear here.",
        );
        return;
    }
    let selected = view.repl_selected.min(cells_len.saturating_sub(1));
    let status_y = area.bottom().saturating_sub(1);
    let body = Rect::new(area.x, body_y, area.w, status_y.saturating_sub(body_y));
    let key = document_cache_key(
        view,
        1,
        body.w,
        selected,
        view.repl_raw,
        view.transparent_background,
        theme,
    );
    let document = repl_document(
        snapshot,
        theme,
        view.repl_raw,
        selected,
        body.w,
        view.transparent_background,
        &view.repl_expanded,
        key,
    );
    let bg = if view.transparent_background {
        fg(theme, "text")
    } else {
        solid(theme, "bg", "text")
    };
    let max_scroll = draw_lines(buffer, &document.lines, body, view.scroll, bg);
    let top = view.scroll.min(max_scroll);
    for (line_index, cell_n) in &document.toggles {
        if *line_index >= top && *line_index < top.saturating_add(body.h) {
            let row = body.y + (*line_index - top);
            let button_w = 15.min(body.w.saturating_sub(2));
            regions.push(
                format!("repl:output:{cell_n}"),
                Rect::new(body.x + 2, row, button_w, 1),
            );
        }
    }
    let indicator = format!(
        "cell {}/{} · line {}/{} ",
        selected + 1,
        cells_len,
        if document.lines.is_empty() {
            0
        } else {
            top + 1
        },
        document.lines.len()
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

fn context_summary_height(snapshot: &Value) -> usize {
    let ctx = snapshot.get("context").unwrap_or(&Value::Null);
    if ctx.get("used").is_some() || ctx.get("window").is_some() || ctx.get("percent").is_some() {
        let mut parts = 0usize;
        if ctx.get("model").and_then(Value::as_str).is_some() {
            parts += 1;
        }
        for key in ["input", "cache_read", "cache_write", "output", "reasoning"] {
            if ctx.get(key).and_then(Value::as_u64).is_some() {
                parts += 1;
            }
        }
        if ctx.get("source").and_then(Value::as_str).is_some() {
            parts += 1;
        }
        if parts == 0 { 1 } else { 2 }
    } else {
        0
    }
}

fn context_lines(
    round: &Value,
    theme: &Theme,
    width_cols: usize,
    selected: bool,
    transparent: bool,
) -> Vec<BlockLine> {
    let bg = if transparent {
        fg(theme, "text")
    } else {
        solid(theme, "surface", "text")
    };
    let border = if selected {
        fg(theme, "accent")
    } else {
        fg(theme, "border")
    };
    let turn = number(round, "turn");
    let round_no = number(round, "round");
    let left = format!(" turn {turn} · round {round_no} ");
    let prompt = number(round, "prompt_tokens");
    let completion = number(round, "completion_tokens");
    let right = format!("prompt {prompt} tok · completion {completion} tok (provider reported) ");
    let strip = solid(theme, "selection", "text");
    let mut lines = vec![
        BlockLine::split(
            left,
            fg(theme, "text").bold(),
            right,
            fg(theme, "muted"),
            strip,
        ),
        BlockLine::rule(width_cols, border, bg),
    ];
    if let Some(messages) = round.get("messages").and_then(Value::as_array) {
        let inner_w = width_cols.saturating_sub(4);
        for message in messages {
            let role = text(message, "role");
            let n = number(message, "n");
            let tokens = number(message, "tokens_est");
            let head = format!(" [ {role} ] #{n}  {} tok est.", thousands(tokens));
            let meta = text(message, "meta").to_owned();
            let mut head_line = BlockLine::text(head, fg(theme, "accent").bold(), bg, 1);
            if !meta.is_empty() {
                head_line.right = Some((meta, fg(theme, "muted")));
            }
            lines.push(head_line);
            for line in fence_aware_lines(text(message, "text"), theme, inner_w) {
                if let Some(spans) = line.spans {
                    lines.push(BlockLine::spans(spans, fg(theme, "text"), bg, 2));
                } else {
                    lines.push(BlockLine::text(line.text, fg(theme, "text"), bg, 2));
                }
            }
            lines.push(BlockLine::text("", fg(theme, "text"), bg, 0));
        }
    }
    lines.push(BlockLine::rule(width_cols, border, bg));
    lines
}

pub(crate) fn render_context(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
) {
    let rounds = snapshot
        .get("context")
        .and_then(|context| context.get("rounds"))
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let _ = heading(
        buffer,
        theme,
        area,
        "Context",
        "Exact messages sent to the model, captured per turn and round. Counts marked est. come from characters.",
        Some("[ Copy round ]"),
    );
    let mut body_y = area.y + 3;
    let ctx = snapshot.get("context").unwrap_or(&Value::Null);
    if ctx.get("used").is_some() || ctx.get("window").is_some() || ctx.get("percent").is_some() {
        let percent_label = crate::render::context_percent_label(ctx);
        let used = ctx.get("used").and_then(Value::as_u64);
        let window = ctx.get("window").and_then(Value::as_u64).unwrap_or(0);
        let line = match used {
            Some(used) => format!(
                "context {percent_label} · {} / {} tokens",
                thousands(used),
                thousands(window)
            ),
            None => format!(
                "context {percent_label} · unmeasured (window {} tokens)",
                thousands(window)
            ),
        };
        write(
            buffer,
            area.x + 1,
            body_y,
            &line,
            area.w.saturating_sub(2),
            fg(theme, "accent").bold(),
        );
        let mut parts: Vec<String> = Vec::new();
        if let Some(model) = ctx.get("model").and_then(Value::as_str) {
            parts.push(format!("model {model}"));
        }
        for (key, label) in [
            ("input", "input"),
            ("cache_read", "cache read"),
            ("cache_write", "cache write"),
            ("output", "output"),
            ("reasoning", "reasoning"),
        ] {
            if let Some(value) = ctx.get(key).and_then(Value::as_u64) {
                parts.push(format!("{label} {}", thousands(value)));
            }
        }
        if let Some(source) = ctx.get("source").and_then(Value::as_str) {
            parts.push(format!("source {source}"));
        }
        if !parts.is_empty() {
            write(
                buffer,
                area.x + 1,
                body_y + 1,
                &parts.join(" · "),
                area.w.saturating_sub(2),
                fg(theme, "muted"),
            );
        }
        body_y += context_summary_height(snapshot);
    }
    let status_y = area.bottom().saturating_sub(1);
    let body = Rect::new(area.x, body_y, area.w, status_y.saturating_sub(body_y));
    if rounds.is_empty() {
        empty_state(
            buffer,
            theme,
            body,
            "No context rounds captured yet",
            "Messages appear here once a turn reaches the model.",
        );
        return;
    }
    let selected = view.context_selected.min(rounds.len().saturating_sub(1));
    let key = document_cache_key(
        view,
        2,
        body.w,
        selected,
        false,
        view.transparent_background,
        theme,
    );
    let document = context_document(
        snapshot,
        theme,
        selected,
        body.w,
        view.transparent_background,
        key,
    );
    let bg = if view.transparent_background {
        fg(theme, "text")
    } else {
        solid(theme, "bg", "text")
    };
    let max_scroll = draw_lines(buffer, &document.lines, body, view.scroll, bg);
    let top = view.scroll.min(max_scroll);
    let indicator = format!(
        "round {}/{} · line {}/{} ",
        selected + 1,
        rounds.len(),
        if document.lines.is_empty() {
            0
        } else {
            top + 1
        },
        document.lines.len()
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

fn body_height(snapshot: &Value, view: &ViewState, area: Rect) -> usize {
    let status_y = area.bottom().saturating_sub(1);
    match view.tab {
        crate::tabs::Tab::Repl => {
            let body_y = if area.h > 3 { area.y + 3 } else { area.y + 2 };
            let has_terminals = snapshot
                .get("terminals")
                .and_then(Value::as_array)
                .is_some_and(|items| !items.is_empty());
            if has_terminals {
                let numbered = view.style_spec.tabs == crate::style::TabStyle::Numbered;
                let (_, tab_rows) = crate::render::terminal_tab_layout(snapshot, area.w, numbered);
                let pane_y = body_y.saturating_add(tab_rows).saturating_add(1);
                status_y.saturating_sub(pane_y)
            } else {
                status_y.saturating_sub(body_y)
            }
        }
        crate::tabs::Tab::Context => {
            let body_y = area.y + 3 + context_summary_height(snapshot);
            status_y.saturating_sub(body_y)
        }
        _ => 0,
    }
}

/// Maximum valid top-anchored line scroll for the active tab in its content area.
pub(crate) fn scroll_limit(snapshot: &Value, theme: &Theme, view: &ViewState, area: Rect) -> usize {
    let body_h = body_height(snapshot, view, area);
    match view.tab {
        crate::tabs::Tab::Repl => {
            let cells_len = repl_cells_len(snapshot);
            if cells_len == 0 {
                return 0;
            }
            let selected = view.repl_selected.min(cells_len.saturating_sub(1));
            let key = document_cache_key(
                view,
                1,
                area.w,
                selected,
                view.repl_raw,
                view.transparent_background,
                theme,
            );
            let document = repl_document(
                snapshot,
                theme,
                view.repl_raw,
                selected,
                area.w,
                view.transparent_background,
                &view.repl_expanded,
                key,
            );
            document.lines.len().saturating_sub(body_h)
        }
        crate::tabs::Tab::Context => {
            let rounds = snapshot
                .get("context")
                .and_then(|context| context.get("rounds"))
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            if rounds.is_empty() {
                return 0;
            }
            let selected = view.context_selected.min(rounds.len().saturating_sub(1));
            let key = document_cache_key(
                view,
                2,
                area.w,
                selected,
                false,
                view.transparent_background,
                theme,
            );
            let document = context_document(
                snapshot,
                theme,
                selected,
                area.w,
                view.transparent_background,
                key,
            );
            document.lines.len().saturating_sub(body_h)
        }
        _ => 0,
    }
}

/// Scroll offset that keeps the selected block visible after a selection move.
pub(crate) fn focus_selected_block(
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
) -> usize {
    let body_h = body_height(snapshot, view, area);
    let (document, selected) = match view.tab {
        crate::tabs::Tab::Repl => {
            if snapshot
                .get("terminals")
                .and_then(Value::as_array)
                .is_some_and(|items| !items.is_empty())
            {
                return 0;
            }
            let cells_len = repl_cells_len(snapshot);
            if cells_len == 0 {
                return 0;
            }
            let selected = view.repl_selected.min(cells_len.saturating_sub(1));
            let key = document_cache_key(
                view,
                1,
                area.w,
                selected,
                view.repl_raw,
                view.transparent_background,
                theme,
            );
            let document = repl_document(
                snapshot,
                theme,
                view.repl_raw,
                selected,
                area.w,
                view.transparent_background,
                &view.repl_expanded,
                key,
            );
            (document, selected)
        }
        crate::tabs::Tab::Context => {
            let count = snapshot
                .get("context")
                .and_then(|context| context.get("rounds"))
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if count == 0 {
                return 0;
            }
            let selected = view.context_selected.min(count - 1);
            let key = document_cache_key(
                view,
                2,
                area.w,
                selected,
                false,
                view.transparent_background,
                theme,
            );
            let document = context_document(
                snapshot,
                theme,
                selected,
                area.w,
                view.transparent_background,
                key,
            );
            (document, selected)
        }
        _ => return view.scroll,
    };
    let max_scroll = document.lines.len().saturating_sub(body_h);
    let current = view.scroll.min(max_scroll);
    let Some((start, end)) = document.ranges.get(selected).copied() else {
        return current;
    };
    if start >= current && end <= current.saturating_add(body_h) {
        current
    } else {
        start.min(max_scroll)
    }
}
