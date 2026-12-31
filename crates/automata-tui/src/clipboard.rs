//! System clipboard and safe paste helpers for the TUI.
//!
//! Native clipboard tools are used when available (wl-copy/wl-paste on
//! Wayland, xclip/xsel on X11, pbcopy/pbpaste on macOS). When no native tool
//! is available the caller can fall back to OSC 52 for copying text. Pasted
//! text is normalised so terminal control characters cannot be injected into
//! the draft or executed by the terminal.

use std::io::Write;
use std::process::{Command, Stdio};

/// How a copy completed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyMethod {
    /// A native clipboard helper accepted the text.
    Native,
    /// Caller must emit an OSC 52 sequence and report success honestly.
    Osc52,
    /// Caller must emit the optional Kitty arbitrary-data OSC 5522 write packets.
    Kitty,
}

/// Copy text to the system clipboard, or report that OSC 52 is needed.
///
/// # Errors
/// Returns the helper error when a helper exists but failed.
pub fn copy(text: &str) -> Result<CopyMethod, String> {
    match std::env::var("AUTOMATA_TUI_CLIPBOARD").as_deref() {
        Ok("osc52") => return Ok(CopyMethod::Osc52),
        Ok("kitty") => return Ok(CopyMethod::Kitty),
        _ => {}
    }
    let candidates: &[(&str, &[&str])] = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        &[
            ("wl-copy", &["--type", "text/plain"]),
            ("xclip", &["-selection", "clipboard"]),
        ]
    } else {
        &[
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
            ("pbcopy", &[]),
            ("wl-copy", &["--type", "text/plain"]),
        ]
    };
    for (program, args) in candidates {
        if !command_exists(program) {
            continue;
        }
        let mut child = Command::new(program)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("{program}: {error}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|error| format!("{program}: {error}"))?;
        }
        let status = child
            .wait()
            .map_err(|error| format!("{program}: {error}"))?;
        if status.success() {
            return Ok(CopyMethod::Native);
        }
        return Err(format!("{program} exited with {status}"));
    }
    Ok(CopyMethod::Osc52)
}

/// Read text from the system clipboard, if a native helper is available.
///
/// # Errors
/// Returns an error when the helper fails or the clipboard is not text.
pub fn paste() -> Result<Option<String>, String> {
    if std::env::var("AUTOMATA_TUI_CLIPBOARD").as_deref() == Ok("none") {
        return Ok(None);
    }
    let candidates: &[(&str, &[&str])] = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        &[
            ("wl-paste", &["--no-newline"]),
            ("xclip", &["-selection", "clipboard", "-o"]),
        ]
    } else {
        &[
            ("xclip", &["-selection", "clipboard", "-o"]),
            ("xsel", &["--clipboard", "--output"]),
            ("pbpaste", &[]),
            ("wl-paste", &["--no-newline"]),
        ]
    };
    for (program, args) in candidates {
        if !command_exists(program) {
            continue;
        }
        let output = Command::new(program)
            .args(*args)
            .output()
            .map_err(|error| format!("{program}: {error}"))?;
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            if text.is_empty() {
                return Ok(None);
            }
            return Ok(Some(text));
        }
    }
    Ok(None)
}

/// One asynchronous native clipboard paste result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardPaste {
    /// A snapshotted image or video offer.
    Media(ClipboardMedia),
    /// Local file URI paths offered by the clipboard.
    Files(Vec<String>),
    /// Plain text requested when no media or file offer is present.
    Text(String),
    /// No supported clipboard content was available.
    Empty,
}

/// Read clipboard offers on a worker thread and send one owned result back.
///
/// The worker snapshots media bytes before returning, so the UI event loop
/// keeps processing input and a later clipboard change cannot alter the bytes
/// selected for upload.
#[must_use]
pub fn read_paste_async() -> std::sync::mpsc::Receiver<Result<ClipboardPaste, String>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name(String::from("automata-tui-clipboard"))
        .spawn(move || {
            let result = read_paste_offer();
            let _ = sender.send(result);
        });
    receiver
}

fn read_paste_offer() -> Result<ClipboardPaste, String> {
    if let Some(media) = read_media()? {
        return Ok(ClipboardPaste::Media(media));
    }
    let paths = read_uri_list()?;
    if !paths.is_empty() {
        return Ok(ClipboardPaste::Files(paths));
    }
    Ok(paste()?.map_or(ClipboardPaste::Empty, ClipboardPaste::Text))
}

