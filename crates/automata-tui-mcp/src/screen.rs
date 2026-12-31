//! Headless terminal screen snapshots, SVG/PNG screenshots and screen diffs.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use font8x8::{BASIC_FONTS, BLOCK_FONTS, BOX_FONTS, UnicodeFonts};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vt100::{Color, Screen};

/// Whether a structured JSON snapshot includes the cell array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncludeCells {
    Included,
    Omitted,
}

impl IncludeCells {
    const fn includes_cells(self) -> bool {
        matches!(self, Self::Included)
    }
}

impl From<bool> for IncludeCells {
    fn from(include_cells: bool) -> Self {
        if include_cells {
            Self::Included
        } else {
            Self::Omitted
        }
    }
}

/// Emphasis flags for a terminal cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellEmphasis {
    pub bold: bool,
    pub dim: bool,
}

/// Decoration flags for a terminal cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellVisual {
    pub underline: bool,
    pub inverse: bool,
    #[serde(default)]
    pub italic: bool,
}

/// Layout flags for a terminal cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellLayout {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wide: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub continuation: bool,
}

/// One terminal cell in a structured snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellSnapshot {
    pub ch: String,
    pub fg: (u8, u8, u8),
    pub bg: (u8, u8, u8),
    #[serde(flatten)]
    pub emphasis: CellEmphasis,
    #[serde(flatten)]
    pub visual: CellVisual,
    #[serde(flatten)]
    pub layout: CellLayout,
}

/// A full screen snapshot with text, ANSI and metadata.
#[derive(Debug, Clone)]
pub struct ScreenSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub lines: Vec<String>,
    pub text: String,
    pub ansi: String,
    pub cursor: (u16, u16),
    pub cursor_hidden: bool,
    pub alternate_screen: bool,
    pub scrollback: usize,
    pub cells: Vec<Vec<CellSnapshot>>,
    pub cursor_style: String,
    pub cursor_blink: bool,
    pub title: Option<String>,
    pub clipboard: Option<String>,
    pub bells: u64,
    pub links: Vec<String>,
    pub modes: crate::terminal::TerminalModes,
    pub rows_wrapped: Vec<bool>,
    pub frame_seq: u64,
    pub frame_hash: String,
}

fn snapshot_cell(cell: Option<&vt100::Cell>) -> CellSnapshot {
    let Some(cell) = cell else {
        return CellSnapshot {
            ch: String::from(" "),
            fg: (230, 232, 238),
            bg: (13, 16, 23),
            emphasis: CellEmphasis {
                bold: false,
                dim: false,
            },
            visual: CellVisual {
                underline: false,
                inverse: false,
                italic: false,
            },
            layout: CellLayout {
                wide: false,
                continuation: false,
            },
        };
    };
    let contents = cell.contents();
    let ch = if contents.is_empty() {
        String::from(" ")
    } else {
        contents.to_owned()
    };
    let (fg, bg) = if cell.inverse() {
        (
            to_rgb(cell.bgcolor(), (230, 232, 238)),
            to_rgb(cell.fgcolor(), (13, 16, 23)),
        )
    } else {
        (
            to_rgb(cell.fgcolor(), (230, 232, 238)),
            to_rgb(cell.bgcolor(), (13, 16, 23)),
        )
    };
    CellSnapshot {
        ch,
        fg,
        bg,
        emphasis: CellEmphasis {
            bold: cell.bold(),
            dim: cell.dim(),
        },
        visual: CellVisual {
            underline: cell.underline(),
            inverse: cell.inverse(),
            italic: cell.italic(),
        },
        layout: CellLayout {
            wide: cell.is_wide(),
            continuation: cell.is_wide_continuation(),
        },
    }
}

