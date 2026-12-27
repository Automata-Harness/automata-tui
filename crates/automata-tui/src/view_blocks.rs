//! Virtualised line-document renderers for REPL and Context views.

use std::cell::RefCell;
use std::rc::Rc;

use automata_ui::Theme;
use serde_json::Value;

use crate::buffer::{CellBuffer, Style};
use crate::highlighter::Language;
use crate::paint::{
    Rect, clip, fg, fill, highlighted_code_lines_for, rule, solid, thousands, width, wrap, write,
    write_right, write_spans,
};
use crate::render::ViewState;
use crate::views::{
    cell_default_expanded, cell_key, cell_language, cell_summary, empty_state, fence_aware_lines,
    heading, live_output_tail, number, repl_cells, repl_cells_len, run_key, state_style, text,
};

struct Document {
    lines: Vec<BlockLine>,
    ranges: Vec<(usize, usize)>,
    /// (line index, cell key) for each REPL cell toggle button.
    toggles: Vec<(usize, String)>,
}

#[derive(Clone, PartialEq, Eq)]
struct DocumentKey {
    generation: u64,
    kind: u8,
    width: usize,
    selected: usize,
    raw: bool,
    expanded_cells: Vec<String>,
    collapsed_cells: Vec<String>,
    transparent: bool,
    theme: String,
}

#[derive(Default)]
struct DocumentCache {
    repl: Option<(DocumentKey, Rc<Document>)>,
    context: Option<(DocumentKey, Rc<Document>)>,
    terminal: Option<(DocumentKey, Rc<Document>)>,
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
        expanded_cells: if kind == 1 || kind == 2 {
            view.expanded_cells.iter().cloned().collect()
        } else {
            Vec::new()
        },
        collapsed_cells: if kind == 1 || kind == 2 {
            view.collapsed_cells.iter().cloned().collect()
        } else {
            Vec::new()
        },
        transparent,
        theme: theme.name.clone(),
    })
}

fn cached_document(
    key: Option<DocumentKey>,
    build: impl FnOnce() -> (Vec<BlockLine>, Vec<(usize, usize)>, Vec<(usize, String)>),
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
        let slot = match key.kind {
            1 => &mut cache.repl,
            2 => &mut cache.terminal,
            _ => &mut cache.context,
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
            text: "\u{2500}".repeat(width_cols),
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
    view: &ViewState,
    key: Option<DocumentKey>,
) -> Rc<Document> {
    cached_document(key, || {
        let cells = repl_cells(snapshot);
        let mut blocks: Vec<Vec<BlockLine>> = Vec::with_capacity(cells.len());
        let mut toggles = Vec::new();
        let mut offset = 0usize;
        for (index, cell) in cells.iter().enumerate() {
            let cell_key = cell_key(cell, index);
            let expanded = view.cell_is_expanded(&cell_key, cell_default_expanded(cell));
            let (lines, toggle_offset) = repl_lines(
                cell,
                theme,
                width_cols,
                ReplLineOptions {
                    raw,
                    selected: index == selected,
                    transparent,
                    expanded,
                },
            );
            if let Some(toggle_offset) = toggle_offset {
                toggles.push((offset + toggle_offset, cell_key));
            }
            offset += lines.len() + 1;
            blocks.push(lines);
        }
        let (lines, ranges) = combine_blocks(blocks, theme);
        (lines, ranges, toggles)
    })
}

#[derive(Clone, Debug)]
pub(crate) struct ContextBlockView {
    pub label: String,
    pub kind: String,
    pub role: String,
    pub message: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub tokens: u64,
    pub preview: String,
    pub instruction: Option<usize>,
}

fn context_block_icon(kind: &str) -> &'static str {
    match kind {
        "system" => "\u{25c6}",
        "repl-tools" => "\u{2699}",
        "tools" => "\u{2699}",
        "skills" | "activated" => "\u{2726}",
        "plan" => "\u{25c7}",
        "context" => "\u{25a3}",
        "retrieval" => "\u{2315}",
        "artifacts" => "\u{25a4}",
        "instructions" => "\u{00b6}",
        "user" => "\u{00bb}",
        "assistant" => "\u{21b3}",
        "tool" => "\u{21b3}",
        _ => "\u{00b7}",
    }
}

