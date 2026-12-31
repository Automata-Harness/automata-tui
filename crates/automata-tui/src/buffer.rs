//! A 2D cell grid with minimal dirty-cell ANSI output.

use std::fmt::Write as _;

/// Whether an ANSI diff emits colour styling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffColour {
    /// Compare styles and emit SGR colour escapes.
    Colour,
    /// Compare glyphs only and omit colour escapes.
    Plain,
}

impl DiffColour {
    /// Whether colour styling is emitted.
    #[must_use]
    pub const fn is_colour(self) -> bool {
        matches!(self, Self::Colour)
    }
}

/// Which side of a cell an SGR escape colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SgrTarget {
    Foreground,
    Background,
}

impl SgrTarget {
    const fn is_foreground(self) -> bool {
        matches!(self, Self::Foreground)
    }
}

/// A truecolour RGB value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Colour {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Colour {
    #[must_use]
    pub fn hex(value: &str) -> Self {
        const fn nibble(byte: u8) -> u8 {
            match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => 0,
            }
        }
        let raw = value.strip_prefix('#').unwrap_or(value);
        let bytes = raw.as_bytes();
        if bytes.len() == 6 {
            Self {
                r: nibble(bytes[0]) * 16 + nibble(bytes[1]),
                g: nibble(bytes[2]) * 16 + nibble(bytes[3]),
                b: nibble(bytes[4]) * 16 + nibble(bytes[5]),
            }
        } else {
            Self {
                r: 255,
                g: 255,
                b: 255,
            }
        }
    }
}

fn push_style_attrs(out: &mut String, style: Style) {
    if style.is_bold() {
        out.push_str("\x1b[1m");
    }
    if style.is_dim() {
        out.push_str("\x1b[2m");
    }
    if style.is_italic() {
        out.push_str("\x1b[3m");
    }
    if style.is_underline() {
        out.push_str("\x1b[4m");
    }
    if style.is_reverse() {
        out.push_str("\x1b[7m");
    }
}

/// One style attribute bit set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Attrs(u8);

impl Attrs {
    /// Bold text.
    pub const BOLD: Self = Self(1);
    /// Dim text.
    pub const DIM: Self = Self(1 << 1);
    /// Italic text.
    pub const ITALIC: Self = Self(1 << 2);
    /// Underlined text.
    pub const UNDERLINE: Self = Self(1 << 3);
    /// Reverse video.
    pub const REVERSE: Self = Self(1 << 4);

    /// Whether every attribute in `other` is set in this set.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    const fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// Cell attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Style {
    /// Foreground colour.
    pub fg: Option<Colour>,
    /// Background colour.
    pub bg: Option<Colour>,
    /// Attribute flags.
    pub attrs: Attrs,
}

impl Style {
    /// Set the foreground colour.
    #[must_use]
    pub const fn fg(mut self, colour: Colour) -> Self {
        self.fg = Some(colour);
        self
    }

    /// Set the background colour.
    #[must_use]
    pub const fn bg(mut self, colour: Colour) -> Self {
        self.bg = Some(colour);
        self
    }

    /// Enable bold.
    #[must_use]
    pub const fn bold(mut self) -> Self {
        self.attrs.insert(Attrs::BOLD);
        self
    }

    /// Enable dim.
    #[must_use]
    pub const fn dim(mut self) -> Self {
        self.attrs.insert(Attrs::DIM);
        self
    }

    /// Enable italic.
    #[must_use]
    pub const fn italic(mut self) -> Self {
        self.attrs.insert(Attrs::ITALIC);
        self
    }

    /// Enable underline.
    #[must_use]
    pub const fn underline(mut self) -> Self {
        self.attrs.insert(Attrs::UNDERLINE);
        self
    }

    /// Enable reverse video.
    #[must_use]
    pub const fn reverse(mut self) -> Self {
        self.attrs.insert(Attrs::REVERSE);
        self
    }

    /// Whether bold is set.
    #[must_use]
    pub const fn is_bold(self) -> bool {
        self.attrs.contains(Attrs::BOLD)
    }

