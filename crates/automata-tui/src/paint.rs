//! Shared cell-painting helpers for TUI layouts and views.

use automata_ui::Theme;
use automata_ui::tokens::{self, AnsiColour, ButtonVariant, SemanticCellKind, StatusTone};

use crate::buffer::{CellBuffer, Colour, Style};
use crate::highlighter::{self, Language, SyntaxRole};
use crate::options::Transparency;

/// A rectangular cell area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl Rect {
    #[must_use]
    pub const fn new(x: usize, y: usize, w: usize, h: usize) -> Self {
        Self { x, y, w, h }
    }

    #[must_use]
    pub const fn right(&self) -> usize {
        self.x + self.w
    }

    #[must_use]
    pub const fn bottom(&self) -> usize {
        self.y + self.h
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }
}

#[must_use]
pub fn colour(theme: &Theme, role: &str) -> Colour {
    Colour::hex(theme.tokens.role(role).unwrap_or(&theme.tokens.text))
}

/// Shared status tone style.
#[must_use]
pub fn status_tone_style(theme: &Theme, tone: StatusTone) -> Style {
    fg(theme, tone.token_role()).bold()
}

/// Shared ANSI 16-colour style.
#[must_use]
pub fn ansi_style(theme: &Theme, colour: AnsiColour) -> Style {
    let resolved = tokens::ansi_style(theme, colour);
    let style = Style::default().fg(Colour::hex(&resolved.colour));
    if resolved.bold { style.bold() } else { style }
}

/// Shared semantic transcript cell style.
#[must_use]
pub fn semantic_cell_style(theme: &Theme, kind: SemanticCellKind) -> Style {
    let resolved = tokens::semantic_cell_style(theme, kind);
    Style::default()
        .fg(Colour::hex(&resolved.text_colour))
        .bg(Colour::hex(&resolved.background_colour))
}

/// Shared status badge style.
#[must_use]
pub fn badge_style(theme: &Theme, tone: StatusTone) -> Style {
    let resolved = tokens::badge_style(theme, tone);
    Style::default()
        .fg(Colour::hex(&resolved.fg_colour))
        .bg(Colour::hex(&resolved.bg_colour))
}

/// Shared button variant style.
#[must_use]
pub fn button_style(theme: &Theme, variant: ButtonVariant) -> Style {
    let resolved = tokens::button_style(theme, variant);
    Style::default()
        .fg(Colour::hex(&resolved.fg_colour))
        .bg(Colour::hex(&resolved.bg_colour))
}

/// Shared focus ring style.
#[must_use]
pub fn focus_style(theme: &Theme) -> Style {
    let ring = tokens::focus_ring(theme);
    Style::default().fg(Colour::hex(&ring.colour)).bold()
}

#[must_use]
pub fn fg(theme: &Theme, role: &str) -> Style {
    Style::default().fg(colour(theme, role))
}

#[must_use]
pub fn solid(theme: &Theme, bg_role: &str, fg_role: &str) -> Style {
    Style::default()
        .fg(colour(theme, fg_role))
        .bg(colour(theme, bg_role))
}

/// A widget surface style that drops its background when transparency is on.
///
/// Use this for widgets that follow the transparent-background preference.
/// Widgets that stay opaque (session tabs, modals, selection rows) keep
/// `solid` regardless of the preference.
#[must_use]
pub fn widget_surface(
    theme: &Theme,
    transparency: Transparency,
    bg_role: &str,
    fg_role: &str,
) -> Style {
    if transparency.is_transparent() {
        fg(theme, fg_role)
    } else {
        solid(theme, bg_role, fg_role)
    }
}

/// Paint a whole rectangle with a filled space style.
pub fn fill(buffer: &mut CellBuffer, rect: Rect, style: Style) {
    if rect.is_empty() {
        return;
    }
    for y in rect.y..rect.bottom().min(buffer.height()) {
        for x in rect.x..rect.right().min(buffer.width()) {
            buffer.set(x, y, ' ', style);
        }
    }
}

/// Fill a horizontal line with a repeated character.
pub fn rule(buffer: &mut CellBuffer, x: usize, y: usize, width: usize, ch: char, style: Style) {
    if y >= buffer.height() {
        return;
    }
    for offset in 0..width {
        if x + offset >= buffer.width() {
            break;
        }
        buffer.set(x + offset, y, ch, style);
    }
}

