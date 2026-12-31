//! Protocol-aware terminal emulation and frame timeline for the TUI MCP.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};
use vt100::{Callbacks, CursorStyle, MouseProtocolEncoding, MouseProtocolMode, Parser, Screen};

use crate::screen::{IncludeCells, ScreenSnapshot};

const START_SYNC: &[u8] = b"\x1b[?2026h";
const END_SYNC: &[u8] = b"\x1b[?2026l";
const TIMELINE_CAP: usize = 256;
const MAX_UNHANDLED: usize = 64;

/// Terminal colour profile used for default colours and colour queries.
#[derive(Debug, Clone)]
pub struct TerminalProfile {
    pub fg: (u8, u8, u8),
    pub bg: (u8, u8, u8),
    pub cursor: (u8, u8, u8),
}

impl Default for TerminalProfile {
    fn default() -> Self {
        Self {
            fg: (230, 232, 238),
            bg: (13, 16, 23),
            cursor: (230, 232, 238),
        }
    }
}

impl TerminalProfile {
    /// Parse optional `fg` / `bg` hex colour parameters.
    pub fn from_params(params: &Value) -> Self {
        let mut profile = Self::default();
        if let Some(value) = params.get("fg").and_then(Value::as_str)
            && let Some(rgb) = parse_hex_rgb(value)
        {
            profile.fg = rgb;
        }
        if let Some(value) = params.get("bg").and_then(Value::as_str)
            && let Some(rgb) = parse_hex_rgb(value)
        {
            profile.bg = rgb;
        }
        if let Some(value) = params.get("cursor_colour").and_then(Value::as_str)
            && let Some(rgb) = parse_hex_rgb(value)
        {
            profile.cursor = rgb;
        }
        profile
    }

    fn osc_rgb(rgb: (u8, u8, u8)) -> String {
        format!(
            "rgb:{:04x}/{:04x}/{:04x}",
            u16::from(rgb.0) * 257,
            u16::from(rgb.1) * 257,
            u16::from(rgb.2) * 257
        )
    }
}

fn parse_hex_rgb(text: &str) -> Option<(u8, u8, u8)> {
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

/// Input-related terminal mode flags.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct TerminalInputModes {
    pub focus_events: bool,
    pub sgr_pixels: bool,
    pub synchronized_update: bool,
}

/// Display-related terminal mode flags.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct TerminalDisplayModes {
    pub alternate_screen: bool,
    pub cursor_hidden: bool,
    pub cursor_style: String,
    pub cursor_blink: bool,
}

/// Negotiated terminal modes visible to input encoders and tests.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct TerminalModes {
    pub application_cursor: bool,
    pub application_keypad: bool,
    pub bracketed_paste: bool,
    pub mouse_mode: String,
    pub mouse_encoding: String,
    #[serde(flatten)]
    pub input: TerminalInputModes,
    pub kitty_keyboard_flags: u32,
    #[serde(flatten)]
    pub display: TerminalDisplayModes,
}

const fn mouse_mode_name(mode: MouseProtocolMode) -> &'static str {
    match mode {
        MouseProtocolMode::None => "none",
        MouseProtocolMode::Press => "press",
        MouseProtocolMode::PressRelease => "press-release",
        MouseProtocolMode::ButtonMotion => "button-motion",
        MouseProtocolMode::AnyMotion => "any-motion",
    }
}

const fn mouse_encoding_name(encoding: MouseProtocolEncoding) -> &'static str {
    match encoding {
        MouseProtocolEncoding::Default => "default",
        MouseProtocolEncoding::Utf8 => "utf8",
        MouseProtocolEncoding::Sgr => "sgr",
    }
}

const fn cursor_style_name(style: CursorStyle) -> (&'static str, bool) {
    match style {
        CursorStyle::Default => ("default", false),
        CursorStyle::BlinkBlock => ("block", true),
        CursorStyle::SteadyBlock => ("block", false),
        CursorStyle::BlinkUnderline => ("underline", true),
        CursorStyle::SteadyUnderline => ("underline", false),
        CursorStyle::BlinkVerticalBar => ("bar", true),
        CursorStyle::SteadyVerticalBar => ("bar", false),
    }
}