pub(crate) fn context_blocks(snapshot: &Value, round: Option<&Value>) -> Vec<ContextBlockView> {
    let messages = round
        .and_then(|round| round.get("messages"))
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let mut blocks = Vec::new();
    if let Some(round) = round {
        if let Some(outline) = round.get("outline").and_then(Value::as_array)
            && !outline.is_empty()
        {
            for item in outline {
                let message = item.get("message").and_then(Value::as_u64).unwrap_or(0) as usize;
                let Some(entry) = messages.get(message) else {
                    continue;
                };
                let body = text(entry, "text");
                let max_line = body.lines().count().saturating_sub(1);
                let start = item.get("start_line").and_then(Value::as_u64).unwrap_or(0) as usize;
                let start = start.min(max_line);
                let end = item
                    .get("end_line")
                    .and_then(Value::as_u64)
                    .unwrap_or(max_line as u64) as usize;
                let end = end.min(max_line).max(start);
                let chars = item.get("chars").and_then(Value::as_u64).unwrap_or(0);
                let tokens = item
                    .get("tokens_est")
                    .and_then(Value::as_u64)
                    .unwrap_or_else(|| chars.div_ceil(4));
                let label = item
                    .get("label")
                    .and_then(Value::as_str)
                    .filter(|label| !label.is_empty())
                    .unwrap_or("Context");
                let kind = item
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("context");
                let role = item.get("role").and_then(Value::as_str).map_or_else(
                    || {
                        entry
                            .get("role")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned()
                    },
                    str::to_owned,
                );
                let preview = item
                    .get("preview")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                blocks.push(ContextBlockView {
                    label: label.to_owned(),
                    kind: kind.to_owned(),
                    role,
                    message,
                    start_line: start,
                    end_line: end,
                    tokens,
                    preview,
                    instruction: None,
                });
            }
        }
        if blocks.is_empty() {
            for (index, message) in messages.iter().enumerate() {
                let role = text(message, "role");
                let (label, kind) = match role {
                    "system" => ("System context", "system"),
                    "user" => ("User context", "user"),
                    "assistant" => ("Agent context", "assistant"),
                    "tool" => ("Tool result", "tool"),
                    _ => ("Context", "context"),
                };
                let body = text(message, "text");
                blocks.push(ContextBlockView {
                    label: label.to_owned(),
                    kind: kind.to_owned(),
                    role: role.to_owned(),
                    message: index,
                    start_line: 0,
                    end_line: body.lines().count().saturating_sub(1),
                    tokens: number(message, "tokens_est"),
                    preview: body.lines().next().unwrap_or("").to_owned(),
                    instruction: None,
                });
            }
        }
    }
    if let Some(instructions) = snapshot.get("instructions").and_then(Value::as_array) {
        for (index, fragment) in instructions.iter().enumerate() {
            let name = text(fragment, "name");
            let label = if name.is_empty() {
                format!("Instructions {}", index + 1)
            } else {
                name.to_owned()
            };
            blocks.push(ContextBlockView {
                label,
                kind: String::from("instructions"),
                role: String::from("prompt"),
                message: 0,
                start_line: 0,
                end_line: 0,
                tokens: number(fragment, "tokens"),
                preview: text(fragment, "preview").to_owned(),
                instruction: Some(index),
            });
        }
    }
    blocks
}

fn context_block_text(snapshot: &Value, round: Option<&Value>, block: &ContextBlockView) -> String {
    if let Some(index) = block.instruction {
        let Some(fragment) = snapshot
            .get("instructions")
            .and_then(Value::as_array)
            .and_then(|items| items.get(index))
        else {
            return String::new();
        };
        let precedence = fragment
            .get("precedence")
            .and_then(Value::as_u64)
            .unwrap_or((index + 1) as u64);
        let active = if fragment
            .get("active")
            .and_then(Value::as_bool)
            .unwrap_or(true)
        {
            "active"
        } else {
            "shadowed"
        };
        let head = format!(
            "{} \u{00b7} precedence {} \u{00b7} sha256 {} \u{00b7} {} tok est. \u{00b7} {}",
            text(fragment, "name"),
            precedence,
            text(fragment, "hash"),
            thousands(number(fragment, "tokens")),
            active
        );
        let meta = format!(
            "source: {} \u{00b7} injected {}",
            text(fragment, "source"),
            text(fragment, "injected")
        );
        let preview = text(fragment, "preview");
        return if preview.is_empty() {
            format!("{head}\n{meta}")
        } else {
            format!("{head}\n{meta}\n\n{preview}")
        };
    }
    let Some(round) = round else {
        return String::new();
    };
    let Some(text_value) = round
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|messages| messages.get(block.message))
    else {
        return String::new();
    };
    let body = text(text_value, "text");
    let lines: Vec<&str> = body.lines().collect();
    if lines.is_empty() {
        return String::new();
    }
    if block.start_line == 0 && block.end_line + 1 >= lines.len() {
        return body.to_owned();
    }
    lines
        .iter()
        .skip(block.start_line)
        .take(block.end_line.saturating_sub(block.start_line) + 1)
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
}

fn context_rounds(snapshot: &Value) -> &[Value] {
    snapshot
        .get("context")
        .and_then(|context| context.get("rounds"))
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
}

fn selected_context_round<'a>(snapshot: &'a Value, view: &ViewState) -> Option<(usize, &'a Value)> {
    let rounds = context_rounds(snapshot);
    if rounds.is_empty() {
        return None;
    }
    let selected = view.context_selected.min(rounds.len() - 1);
    Some((selected, &rounds[selected]))
}

fn context_outline_rows(
    blocks: &[ContextBlockView],
    width_cols: usize,
) -> (usize, Vec<(usize, usize, usize, usize)>) {
    if blocks.is_empty() {
        return (0, Vec::new());
    }
    let max_w = width_cols.max(12);
    let mut rows = 0usize;
    let mut x = 0usize;
    let mut chips = Vec::with_capacity(blocks.len());
    for (index, block) in blocks.iter().enumerate() {
        let icon = context_block_icon(&block.kind);
        let raw = format!(" {icon} {} ", block.label);
        let raw = clip(&raw, max_w.min(30));
        let chip_w = width(&raw).max(4).min(max_w);
        if x > 0 && x + chip_w > max_w {
            rows += 1;
            x = 0;
        }
        chips.push((rows, x, chip_w, index));
        x += chip_w + 1;
    }
    (rows + 1, chips)
}