    /// Whether dim is set.
    #[must_use]
    pub const fn is_dim(self) -> bool {
        self.attrs.contains(Attrs::DIM)
    }

    /// Whether italic is set.
    #[must_use]
    pub const fn is_italic(self) -> bool {
        self.attrs.contains(Attrs::ITALIC)
    }

    /// Whether underline is set.
    #[must_use]
    pub const fn is_underline(self) -> bool {
        self.attrs.contains(Attrs::UNDERLINE)
    }

    /// Whether reverse video is set.
    #[must_use]
    pub const fn is_reverse(self) -> bool {
        self.attrs.contains(Attrs::REVERSE)
    }
}

/// One character cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub style: Style,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            style: Style::default(),
        }
    }
}

/// A rectangular cell buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellBuffer {
    width: usize,
    height: usize,
    cells: Vec<Cell>,
    cursor_x: usize,
    cursor_y: usize,
}

impl CellBuffer {
    #[must_use]
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            cells: vec![Cell::default(); width * height],
            cursor_x: 0,
            cursor_y: 0,
        }
    }

    #[must_use]
    pub const fn width(&self) -> usize {
        self.width
    }
    #[must_use]
    pub const fn height(&self) -> usize {
        self.height
    }
    #[must_use]
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    #[must_use]
    pub fn cell(&self, x: usize, y: usize) -> Option<&Cell> {
        if x < self.width && y < self.height {
            Some(&self.cells[y * self.width + x])
        } else {
            None
        }
    }

    /// Restyle an existing cell without changing its glyph or background.
    pub fn set_style(&mut self, x: usize, y: usize, style: Style) {
        if x < self.width && y < self.height {
            let cell = &mut self.cells[y * self.width + x];
            cell.style = style;
        }
    }

    pub fn set(&mut self, x: usize, y: usize, ch: char, style: Style) {
        if x < self.width && y < self.height {
            let index = y * self.width + x;
            // Glyph/style overrides normally carry only a foreground colour.
            // Inherit the painted cell background so themed light surfaces do
            // not fall back to the terminal default behind individual glyphs.
            let mut style = style;
            if style.bg.is_none() {
                style.bg = self.cells[index].style.bg;
            }
            self.cells[index] = Cell { ch, style };
        }
    }

    /// Write `text` at `(x, y)`, clipping at `max_width` terminal columns.
    /// Returns the number of columns written.
    pub fn write_text(
        &mut self,
        x: usize,
        y: usize,
        text: &str,
        max_width: usize,
        style: Style,
    ) -> usize {
        let mut column = 0;
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                break;
            }
            let width = if ch.is_ascii() {
                1
            } else {
                unicode_width::UnicodeWidthChar::width(ch)
                    .unwrap_or(1)
                    .max(1)
            };
            if column + width > max_width || x + column >= self.width {
                break;
            }
            self.set(x + column, y, ch, style);
            column += width;
            if width > 1 {
                for offset in 1..width {
                    if x + column - width + offset < self.width {
                        self.set(x + column - width + offset, y, ' ', style);
                    }
                }
            }
        }
        column
    }

    /// Text of one row without styles.
    #[must_use]
    pub fn row_text(&self, y: usize) -> String {
        if y >= self.height {
            return String::new();
        }
        let mut row = String::new();
        for x in 0..self.width {
            let cell = &self.cells[y * self.width + x];
            if cell.ch != '\0' {
                row.push(cell.ch);
            }
        }
        row.trim_end().to_owned()
    }

    /// Plain text frame for golden-frame tests.
    #[must_use]
    pub fn as_text(&self) -> String {
        (0..self.height)
            .map(|y| self.row_text(y))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Cells that differ from `previous`, as `(x, y)`.
    #[must_use]
    pub fn diff(&self, previous: &Self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for y in 0..self.height {
            for x in 0..self.width {
                let index = y * self.width + x;
                if self.cells[index] != previous.cells[index] {
                    out.push((x, y));
                }
            }
        }
        out
    }

    /// Minimal ANSI diff writing only changed cells.
    #[must_use]
    pub fn ansi_diff(&self, previous: &Self) -> String {
        self.ansi_diff_with(previous, DiffColour::Colour)
    }

    /// Minimal cell diff with cursor positioning, optionally without colour.
    ///
    /// Cursor movement is always emitted explicitly so raw mode never relies
    /// on newline translation (raw mode disables `ONLCR`, so a bare `\n` moves
    /// down without returning to column zero). When `colour` is
    /// `DiffColour::Plain`, the diff compares characters only and omits SGR
    /// escapes; callers clear the screen before a full repaint.
    #[must_use]
    pub fn ansi_diff_with(&self, previous: &Self, colour: DiffColour) -> String {
        let blank;
        let previous = if self.width == previous.width && self.height == previous.height {
            previous
        } else {
            blank = Self::new(self.width, self.height);
            &blank
        };
        let mut out = String::new();
        let mut current_style: Option<Style> = None;
        let mut last_pos: Option<(usize, usize)> = None;
        let mut emitted = false;
        for y in 0..self.height {
            for x in 0..self.width {
                let index = y * self.width + x;
                let cell = &self.cells[index];
                let differs = if colour.is_colour() {
                    *cell != previous.cells[index]
                } else {
                    cell.ch != previous.cells[index].ch
                };
                if !differs {
                    continue;
                }
                // A wide character occupies the cell to its right as a blank
                // continuation cell. Writing that blank after the wide glyph would
                // advance the terminal an extra column and corrupt following rows.
                if x > 0 && cell.ch == ' ' && !crate::fault::active("wide-continuation") {
                    let left = &self.cells[y * self.width + x - 1];
                    if char_width(left.ch) > 1 {
                        continue;
                    }
                }
                let move_cursor = !matches!(last_pos, Some((lx, ly)) if ly == y && lx + 1 == x);
                if move_cursor {
                    let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
                }
                if colour.is_colour() && current_style != Some(cell.style) {
                    out.push_str("\x1b[0m");
                    if let Some(fg) = cell.style.fg {
                        let _ = write!(out, "\x1b[38;2;{};{};{}m", fg.r, fg.g, fg.b);
                    }
                    if let Some(bg) = cell.style.bg {
                        let _ = write!(out, "\x1b[48;2;{};{};{}m", bg.r, bg.g, bg.b);
                    }
                    push_style_attrs(&mut out, cell.style);
                    current_style = Some(cell.style);
                }
                out.push(cell.ch);
                let width = char_width(cell.ch);
                last_pos = Some((x + width - 1, y));
                emitted = true;
            }
        }
        if colour.is_colour() && emitted {
            out.push_str("\x1b[0m");
        }
        out
    }

    /// Move the internal cursor (used by small tests).
    pub fn cursor(&mut self, x: usize, y: usize) {
        self.cursor_x = x.min(self.width.saturating_sub(1));
        self.cursor_y = y.min(self.height.saturating_sub(1));
    }

    #[must_use]
    pub const fn cursor_position(&self) -> (usize, usize) {
        (self.cursor_x, self.cursor_y)
    }

    /// Render the whole frame with ANSI colours.
    #[must_use]
    pub fn ansi_full(&self) -> String {
        let blank = Self::new(self.width, self.height);
        self.ansi_diff(&blank)
    }

    /// Render a diff for a negotiated colour profile.
    #[must_use]
    pub fn ansi_diff_profile(
        &self,
        previous: &Self,
        profile: automata_ui::ColourProfile,
        base_bg: Option<Colour>,
    ) -> String {
        match profile {
            automata_ui::ColourProfile::Truecolor => {
                self.ansi_diff_with(previous, DiffColour::Colour)
            }
            automata_ui::ColourProfile::Ansi256 => {
                self.ansi_diff_quantized(previous, automata_ui::ColourProfile::Ansi256)
            }
            automata_ui::ColourProfile::Ansi16 => {
                self.ansi_diff_quantized(previous, automata_ui::ColourProfile::Ansi16)
            }
            automata_ui::ColourProfile::Mono => self.ansi_diff_mono(previous, base_bg),
        }
    }

    /// Render the whole frame for a negotiated colour profile.
    #[must_use]
    pub fn ansi_full_profile(
        &self,
        profile: automata_ui::ColourProfile,
        base_bg: Option<Colour>,
    ) -> String {
        let blank = Self::new(self.width, self.height);
        self.ansi_diff_profile(&blank, profile, base_bg)
    }

    fn ansi_diff_quantized(&self, previous: &Self, profile: automata_ui::ColourProfile) -> String {
        let blank;
        let previous = if self.width == previous.width && self.height == previous.height {
            previous
        } else {
            blank = Self::new(self.width, self.height);
            &blank
        };
        let mut out = String::new();
        let mut current_style: Option<Style> = None;
        let mut last_pos: Option<(usize, usize)> = None;
        for y in 0..self.height {
            for x in 0..self.width {
                let index = y * self.width + x;
                let cell = &self.cells[index];
                if self.cells[index] == previous.cells[index] {
                    continue;
                }
                if x > 0
                    && cell.ch == ' '
                    && !crate::fault::active("wide-continuation")
                    && char_width(self.cells[index - 1].ch) > 1
                {
                    continue;
                }
                let move_cursor = !matches!(last_pos, Some((lx, ly)) if ly == y && lx + 1 == x);
                if move_cursor {
                    let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
                }
                if current_style != Some(cell.style) {
                    out.push_str("\x1b[0m");
                    if let Some(fg) = cell.style.fg {
                        out.push_str(&sgr_colour(profile, fg, SgrTarget::Foreground));
                    }
                    if let Some(bg) = cell.style.bg {
                        out.push_str(&sgr_colour(profile, bg, SgrTarget::Background));
                    }
                    push_style_attrs(&mut out, cell.style);
                    current_style = Some(cell.style);
                }
                out.push(cell.ch);
                let width = char_width(cell.ch);
                last_pos = Some((x + width - 1, y));
            }
        }
        out.push_str("\x1b[0m");
        out
    }

    fn ansi_diff_mono(&self, previous: &Self, base_bg: Option<Colour>) -> String {
        let blank;
        let previous = if self.width == previous.width && self.height == previous.height {
            previous
        } else {
            blank = Self::new(self.width, self.height);
            &blank
        };
        let mut out = String::new();
        let mut last_pos: Option<(usize, usize)> = None;
        let mut current: Option<(bool, bool, bool, bool, bool)> = None;
        for y in 0..self.height {
            for x in 0..self.width {
                let index = y * self.width + x;
                let cell = &self.cells[index];
                let reverse = cell.style.is_reverse()
                    || (cell.style.bg.is_some() && cell.style.bg != base_bg);
                let attrs = (
                    cell.style.is_bold(),
                    cell.style.is_dim(),
                    cell.style.is_italic(),
                    cell.style.is_underline(),
                    reverse,
                );
                let prev = &previous.cells[index];
                let prev_reverse = prev.style.is_reverse()
                    || (prev.style.bg.is_some() && prev.style.bg != base_bg);
                let prev_attrs = (
                    prev.style.is_bold(),
                    prev.style.is_dim(),
                    prev.style.is_italic(),
                    prev.style.is_underline(),
                    prev_reverse,
                );
                if cell.ch == prev.ch && attrs == prev_attrs {
                    continue;
                }
                if x > 0
                    && cell.ch == ' '
                    && !crate::fault::active("wide-continuation")
                    && char_width(self.cells[index - 1].ch) > 1
                {
                    continue;
                }
                let move_cursor = !matches!(last_pos, Some((lx, ly)) if ly == y && lx + 1 == x);
                if move_cursor {
                    let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
                }
                if current != Some(attrs) {
                    out.push_str("\x1b[0m");
                    if attrs.0 {
                        out.push_str("\x1b[1m");
                    }
                    if attrs.1 {
                        out.push_str("\x1b[2m");
                    }
                    if attrs.2 {
                        out.push_str("\x1b[3m");
                    }
                    if attrs.3 {
                        out.push_str("\x1b[4m");
                    }
                    if attrs.4 {
                        out.push_str("\x1b[7m");
                    }
                    current = Some(attrs);
                }
                out.push(cell.ch);
                let width = char_width(cell.ch);
                last_pos = Some((x + width - 1, y));
            }
        }
        if !out.is_empty() {
            out.push_str("\x1b[0m");
        }
        out
    }
}