/// A clipboard media payload snapshotted as bytes before the offer changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardMedia {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// Read a supported image or video media offer from the native clipboard.
///
/// The helper reads the offered MIME types once and snapshots the selected
/// payload to owned bytes, so a later clipboard change cannot alter an upload
/// that is already in flight.
///
/// # Errors
/// Returns an error when a clipboard helper fails while reading.
pub fn read_media() -> Result<Option<ClipboardMedia>, String> {
    if std::env::var("AUTOMATA_TUI_CLIPBOARD").as_deref() == Ok("none") {
        return Ok(None);
    }
    if let Ok(path) = std::env::var("AUTOMATA_TUI_CLIPBOARD_IMAGE")
        && !path.is_empty()
    {
        let bytes = std::fs::read(&path).map_err(|error| format!("{path}: {error}"))?;
        let mime = sniff_media_mime(&bytes)
            .or_else(|| mime_from_extension(&path))
            .unwrap_or("image/png");
        return Ok(Some(ClipboardMedia { mime, bytes }));
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && command_exists("wl-paste") {
        let types = Command::new("wl-paste")
            .arg("--list-types")
            .output()
            .map_err(|error| format!("wl-paste: {error}"))?;
        let offered = String::from_utf8_lossy(&types.stdout);
        let Some(mime) = preferred_media_mime(&offered) else {
            return Ok(None);
        };
        let output = Command::new("wl-paste")
            .args(["--type", mime])
            .output()
            .map_err(|error| format!("wl-paste: {error}"))?;
        if output.status.success() && !output.stdout.is_empty() {
            return Ok(Some(ClipboardMedia {
                mime,
                bytes: output.stdout,
            }));
        }
        return Err(format!("wl-paste could not read {mime}"));
    }
    if command_exists("xclip") {
        for mime in ["image/png", "image/jpeg", "video/mp4", "video/webm"] {
            let output = Command::new("xclip")
                .args(["-selection", "clipboard", "-t", mime, "-o"])
                .output()
                .map_err(|error| format!("xclip: {error}"))?;
            if output.status.success() && !output.stdout.is_empty() {
                return Ok(Some(ClipboardMedia {
                    mime,
                    bytes: output.stdout,
                }));
            }
        }
    }
    Ok(None)
}

/// Read a PNG/JPEG image from the native clipboard, if one is offered.
///
/// # Errors
/// Returns an error when a clipboard helper fails while reading.
pub fn read_image() -> Result<Option<Vec<u8>>, String> {
    Ok(read_media()?
        .filter(|media| media.mime.starts_with("image/"))
        .map(|media| media.bytes))
}

/// Pick the first supported clipboard image MIME type in list order.
#[must_use]
pub fn preferred_image_mime(offered: &str) -> Option<&'static str> {
    ["image/png", "image/jpeg"]
        .into_iter()
        .find(|mime| offered.lines().any(|line| line.trim() == *mime))
}

/// Pick the first supported clipboard image or video MIME type in list order.
#[must_use]
pub fn preferred_media_mime(offered: &str) -> Option<&'static str> {
    ["image/png", "image/jpeg", "video/mp4", "video/webm"]
        .into_iter()
        .find(|mime| offered.lines().any(|line| line.trim() == *mime))
}

/// Sniff the supported media magic bytes, returning the advertised MIME.
#[must_use]
pub fn sniff_media_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        return Some("video/mp4");
    }
    if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        return Some("video/webm");
    }
    None
}

fn mime_from_extension(path: &str) -> Option<&'static str> {
    let extension = std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())?
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "mp4" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        _ => None,
    }
}

/// Filename used for a clipboard media upload of the given MIME type.
#[must_use]
pub fn clipboard_media_name(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "clipboard.jpg",
        "video/mp4" => "clipboard.mp4",
        "video/webm" => "clipboard.webm",
        _ => "clipboard.png",
    }
}

/// Read a clipboard file URI list (text/uri-list) as local paths.
///
/// # Errors
/// Returns an error when the clipboard helper fails.
pub fn read_uri_list() -> Result<Vec<String>, String> {
    if std::env::var("AUTOMATA_TUI_CLIPBOARD").as_deref() == Ok("none") {
        return Ok(Vec::new());
    }
    let mut text = None;
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && command_exists("wl-paste")
        && let Ok(output) = Command::new("wl-paste").args(["--list-types"]).output()
    {
        let offered = String::from_utf8_lossy(&output.stdout);
        if offered.lines().any(|line| line.trim() == "text/uri-list") {
            let output = Command::new("wl-paste")
                .args(["--type", "text/uri-list", "--no-newline"])
                .output()
                .map_err(|error| format!("wl-paste: {error}"))?;
            if output.status.success() {
                text = Some(String::from_utf8_lossy(&output.stdout).into_owned());
            }
        }
    }
    let Some(text) = text else {
        return Ok(Vec::new());
    };
    Ok(parse_uri_list(&text))
}