impl ScreenSnapshot {
    /// Capture a `vt100::Screen` into our structured snapshot.
    #[must_use]
    pub fn capture(screen: &Screen) -> Self {
        let (rows, cols) = screen.size();
        let cols = usize::from(cols.get());
        let rows = usize::from(rows.get());
        let mut lines = Vec::with_capacity(rows);
        let mut cells = Vec::with_capacity(rows);
        for row in 0..rows {
            let mut line = String::new();
            let mut row_cells = Vec::with_capacity(cols);
            for col in 0..cols {
                let cell = snapshot_cell(screen.cell(
                    u16::try_from(row).unwrap_or(0),
                    u16::try_from(col).unwrap_or(0),
                ));
                if !cell.layout.continuation {
                    line.push_str(&cell.ch);
                }
                row_cells.push(cell);
            }
            lines.push(line);
            cells.push(row_cells);
        }
        // `contents()` includes full blank rows; trim trailing spaces per row for
        // stable text assertions while preserving leading layout.
        let lines: Vec<String> = lines
            .into_iter()
            .map(|line| line.trim_end_matches(' ').to_owned())
            .collect();
        let text = lines.join("\n");
        let ansi = screen.contents_formatted();
        Self {
            cols,
            rows,
            lines,
            text,
            ansi,
            cursor: screen.cursor_position(),
            cursor_hidden: screen.hide_cursor(),
            alternate_screen: screen.alternate_screen(),
            scrollback: screen.scrollback(),
            cells,
            cursor_style: "default".to_owned(),
            cursor_blink: false,
            title: None,
            clipboard: None,
            bells: 0,
            links: Vec::new(),
            modes: crate::terminal::TerminalModes::default(),
            rows_wrapped: (0..rows)
                .map(|row| screen.row_wrapped(u16::try_from(row).unwrap_or(0)))
                .collect(),
            frame_seq: 0,
            frame_hash: String::new(),
        }
    }

    /// Structured JSON representation (without the huge cells array by default).
    #[must_use]
    pub fn to_json(&self, include_cells: IncludeCells) -> Value {
        let mut value = json!({
            "cols": self.cols,
            "rows": self.rows,
            "lines": self.lines,
            "text": self.text,
            "ansi": self.ansi,
            "cursor": {"row": self.cursor.0, "col": self.cursor.1, "hidden": self.cursor_hidden},
            "alternate_screen": self.alternate_screen,
            "scrollback": self.scrollback,
            "cursor_style": self.cursor_style,
            "cursor_blink": self.cursor_blink,
            "title": self.title,
            "clipboard": self.clipboard,
            "bells": self.bells,
            "links": self.links,
            "modes": self.modes,
            "rows_wrapped": self.rows_wrapped,
            "frame_seq": self.frame_seq,
            "frame_hash": self.frame_hash,
        });
        if include_cells.includes_cells() {
            value["cells"] = serde_json::to_value(&self.cells).unwrap_or(Value::Null);
        }
        value
    }

    /// Find a cell containing `needle` as a contiguous horizontal substring.
    #[must_use]
    pub fn find_text(&self, needle: &str) -> Option<(u16, u16)> {
        for (row, line) in self.lines.iter().enumerate() {
            if let Some(col) = line.find(needle) {
                return Some((
                    u16::try_from(row).unwrap_or(0),
                    u16::try_from(col).unwrap_or(0),
                ));
            }
        }
        None
    }