fn sgr_colour(profile: automata_ui::ColourProfile, colour: Colour, target: SgrTarget) -> String {
    let rgb = (colour.r, colour.g, colour.b);
    match profile {
        automata_ui::ColourProfile::Ansi256 => {
            let index = automata_ui::colour::nearest_ansi256(rgb);
            if target.is_foreground() {
                format!("\x1b[38;5;{index}m")
            } else {
                format!("\x1b[48;5;{index}m")
            }
        }
        automata_ui::ColourProfile::Ansi16 => {
            let index = automata_ui::colour::nearest_ansi16(rgb);
            let code = if target.is_foreground() {
                if index < 8 {
                    30 + index
                } else {
                    90 + (index - 8)
                }
            } else if index < 8 {
                40 + index
            } else {
                100 + (index - 8)
            };
            format!("\x1b[{code}m")
        }
        _ => {
            if target.is_foreground() {
                format!("\x1b[38;2;{};{};{}m", colour.r, colour.g, colour.b)
            } else {
                format!("\x1b[48;2;{};{};{}m", colour.r, colour.g, colour.b)
            }
        }
    }
}

fn char_width(ch: char) -> usize {
    if ch.is_ascii() {
        return 1;
    }
    unicode_width::UnicodeWidthChar::width(ch)
        .unwrap_or(1)
        .max(1)
}