/// Extra protocol state tracked alongside the vt100 grid.
#[derive(Debug, Default)]
pub struct ProtocolState {
    pub title: Option<String>,
    pub icon_name: Option<String>,
    pub clipboard: Option<String>,
    pub bell_count: u64,
    pub visual_bell_count: u64,
    pub links: Vec<String>,
    pub unhandled: Vec<String>,
    pub unhandled_count: u64,
    pub extra_modes: BTreeMap<u32, bool>,
    pub kitty_keyboard_flags: u32,
    pub kitty_stack: Vec<u32>,
    pub frame_seq: u64,
    pub frame_hash: String,
    pub query_count: u64,
    pub reply_count: u64,
}

impl ProtocolState {
    fn record_unhandled(&mut self, label: String) {
        self.unhandled_count = self.unhandled_count.saturating_add(1);
        if self.unhandled.len() >= MAX_UNHANDLED {
            self.unhandled.remove(0);
        }
        self.unhandled.push(label);
    }

    /// Focus reporting mode (DECSET 1004).
    #[must_use]
    pub fn focus_events(&self) -> bool {
        self.extra_modes.get(&1004).copied().unwrap_or(false)
    }

    /// SGR pixel mouse mode (DECSET 1016).
    #[must_use]
    pub fn sgr_pixels(&self) -> bool {
        self.extra_modes.get(&1016).copied().unwrap_or(false)
    }

    /// Synchronized output mode (DECSET 2026).
    #[must_use]
    pub fn synchronized_update(&self) -> bool {
        self.extra_modes.get(&2026).copied().unwrap_or(false)
    }
}

/// vt100 callbacks that feed the shared protocol state.
#[derive(Clone)]
pub struct TapCallbacks {
    pub state: Arc<Mutex<ProtocolState>>,
}

impl Callbacks for TapCallbacks {
    fn audible_bell(&mut self, _: &mut Screen) {
        if let Ok(mut state) = self.state.lock() {
            state.bell_count = state.bell_count.saturating_add(1);
        }
    }

    fn visual_bell(&mut self, _: &mut Screen) {
        if let Ok(mut state) = self.state.lock() {
            state.visual_bell_count = state.visual_bell_count.saturating_add(1);
        }
    }

    fn set_window_icon_name(&mut self, _: &mut Screen, icon_name: &[u8]) {
        if let Ok(mut state) = self.state.lock() {
            state.icon_name = Some(String::from_utf8_lossy(icon_name).into_owned());
        }
    }

    fn set_window_title(&mut self, _: &mut Screen, title: &[u8]) {
        if let Ok(mut state) = self.state.lock() {
            state.title = Some(String::from_utf8_lossy(title).into_owned());
        }
    }

    fn copy_to_clipboard(&mut self, _: &mut Screen, _ty: &[u8], data: &[u8]) {
        if let Ok(text) = String::from_utf8(data.to_vec())
            && let Some(decoded) = base64_decode(text.as_bytes())
            && let Ok(mut state) = self.state.lock()
        {
            state.clipboard = Some(String::from_utf8_lossy(&decoded).into_owned());
        }
    }

    fn unhandled_osc(&mut self, _: &mut Screen, params: &[&[u8]]) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if params.len() == 3 && params[0] == b"8" {
            let uri = String::from_utf8_lossy(params[2]).into_owned();
            if !uri.is_empty() {
                state.links.push(uri);
            }
            return;
        }
        if params.len() >= 2
            && (params[0] == b"4" || params[0] == b"10" || params[0] == b"11" || params[0] == b"12")
        {
            return;
        }
        let label = format!(
            "OSC {}",
            params
                .iter()
                .map(|part| String::from_utf8_lossy(part))
                .collect::<Vec<_>>()
                .join(";")
        );
        state.record_unhandled(label);
    }

    fn unhandled_csi(
        &mut self,
        _: &mut Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let prefix = match (i1, i2) {
            (Some(a), Some(b)) => format!("{}{}", a as char, b as char),
            (Some(a), None) => format!("{}", a as char),
            _ => String::new(),
        };
        let params = params
            .iter()
            .map(|part| {
                part.iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(":")
            })
            .collect::<Vec<_>>()
            .join(";");
        let label = format!("CSI {prefix}{params}{c}");
        if ["?1004", "?1015", "?1016", "?2026"]
            .iter()
            .any(|tracked| label.contains(tracked))
        {
            return;
        }
        if matches!(c, 'c' | 'n' | 'p') || (c == 'u' && prefix.starts_with(['>', '<', '='])) {
            return;
        }
        state.record_unhandled(label);
    }

    fn unhandled_escape(&mut self, _: &mut Screen, i1: Option<u8>, i2: Option<u8>, b: u8) {
        if b == b'\\' {
            return;
        }
        if let Ok(mut state) = self.state.lock() {
            let label = format!(
                "ESC {}{}{}",
                i1.map_or(String::new(), |value| (value as char).to_string()),
                i2.map_or(String::new(), |value| (value as char).to_string()),
                b as char
            );
            state.record_unhandled(label);
        }
    }

    fn unhandled_control(&mut self, _: &mut Screen, b: u8) {
        if b == 0x07 {
            return;
        }
        if let Ok(mut state) = self.state.lock() {
            state.record_unhandled(format!("CTRL 0x{b:02x}"));
        }
    }
}