    /// Render a deterministic PNG screenshot into `path`.
    ///
    /// Bold is smeared one pixel, italic is sheared, dim reduces intensity,
    /// reverse swaps foreground and background (the capture already swaps
    /// them), and box-drawing, block elements, braille and common symbols
    /// are drawn procedurally so screenshots match a real terminal.
    ///
    /// # Errors
    /// Returns an error when the file cannot be created or encoded.
    pub fn save_png(&self, path: &Path) -> Result<(), String> {
        const CELL_W: usize = 8;
        const CELL_H: usize = 16;
        let width = self.cols * CELL_W;
        let height = self.rows * CELL_H;
        let mut pixels = vec![0u8; width * height * 4];
        let mut raster = Raster {
            pixels: &mut pixels,
            width,
            height,
        };
        for (row, row_cells) in self.cells.iter().enumerate() {
            for (col, cell) in row_cells.iter().enumerate() {
                let x0 = col * CELL_W;
                let y0 = row * CELL_H;
                raster.fill_rect(x0, y0, CELL_W, CELL_H, cell.bg);
                let mut fg = cell.fg;
                if cell.emphasis.dim {
                    fg = (
                        u8::try_from(u16::from(fg.0) * 7 / 10).unwrap_or(u8::MAX),
                        u8::try_from(u16::from(fg.1) * 7 / 10).unwrap_or(u8::MAX),
                        u8::try_from(u16::from(fg.2) * 7 / 10).unwrap_or(u8::MAX),
                    );
                }
                let ch = cell.ch.chars().next().unwrap_or(' ');
                let span = if unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1) > 1 {
                    2
                } else {
                    1
                };
                raster.draw_cell_glyph(x0, y0, CELL_W * span, cell, fg);
                if cell.visual.underline {
                    raster.fill_rect(x0, y0 + CELL_H - 2, CELL_W * span, 1, fg);
                }
            }
        }
        let file =
            fs::File::create(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut encoder = png::Encoder::new(
            file,
            u32::try_from(width).unwrap_or(1),
            u32::try_from(height).unwrap_or(1),
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| format!("png header: {error}"))?;
        writer
            .write_image_data(&pixels)
            .map_err(|error| format!("png data: {error}"))?;
        Ok(())
    }