fn context_outline_height(snapshot: &Value, view: &ViewState, area: Rect) -> usize {
    let round = selected_context_round(snapshot, view).map(|(_, round)| round);
    let blocks = context_blocks(snapshot, round);
    if blocks.is_empty() {
        return 0;
    }
    context_outline_rows(&blocks, area.w.saturating_sub(2)).0
}

fn context_body_top(snapshot: &Value, view: &ViewState, area: Rect) -> usize {
    area.y + 3 + context_summary_height(snapshot) + context_outline_height(snapshot, view, area) + 1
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
        let rounds = context_rounds(snapshot);
        let round = rounds.get(selected);
        let (lines, ranges) = context_lines(snapshot, round, theme, width_cols, transparent);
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
    let marker = if expanded { "\u{25be}" } else { "\u{25b8}" };
    let title = format!(
        " {marker} REPL cell {n} \u{00b7} {} ",
        cell_state_label(state)
    );
    let badge = format!(
        "{} \u{00b7} {}",
        if state == "ok" { "ok" } else { state },
        text(cell, "duration")
    );
    let badge = badge.trim_end_matches(" \u{00b7} ");
    let summary = if raw {
        String::from("raw JSON")
    } else {
        cell_summary(cell)
    };
    let code = text(cell, "code");
    let has_output = !raw
        && (!text(cell, "stdout").trim_end().is_empty()
            || !text(cell, "result").trim().is_empty()
            || !text(cell, "traceback").trim().is_empty()
            || cell
                .get("annotations")
                .and_then(Value::as_array)
                .is_some_and(|items| !items.is_empty()));
    let has_body = raw || !code.is_empty() || has_output;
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
    let toggle_offset = has_body.then_some(0);
    if expanded {
        if raw {
            let pretty = serde_json::to_string_pretty(cell).unwrap_or_default();
            for spans in highlighted_code_lines_for(
                &pretty,
                crate::highlighter::Language::Json,
                theme,
                inner_w,
            ) {
                lines.push(BlockLine::spans(spans, fg(theme, "text"), bg, 2));
            }
        } else {
            if !code.is_empty() {
                let code_lines =
                    highlighted_code_lines_for(code, cell_language(cell), theme, inner_w);
                for spans in code_lines {
                    lines.push(BlockLine::spans(spans, fg(theme, "text"), bg, 2));
                }
            }
            let stdout = text(cell, "stdout").trim_end();
            let result = text(cell, "result");
            let traceback = text(cell, "traceback");
            let annotations: Vec<&str> = cell
                .get("annotations")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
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
                        "  \u{25b8} Traceback: "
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
    } else {
        if !summary.is_empty() {
            lines.push(BlockLine::text(
                format!("  {summary}"),
                fg(theme, "muted"),
                bg,
                2,
            ));
        }
        if state == "running" && !raw {
            for line in live_output_tail(cell, 3) {
                for wrapped in wrap(&line, inner_w.saturating_sub(2)) {
                    lines.push(BlockLine::text(
                        format!("  {wrapped}"),
                        fg(theme, "muted"),
                        bg,
                        2,
                    ));
                }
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

struct TerminalCell {
    run_id: String,
    code: String,
    stdout: String,
    stderr: String,
    state: String,
    exception: Option<String>,
    semantics: Vec<Value>,
    notes: Vec<String>,
}

fn terminal_cells_from_events(events: &[Value]) -> Vec<TerminalCell> {
    let mut cells: Vec<TerminalCell> = Vec::new();
    for event in events {
        let kind = event.get("kind").and_then(Value::as_str).unwrap_or("");
        let payload = event.get("payload").cloned().unwrap_or(Value::Null);
        match kind {
            "run_started" => {
                let run_id = payload
                    .get("run_id")
                    .and_then(Value::as_str)
                    .unwrap_or("run")
                    .to_owned();
                let code = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                cells.push(TerminalCell {
                    run_id,
                    code,
                    stdout: String::new(),
                    stderr: String::new(),
                    state: String::from("running"),
                    exception: None,
                    semantics: Vec::new(),
                    notes: Vec::new(),
                });
            }
            "output_delta" => {
                let text = payload.get("text").and_then(Value::as_str).unwrap_or("");
                if cells.is_empty() {
                    cells.push(TerminalCell {
                        run_id: String::from("output"),
                        code: String::new(),
                        stdout: String::new(),
                        stderr: String::new(),
                        state: String::from("ok"),
                        exception: None,
                        semantics: Vec::new(),
                        notes: Vec::new(),
                    });
                }
                let cell = cells.last_mut().expect("cell just ensured");
                if payload.get("stream").and_then(Value::as_str) == Some("stderr") {
                    cell.stderr.push_str(text);
                } else {
                    cell.stdout.push_str(text);
                }
            }
            "semantic_cell" => {
                if let Some(cell) = cells.last_mut() {
                    cell.semantics.push(payload);
                }
            }
            "run_finished" => {
                if let Some(cell) = cells.last_mut() {
                    cell.state = payload
                        .get("run_state")
                        .and_then(Value::as_str)
                        .unwrap_or("ok")
                        .to_owned();
                    cell.exception = payload
                        .get("exception")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned);
                }
            }
            "terminal_state" => {
                let state = payload
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("updated");
                if let Some(cell) = cells.last_mut() {
                    cell.notes.push(format!("state: {state}"));
                } else {
                    cells.push(TerminalCell {
                        run_id: String::from("state"),
                        code: String::new(),
                        stdout: String::new(),
                        stderr: String::new(),
                        state: state.to_owned(),
                        exception: None,
                        semantics: Vec::new(),
                        notes: vec![format!("terminal {state}")],
                    });
                }
            }
            other => {
                let text = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| serde_json::to_string(&payload).unwrap_or_default());
                if let Some(cell) = cells.last_mut() {
                    cell.notes.push(format!("[{other}] {text}"));
                } else {
                    cells.push(TerminalCell {
                        run_id: String::from("event"),
                        code: String::new(),
                        stdout: String::new(),
                        stderr: String::new(),
                        state: String::from("ok"),
                        exception: None,
                        semantics: Vec::new(),
                        notes: vec![format!("[{other}] {text}")],
                    });
                }
            }
        }
    }
    cells
}

fn terminal_cells(terminal: &Value) -> (Vec<TerminalCell>, usize) {
    let events = terminal
        .get("events")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let omitted = events.len().saturating_sub(200);
    (terminal_cells_from_events(&events[omitted..]), omitted)
}

fn strip_inline_chars(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '*' && chars.peek() == Some(&'*') {
            chars.next();
            continue;
        }
        if ch == '`' {
            continue;
        }
        out.push(ch);
    }
    out
}

fn strip_inline_markdown(text: &str) -> String {
    let mut lines = Vec::new();
    for line in text.lines() {
        let indent_len = line.len() - line.trim_start().len();
        let indent = &line[..indent_len];
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            lines.push(format!("{indent}\u{2022} {}", strip_inline_chars(rest)));
        } else {
            lines.push(format!("{indent}{}", strip_inline_chars(trimmed)));
        }
    }
    lines.join("\n")
}

fn terminal_cell_summary(cell: &TerminalCell) -> String {
    let mut parts = Vec::new();
    let stdout = cell.stdout.trim_end().lines().count();
    if stdout > 0 {
        parts.push(format!(
            "{stdout} stdout {}",
            if stdout == 1 { "line" } else { "lines" }
        ));
    }
    let stderr = cell.stderr.trim_end().lines().count();
    if stderr > 0 {
        parts.push(format!(
            "{stderr} stderr {}",
            if stderr == 1 { "line" } else { "lines" }
        ));
    }
    if cell.exception.is_some() {
        parts.push(String::from("exception"));
    }
    if !cell.semantics.is_empty() {
        parts.push(format!("{} semantic", cell.semantics.len()));
    }
    if !cell.notes.is_empty() {
        parts.push(format!("{} note", cell.notes.len()));
    }
    parts.join(" \u{00b7} ")
}

fn terminal_cell_tail(cell: &TerminalCell) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for text in [&cell.stdout, &cell.stderr] {
        for line in text.trim_end().lines() {
            if !line.trim().is_empty() {
                lines.push(line.to_owned());
            }
        }
    }
    if let Some(exception) = &cell.exception {
        for line in exception.lines() {
            if !line.trim().is_empty() {
                lines.push(line.to_owned());
            }
        }
    }
    let start = lines.len().saturating_sub(3);
    lines.split_off(start)
}