/// Complete terminal escape sequence seen on the output stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scanned {
    Csi(String),
    Osc(Vec<String>),
}

/// Terminal query detected in app output that a real terminal answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Query {
    Da1,
    Da2,
    DsrStatus,
    CursorPosition,
    Decrqm(u32),
    OscColor(u8),
    ClipboardRead(Vec<u8>),
}

/// A terminal reply ready to write back to the PTY.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryReply {
    pub label: String,
    pub bytes: String,
}

/// Incremental scanner for CSI and OSC sequences crossing read chunks.
#[derive(Default)]
pub struct EscapeScanner {
    pending: Vec<u8>,
}

impl EscapeScanner {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Scanned> {
        self.pending.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            let Some(start) = self.pending.iter().position(|byte| *byte == 0x1b) else {
                self.pending.clear();
                break;
            };
            if start > 0 {
                self.pending.drain(..start);
            }
            if self.pending.len() < 2 {
                break;
            }
            match self.pending[1] {
                b'[' => {
                    let final_pos = self.pending[2..]
                        .iter()
                        .position(|byte| (0x40..=0x7e).contains(byte))
                        .map(|index| index + 2);
                    let Some(end) = final_pos else {
                        if self.pending.len() > 8192 {
                            self.pending.clear();
                        }
                        break;
                    };
                    let body = String::from_utf8_lossy(&self.pending[2..=end]).into_owned();
                    self.pending.drain(..=end);
                    out.push(Scanned::Csi(body));
                }
                b']' => {
                    let mut end = None;
                    let mut index = 2;
                    while index < self.pending.len() {
                        if self.pending[index] == 0x07 {
                            end = Some((index, index + 1));
                            break;
                        }
                        if self.pending[index] == 0x1b
                            && self.pending.get(index + 1) == Some(&b'\\')
                        {
                            end = Some((index, index + 2));
                            break;
                        }
                        index += 1;
                    }
                    let Some((body_end, total_end)) = end else {
                        if self.pending.len() > 16384 {
                            self.pending.clear();
                        }
                        break;
                    };
                    let raw = String::from_utf8_lossy(&self.pending[2..body_end]).into_owned();
                    self.pending.drain(..total_end);
                    let params = raw.split(';').map(str::to_owned).collect();
                    out.push(Scanned::Osc(params));
                }
                b'P' | b'_' | b'^' | b'X' => {
                    let mut end = None;
                    let mut index = 2;
                    while index + 1 < self.pending.len() {
                        if self.pending[index] == 0x1b && self.pending[index + 1] == b'\\' {
                            end = Some(index + 2);
                            break;
                        }
                        index += 1;
                    }
                    let Some(total_end) = end else {
                        if self.pending.len() > 16384 {
                            self.pending.clear();
                        }
                        break;
                    };
                    self.pending.drain(..total_end);
                }
                other => {
                    let _ = other;
                    self.pending.drain(..2);
                }
            }
        }
        out
    }
}

fn parse_param_list(params: &str) -> Vec<u32> {
    params
        .split(';')
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect()
}