    /// Render a deterministic SVG screenshot into `path`.
    ///
    /// # Errors
    /// Returns an error when the file cannot be written.
    pub fn save_svg(&self, path: &Path) -> Result<(), String> {
        let cell_w = 9usize;
        let cell_h = 18usize;
        let width = self.cols * cell_w;
        let height = self.rows * cell_h;
        let mut svg = String::new();
        let background = self
            .cells
            .first()
            .and_then(|row| row.first())
            .map_or((13, 16, 23), |cell| cell.bg);
        let _ = writeln!(
            svg,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">"
        );
        let _ = writeln!(
            svg,
            "<rect width=\"100%\" height=\"100%\" fill=\"#{:02x}{:02x}{:02x}\"/>",
            background.0, background.1, background.2
        );
        for (row, row_cells) in self.cells.iter().enumerate() {
            let mut col = 0usize;
            while col < row_cells.len() {
                let cell = &row_cells[col];
                let start = col;
                let mut text = String::new();
                let fg = cell.fg;
                let bg = cell.bg;
                let bold = cell.emphasis.bold;
                let italic = cell.visual.italic;
                let underline = cell.visual.underline;
                let dim = cell.emphasis.dim;
                while col < row_cells.len()
                    && row_cells[col].fg == fg
                    && row_cells[col].bg == bg
                    && row_cells[col].emphasis.bold == bold
                    && row_cells[col].visual.italic == italic
                    && row_cells[col].emphasis.dim == dim
                    && row_cells[col].visual.underline == underline
                {
                    let ch = &row_cells[col].ch;
                    text.push_str(if ch.is_empty() { " " } else { ch });
                    col += 1;
                }
                if bg != background {
                    let _ = writeln!(
                        svg,
                        "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"#{:02x}{:02x}{:02x}\"/>",
                        start * cell_w,
                        row * cell_h,
                        (col - start) * cell_w,
                        cell_h,
                        bg.0,
                        bg.1,
                        bg.2
                    );
                }
                let escaped = xml_escape(&text);
                let decoration = if underline {
                    " text-decoration=\"underline\""
                } else {
                    ""
                };
                let weight = if bold { " font-weight=\"bold\"" } else { "" };
                let style = if italic { " font-style=\"italic\"" } else { "" };
                let opacity = if dim { " opacity=\"0.72\"" } else { "" };
                let _ = writeln!(
                    svg,
                    "<text x=\"{}\" y=\"{}\" font-family=\"'JetBrains Mono','DejaVu Sans Mono',ui-monospace,monospace\" font-size=\"14\" fill=\"#{:02x}{:02x}{:02x}\"{weight}{style}{decoration}{opacity} xml:space=\"preserve\">{escaped}</text>",
                    start * cell_w + 1,
                    row * cell_h + 13,
                    fg.0,
                    fg.1,
                    fg.2
                );
            }
        }
        svg.push_str("</svg>\n");
        fs::write(path, svg).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Save text, ANSI, JSON, SVG and PNG artifacts for a screenshot.
    ///
    /// # Errors
    /// Returns an error if the directory or any artifact cannot be written.
    pub fn save_artifacts(&self, directory: &Path, name: &str) -> Result<Value, String> {
        fs::create_dir_all(directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?;
        let safe: String = name
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let base = directory.join(if safe.is_empty() {
            String::from("screen")
        } else {
            safe
        });
        let text_path = base.with_extension("txt");
        let ansi_path = base.with_extension("ansi");
        let json_path = base.with_extension("json");
        let svg_path = base.with_extension("svg");
        let png_path = base.with_extension("png");
        fs::write(&text_path, &self.text)
            .map_err(|error| format!("{}: {error}", text_path.display()))?;
        fs::write(&ansi_path, &self.ansi)
            .map_err(|error| format!("{}: {error}", ansi_path.display()))?;
        fs::write(
            &json_path,
            serde_json::to_string_pretty(&self.to_json(IncludeCells::Included)).unwrap_or_default(),
        )
        .map_err(|error| format!("{}: {error}", json_path.display()))?;
        self.save_svg(&svg_path)?;
        self.save_png(&png_path)?;
        Ok(json!({
            "name": name,
            "text": text_path.display().to_string(),
            "ansi": ansi_path.display().to_string(),
            "json": json_path.display().to_string(),
            "svg": svg_path.display().to_string(),
            "png": png_path.display().to_string(),
            "cols": self.cols,
            "rows": self.rows,
            "cursor": {"row": self.cursor.0, "col": self.cursor.1, "hidden": self.cursor_hidden},
        }))
    }
}

/// Compare two snapshots; returns a concise structured diff.
#[must_use]
pub fn diff_snapshots(before: &ScreenSnapshot, after: &ScreenSnapshot) -> Value {
    let mut changed_rows = Vec::new();
    let max_rows = before.rows.max(after.rows);
    for row in 0..max_rows {
        let left = before.lines.get(row).map_or("", String::as_str);
        let right = after.lines.get(row).map_or("", String::as_str);
        if left != right {
            changed_rows.push(json!({"row": row, "before": left, "after": right}));
        }
    }
    let mut changed_cells = Vec::new();
    let mut changed_cell_count = 0usize;
    let max_cols = before.cols.max(after.cols);
    for row in 0..max_rows {
        for col in 0..max_cols {
            let left = before.cells.get(row).and_then(|cells| cells.get(col));
            let right = after.cells.get(row).and_then(|cells| cells.get(col));
            if left != right {
                changed_cell_count += 1;
                if changed_cells.len() < 100 {
                    changed_cells.push(json!({
                        "row": row,
                        "col": col,
                        "before": left,
                        "after": right,
                    }));
                }
            }
        }
    }
    let cells_equal =
        changed_cell_count == 0 && before.cols == after.cols && before.rows == after.rows;
    let metadata_equal = before.cursor_hidden == after.cursor_hidden
        && before.cursor_style == after.cursor_style
        && before.cursor_blink == after.cursor_blink
        && before.title == after.title
        && before.clipboard == after.clipboard
        && before.bells == after.bells
        && before.links == after.links
        && before.modes.mouse_mode == after.modes.mouse_mode
        && before.modes.mouse_encoding == after.modes.mouse_encoding
        && before.modes.bracketed_paste == after.modes.bracketed_paste
        && before.modes.application_cursor == after.modes.application_cursor
        && before.modes.input.focus_events == after.modes.input.focus_events
        && before.modes.input.sgr_pixels == after.modes.input.sgr_pixels
        && before.modes.kitty_keyboard_flags == after.modes.kitty_keyboard_flags;
    json!({
        "equal": before.text == after.text
            && before.cursor == after.cursor
            && cells_equal
            && metadata_equal,
        "text_equal": before.text == after.text,
        "cursor_equal": before.cursor == after.cursor,
        "cells_equal": cells_equal,
        "metadata_equal": metadata_equal,
        "before_cursor": {"row": before.cursor.0, "col": before.cursor.1},
        "after_cursor": {"row": after.cursor.0, "col": after.cursor.1},
        "changed_rows": changed_rows,
        "changed_cell_count": changed_cell_count,
        "changed_cells": changed_cells,
        "before_metadata": {
            "title": before.title,
            "clipboard": before.clipboard,
            "bells": before.bells,
            "cursor_style": before.cursor_style,
            "cursor_blink": before.cursor_blink,
            "cursor_hidden": before.cursor_hidden,
            "modes": before.modes,
            "links": before.links,
        },
        "after_metadata": {
            "title": after.title,
            "clipboard": after.clipboard,
            "bells": after.bells,
            "cursor_style": after.cursor_style,
            "cursor_blink": after.cursor_blink,
            "cursor_hidden": after.cursor_hidden,
            "modes": after.modes,
            "links": after.links,
        },
    })
}

/// Common symbols that the bundled 8x8 font does not carry.
const fn symbol_glyph(ch: char) -> Option<[u8; 8]> {
    Some(match ch {
        '●' => [0x3c, 0x7e, 0xff, 0xff, 0xff, 0xff, 0x7e, 0x3c],
        '○' => [0x3c, 0x42, 0x81, 0x81, 0x81, 0x81, 0x42, 0x3c],
        '◎' => [0x3c, 0x42, 0x99, 0xa5, 0xa5, 0x99, 0x42, 0x3c],
        '◆' => [0x10, 0x38, 0x7c, 0xfe, 0x7c, 0x38, 0x10, 0x00],
        '◇' => [0x10, 0x28, 0x44, 0x82, 0x44, 0x28, 0x10, 0x00],
        '◈' => [0x10, 0x28, 0x54, 0x82, 0x54, 0x28, 0x10, 0x00],
        '▸' | '▶' => [0x80, 0xc0, 0xe0, 0xf0, 0xf0, 0xe0, 0xc0, 0x80],
        '▾' => [0x00, 0x00, 0x7e, 0x7e, 0x3c, 0x3c, 0x18, 0x00],
        '▴' => [0x00, 0x18, 0x3c, 0x3c, 0x7e, 0x7e, 0x00, 0x00],
        '◀' => [0x01, 0x03, 0x07, 0x0f, 0x0f, 0x07, 0x03, 0x01],
        '❯' => [0x03, 0x07, 0x0e, 0x1c, 0x1c, 0x0e, 0x07, 0x03],
        '›' => [0x03, 0x06, 0x0c, 0x18, 0x18, 0x0c, 0x06, 0x03],
        '‹' => [0xc0, 0x60, 0x30, 0x18, 0x18, 0x30, 0x60, 0xc0],
        '→' => [0x00, 0x10, 0x18, 0xff, 0xff, 0x18, 0x10, 0x00],
        '←' => [0x00, 0x08, 0x18, 0xff, 0xff, 0x18, 0x08, 0x00],
        '↑' => [0x10, 0x38, 0x7c, 0x10, 0x10, 0x10, 0x10, 0x00],
        '↓' => [0x10, 0x10, 0x10, 0x10, 0x7c, 0x38, 0x10, 0x00],
        '↳' => [0x00, 0x80, 0x80, 0x80, 0xbc, 0xa2, 0x94, 0x08],
        '↵' => [0x00, 0x80, 0x80, 0x84, 0x84, 0xfe, 0x7c, 0x00],
        '⑂' => [0x00, 0x82, 0x44, 0x28, 0x10, 0x28, 0x44, 0x82],
        '⚠' => [0x10, 0x38, 0x38, 0x7c, 0x94, 0xee, 0x10, 0x00],
        '✓' => [0x00, 0x02, 0x06, 0x0c, 0x98, 0xf0, 0x60, 0x00],
        '✗' => [0x00, 0x42, 0x24, 0x18, 0x18, 0x24, 0x42, 0x00],
        '·' => [0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00],
        '•' => [0x00, 0x00, 0x3c, 0x7e, 0x7e, 0x3c, 0x00, 0x00],
        '…' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x24, 0x24],
        '—' => [0x00, 0x00, 0x00, 0x7e, 0x7e, 0x00, 0x00, 0x00],
        '–' => [0x00, 0x00, 0x00, 0x3c, 0x3c, 0x00, 0x00, 0x00],
        '▤' => [0x00, 0xff, 0x00, 0xff, 0x00, 0xff, 0x00, 0x00],
        '▏' => [0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80],
        '▎' => [0xc0, 0xc0, 0xc0, 0xc0, 0xc0, 0xc0, 0xc0, 0xc0],
        '▍' => [0xe0, 0xe0, 0xe0, 0xe0, 0xe0, 0xe0, 0xe0, 0xe0],
        '▌' => [0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0, 0xf0],
        '▋' => [0xf8, 0xf8, 0xf8, 0xf8, 0xf8, 0xf8, 0xf8, 0xf8],
        '▊' => [0xfc, 0xfc, 0xfc, 0xfc, 0xfc, 0xfc, 0xfc, 0xfc],
        '▉' => [0xfe, 0xfe, 0xfe, 0xfe, 0xfe, 0xfe, 0xfe, 0xfe],
        '▐' => [0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f],
        '░' => [0x88, 0x22, 0x88, 0x22, 0x88, 0x22, 0x88, 0x22],
        '▒' => [0xaa, 0x55, 0xaa, 0x55, 0xaa, 0x55, 0xaa, 0x55],
        '▓' => [0xee, 0xbb, 0xee, 0xbb, 0xee, 0xbb, 0xee, 0xbb],
        '█' => [0xff; 8],
        '▁' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff],
        '▂' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff],
        '▃' => [0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff],
        '▄' => [0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff],
        '▅' => [0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff],
        '▆' => [0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        '▇' => [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        '▀' => [0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00],
        _ => return None,
    })
}

fn glyph_for(ch: char) -> Option<[u8; 8]> {
    if let Some(glyph) = symbol_glyph(ch) {
        return Some(glyph);
    }
    if let Some(glyph) = BASIC_FONTS.get(ch) {
        return Some(glyph);
    }
    if let Some(glyph) = BOX_FONTS.get(ch).or_else(|| BLOCK_FONTS.get(ch)) {
        return Some(glyph);
    }
    let simplified = match ch {
        '─' | '━' => '-',
        '│' | '┃' => '|',
        '┌' | '┐' | '└' | '┘' | '├' | '┤' | '┬' | '┴' | '┼' | '╭' | '╮' | '╰' | '╯' => {
            '+'
        }
        '…' => '.',
        '↑' => '^',
        '↓' => 'v',
        '↵' | '←' => '<',
        '→' => '>',
        '⚠' => '!',
        _ => return None,
    };
    BASIC_FONTS.get(simplified)
}

struct Raster<'a> {
    pixels: &'a mut [u8],
    width: usize,
    height: usize,
}