fn terminal_cell_lines(
    cell: &TerminalCell,
    index: usize,
    terminal_id: &str,
    theme: &Theme,
    width_cols: usize,
    selected: bool,
    style: crate::style::ReplStyle,
    transparent: bool,
    expanded: bool,
) -> (Vec<BlockLine>, Option<usize>) {
    let surface = if transparent {
        fg(theme, "text")
    } else {
        solid(theme, "surface", "text")
    };
    let header_bg = if transparent {
        fg(theme, "text")
    } else {
        match style {
            crate::style::ReplStyle::Notebook => solid(theme, "surface-raised", "text"),
            crate::style::ReplStyle::Ledger => fg(theme, "text"),
            crate::style::ReplStyle::Instrument => solid(theme, "surface", "text"),
        }
    };
    let border = if selected {
        fg(theme, "accent")
    } else {
        fg(theme, "border")
    };
    let state_style = match cell.state.as_str() {
        "error" | "failed" => fg(theme, "danger").bold(),
        "running" => fg(theme, "warning").bold(),
        "cancelled" | "interrupted" => fg(theme, "warning").bold(),
        _ => fg(theme, "success").bold(),
    };
    let width_cols = width_cols.max(20);
    let inner_w = width_cols.saturating_sub(5).max(12);
    let mut lines: Vec<BlockLine> = Vec::new();
    let marker = if expanded { "\u{25be}" } else { "\u{25b8}" };
    let state_label = match cell.state.as_str() {
        "error" | "failed" => "error",
        "running" => "running",
        "cancelled" | "interrupted" => "cancelled",
        _ => "ok",
    };
    match style {
        crate::style::ReplStyle::Notebook => {
            let left = format!(" {marker} run {:02} \u{00b7} {} ", index + 1, cell.run_id);
            let right = format!("[ {state_label} ] ");
            lines.push(BlockLine::split(
                left,
                fg(theme, "text").bold(),
                right,
                state_style,
                header_bg,
            ));
            lines.push(BlockLine::rule(width_cols, border, header_bg));
        }
        crate::style::ReplStyle::Ledger => {
            let left = format!(
                " {marker} {:02}  {}  {}",
                index + 1,
                cell.run_id,
                terminal_id
            );
            let right = format!("{state_label} ");
            lines.push(BlockLine::split(
                left,
                fg(theme, "accent").bold(),
                right,
                state_style,
                header_bg,
            ));
            lines.push(BlockLine::rule(width_cols, fg(theme, "border"), header_bg));
        }
        crate::style::ReplStyle::Instrument => {
            let left = format!(" {marker} {}  {}", cell.run_id, terminal_id);
            let right = format!(" {state_label} ");
            let badge_bg = match state_label {
                "error" => solid(theme, "danger", "bg"),
                "running" | "cancelled" => solid(theme, "warning", "bg"),
                _ => solid(theme, "success", "bg"),
            };
            lines.push(BlockLine::split(
                left,
                fg(theme, "accent").bold(),
                right,
                badge_bg.bold(),
                header_bg,
            ));
            lines.push(BlockLine::rule(width_cols, border, header_bg));
        }
    }
    let summary = terminal_cell_summary(cell);
    let has_body = !cell.code.is_empty()
        || !cell.stdout.trim().is_empty()
        || !cell.stderr.trim().is_empty()
        || cell.exception.is_some()
        || !cell.semantics.is_empty()
        || !cell.notes.is_empty();
    let toggle_offset = has_body.then_some(0);
    if expanded {
        let code_bg = if matches!(style, crate::style::ReplStyle::Ledger) || transparent {
            fg(theme, "text")
        } else {
            surface
        };
        if !cell.code.is_empty() {
            let code_w = width_cols.saturating_sub(4);
            for spans in crate::paint::highlighted_code_lines_for(
                &cell.code,
                Language::Python,
                theme,
                code_w,
            ) {
                let mut prefixed: Vec<(String, Style)> = match style {
                    crate::style::ReplStyle::Instrument => {
                        vec![(String::from(" \u{2502} "), border)]
                    }
                    _ => vec![(String::from("   "), border)],
                };
                prefixed.extend(spans);
                lines.push(BlockLine::spans(prefixed, fg(theme, "text"), code_bg, 0));
            }
        }
        let mut separated = false;
        let mut push_output = |lines: &mut Vec<BlockLine>, text: &str, style_color: Style| {
            if text.trim().is_empty() {
                return;
            }
            if !separated {
                let rule_style = match style {
                    crate::style::ReplStyle::Ledger => fg(theme, "border"),
                    _ => fg(theme, "border"),
                };
                lines.push(BlockLine::rule(
                    width_cols.saturating_sub(2),
                    rule_style,
                    code_bg,
                ));
                separated = true;
            }
            for raw in text.trim_end().lines() {
                for wrapped in wrap(raw, inner_w) {
                    let prefix = match style {
                        crate::style::ReplStyle::Instrument => " \u{203a} ",
                        _ => "   ",
                    };
                    lines.push(BlockLine::text(
                        format!("{prefix}{wrapped}"),
                        style_color,
                        code_bg,
                        if prefix.starts_with(' ') { 0 } else { 0 },
                    ));
                }
            }
        };
        push_output(&mut lines, &cell.stdout, fg(theme, "text"));
        push_output(&mut lines, &cell.stderr, fg(theme, "danger"));
        if let Some(exception) = &cell.exception {
            push_output(&mut lines, exception, fg(theme, "danger"));
        }
        for note in &cell.notes {
            push_output(&mut lines, note, fg(theme, "muted"));
        }
        for semantic in &cell.semantics {
            let kind = semantic
                .get("cell")
                .and_then(Value::as_str)
                .unwrap_or("semantic");
            match kind {
                "diff" => {
                    let path = semantic.get("path").and_then(Value::as_str).unwrap_or("");
                    let summary = semantic
                        .get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or("diff");
                    lines.push(BlockLine::rule(
                        width_cols.saturating_sub(2),
                        fg(theme, "border"),
                        code_bg,
                    ));
                    lines.push(BlockLine::text(
                        format!("   diff {path} \u{00b7} {summary}"),
                        fg(theme, "accent").bold(),
                        code_bg,
                        0,
                    ));
                    for raw in semantic
                        .get("diff")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .lines()
                    {
                        let style_color = if raw.starts_with('+') {
                            fg(theme, "diff-add")
                        } else if raw.starts_with('-') {
                            fg(theme, "diff-remove")
                        } else {
                            fg(theme, "muted")
                        };
                        for wrapped in wrap(raw, inner_w) {
                            lines.push(BlockLine::text(
                                format!("   {wrapped}"),
                                style_color,
                                code_bg,
                                0,
                            ));
                        }
                    }
                }
                "table" => {
                    let columns: Vec<String> = semantic
                        .get("columns")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .take(8)
                                .map(|item| item.as_str().unwrap_or("").to_owned())
                                .collect()
                        })
                        .unwrap_or_default();
                    lines.push(BlockLine::rule(
                        width_cols.saturating_sub(2),
                        fg(theme, "border"),
                        code_bg,
                    ));
                    lines.push(BlockLine::text(
                        format!("   table \u{00b7} {}", columns.join(" \u{2502} ")),
                        fg(theme, "accent").bold(),
                        code_bg,
                        0,
                    ));
                    if let Some(rows) = semantic.get("rows").and_then(Value::as_array) {
                        for row in rows.iter().take(32) {
                            let text = row
                                .as_array()
                                .map(|cells| {
                                    cells
                                        .iter()
                                        .take(8)
                                        .map(|cell| cell.as_str().unwrap_or("").to_owned())
                                        .collect::<Vec<_>>()
                                        .join(" \u{2502} ")
                                })
                                .unwrap_or_default();
                            for wrapped in wrap(&text, inner_w) {
                                lines.push(BlockLine::text(
                                    format!("   {wrapped}"),
                                    fg(theme, "text"),
                                    code_bg,
                                    0,
                                ));
                            }
                        }
                    }
                }
                "markdown" => {
                    let raw = semantic.get("text").and_then(Value::as_str).unwrap_or("");
                    push_output(&mut lines, &strip_inline_markdown(raw), fg(theme, "text"));
                }
                _ => {
                    let text = serde_json::to_string(semantic).unwrap_or_default();
                    push_output(&mut lines, &text, fg(theme, "muted"));
                }
            }
        }
    } else {
        if !summary.is_empty() {
            lines.push(BlockLine::text(
                format!("  {summary}"),
                fg(theme, "muted"),
                header_bg,
                0,
            ));
        }
        if cell.state == "running" {
            for line in terminal_cell_tail(cell) {
                for wrapped in wrap(&line, inner_w.saturating_sub(2)) {
                    lines.push(BlockLine::text(
                        format!("  {wrapped}"),
                        fg(theme, "muted"),
                        header_bg,
                        0,
                    ));
                }
            }
        }
    }
    match style {
        crate::style::ReplStyle::Notebook => {
            lines.push(BlockLine::rule(width_cols, border, header_bg));
            lines.push(BlockLine::text("", fg(theme, "text"), surface, 0));
        }
        crate::style::ReplStyle::Ledger => {
            lines.push(BlockLine::rule(width_cols, fg(theme, "border"), header_bg));
            lines.push(BlockLine::text("", fg(theme, "text"), header_bg, 0));
        }
        crate::style::ReplStyle::Instrument => {
            lines.push(BlockLine::rule(width_cols, border, header_bg));
        }
    }
    (lines, toggle_offset)
}