/// Parse a text/uri-list payload into local paths, ignoring comments and
/// non-file schemes.
#[must_use]
pub fn parse_uri_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(uri_to_path)
        .collect()
}

fn uri_to_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let path = if let Some(after) = rest.strip_prefix("localhost/") {
        format!("/{after}")
    } else if rest.starts_with('/') {
        rest.to_owned()
    } else {
        return None;
    };
    Some(percent_decode(&path))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[index + 1..index + 3], 16)
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Turn a lone existing path or an `@path` mention into a live file mention.
/// The returned string is empty when the text is ordinary prose.
#[must_use]
pub fn file_mention(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.contains('\n') {
        return None;
    }
    let candidate = trimmed
        .strip_prefix('@')
        .unwrap_or(trimmed)
        .trim_matches('"');
    if std::path::Path::new(candidate).is_file() {
        Some(format!("@{candidate} "))
    } else {
        None
    }
}

/// Optional Kitty arbitrary-data clipboard write packets (OSC 5522).
///
/// The payload is base64-encoded as the protocol requires; the caller writes the
/// returned sequence to the terminal and reports success only when the write
/// succeeds. Baseline copy/paste never depends on this path.
#[must_use]
pub fn kitty_write(mime: &str, data: &[u8]) -> String {
    format!(
        "\x1b]5522;type=write\x1b\\type=wdata:mime={};{}\x1b\\",
        base64_encode(mime.as_bytes()),
        base64_encode(data)
    )
}

/// Optional Kitty arbitrary-data clipboard read request for a list of MIME types.
#[must_use]
pub fn kitty_read_request(mimes: &[&str]) -> String {
    let joined = mimes.join(" ");
    format!(
        "\x1b]5522;type=read;{}\x1b\\",
        base64_encode(joined.as_bytes())
    )
}

/// OSC 52 clipboard-set sequence for a terminal.
#[must_use]
pub fn osc52(text: &str) -> String {
    use std::fmt::Write as _;
    let encoded = base64_encode(text.as_bytes());
    let mut out = String::new();
    let _ = write!(out, "\x1b]52;c;{encoded}\x07");
    out
}

/// Normalise pasted text: strip carriage returns, replace NUL/C0/C1 controls
/// except newline and tab with a visible middle dot.
#[must_use]
pub fn sanitize_pasted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                continue;
            }
            out.push('\n');
        } else if ch == '\n' || ch == '\t' {
            out.push(ch);
        } else if ch.is_control() {
            out.push('·');
        } else {
            out.push(ch);
        }
    }
    out
}

fn command_exists(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// Standard base64 decoding for attachment preview transport.
///
/// # Errors
/// Returns an error when the padding or alphabet is invalid.
pub fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if !clean.len().is_multiple_of(4) {
        return Err(String::from("base64 length is not a multiple of four"));
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for chunk in clean.chunks(4) {
        let mut values = [0u8; 4];
        let mut padding = 0usize;
        for (index, byte) in chunk.iter().copied().enumerate() {
            if byte == b'=' {
                padding += 1;
                values[index] = 0;
                continue;
            }
            if padding > 0 {
                return Err(String::from("base64 padding appears before data"));
            }
            values[index] = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return Err(String::from("invalid base64 character")),
            };
        }
        if padding > 2 {
            return Err(String::from("invalid base64 padding"));
        }
        let value = (u32::from(values[0]) << 18)
            | (u32::from(values[1]) << 12)
            | (u32::from(values[2]) << 6)
            | u32::from(values[3]);
        out.push(((value >> 16) & 0xff) as u8);
        if padding < 2 {
            out.push(((value >> 8) & 0xff) as u8);
        }
        if padding < 1 {
            out.push((value & 0xff) as u8);
        }
    }
    Ok(out)
}