impl Raster<'_> {
    /// Draw one cell glyph, honouring wide cells, bold smear and italic shear.
    fn draw_cell_glyph(
        &mut self,
        x0: usize,
        y0: usize,
        cell_w: usize,
        cell: &CellSnapshot,
        fg: (u8, u8, u8),
    ) {
        let ch = cell.ch.chars().next().unwrap_or(' ');
        if ch == ' ' || ch.is_control() {
            return;
        }
        let code = u32::from(ch);
        if (0x2800..=0x28ff).contains(&code) {
            let bits = code - 0x2800;
            let dots: [(usize, usize); 8] = [
                (0, 0),
                (0, 1),
                (0, 2),
                (1, 0),
                (1, 1),
                (1, 2),
                (0, 3),
                (1, 3),
            ];
            for (bit, (dx, dy)) in dots.iter().enumerate() {
                if bits & (1 << bit) != 0 {
                    let px = x0 + 1 + *dx * 4;
                    let py = y0 + 2 + *dy * 3;
                    self.fill_rect(px, py, 3, 3, fg);
                }
            }
            return;
        }
        if let Some(glyph) = glyph_for(ch) {
            let scale_x = if cell_w > 8 { 2 } else { 1 };
            for (gy, byte) in glyph.iter().enumerate() {
                for gx in 0..8u8 {
                    if byte & (1 << gx) == 0 {
                        continue;
                    }
                    let mut px = x0 + usize::from(gx) * scale_x;
                    let py = y0 + gy * 2;
                    if cell.visual.italic {
                        let shear = ((7 - gy) * 2) / 7;
                        px = px.saturating_add(shear);
                    }
                    let pw = scale_x * if cell.emphasis.bold { 2 } else { 1 };
                    self.fill_rect(px, py, pw, 2, fg);
                }
            }
            return;
        }
        let w = cell_w.saturating_sub(4).max(2);
        self.fill_rect(x0 + 2, y0 + 4, w, 8, fg);
    }

    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: (u8, u8, u8)) {
        for py in y..(y + h).min(self.height) {
            for px in x..(x + w).min(self.width) {
                let index = (py * self.width + px) * 4;
                if index + 3 < self.pixels.len() {
                    self.pixels[index] = color.0;
                    self.pixels[index + 1] = color.1;
                    self.pixels[index + 2] = color.2;
                    self.pixels[index + 3] = 255;
                }
            }
        }
    }
}