/// Update protocol state from a scanned sequence and collect any query.
pub fn handle_scanned(state: &mut ProtocolState, scanned: &Scanned) -> Option<Query> {
    match scanned {
        Scanned::Csi(body) => {
            if body.is_empty() {
                return None;
            }
            let (params, final_char) = body.split_at(body.len() - 1);
            let final_char = final_char.chars().next().unwrap_or(' ');
            if (final_char == 'h' || final_char == 'l')
                && let Some(rest) = params.strip_prefix('?')
            {
                for mode in parse_param_list(rest) {
                    state.extra_modes.insert(mode, final_char == 'h');
                }
                return None;
            }
            if final_char == 'u' {
                if let Some(rest) = params.strip_prefix('>') {
                    let flags = parse_param_list(rest).first().copied().unwrap_or(0);
                    state.kitty_stack.push(state.kitty_keyboard_flags);
                    state.kitty_keyboard_flags = flags;
                    return None;
                }
                if let Some(rest) = params.strip_prefix('<') {
                    let count = parse_param_list(rest).first().copied().unwrap_or(1).max(1);
                    for _ in 0..count {
                        state.kitty_keyboard_flags = state.kitty_stack.pop().unwrap_or(0);
                    }
                    return None;
                }
                if let Some(rest) = params.strip_prefix('=') {
                    let values = parse_param_list(rest);
                    let flags = values.first().copied().unwrap_or(0);
                    let mode = values.get(1).copied().unwrap_or(1);
                    match mode {
                        2 => state.kitty_keyboard_flags |= flags,
                        3 => state.kitty_keyboard_flags &= !flags,
                        _ => state.kitty_keyboard_flags = flags,
                    }
                    return None;
                }
            }
            match (params, final_char) {
                ("" | "0", 'c') => return Some(Query::Da1),
                (">" | ">0", 'c') => return Some(Query::Da2),
                ("5", 'n') => return Some(Query::DsrStatus),
                ("6", 'n') => return Some(Query::CursorPosition),
                (rest, 'p') if rest.ends_with('$') => {
                    let mode_part = rest.trim_end_matches('$');
                    if let Some(mode) = mode_part.strip_prefix('?') {
                        let mode = mode.parse::<u32>().ok()?;
                        return Some(Query::Decrqm(mode));
                    }
                }
                _ => {}
            }
            None
        }
        Scanned::Osc(params) => {
            let first = params.first().map_or("", String::as_str);
            let second = params.get(1).map_or("", String::as_str);
            match first {
                "10" | "11" | "12" if second == "?" => {
                    Some(Query::OscColor(first.parse::<u8>().ok()?))
                }
                "52" if params.len() >= 3 && params.get(2).map(String::as_str) == Some("?") => {
                    Some(Query::ClipboardRead(
                        params.get(1).cloned().unwrap_or_default().into_bytes(),
                    ))
                }
                _ => None,
            }
        }
    }
}

/// Text and metadata for one committed terminal frame.
#[derive(Debug, Clone)]
pub struct FrameRecord {
    pub seq: u64,
    pub at_ms: u64,
    pub hash: String,
    pub trigger: String,
    pub screen: ScreenSnapshot,
}

/// Bounded frame timeline for animation and visual-regression tests.
#[derive(Debug)]
pub struct Timeline {
    pub frames: VecDeque<FrameRecord>,
    pub started: Instant,
    pub total: u64,
}

impl Timeline {
    #[must_use]
    pub const fn new(started: Instant) -> Self {
        Self {
            frames: VecDeque::new(),
            started,
            total: 0,
        }
    }

    pub fn push(&mut self, record: FrameRecord) {
        self.total = self.total.saturating_add(1);
        if self.frames.len() >= TIMELINE_CAP {
            self.frames.pop_front();
        }
        self.frames.push_back(record);
    }

