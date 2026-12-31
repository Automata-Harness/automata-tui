// SPDX-License-Identifier: MIT OR Apache-2.0
//! Terminal graphics protocol detection and encoders for inline images.
//!
//! The TUI cell grid stays the primary surface. When the terminal supports a
//! pixel protocol, an image preview is emitted after the cell diff as a
//! protocol overlay; unsupported terminals keep the bounded block preview.

use std::fmt::Write as _;

/// One supported inline image protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsProtocol {
    /// No graphics output; the cell preview is the only rendering.
    None,
    /// Kitty graphics protocol (also Ghostty, `WezTerm`, Rio).
    Kitty,
    /// iTerm2 inline images (OSC 1337 File).
    Iterm2,
    /// Sixel DCS graphics.
    Sixel,
    /// Block-character fallback rendered by the cell grid.
    Halfblocks,
}

impl GraphicsProtocol {
    /// Parse an explicit override or `auto`.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::detect()),
            "none" | "off" => Some(Self::None),
            "kitty" => Some(Self::Kitty),
            "iterm2" | "iterm" => Some(Self::Iterm2),
            "sixel" => Some(Self::Sixel),
            "halfblocks" | "blocks" => Some(Self::Halfblocks),
            _ => None,
        }
    }

    /// Detect the best protocol from the environment.
    #[must_use]
    pub fn detect() -> Self {
        use std::io::IsTerminal as _;
        if let Ok(explicit) = std::env::var("AUTOMATA_TUI_GRAPHICS")
            && let Some(protocol) = Self::parse_env(&explicit)
        {
            return protocol;
        }
        // Pipes and snapshot tests have no terminal to draw pixels on.
        if !std::io::stdout().is_terminal() {
            return Self::Halfblocks;
        }
        if std::env::var_os("KITTY_WINDOW_ID").is_some()
            || std::env::var_os("GHOSTTY_RESOURCES_DIR").is_some()
        {
            return Self::Kitty;
        }
        let term = std::env::var("TERM")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let program = std::env::var("TERM_PROGRAM")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if term.contains("kitty") || term.contains("ghostty") || term.contains("wezterm") {
            return Self::Kitty;
        }
        if std::env::var_os("ITERM_SESSION_ID").is_some()
            || std::env::var_os("WEZTERM_PANE").is_some()
            || program.contains("iterm")
            || program.contains("wezterm")
            || program == "vscode"
        {
            return Self::Iterm2;
        }
        if term.contains("foot")
            || term.contains("mlterm")
            || term.contains("contour")
            || term.contains("sixel")
        {
            return Self::Sixel;
        }
        Self::Halfblocks
    }

    fn parse_env(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "none" | "off" => Some(Self::None),
            "kitty" => Some(Self::Kitty),
            "iterm2" | "iterm" => Some(Self::Iterm2),
            "sixel" => Some(Self::Sixel),
            "halfblocks" | "blocks" => Some(Self::Halfblocks),
            _ => None,
        }
    }
}

/// Whether the protocol draws pixels itself.
#[must_use]
pub const fn is_pixel(protocol: GraphicsProtocol) -> bool {
    matches!(
        protocol,
        GraphicsProtocol::Kitty | GraphicsProtocol::Iterm2 | GraphicsProtocol::Sixel
    )
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || !bytes.starts_with(SIGNATURE) || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (width > 0 && height > 0).then_some((width, height))
}

/// Decode an image into PNG bytes and dimensions, when a bundled decoder handles it.
///
/// A PNG that the strict decoder rejects (for example a damaged chunk CRC) is
/// still forwarded as-is when its signature and IHDR header are readable, so a
/// tolerant terminal can display it instead of dropping the preview overlay.
#[must_use]
pub fn to_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if let Ok(image) = image::load_from_memory(bytes) {
        let (width, height) = (image.width(), image.height());
        let mut png = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        return Some((width, height, png));
    }
    let (width, height) = png_dimensions(bytes)?;
    Some((width, height, bytes.to_vec()))
}

/// Decode an image into RGBA bytes and dimensions for Sixel.
#[must_use]
pub fn to_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let image = image::load_from_memory(bytes).ok()?;
    let (width, height) = (image.width(), image.height());
    Some((width, height, image.to_rgba8().into_raw()))
}

/// Kitty graphics transmit-and-place sequence for one PNG image.
#[must_use]
pub fn kitty_png(image_id: u32, cols: u32, rows: u32, png: &[u8]) -> String {
    let encoded = crate::clipboard::base64_encode(png);
    let chunks: Vec<&str> = encoded
        .as_bytes()
        .chunks(4096)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or(""))
        .collect();
    let mut out = String::new();
    for (index, chunk) in chunks.iter().enumerate() {
        let last = index + 1 == chunks.len();
        out.push_str("\x1b_G");
        if index == 0 {
            let _ = write!(out, "a=T,f=100,i={image_id},c={cols},r={rows},q=2,");
        }
        let _ = write!(out, "m={};", i32::from(!last));
        out.push_str(chunk);
        out.push_str("\x1b\\");
    }
    out
}