/// Clip text to `max_width` columns, appending an ellipsis when truncated.
#[must_use]
pub fn clip_ellipsis(text: &str, max_width: usize) -> String {
    if width(text) <= max_width {
        return text.to_owned();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return String::from("…");
    }
    let mut out = clip(text, max_width - 1);
    out.push('…');
    out
}

/// Write text clipped to `max_width` columns with an ellipsis on truncation.
pub fn write_ellipsis(
    buffer: &mut CellBuffer,
    x: usize,
    y: usize,
    text: &str,
    max_width: usize,
    style: Style,
) {
    let fitted = clip_ellipsis(text, max_width);
    write(buffer, x, y, &fitted, max_width, style);
}

#[must_use]
pub fn width(text: &str) -> usize {
    if text.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        return text.len();
    }
    unicode_width::UnicodeWidthStr::width(text)
}

/// Clip text to a display column width without splitting wide glyphs.
#[must_use]
pub fn clip(text: &str, max_width: usize) -> String {
    if text.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        let end = max_width.min(text.len());
        return text[..end].to_owned();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch)
            .unwrap_or(1)
            .max(1);
        if used + cw > max_width {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out
}

/// Write text clipped to `max_width` display columns.
pub fn write(
    buffer: &mut CellBuffer,
    x: usize,
    y: usize,
    text: &str,
    max_width: usize,
    style: Style,
) -> usize {
    buffer.write_text(x, y, text, max_width, style)
}

/// Write text right-aligned within `[x, x + max_width)`; returns start column.
pub fn write_right(
    buffer: &mut CellBuffer,
    x: usize,
    y: usize,
    max_width: usize,
    text: &str,
    style: Style,
) -> usize {
    let text_width = width(text);
    let start = x + max_width.saturating_sub(text_width);
    write(buffer, start, y, text, max_width, style)
}

/// Write text on a filled background strip, padding the remainder of `width`.
pub fn write_strip(
    buffer: &mut CellBuffer,
    x: usize,
    y: usize,
    text: &str,
    width: usize,
    style: Style,
) {
    if y >= buffer.height() || width == 0 {
        return;
    }
    for offset in 0..width {
        if x + offset >= buffer.width() {
            break;
        }
        buffer.set(x + offset, y, ' ', style);
    }
    let _ = buffer.write_text(x, y, text, width, style);
}

/// Write a left and right segment on the same filled row.
pub fn write_row_ends(
    buffer: &mut CellBuffer,
    x: usize,
    y: usize,
    row_width: usize,
    left: &str,
    right: &str,
    style: Style,
) {
    if row_width == 0 || y >= buffer.height() {
        return;
    }
    for offset in 0..row_width {
        if x + offset >= buffer.width() {
            break;
        }
        buffer.set(x + offset, y, ' ', style);
    }
    let right = clip(right, row_width);
    let right_width = width(&right);
    let left_width = row_width.saturating_sub(right_width + 1);
    let _ = buffer.write_text(x, y, &clip(left, left_width), left_width, style);
    let _ = buffer.write_text(
        x + row_width.saturating_sub(right_width),
        y,
        &right,
        right_width,
        style,
    );
}

/// Characters that can host a soft break inside an overlong word (paths,
/// URLs, hyphenated or dotted identifiers) without splitting a plain word.
#[must_use]
pub const fn is_soft_wrap_break(ch: char) -> bool {
    matches!(
        ch,
        '/' | '\\'
            | '-'
            | '_'
            | '.'
            | ':'
            | ','
            | ';'
            | '='
            | '&'
            | '?'
            | '#'
            | '|'
            | ')'
            | ']'
            | '}'
    )
}

fn word_pieces(word: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut start = 0;
    for (index, ch) in word.char_indices() {
        if is_soft_wrap_break(ch) {
            let end = index + ch.len_utf8();
            pieces.push(&word[start..end]);
            start = end;
        }
    }
    if start < word.len() {
        pieces.push(&word[start..]);
    }
    pieces
}