    #[must_use]
    pub fn latest_seq(&self) -> u64 {
        self.frames.back().map_or(0, |frame| frame.seq)
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn partial_marker_prefix(bytes: &[u8], marker: &[u8]) -> usize {
    let max = bytes.len().min(marker.len().saturating_sub(1));
    for len in (1..=max).rev() {
        if bytes[bytes.len() - len..] == marker[..len] {
            return len;
        }
    }
    0
}

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Minimal standard base64 encoder for OSC 52 replies.
#[must_use]
pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(BASE64_ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(BASE64_ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(BASE64_ALPHABET[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_ALPHABET[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Minimal standard base64 decoder for OSC 52 writes.
#[must_use]
pub fn base64_decode(bytes: &[u8]) -> Option<Vec<u8>> {
    const fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let filtered: Vec<u8> = bytes
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if !filtered.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::new();
    for chunk in filtered.chunks(4) {
        let a = value(chunk[0])?;
        let b = value(chunk[1])?;
        let c = if chunk[2] == b'=' {
            None
        } else {
            Some(value(chunk[2])?)
        };
        let d = if chunk[3] == b'=' {
            None
        } else {
            Some(value(chunk[3])?)
        };
        out.push((a << 2) | (b >> 4));
        if let Some(c) = c {
            out.push((b << 4) | (c >> 2));
            if let Some(d) = d {
                out.push((c << 6) | d);
            }
        }
    }
    Some(out)
}

/// Protocol-aware terminal core owning the vt100 parser, modes and timeline.
pub struct TerminalCore {
    pub parser: Parser<TapCallbacks>,
    pub protocol: Arc<Mutex<ProtocolState>>,
    pub profile: TerminalProfile,
    pub timeline: Timeline,
    pending: Vec<u8>,
    sync_active: bool,
}

impl TerminalCore {
    #[must_use]
    pub fn new(rows: u16, cols: u16, profile: TerminalProfile) -> Self {
        let started = Instant::now();
        let protocol = Arc::new(Mutex::new(ProtocolState::default()));
        let callbacks = TapCallbacks {
            state: Arc::clone(&protocol),
        };
        let parser = Parser::new_with_callbacks(
            std::num::NonZeroU16::new(rows).unwrap_or(std::num::NonZeroU16::MIN),
            std::num::NonZeroU16::new(cols).unwrap_or(std::num::NonZeroU16::MIN),
            4096,
            callbacks,
        );
        Self {
            parser,
            protocol,
            profile,
            timeline: Timeline::new(started),
            pending: Vec::new(),
            sync_active: false,
        }
    }

    /// Feed app output bytes, buffering synchronized updates until their end
    /// marker so a frame is committed atomically.
    pub fn process(&mut self, bytes: &[u8], trigger: &str) {
        self.pending.extend_from_slice(bytes);
        let mut processed = false;
        loop {
            if self.sync_active {
                if let Some(pos) = find_subslice(&self.pending, END_SYNC) {
                    if pos > 0 {
                        self.parser.process(&self.pending[..pos]);
                    }
                    self.pending.drain(..pos + END_SYNC.len());
                    self.sync_active = false;
                    if let Ok(mut state) = self.protocol.lock() {
                        state.extra_modes.insert(2026, false);
                    }
                    self.commit_frame("sync");
                    processed = false;
                    continue;
                }
                break;
            }
            if let Some(pos) = find_subslice(&self.pending, START_SYNC) {
                if pos > 0 {
                    self.parser.process(&self.pending[..pos]);
                    processed = true;
                }
                self.pending.drain(..pos + START_SYNC.len());
                self.sync_active = true;
                if let Ok(mut state) = self.protocol.lock() {
                    state.extra_modes.insert(2026, true);
                }
                continue;
            }
            let keep = partial_marker_prefix(&self.pending, START_SYNC);
            let flush = self.pending.len().saturating_sub(keep);
            if flush > 0 {
                self.parser.process(&self.pending[..flush]);
                self.pending.drain(..flush);
                processed = true;
            }
            break;
        }
        if processed && !self.sync_active {
            self.commit_frame(trigger);
        }
    }

    fn commit_frame(&mut self, trigger: &str) {
        let Ok(mut state) = self.protocol.lock() else {
            return;
        };
        state.frame_seq = state.frame_seq.saturating_add(1);
        let mut snapshot = self.capture(&state);
        snapshot.frame_seq = state.frame_seq;
        snapshot.frame_hash = snapshot_hash(&snapshot);
        state.frame_hash.clone_from(&snapshot.frame_hash);
        let record = FrameRecord {
            seq: state.frame_seq,
            at_ms: u64::try_from(self.timeline.started.elapsed().as_millis()).unwrap_or(0),
            hash: snapshot.frame_hash.clone(),
            trigger: trigger.to_owned(),
            screen: snapshot,
        };
        self.timeline.push(record);
    }

    fn capture(&self, state: &ProtocolState) -> ScreenSnapshot {
        let screen = self.parser.screen();
        let mut snapshot = ScreenSnapshot::capture(screen);
        let modes = modes_for(screen, state);
        snapshot
            .cursor_style
            .clone_from(&modes.display.cursor_style);
        snapshot.cursor_blink = modes.display.cursor_blink;
        snapshot.title.clone_from(&state.title);
        snapshot.clipboard.clone_from(&state.clipboard);
        snapshot.bells = state.bell_count;
        snapshot.links.clone_from(&state.links);
        snapshot.modes = modes;
        snapshot.frame_seq = state.frame_seq;
        snapshot.frame_hash.clone_from(&state.frame_hash);
        snapshot
    }

    /// Capture a coherent screen snapshot including protocol metadata.
    #[must_use]
    pub fn screen(&self) -> ScreenSnapshot {
        let state = self
            .protocol
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.capture(&state)
    }

    /// Current negotiated terminal modes.
    #[must_use]
    pub fn modes(&self) -> TerminalModes {
        let state = self
            .protocol
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        modes_for(self.parser.screen(), &state)
    }

    /// Resize the emulated grid.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.parser.set_size(
            std::num::NonZeroU16::new(rows).unwrap_or(std::num::NonZeroU16::MIN),
            std::num::NonZeroU16::new(cols).unwrap_or(std::num::NonZeroU16::MIN),
        );
        self.commit_frame("resize");
    }

    /// Build the terminal reply for a query sequence.
    #[must_use]
    pub fn answer_query(&self, query: &Query) -> Option<QueryReply> {
        let screen = self.parser.screen();
        let (label, bytes) = match query {
            Query::Da1 => ("DA1".to_owned(), "\x1b[?62;22c".to_owned()),
            Query::Da2 => ("DA2".to_owned(), "\x1b[>0;10;1c".to_owned()),
            Query::DsrStatus => ("DSR-status".to_owned(), "\x1b[0n".to_owned()),
            Query::CursorPosition => {
                let (row, col) = screen.cursor_position();
                (
                    "DSR-cursor".to_owned(),
                    format!("\x1b[{};{}R", row.saturating_add(1), col.saturating_add(1)),
                )
            }
            Query::Decrqm(mode) => {
                let status = {
                    let state = self
                        .protocol
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    decrqm_status(screen, &state, *mode)
                };
                (format!("DECRQM-{mode}"), format!("\x1b[?{mode};{status}$y"))
            }
            Query::OscColor(index) => {
                let rgb = match index {
                    10 => self.profile.fg,
                    11 => self.profile.bg,
                    _ => self.profile.cursor,
                };
                (
                    format!("OSC-{index}-colour"),
                    format!("\x1b]{index};{}\x1b\\", TerminalProfile::osc_rgb(rgb)),
                )
            }
            Query::ClipboardRead(selection) => {
                let selection = String::from_utf8_lossy(selection);
                let selection = if selection.is_empty() || selection == "?" {
                    "c"
                } else {
                    selection.as_ref()
                };
                let encoded = {
                    let state = self
                        .protocol
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    base64_encode(state.clipboard.as_deref().unwrap_or("").as_bytes())
                };
                (
                    "OSC-52-read".to_owned(),
                    format!("\x1b]52;{selection};{encoded}\x1b\\"),
                )
            }
        };
        Some(QueryReply { label, bytes })
    }

    /// Count a query that was observed but not answered.
    pub fn note_query(&self) {
        if let Ok(mut state) = self.protocol.lock() {
            state.query_count = state.query_count.saturating_add(1);
        }
    }

    /// Count a reply written back to the PTY.
    pub fn note_reply(&self) {
        if let Ok(mut state) = self.protocol.lock() {
            state.reply_count = state.reply_count.saturating_add(1);
        }
    }

    /// Latest committed frame sequence.
    #[must_use]
    pub fn frame_seq(&self) -> u64 {
        self.protocol.lock().map_or(0, |state| state.frame_seq)
    }

    /// Whether a synchronized update is currently buffered.
    #[must_use]
    pub const fn sync_active(&self) -> bool {
        self.sync_active
    }
}

fn modes_for(screen: &Screen, state: &ProtocolState) -> TerminalModes {
    let (cursor_style, cursor_blink) = cursor_style_name(screen.cursor_style());
    TerminalModes {
        application_cursor: screen.application_cursor(),
        application_keypad: screen.application_keypad(),
        bracketed_paste: screen.bracketed_paste(),
        mouse_mode: mouse_mode_name(screen.mouse_protocol_mode()).to_owned(),
        mouse_encoding: mouse_encoding_name(screen.mouse_protocol_encoding()).to_owned(),
        input: TerminalInputModes {
            focus_events: state.focus_events(),
            sgr_pixels: state.sgr_pixels(),
            synchronized_update: state.synchronized_update(),
        },
        kitty_keyboard_flags: state.kitty_keyboard_flags,
        display: TerminalDisplayModes {
            alternate_screen: screen.alternate_screen(),
            cursor_hidden: screen.hide_cursor(),
            cursor_style: cursor_style.to_owned(),
            cursor_blink,
        },
    }
}

fn decrqm_status(screen: &Screen, state: &ProtocolState, mode: u32) -> u8 {
    let value = if let Some(value) = state.extra_modes.get(&mode) {
        *value
    } else {
        match mode {
            1 => screen.application_cursor(),
            25 => !screen.hide_cursor(),
            1006 => screen.mouse_protocol_encoding() == MouseProtocolEncoding::Sgr,
            1049 => screen.alternate_screen(),
            2004 => screen.bracketed_paste(),
            _ => return 0,
        }
    };
    if value { 1 } else { 2 }
}

fn snapshot_hash(snapshot: &ScreenSnapshot) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    snapshot.text.hash(&mut hasher);
    snapshot.ansi.hash(&mut hasher);
    snapshot.cursor.hash(&mut hasher);
    snapshot.cursor_hidden.hash(&mut hasher);
    snapshot.cursor_style.hash(&mut hasher);
    snapshot.title.hash(&mut hasher);
    snapshot.clipboard.hash(&mut hasher);
    snapshot.modes.mouse_mode.hash(&mut hasher);
    snapshot.modes.kitty_keyboard_flags.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Convert a colour for compatibility with existing screen helpers.
#[must_use]
pub fn color_hex(rgb: (u8, u8, u8)) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2)
}

/// Whether a frame summary includes the full screen snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameDetail {
    Full,
    Summary,
}

impl FrameDetail {
    const fn is_full(self) -> bool {
        matches!(self, Self::Full)
    }
}

impl From<bool> for FrameDetail {
    fn from(full: bool) -> Self {
        if full { Self::Full } else { Self::Summary }
    }
}

/// Summary value for a frame record.
#[must_use]
pub fn frame_summary(record: &FrameRecord, full: FrameDetail) -> Value {
    let screen = &record.screen;
    let mut value = json!({
        "seq": record.seq,
        "at_ms": record.at_ms,
        "hash": record.hash,
        "trigger": record.trigger,
        "cols": screen.cols,
        "rows": screen.rows,
        "cursor": {"row": screen.cursor.0, "col": screen.cursor.1, "hidden": screen.cursor_hidden},
        "title": screen.title,
        "bells": screen.bells,
        "frame_hash": screen.frame_hash,
        "text": screen.text,
    });
    if full.is_full() {
        value["screen"] = screen.to_json(IncludeCells::Included);
    }
    value
}

/// Clone a timeline slice for MCP responses.
#[must_use]
pub fn timeline_json(timeline: &Timeline, since: u64, limit: usize, full: FrameDetail) -> Value {
    let frames: Vec<Value> = timeline
        .frames
        .iter()
        .filter(|frame| frame.seq > since)
        .rev()
        .take(limit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|frame| frame_summary(frame, full))
        .collect();
    json!({
        "frames": frames,
        "count": frames.len(),
        "latest_seq": timeline.latest_seq(),
        "total": timeline.total,
        "started_at_ms": u64::try_from(timeline.started.elapsed().as_millis()).unwrap_or(0),
    })
}

/// Normalize a terminal reply string to bytes.
#[must_use]
pub fn reply_bytes(reply: &QueryReply) -> Vec<u8> {
    reply.bytes.as_bytes().to_vec()
}

/// Convert an escape-bearing string to a readable JSON-safe label.
#[must_use]
pub fn escape_visible(bytes: &[u8]) -> String {
    let mut out = String::new();
    for byte in bytes {
        match byte {
            b'\x1b' => out.push_str("\\x1b"),
            b'\r' => out.push_str("\\r"),
            b'\n' => out.push_str("\\n"),
            0x20..=0x7e => out.push(*byte as char),
            _ => {
                let _ = write!(out, "\\x{byte:02x}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core() -> TerminalCore {
        TerminalCore::new(24, 80, TerminalProfile::default())
    }

    fn scan(core: &TerminalCore, bytes: &[u8]) -> Vec<Query> {
        let mut scanner = EscapeScanner::new();
        let items = scanner.feed(bytes);
        let mut queries = Vec::new();
        if let Ok(mut state) = core.protocol.lock() {
            for item in &items {
                if let Some(query) = handle_scanned(&mut state, item) {
                    queries.push(query);
                }
            }
        }
        queries
    }

    #[test]
    fn tracks_negotiated_modes_and_kitty_flags() {
        let mut term = core();
        let bytes = b"\x1b[?2004h\x1b[?1004h\x1b[?1016h\x1b[?2026h\x1b[>3u\x1b[?2026l";
        let queries = scan(&term, bytes);
        assert_eq!(queries, Vec::new());
        term.process(bytes, "test");
        let modes = term.modes();
        assert!(modes.bracketed_paste);
        assert!(modes.input.focus_events);
        assert!(modes.input.sgr_pixels);
        assert_eq!(modes.kitty_keyboard_flags, 3);
        assert!(!modes.input.synchronized_update);
    }

    #[test]
    fn answers_terminal_queries_from_profile_and_cursor() {
        let mut core = core();
        core.process(b"hi", "test");
        assert_eq!(
            core.answer_query(&Query::CursorPosition)
                .unwrap_or_else(|| panic!("unexpected None"))
                .bytes,
            "\x1b[1;3R"
        );
        assert_eq!(
            core.answer_query(&Query::Da1)
                .unwrap_or_else(|| panic!("unexpected None"))
                .bytes,
            "\x1b[?62;22c"
        );
        assert_eq!(
            core.answer_query(&Query::DsrStatus)
                .unwrap_or_else(|| panic!("unexpected None"))
                .bytes,
            "\x1b[0n"
        );
        assert_eq!(
            core.answer_query(&Query::OscColor(10))
                .unwrap_or_else(|| panic!("unexpected None"))
                .bytes,
            "\x1b]10;rgb:e6e6/e8e8/eeee\x1b\\"
        );
        let queries = scan(&core, b"\x1b[6n\x1b[c\x1b[>0c\x1b[?1004$p");
        assert!(queries.contains(&Query::CursorPosition));
        assert!(queries.contains(&Query::Da1));
        assert!(queries.contains(&Query::Da2));
        assert!(queries.contains(&Query::Decrqm(1004)));
    }

    #[test]
    fn captures_title_clipboard_bells_and_links() {
        let mut core = core();
        let bytes =
            b"\x1b]2;Automata Test\x07\x1b]52;c;aGk=\x07\x07\x1b]8;;https://example.test\x07";
        core.process(bytes, "test");
        let screen = core.screen();
        assert_eq!(screen.title.as_deref(), Some("Automata Test"));
        assert_eq!(screen.clipboard.as_deref(), Some("hi"));
        assert_eq!(screen.bells, 1);
        assert_eq!(screen.links, vec!["https://example.test".to_owned()]);
        assert!(screen.frame_seq >= 1);
        assert_ne!(screen.frame_hash, "");
    }

    #[test]
    fn synchronized_updates_commit_one_atomic_frame() {
        let mut core = core();
        core.process(b"before", "output");
        let first = core.timeline.latest_seq();
        core.process(b"\x1b[?2026hAFTER", "output");
        assert!(core.sync_active());
        assert_eq!(core.timeline.latest_seq(), first);
        assert!(!core.screen().text.contains("AFTER"));
        core.process(b"\x1b[?2026l", "output");
        assert!(!core.sync_active());
        assert_eq!(core.timeline.latest_seq(), first + 1);
        assert!(core.screen().text.contains("AFTER"));
    }

    #[test]
    fn scanner_and_base64_handle_split_sequences() {
        let mut scanner = EscapeScanner::new();
        assert_eq!(scanner.feed(b"abc\x1b["), Vec::new());
        assert_eq!(scanner.feed(b"6n"), vec![Scanned::Csi("6n".to_owned())]);
        assert_eq!(scanner.feed(b"\x1b]52;c;aG"), Vec::new());
        assert_eq!(
            scanner.feed(b"k=\x07"),
            vec![Scanned::Osc(vec![
                "52".to_owned(),
                "c".to_owned(),
                "aGk=".to_owned()
            ])]
        );
        let encoded = base64_encode(b"hello world");
        assert_eq!(
            base64_decode(encoded.as_bytes()).unwrap_or_else(|| panic!("unexpected None")),
            b"hello world"
        );
    }

    #[test]
    fn decrqm_reports_mode_state() {
        let mut core = core();
        let bytes = b"\x1b[?2004h\x1b[?1004l";
        scan(&core, bytes);
        core.process(bytes, "test");
        assert_eq!(
            core.answer_query(&Query::Decrqm(2004))
                .unwrap_or_else(|| panic!("unexpected None"))
                .bytes,
            "\x1b[?2004;1$y"
        );
        assert_eq!(
            core.answer_query(&Query::Decrqm(1004))
                .unwrap_or_else(|| panic!("unexpected None"))
                .bytes,
            "\x1b[?1004;2$y"
        );
        assert_eq!(
            core.answer_query(&Query::Decrqm(9999))
                .unwrap_or_else(|| panic!("unexpected None"))
                .bytes,
            "\x1b[?9999;0$y"
        );
    }
}