fn terminal_cells_lines(
    snapshot: &Value,
    terminal: &Value,
    theme: &Theme,
    view: &ViewState,
    width_cols: usize,
) -> (Vec<BlockLine>, Vec<(usize, String)>) {
    let terminal_id = terminal.get("id").and_then(Value::as_str).unwrap_or("main");
    let (cells, omitted) = terminal_cells(terminal);
    let bg = if view.transparent_background {
        fg(theme, "text")
    } else {
        solid(theme, "bg", "text")
    };
    let observer = snapshot
        .get("read_only")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || snapshot
            .get("observer")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        || terminal
            .get("read_only")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let mut lines = Vec::new();
    let mut toggles = Vec::new();
    if observer {
        lines.push(BlockLine::text(
            "OBSERVER \u{00b7} READ-ONLY \u{00b7} no input/run/terminate",
            fg(theme, "warning").bold(),
            bg,
            0,
        ));
    }
    let purpose = terminal
        .get("purpose")
        .and_then(Value::as_str)
        .filter(|purpose| !purpose.is_empty())
        .unwrap_or("python terminal");
    let state = terminal
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("idle");
    let unread = terminal.get("unread").and_then(Value::as_u64).unwrap_or(0);
    let mut header = format!("[{terminal_id}] {purpose} \u{00b7} {state}");
    if unread > 0 {
        header.push_str(&format!(" \u{00b7} {unread} unread"));
    }
    if observer {
        header.push_str(" \u{00b7} READ-ONLY");
    }
    lines.push(BlockLine::text(header, fg(theme, "accent").bold(), bg, 0));
    if let Some(tools) = terminal.get("tools_executed").and_then(Value::as_array)
        && !tools.is_empty()
    {
        let names = tools
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(BlockLine::text(
            format!("REPL-Tools: {names}"),
            fg(theme, "muted"),
            bg,
            0,
        ));
    }
    if omitted > 0 {
        lines.push(BlockLine::text(
            format!("{omitted} earlier event(s) omitted; bounded transcript rendering"),
            fg(theme, "muted"),
            bg,
            0,
        ));
    }
    lines.push(BlockLine::text("", fg(theme, "text"), bg, 0));
    if cells.is_empty() {
        lines.push(BlockLine::text(
            format!("Terminal {terminal_id} has no runs yet ({state})."),
            fg(theme, "muted"),
            bg,
            0,
        ));
        return (lines, toggles);
    }
    for (index, cell) in cells.iter().enumerate() {
        let key = run_key(terminal_id, &cell.run_id);
        let default_open = cell.state == "error" || cell.state == "failed";
        let expanded = view.cell_is_expanded(&key, default_open);
        let offset = lines.len();
        let (cell_lines, toggle_offset) = terminal_cell_lines(
            cell,
            index,
            terminal_id,
            theme,
            width_cols,
            index == cells.len().saturating_sub(1),
            view.repl_style(),
            view.transparent_background,
            expanded,
        );
        if let Some(toggle_offset) = toggle_offset {
            toggles.push((offset + toggle_offset, key));
        }
        lines.extend(cell_lines);
        if !matches!(view.repl_style(), crate::style::ReplStyle::Instrument) {
            lines.push(BlockLine::text("", fg(theme, "text"), bg, 0));
        }
    }
    for (text_line, style) in crate::render::terminal_journal_lines(
        snapshot,
        theme,
        width_cols,
        Some(selected_terminal_index(snapshot, terminal_id)),
    ) {
        lines.push(BlockLine::text(text_line, style, bg, 0));
    }
    (lines, toggles)
}