/// Delete one Kitty image by id.
#[must_use]
pub fn kitty_delete(image_id: u32) -> String {
    format!("\x1b_Ga=d,d=I,i={image_id},q=2\x1b\\")
}

/// iTerm2 inline image sequence for one PNG image.
#[must_use]
pub fn iterm2_png(cols: u32, rows: u32, png: &[u8]) -> String {
    let encoded = crate::clipboard::base64_encode(png);
    format!(
        "\x1b]1337;File=inline=1;size={};width={cols};height={rows};preserveAspectRatio=1:{encoded}\x07",
        png.len()
    )
}

/// Sixel sequence from a decoded RGBA image, quantized to 16 gray levels.
#[must_use]
pub fn sixel_rgba(width: u32, height: u32, rgba: &[u8]) -> String {
    let mut out = String::from("\x1bPq");
    out.push_str("\"1;1;");
    out.push_str(&width.to_string());
    out.push(';');
    out.push_str(&height.to_string());
    // 16 gray levels from black to white.
    for level in 0..16u32 {
        let value = level * 17;
        let _ = write!(out, "#{level};2;{value};{value};{value}");
    }
    let pixels = |x: u32, y: u32| -> u32 {
        let offset = ((y * width + x) * 4) as usize;
        if offset + 3 >= rgba.len() {
            return 0;
        }
        let r = u32::from(rgba[offset]);
        let g = u32::from(rgba[offset + 1]);
        let b = u32::from(rgba[offset + 2]);
        (r * 30 + g * 59 + b * 11) / 100 * 15 / 255
    };
    let mut y = 0u32;
    while y < height {
        for level in 0..16u32 {
            let _ = write!(out, "#{level}");
            let mut any = false;
            let mut x = 0u32;
            while x < width {
                let mut bits = 0u8;
                for row in 0..6u32 {
                    if y + row < height && pixels(x, y + row) == level {
                        bits |= 1 << row;
                    }
                }
                if bits != 0 {
                    any = true;
                }
                out.push((b'?' + bits) as char);
                x += 1;
            }
            if any {
                out.push('$');
            }
        }
        out.push('-');
        y += 6;
    }
    out.push_str("\x1b\\");
    out
}

#[cfg(test)]
mod tests {
    use super::{GraphicsProtocol, iterm2_png, kitty_delete, kitty_png, sixel_rgba, to_png};

    #[test]
    fn explicit_protocol_names_parse() {
        assert_eq!(
            GraphicsProtocol::parse("none"),
            Some(GraphicsProtocol::None)
        );
        assert_eq!(
            GraphicsProtocol::parse("kitty"),
            Some(GraphicsProtocol::Kitty)
        );
        assert_eq!(
            GraphicsProtocol::parse("iterm2"),
            Some(GraphicsProtocol::Iterm2)
        );
        assert_eq!(
            GraphicsProtocol::parse("sixel"),
            Some(GraphicsProtocol::Sixel)
        );
        assert_eq!(GraphicsProtocol::parse("bogus"), None);
    }

    #[test]
    fn kitty_chunks_respect_the_protocol_size_and_terminate() {
        let png = vec![0u8; 9000];
        let sequence = kitty_png(7, 20, 10, &png);
        assert!(sequence.contains("a=T,f=100,i=7,c=20,r=10,q=2,m=1;"));
        assert!(sequence.contains("m=0;"));
        assert!(sequence.ends_with("\x1b\\"));
        assert!(kitty_delete(7).contains("a=d,d=I,i=7"));
    }

    #[test]
    fn to_png_forwards_a_png_with_a_readable_header() {
        let mut bytes = vec![0u8; 24];
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes[8..12].copy_from_slice(&13u32.to_be_bytes());
        bytes[12..16].copy_from_slice(b"IHDR");
        bytes[16..20].copy_from_slice(&800u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&600u32.to_be_bytes());
        let (width, height, png) = to_png(&bytes).unwrap_or_else(|| panic!("readable PNG header"));
        assert_eq!((width, height), (800, 600));
        assert_eq!(png, bytes);
        assert!(to_png(b"not a png").is_none());
    }

    #[test]
    fn iterm_and_sixel_sequences_carry_the_image() {
        let png = b"png";
        let iterm = iterm2_png(10, 5, png);
        assert!(iterm.starts_with("\x1b]1337;File=inline=1;size=3;width=10;height=5"));
        let rgba = vec![255u8; 2 * 2 * 4];
        let sixel = sixel_rgba(2, 2, &rgba);
        assert!(sixel.starts_with("\x1bPq"));
        assert!(sixel.ends_with("\x1b\\"));
        assert!(sixel.contains("#15"));
    }
}