/// Word-wrap text while preserving explicit newlines and whole words.
///
/// Words are moved to the next line intact. Only a word wider than the whole
/// line is split, and then only at soft punctuation boundaries; an
/// unbreakable token stays on one line instead of being cut mid-character.
#[must_use]
pub fn wrap(text: &str, max_width: usize) -> Vec<String> {
    if max_width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_width = 0;
        let words: Vec<&str> = raw.split_whitespace().collect();
        if words.is_empty() {
            lines.push(String::new());
            continue;
        }
        for word in words {
            let word_width = width(word);
            if word_width <= max_width {
                let space = usize::from(!current.is_empty());
                if current_width + space + word_width > max_width && !current.is_empty() {
                    lines.push(std::mem::take(&mut current));
                    current_width = 0;
                }
                if !current.is_empty() {
                    current.push(' ');
                    current_width += 1;
                }
                current.push_str(word);
                current_width += word_width;
            } else {
                if !current.is_empty() {
                    lines.push(std::mem::take(&mut current));
                    current_width = 0;
                }
                for piece in word_pieces(word) {
                    let piece_width = width(piece);
                    if piece_width > max_width {
                        for ch in piece.chars() {
                            let cw = unicode_width::UnicodeWidthChar::width(ch)
                                .unwrap_or(1)
                                .max(1);
                            if current_width + cw > max_width && !current.is_empty() {
                                lines.push(std::mem::take(&mut current));
                                current_width = 0;
                            }
                            current.push(ch);
                            current_width += cw;
                        }
                        continue;
                    }
                    if current_width > 0 && current_width + piece_width > max_width {
                        lines.push(std::mem::take(&mut current));
                        current_width = 0;
                    }
                    current.push_str(piece);
                    current_width += piece_width;
                }
            }
        }
        lines.push(current);
    }
    lines
}

#[must_use]
pub fn syntax_style(theme: &Theme, role: SyntaxRole) -> Style {
    let resolved = theme.syntax_style(role.token_name());
    let mut style = Style::default().fg(Colour::hex(&resolved.fg));
    if let Some(bg) = &resolved.bg {
        style.bg = Some(Colour::hex(bg));
    }
    if resolved.bold {
        style = style.bold();
    }
    if resolved.dim {
        style = style.dim();
    }
    if resolved.italic {
        style = style.italic();
    }
    if resolved.underline {
        style = style.underline();
    }
    if resolved.reverse {
        style = style.reverse();
    }
    style
}

/// Syntax-highlighted code lines clipped to `max_width`.
#[must_use]
pub fn highlighted_code_lines(
    source: &str,
    theme: &Theme,
    max_width: usize,
) -> Vec<Vec<(String, Style)>> {
    highlighted_code_lines_for(source, Language::Python, theme, max_width)
}

/// Syntax-highlighted code lines for an explicit language.
#[must_use]
pub fn highlighted_code_lines_for(
    source: &str,
    language: Language,
    theme: &Theme,
    max_width: usize,
) -> Vec<Vec<(String, Style)>> {
    styled_lines(highlighter::highlight(source, language), theme, max_width)
}

/// Theme-styled lexical fallback lines for languages without a bundled AST.
#[must_use]
pub fn highlighted_fallback_lines(
    source: &str,
    theme: &Theme,
    max_width: usize,
) -> Vec<Vec<(String, Style)>> {
    styled_lines(highlighter::highlight_fallback(source), theme, max_width)
}

/// Highlighted lines for a fenced or labelled code block. Diff/patch
/// blocks use the unified-diff highlighter; unknown languages use the
/// theme-styled lexical fallback.
#[must_use]
pub fn highlighted_fence_lines(
    source: &str,
    label: &str,
    theme: &Theme,
    max_width: usize,
) -> Vec<Vec<(String, Style)>> {
    let normal = label.trim().to_ascii_lowercase();
    if matches!(normal.as_str(), "diff" | "patch") {
        return highlighted_diff_lines(source, theme, None, max_width)
            .into_iter()
            .map(|line| line.spans)
            .collect();
    }
    highlighted_lines(source, Language::detect(label), theme, max_width)
}