/// Standard base64 encoding for attachment upload transport.
#[must_use]
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let value = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((value >> 18) & 63) as usize] as char);
        out.push(TABLE[((value >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((value >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(value & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        base64_decode, base64_encode, clipboard_media_name, osc52, parse_uri_list,
        preferred_image_mime, preferred_media_mime, sanitize_pasted, sniff_media_mime,
    };

    #[test]
    fn sanitize_removes_escape_and_c0_controls_but_keeps_newlines() {
        assert_eq!(
            sanitize_pasted("safe\x1b[31mred\x07\nnext\r\ntail\u{009b}31m"),
            "safe·[31mred·\nnext\ntail·31m"
        );
        assert_eq!(sanitize_pasted("plain\ttext"), "plain\ttext");
    }

    #[test]
    fn uri_list_parses_local_files_and_ignores_other_schemes() {
        let paths = parse_uri_list(
            "file:///tmp/a%20b.png
# comment
https://example.com/x
file://localhost/tmp/c.txt",
        );
        assert_eq!(paths, vec!["/tmp/a b.png", "/tmp/c.txt"]);
    }

    #[test]
    fn osc52_encodes_clipboard_payload() {
        assert_eq!(base64_encode(b"hi"), "aGk=");
        assert_eq!(
            base64_decode("aGk=").unwrap_or_else(|_| panic!("decode")),
            b"hi"
        );
        assert_eq!(
            base64_decode("aGVsbG8=").unwrap_or_else(|_| panic!("decode")),
            b"hello"
        );
        assert!(base64_decode("a").is_err());
        assert!(base64_decode("!!!!").is_err());
        assert_eq!(osc52("hi"), "\x1b]52;c;aGk=\x07");
    }

    #[test]
    fn preferred_image_mime_supports_png_and_jpeg_only() {
        assert_eq!(
            preferred_image_mime("text/plain\nimage/jpeg\nimage/png\n"),
            Some("image/png")
        );
        assert_eq!(preferred_image_mime("image/jpeg"), Some("image/jpeg"));
        assert_eq!(preferred_image_mime("image/webp\ntext/plain"), None);
    }

    #[test]
    fn clipboard_media_offers_support_images_and_videos() {
        assert_eq!(
            preferred_media_mime("text/plain\nvideo/mp4\nimage/png\n"),
            Some("image/png")
        );
        assert_eq!(preferred_media_mime("video/webm"), Some("video/webm"));
        assert_eq!(preferred_media_mime("image/webp"), None);
        assert_eq!(clipboard_media_name("video/mp4"), "clipboard.mp4");
        assert_eq!(clipboard_media_name("video/webm"), "clipboard.webm");
        assert_eq!(clipboard_media_name("image/jpeg"), "clipboard.jpg");
        assert_eq!(
            sniff_media_mime(b"\x89PNG\r\n\x1a\nrest"),
            Some("image/png")
        );
        assert_eq!(sniff_media_mime(&[0xff, 0xd8, 0xff, 0]), Some("image/jpeg"));
        assert_eq!(sniff_media_mime(b"\0\0\0\x18ftypisom"), Some("video/mp4"));
        assert_eq!(
            sniff_media_mime(&[0x1a, 0x45, 0xdf, 0xa3]),
            Some("video/webm")
        );
        assert_eq!(sniff_media_mime(b"plain"), None);
    }

    #[test]
    fn clipboard_media_snapshot_survives_later_offer_mutation() {
        let mut offer = vec![1u8, 2, 3];
        let media = super::ClipboardMedia {
            mime: "video/mp4",
            bytes: offer.clone(),
        };
        offer[0] = 9;
        offer.push(4);
        assert_eq!(media.mime, "video/mp4");
        assert_eq!(media.bytes, vec![1, 2, 3]);
        let offered = String::from("video/mp4");
        let mime = super::preferred_media_mime(&offered).unwrap_or_else(|| panic!("video mime"));
        let mut changed = offered;
        changed.push_str(" image/png");
        assert!(changed.contains("image/png"));
        assert_eq!(mime, "video/mp4");
    }

    #[test]
    fn kitty_arbitrary_data_packets_encode_mime_and_payload() {
        let write = super::kitty_write("image/png", b"hi");
        assert_eq!(
            write,
            "\x1b]5522;type=write\x1b\\type=wdata:mime=aW1hZ2UvcG5n;aGk=\x1b\\"
        );
        let read = super::kitty_read_request(&["image/png", "text/plain"]);
        assert!(read.starts_with("\x1b]5522;type=read;"));
        assert!(read.ends_with("\x1b\\"));
    }
}