fn selected_terminal_index(snapshot: &Value, terminal_id: &str) -> usize {
    snapshot
        .get("terminals")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .position(|item| item.get("id").and_then(Value::as_str) == Some(terminal_id))
        })
        .unwrap_or(0)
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
    let terminals = snapshot
        .get("terminals")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    // Rebuilding all visible terminal cells is O(terminal history); cache it by
    // generation/layout so spinner and caret frames do not repeat that work.
    let key = document_cache_key(
        view,
        2,
        pane.w,
        selected,
        false,
        view.transparent_background,
        theme,
    );
    let document = cached_document(key, || {
        let (lines, toggles) = terminals.get(selected).map_or_else(
            || (Vec::new(), Vec::new()),
            |terminal| {
                terminal_cells_lines(snapshot, terminal, theme, view, area.w.saturating_sub(2))
            },
        );
        (lines, Vec::new(), toggles)
    });
    let lines = &document.lines;
    let max_scroll = draw_lines(buffer, lines, pane, view.scroll, bg);
    let top = view.scroll.min(max_scroll);
    for (line_index, key) in &document.toggles {
        if *line_index >= top && *line_index < top.saturating_add(pane.h) {
            let row = pane.y + (*line_index - top);
            regions.push(
                format!("cell:toggle:{key}"),
                Rect::new(pane.x, row, pane.w, 1),
            );
        }
    }
    let indicator = format!(
        "terminal {}/{} \u{00b7} line {}/{} ",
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
        view,
        key,
    );
    let bg = if view.transparent_background {
        fg(theme, "text")
    } else {
        solid(theme, "bg", "text")
    };
    let max_scroll = draw_lines(buffer, &document.lines, body, view.scroll, bg);
    let top = view.scroll.min(max_scroll);
    for (line_index, key) in &document.toggles {
        if *line_index >= top && *line_index < top.saturating_add(body.h) {
            let row = body.y + (*line_index - top);
            regions.push(
                format!("cell:toggle:{key}"),
                Rect::new(body.x, row, body.w, 1),
            );
        }
    }
    let indicator = format!(
        "cell {}/{} \u{00b7} line {}/{} ",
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
    snapshot: &Value,
    round: Option<&Value>,
    theme: &Theme,
    width_cols: usize,
    transparent: bool,
) -> (Vec<BlockLine>, Vec<(usize, usize)>) {
    let body_bg = if transparent {
        fg(theme, "text")
    } else {
        solid(theme, "surface", "text")
    };
    let header_bg = if transparent {
        fg(theme, "text")
    } else {
        solid(theme, "surface-raised", "text")
    };
    let border = fg(theme, "border");
    let inner_w = width_cols.saturating_sub(4).max(8);
    let mut lines = Vec::new();
    let mut ranges = Vec::new();
    for block in context_blocks(snapshot, round) {
        let start = lines.len();
        let accent = match block.kind.as_str() {
            "system" | "plan" => fg(theme, "accent").bold(),
            "user" => fg(theme, "success").bold(),
            "assistant" => fg(theme, "text").bold(),
            "tool" => fg(theme, "warning").bold(),
            "context" | "retrieval" => fg(theme, "accent"),
            _ => fg(theme, "muted").bold(),
        };
        let icon = context_block_icon(&block.kind);
        let meta = format!(
            "{} \u{00b7} {} tok est. ",
            block.role,
            thousands(block.tokens)
        );
        lines.push(BlockLine::split(
            format!(" {icon} {} ", block.label),
            accent,
            meta,
            fg(theme, "muted"),
            header_bg,
        ));
        lines.push(BlockLine::rule(width_cols, border, header_bg));
        let body = context_block_text(snapshot, round, &block);
        let body_lines = fence_aware_lines(&body, theme, inner_w);
        if body_lines.is_empty() {
            lines.push(BlockLine::text(
                "(empty block)",
                fg(theme, "muted"),
                body_bg,
                2,
            ));
        } else {
            for line in body_lines {
                if let Some(spans) = line.spans {
                    lines.push(BlockLine::spans(spans, fg(theme, "text"), body_bg, 2));
                } else {
                    lines.push(BlockLine::text(line.text, fg(theme, "text"), body_bg, 2));
                }
            }
        }
        lines.push(BlockLine::rule(width_cols, border, body_bg));
        lines.push(BlockLine::text("", fg(theme, "text"), body_bg, 0));
        ranges.push((start, lines.len()));
    }
    (lines, ranges)
}