/// Highlight with an optional language, using the theme-styled lexical
/// fallback when no grammar is bundled.
#[must_use]
pub fn highlighted_lines(
    source: &str,
    language: Option<Language>,
    theme: &Theme,
    max_width: usize,
) -> Vec<Vec<(String, Style)>> {
    language.map_or_else(
        || highlighted_fallback_lines(source, theme, max_width),
        |language| highlighted_code_lines_for(source, language, theme, max_width),
    )
}

fn styled_lines(
    lines: Vec<highlighter::HighlightedLine>,
    theme: &Theme,
    max_width: usize,
) -> Vec<Vec<(String, Style)>> {
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let mut spans = Vec::new();
        let mut used = 0usize;
        for (text, role) in line {
            let style = role.map_or_else(|| fg(theme, "text"), |role| syntax_style(theme, role));
            let chunk_width = width(&text);
            if used + chunk_width > max_width {
                let remaining = max_width.saturating_sub(used);
                let clipped = clip(&text, remaining);
                if !clipped.is_empty() {
                    spans.push((clipped, style));
                }
                break;
            }
            used += chunk_width;
            spans.push((text, style));
        }
        out.push(spans);
    }
    out
}

/// One rendered diff line: gutter marker, syntax spans and semantic background.
#[derive(Debug, Clone)]
pub struct DiffLine {
    pub gutter: char,
    pub spans: Vec<(String, Style)>,
    pub background: Option<Colour>,
}

fn tint(theme: &Theme, other: &str, amount: f64) -> Colour {
    let base = automata_ui::colour::rgb_from_hex(&theme.tokens.bg).unwrap_or((0, 0, 0));
    let accent = automata_ui::colour::rgb_from_hex(other).unwrap_or(base);
    Colour::hex(&automata_ui::colour::hex_from_rgb(
        automata_ui::colour::mix(base, accent, amount),
    ))
}

struct DiffTints {
    add: Colour,
    remove: Colour,
    context: Colour,
}

struct DiffFlushContext<'a> {
    theme: &'a Theme,
    default_language: Option<Language>,
    max_width: usize,
    tints: DiffTints,
}

fn flush_diff_lines(
    out: &mut Vec<DiffLine>,
    filename: &str,
    old_lines: &[String],
    new_lines: &[String],
    display: &[(char, usize)],
    context: &DiffFlushContext<'_>,
) {
    if display.is_empty() {
        return;
    }
    let theme = context.theme;
    let language = Language::detect(filename).or(context.default_language);
    let old_source = old_lines.join("\n");
    let new_source = new_lines.join("\n");
    let old_hl = language.map_or_else(
        || highlighter::highlight_fallback(&old_source),
        |lang| highlighter::highlight(&old_source, lang),
    );
    let new_hl = language.map_or_else(
        || highlighter::highlight_fallback(&new_source),
        |lang| highlighter::highlight(&new_source, lang),
    );
    for (kind, index) in display {
        let source = match kind {
            '-' => old_hl.get(*index),
            '+' => new_hl.get(*index),
            _ => new_hl.get(*index).or_else(|| old_hl.get(*index)),
        };
        let mut spans = Vec::new();
        let bg_colour = match kind {
            '+' => Some(context.tints.add),
            '-' => Some(context.tints.remove),
            _ => Some(context.tints.context),
        };
        let gutter_base = match kind {
            '+' => fg(theme, "diff-add").bold(),
            '-' => fg(theme, "diff-remove").bold(),
            _ => fg(theme, "muted"),
        };
        let gutter = Style {
            fg: gutter_base.fg,
            bg: bg_colour,
            attrs: gutter_base.attrs,
        };
        spans.push((format!("{kind} "), gutter));
        let mut used = 2usize;
        if let Some(line) = source {
            for (text, role) in line {
                let mut style =
                    role.map_or_else(|| fg(theme, "text"), |role| syntax_style(theme, role));
                style.bg = bg_colour;
                let chunk_w = width(text);
                if used + chunk_w > context.max_width {
                    let remaining = context.max_width.saturating_sub(used);
                    let clipped = clip(text, remaining);
                    if !clipped.is_empty() {
                        spans.push((clipped, style));
                    }
                    break;
                }
                used += chunk_w;
                spans.push((text.clone(), style));
            }
        }
        out.push(DiffLine {
            gutter: *kind,
            spans,
            background: bg_colour,
        });
    }
}