#[cfg(test)]
mod tests {
    use super::{CellBuffer, DiffColour, Style};

    #[test]
    fn write_text_clips_and_rows_trim() {
        let mut buffer = CellBuffer::new(8, 2);
        let written = buffer.write_text(0, 0, "hello world", 5, Style::default());
        assert_eq!(written, 5);
        assert_eq!(buffer.row_text(0), "hello");
    }

    #[test]
    fn diff_returns_only_changed_cells() {
        let before = CellBuffer::new(4, 1);
        let mut after = before.clone();
        after.set(1, 0, 'x', Style::default());
        assert_eq!(after.diff(&before), vec![(1, 0)]);
        let ansi = after.ansi_diff(&before);
        assert!(ansi.contains("\x1b[1;2H"));
        assert!(ansi.contains('x'));
        assert!(!ansi.contains(' ') || ansi.starts_with("\x1b[1;2H"));
    }

    #[test]
    fn plain_diff_uses_cursor_moves_not_newlines() {
        let before = CellBuffer::new(4, 2);
        let mut after = before.clone();
        after.set(0, 0, 'a', Style::default());
        after.set(3, 1, 'z', Style::default());
        let ansi = after.ansi_diff_with(&before, DiffColour::Plain);
        assert!(
            !ansi.contains('\n') && !ansi.contains("\x1b[38;"),
            "plain diff: {ansi:?}"
        );
        assert!(ansi.contains("\x1b[1;1Ha"), "home cursor: {ansi:?}");
        assert!(ansi.contains("\x1b[2;4Hz"), "absolute cursor: {ansi:?}");
    }

    #[test]
    fn wide_glyph_does_not_emit_its_continuation_cell() {
        let before = CellBuffer::new(6, 1);
        let mut after = before.clone();
        after.write_text(0, 0, "界a", 6, Style::default());
        let ansi = after.ansi_diff_with(&before, DiffColour::Plain);
        assert!(ansi.contains('界'));
        assert!(
            !ansi.contains("界 "),
            "continuation must not follow wide glyph: {ansi:?}"
        );
        assert!(ansi.contains('a'));
    }
}