pub(crate) fn render_context(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
    regions: &mut crate::render::HitMap,
) {
    let rounds = context_rounds(snapshot);
    let _ = heading(
        buffer,
        theme,
        area,
        "Context",
        "Exact messages sent to the model plus injected prompt fragments. Up/Down jumps labels, Left/Right switches round.",
        Some("[ Copy round ]"),
    );
    let status_y = area.bottom().saturating_sub(1);
    let mut y = area.y + 3;
    let ctx = snapshot.get("context").unwrap_or(&Value::Null);
    if ctx.get("used").is_some() || ctx.get("window").is_some() || ctx.get("percent").is_some() {
        let percent_label = crate::render::context_percent_label(ctx);
        let used = ctx.get("used").and_then(Value::as_u64);
        let window = ctx.get("window").and_then(Value::as_u64).unwrap_or(0);
        let line = match used {
            Some(used) => format!(
                "context {percent_label} \u{00b7} {} / {} tokens",
                thousands(used),
                thousands(window)
            ),
            None => format!(
                "context {percent_label} \u{00b7} unmeasured (window {} tokens)",
                thousands(window)
            ),
        };
        write(
            buffer,
            area.x + 1,
            y,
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
                y + 1,
                &parts.join(" \u{00b7} "),
                area.w.saturating_sub(2),
                fg(theme, "muted"),
            );
        }
        y += context_summary_height(snapshot);
    }
    let selected = if rounds.is_empty() {
        0
    } else {
        view.context_selected.min(rounds.len() - 1)
    };
    let round = rounds.get(selected);
    let blocks = context_blocks(snapshot, round);
    if blocks.is_empty() {
        let body = Rect::new(area.x, y, area.w, status_y.saturating_sub(y));
        empty_state(
            buffer,
            theme,
            body,
            "No context rounds captured yet",
            "Messages appear here once a turn reaches the model.",
        );
        return;
    }
    let selected_block = view
        .context_block_selected
        .min(blocks.len().saturating_sub(1));
    let (outline_h, chips) = context_outline_rows(&blocks, area.w.saturating_sub(2));
    let outline_y = y;
    for (row, x, chip_w, index) in chips {
        let chip_text = format!(
            " {} {} ",
            context_block_icon(&blocks[index].kind),
            blocks[index].label
        );
        let chip_text = clip(&chip_text, chip_w);
        let active = index == selected_block;
        let chip_bg = if active {
            solid(theme, "selection", "text")
        } else {
            solid(theme, "surface", "text")
        };
        let chip_style = if active {
            fg(theme, "accent").bold()
        } else {
            fg(theme, "muted")
        };
        fill(
            buffer,
            Rect::new(area.x + 2 + x, outline_y + row, chip_w, 1),
            chip_bg,
        );
        write(
            buffer,
            area.x + 2 + x,
            outline_y + row,
            &chip_text,
            chip_w,
            chip_style,
        );
        regions.push(
            format!("context:block:{index}"),
            Rect::new(area.x + 2 + x, outline_y + row, chip_w, 1),
        );
    }
    y += outline_h;
    if y < status_y {
        rule(buffer, area.x, y, area.w, '\u{2500}', fg(theme, "border"));
        y += 1;
    }
    let body = Rect::new(area.x, y, area.w, status_y.saturating_sub(y));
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
    let block_label = blocks
        .get(selected_block)
        .map_or("", |block| block.label.as_str());
    let scope = if rounds.is_empty() {
        String::from("instructions")
    } else {
        format!("round {}/{}", selected + 1, rounds.len())
    };
    let indicator = format!(
        "{scope} \u{00b7} {}/{} {} \u{00b7} line {}/{} ",
        if blocks.is_empty() {
            0
        } else {
            selected_block + 1
        },
        blocks.len(),
        clip(block_label, 22),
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
            let body_y = context_body_top(snapshot, view, area);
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
                view,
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
            if rounds.is_empty()
                && !snapshot
                    .get("instructions")
                    .and_then(Value::as_array)
                    .is_some_and(|items| !items.is_empty())
            {
                return 0;
            }
            let selected = if rounds.is_empty() {
                0
            } else {
                view.context_selected.min(rounds.len() - 1)
            };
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
                view,
                key,
            );
            (document, selected)
        }
        crate::tabs::Tab::Context => {
            let rounds = context_rounds(snapshot);
            if rounds.is_empty()
                && !snapshot
                    .get("instructions")
                    .and_then(Value::as_array)
                    .is_some_and(|items| !items.is_empty())
            {
                return 0;
            }
            let selected = if rounds.is_empty() {
                0
            } else {
                view.context_selected.min(rounds.len() - 1)
            };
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
            let block = view
                .context_block_selected
                .min(document.ranges.len().saturating_sub(1));
            let max_scroll = document.lines.len().saturating_sub(body_h);
            let Some((start, _)) = document.ranges.get(block).copied() else {
                return 0;
            };
            return start.min(max_scroll);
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