/// Parse a unified diff and syntax-highlight both sides per hunk/file.
///
/// Old and new sides are parsed separately so multi-line constructs retain
/// their AST context; each display line maps back to its side's highlighted
/// line. Added/removed lines keep their diff background tint while tokens use
/// the theme's syntax styles.
#[must_use]
pub fn highlighted_diff_lines(
    diff: &str,
    theme: &Theme,
    default_language: Option<Language>,
    max_width: usize,
) -> Vec<DiffLine> {
    let mut out = Vec::new();
    let mut filename = String::new();
    let mut old_lines: Vec<String> = Vec::new();
    let mut new_lines: Vec<String> = Vec::new();
    let mut display: Vec<(char, usize)> = Vec::new();
    let context = DiffFlushContext {
        theme,
        default_language,
        max_width,
        tints: DiffTints {
            add: tint(theme, &theme.tokens.diff_add, 0.16),
            remove: tint(theme, &theme.tokens.diff_remove, 0.16),
            context: Colour::hex(&theme.tokens.surface),
        },
    };
    for raw in diff.lines() {
        if let Some(rest) = raw.strip_prefix("+++ b/") {
            rest.trim().clone_into(&mut filename);
        } else if raw.starts_with("diff --git ") {
            flush_diff_lines(
                &mut out, &filename, &old_lines, &new_lines, &display, &context,
            );
            old_lines.clear();
            new_lines.clear();
            display.clear();
            if let Some(b) = raw
                .split_whitespace()
                .last()
                .and_then(|p| p.strip_prefix("b/"))
            {
                b.clone_into(&mut filename);
            }
        } else if raw.starts_with("@@") {
            flush_diff_lines(
                &mut out, &filename, &old_lines, &new_lines, &display, &context,
            );
            old_lines.clear();
            new_lines.clear();
            display.clear();
            let header_style = fg(theme, "accent").bold();
            out.push(DiffLine {
                gutter: '@',
                spans: vec![(raw.to_owned(), header_style)],
                background: None,
            });
        } else if let Some(rest) = raw.strip_prefix('+') {
            if raw.starts_with("+++") {
                continue;
            }
            let idx = new_lines.len();
            new_lines.push(rest.to_owned());
            display.push(('+', idx));
        } else if let Some(rest) = raw.strip_prefix('-') {
            if raw.starts_with("---") {
                continue;
            }
            let idx = old_lines.len();
            old_lines.push(rest.to_owned());
            display.push(('-', idx));
        } else {
            let rest = raw.strip_prefix(' ').unwrap_or(raw);
            let idx = new_lines.len();
            new_lines.push(rest.to_owned());
            old_lines.push(rest.to_owned());
            display.push((' ', idx));
        }
    }
    flush_diff_lines(
        &mut out, &filename, &old_lines, &new_lines, &display, &context,
    );
    out
}

/// Blit syntax spans starting at `(x, y)` within `max_width`; returns columns used.
pub fn write_spans(
    buffer: &mut CellBuffer,
    x: usize,
    y: usize,
    spans: &[(String, Style)],
    max_width: usize,
) -> usize {
    let mut column = 0usize;
    for (chunk, style) in spans {
        let remaining = max_width.saturating_sub(column);
        if remaining == 0 {
            break;
        }
        let written = buffer.write_text(x + column, y, chunk, remaining, *style);
        column += written;
    }
    column
}

/// Format an integer with comma thousands separators.
#[must_use]
pub fn thousands(value: u64) -> String {
    let raw = value.to_string();
    let mut out = String::new();
    for (index, ch) in raw.chars().enumerate() {
        if index > 0 && (raw.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Index selected in a list, clamped to the available length.
#[must_use]
pub fn selected_index(selected: usize, len: usize) -> usize {
    selected.min(len.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::{is_soft_wrap_break, wrap};

    #[test]
    fn wrap_breaks_long_paths_at_soft_boundaries() {
        assert!(is_soft_wrap_break('/'));
        assert!(!is_soft_wrap_break('a'));
        let lines = wrap("alpha some/very/long/path beta", 10);
        assert_eq!(lines, vec!["alpha", "some/very/", "long/path", "beta"]);
        assert_eq!(wrap("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap("one\n\ntwo", 10), vec!["one", "", "two"]);
    }
}