fn to_rgb(color: Color, default: (u8, u8, u8)) -> (u8, u8, u8) {
    match color {
        Color::Default => default,
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Idx(index) => indexed_color(index),
    }
}

fn indexed_color(index: u8) -> (u8, u8, u8) {
    const BASIC: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (128, 0, 0),
        (0, 128, 0),
        (128, 128, 0),
        (0, 0, 128),
        (128, 0, 128),
        (0, 128, 128),
        (192, 192, 192),
        (128, 128, 128),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (0, 0, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    if index < 16 {
        return BASIC[usize::from(index)];
    }
    if index < 232 {
        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        let n = usize::from(index - 16);
        let r = LEVELS[n / 36];
        let g = LEVELS[(n % 36) / 6];
        let b = LEVELS[n % 6];
        return (r, g, b);
    }
    let value = 8u8.saturating_add(10u8.saturating_mul(index - 232));
    (value, value, value)
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::ScreenSnapshot;

    #[test]
    fn indexed_palette_has_expected_anchors() {
        assert_eq!(super::indexed_color(1), (128, 0, 0));
        assert_eq!(super::indexed_color(196), (255, 0, 0));
        assert_eq!(super::indexed_color(232), (8, 8, 8));
    }

    #[test]
    fn snapshot_searches_text_and_diffs_rows() {
        let mut parser = vt100::Parser::new(
            std::num::NonZeroU16::new(3).unwrap_or(std::num::NonZeroU16::MIN),
            std::num::NonZeroU16::new(20).unwrap_or(std::num::NonZeroU16::MIN),
            10,
        );
        parser.process(b"hello\r\nworld");
        let before = ScreenSnapshot::capture(parser.screen());
        assert!(before.text.contains("hello"));
        assert_eq!(before.find_text("world"), Some((1, 0)));
        parser.process(b"\x1b[1;1HHELLO");
        let after = ScreenSnapshot::capture(parser.screen());
        let diff = super::diff_snapshots(&before, &after);
        assert_eq!(diff["text_equal"], false);
    }
}
