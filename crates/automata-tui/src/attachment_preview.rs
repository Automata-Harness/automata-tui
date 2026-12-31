//! Cell-safe, bounded attachment previews for the TUI modal.
//!
//! Preview decoding never runs on untrusted provider bytes without limits and
//! never exceeds a small grayscale glyph grid. PNG/JPEG/WebP images and video
//! poster frames (bounded ffmpeg timeout, scaled single frame) render through
//! the same bounded grid; unavailable types fall back to explicit metadata-only
//! notices instead of pretending the content was inspected.

use std::io::Cursor;

/// Width of the bounded cell preview grid.
pub const PREVIEW_COLUMNS: u32 = 36;
/// Height of the bounded cell preview grid.
pub const PREVIEW_ROWS: u32 = 12;
/// Maximum source edge decoded for a preview.
pub const MAX_PREVIEW_EDGE: u32 = 1024;
/// Maximum source pixels decoded for a preview.
pub const MAX_PREVIEW_PIXELS: u64 = 1_000_000;

const fn ramp(level: usize) -> char {
    match level {
        0 => ' ',
        1 => '░',
        2 => '▒',
        3 => '▓',
        _ => '█',
    }
}

/// Build preview lines for an attachment's metadata and fetched bytes.
#[must_use]
pub fn preview_lines(meta: &serde_json::Value, bytes: &[u8]) -> Vec<String> {
    let name = meta
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("attachment");
    let kind = meta
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("file");
    let mime = meta
        .get("mime")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let expected_bytes = meta
        .get("bytes")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(bytes.len() as u64);
    let mut lines = vec![
        format!("{name} · {kind} · {mime}"),
        format!(
            "Will send exactly {expected_bytes} bytes ({} fetched)",
            bytes.len()
        ),
    ];
    if let (Some(width), Some(height)) = (
        meta.get("width").and_then(serde_json::Value::as_u64),
        meta.get("height").and_then(serde_json::Value::as_u64),
    ) {
        lines.push(format!("Dimensions: {width}x{height}"));
    }
    if let Some(duration) = meta.get("duration_ms").and_then(serde_json::Value::as_u64) {
        lines.push(format!(
            "Duration: {}.{}s",
            duration / 1000,
            (duration % 1000) / 100
        ));
    }
    match mime {
        "image/png" => match png_thumbnail(bytes) {
            Ok((width, height, rows)) => {
                lines.push(format!(
                    "Cell-safe PNG preview (source {width}x{height}, bounded {PREVIEW_COLUMNS}x{PREVIEW_ROWS}):"
                ));
                lines.extend(rows);
            }
            Err(error) => lines.push(format!("PNG preview unavailable: {error}")),
        },
        "image/jpeg" => push_raster_preview(&mut lines, bytes, image::ImageFormat::Jpeg, "JPEG"),
        "image/webp" => push_raster_preview(&mut lines, bytes, image::ImageFormat::WebP, "WebP"),
        other if other.starts_with("image/") => lines.push(format!(
            "Raster preview unavailable for {other}; metadata only (no bundled decoder)."
        )),
        "video/mp4" | "video/webm" => match video_poster_thumbnail(bytes) {
            Ok((width, height, rows)) => {
                lines.push(format!(
                    "Cell-safe video poster preview (poster {width}x{height}, bounded {PREVIEW_COLUMNS}x{PREVIEW_ROWS}):"
                ));
                lines.extend(rows);
            }
            Err(error) => lines.push(format!(
                "Video poster preview unavailable: {error}; metadata only. Unless a native video path is configured, the model receives a generic file reference and does not watch the video."
            )),
        },
        _ => lines.push(String::from(
            "No raster preview for this file type; metadata only.",
        )),
    }
    lines
}

fn rgb_luminance(r: u8, g: u8, b: u8) -> u8 {
    let weighted = u16::from(r) * 30 + u16::from(g) * 59 + u16::from(b) * 11;
    u8::try_from(weighted / 100).unwrap_or(u8::MAX)
}

/// Decode a PNG into a bounded grayscale block-character thumbnail.
///
/// # Errors
/// Returns an error for malformed PNG data or dimensions beyond the bounds.
pub fn png_thumbnail(bytes: &[u8]) -> Result<(u32, u32, Vec<String>), String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("PNG header refused: {error}"))?;
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    if width == 0 || height == 0 {
        return Err(String::from("PNG has zero dimensions"));
    }
    if width > MAX_PREVIEW_EDGE
        || height > MAX_PREVIEW_EDGE
        || u64::from(width) * u64::from(height) > MAX_PREVIEW_PIXELS
    {
        return Err(format!(
            "PNG {width}x{height} exceeds preview bounds {MAX_PREVIEW_EDGE}x{MAX_PREVIEW_EDGE}/{MAX_PREVIEW_PIXELS} pixels"
        ));
    }
    let mut buffer = vec![0u8; reader.output_buffer_size()];
    let frame = reader
        .next_frame(&mut buffer)
        .map_err(|error| format!("PNG decode failed: {error}"))?;
    let pixels = &buffer[..frame.buffer_size()];
    let count = (width * height) as usize;
    let luminance = |index: usize| -> u8 {
        match frame.color_type {
            png::ColorType::Rgb => {
                let offset = index * 3;
                rgb_luminance(pixels[offset], pixels[offset + 1], pixels[offset + 2])
            }
            png::ColorType::Rgba => {
                let offset = index * 4;
                rgb_luminance(pixels[offset], pixels[offset + 1], pixels[offset + 2])
            }
            png::ColorType::Grayscale => pixels[index],
            png::ColorType::GrayscaleAlpha => pixels[index * 2],
            png::ColorType::Indexed => 0,
        }
    };
    let bytes_per_pixel = match frame.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Indexed => {
            return Err(String::from("indexed PNG was not expanded"));
        }
    };
    if pixels.len() < count * bytes_per_pixel {
        return Err(String::from("PNG pixel buffer too short"));
    }
    let rows = preview_rows(width, height, luminance);
    Ok((width, height, rows))
}

fn preview_dimensions(width: u32, height: u32, label: &str) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err(format!("{label} has zero dimensions"));
    }
    if width > MAX_PREVIEW_EDGE
        || height > MAX_PREVIEW_EDGE
        || u64::from(width) * u64::from(height) > MAX_PREVIEW_PIXELS
    {
        return Err(format!(
            "{label} {width}x{height} exceeds preview bounds {MAX_PREVIEW_EDGE}x{MAX_PREVIEW_EDGE}/{MAX_PREVIEW_PIXELS} pixels"
        ));
    }
    Ok(())
}

fn push_raster_preview(
    lines: &mut Vec<String>,
    bytes: &[u8],
    format: image::ImageFormat,
    label: &str,
) {
    match raster_thumbnail(bytes, format, label) {
        Ok((width, height, rows)) => {
            lines.push(format!(
                "Cell-safe {label} preview (source {width}x{height}, bounded {PREVIEW_COLUMNS}x{PREVIEW_ROWS}):"
            ));
            lines.extend(rows);
        }
        Err(error) => lines.push(format!(
            "{label} preview unavailable: {error}; metadata only"
        )),
    }
}

fn raster_thumbnail(
    bytes: &[u8],
    format: image::ImageFormat,
    label: &str,
) -> Result<(u32, u32, Vec<String>), String> {
    let probe = image::ImageReader::with_format(Cursor::new(bytes), format);
    let (width, height) = probe
        .into_dimensions()
        .map_err(|error| format!("{label} header refused: {error}"))?;
    preview_dimensions(width, height, label)?;
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_PREVIEW_EDGE);
    limits.max_image_height = Some(MAX_PREVIEW_EDGE);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|error| format!("{label} decode failed: {error}"))?;
    let rgba = image.to_rgba8();
    let pixels = rgba.as_raw();
    let luminance = |index: usize| -> u8 {
        let offset = index * 4;
        rgb_luminance(pixels[offset], pixels[offset + 1], pixels[offset + 2])
    };
    let rows = preview_rows(width, height, luminance);
    Ok((width, height, rows))
}

const MAX_POSTER_BYTES: u64 = 512 * 1024;

fn video_poster_thumbnail(bytes: &[u8]) -> Result<(u32, u32, Vec<String>), String> {
    use std::io::Read as _;
    use std::io::Write as _;
    use std::process::{Command, Stdio};
    let mut child = Command::new("timeout")
        .args([
            "5s",
            "ffmpeg",
            "-v",
            "error",
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-vf",
            "scale=160:-1:flags=neighbor",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("ffmpeg unavailable: {error}"))?;
    let mut stdin = child.stdin.take().ok_or("ffmpeg stdin unavailable")?;
    let input = bytes.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let mut stdout = child.stdout.take().ok_or("ffmpeg stdout unavailable")?;
    let mut poster = Vec::new();
    stdout
        .by_ref()
        .take(MAX_POSTER_BYTES)
        .read_to_end(&mut poster)
        .map_err(|error| format!("ffmpeg poster read failed: {error}"))?;
    let _ = writer.join();
    let status = child
        .wait()
        .map_err(|error| format!("ffmpeg wait failed: {error}"))?;
    if !status.success() || poster.is_empty() {
        return Err(String::from("ffmpeg could not extract a poster frame"));
    }
    png_thumbnail(&poster)
}

fn preview_rows(width: u32, height: u32, luminance: impl Fn(usize) -> u8) -> Vec<String> {
    let cols = PREVIEW_COLUMNS.min(width);
    let rows = PREVIEW_ROWS.min(height);
    let mut lines = Vec::with_capacity(rows as usize);
    for row in 0..rows {
        let mut line = String::with_capacity(cols as usize);
        for col in 0..cols {
            let x0 = u64::from(col) * u64::from(width) / u64::from(cols);
            let x1 = ((u64::from(col + 1) * u64::from(width) / u64::from(cols)).max(x0 + 1))
                .min(u64::from(width));
            let y0 = u64::from(row) * u64::from(height) / u64::from(rows);
            let y1 = ((u64::from(row + 1) * u64::from(height) / u64::from(rows)).max(y0 + 1))
                .min(u64::from(height));
            let mut total = 0u64;
            let mut samples = 0u64;
            for y in y0..y1 {
                for x in x0..x1 {
                    let Some(index) = usize::try_from(y * u64::from(width) + x).ok() else {
                        continue;
                    };
                    total += u64::from(luminance(index));
                    samples += 1;
                }
            }
            let average = total.checked_div(samples).unwrap_or(0);
            let level = ((average * 4 + 127) / 255).min(4) as usize;
            line.push(ramp(level));
        }
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{png_thumbnail, preview_lines};

    fn tiny_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap_or_else(|_| panic!("header"));
            let mut pixels = Vec::with_capacity((width * height * 4) as usize);
            for y in 0..height {
                for x in 0..width {
                    let value = if (x + y) % 2 == 0 { 255 } else { 0 };
                    pixels.extend_from_slice(&[value, value, value, 255]);
                }
            }
            writer
                .write_image_data(&pixels)
                .unwrap_or_else(|_| panic!("pixels"));
        }
        out
    }

    #[test]
    fn png_preview_is_bounded_and_cell_safe() {
        let bytes = tiny_png(4, 2);
        let (width, height, rows) = png_thumbnail(&bytes).unwrap_or_else(|_| panic!("thumbnail"));
        assert_eq!((width, height), (4, 2));
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.chars().count() == 4));
        assert!(
            rows.iter()
                .all(|row| row.chars().all(|ch| !ch.is_control()))
        );
        let meta = serde_json::json!({
            "name": "shot.png", "kind": "image", "mime": "image/png",
            "bytes": bytes.len(), "width": 4, "height": 2
        });
        let lines = preview_lines(&meta, &bytes);
        let joined = lines.join("\n");
        assert!(
            joined.contains(&format!("Will send exactly {} bytes", bytes.len())),
            "{joined}"
        );
        assert!(joined.contains("4x2"), "{joined}");
        assert!(joined.contains("Cell-safe PNG preview"), "{joined}");
    }

    #[test]
    fn oversized_png_is_refused_before_decode() {
        let bytes = tiny_png(super::MAX_PREVIEW_EDGE + 1, 1);
        let error = png_thumbnail(&bytes)
            .err()
            .unwrap_or_else(|| panic!("oversized png must be refused"));
        assert!(error.contains("exceeds preview bounds"), "{error}");
    }

    #[test]
    fn unsupported_images_and_video_never_fake_a_raster_preview() {
        let jpeg = serde_json::json!({
            "name": "shot.jpg", "kind": "image", "mime": "image/jpeg", "bytes": 10
        });
        let lines = preview_lines(&jpeg, &[0xff, 0xd8, 0xff, 0]).join(" ");
        assert!(lines.contains("JPEG preview unavailable"), "{lines}");
        assert!(lines.contains("metadata only"), "{lines}");
        let video = serde_json::json!({
            "name": "clip.mp4", "kind": "video", "mime": "video/mp4",
            "bytes": 10, "duration_ms": 1500
        });
        let lines = preview_lines(&video, b"0123456789").join(
            "
",
        );
        assert!(
            lines.contains("Video poster preview unavailable"),
            "{lines}"
        );
        assert!(lines.contains("generic file reference"), "{lines}");
        assert!(lines.contains("not watch"), "{lines}");
        let pdf = serde_json::json!({
            "name": "doc.pdf", "kind": "file", "mime": "application/pdf", "bytes": 3
        });
        let lines = preview_lines(&pdf, b"abc").join(
            "
",
        );
        assert!(lines.contains("No raster preview"), "{lines}");
    }

    fn tiny_rgb(width: u32, height: u32) -> Vec<u8> {
        let mut pixels = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                let value = if (x + y) % 2 == 0 { 255 } else { 16 };
                pixels.extend_from_slice(&[value, value, value]);
            }
        }
        pixels
    }

    #[test]
    fn jpeg_and_webp_previews_decode_bounded() {
        let rgb = tiny_rgb(4, 2);
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(&rgb, 4, 2, image::ExtendedColorType::Rgb8)
            .unwrap_or_else(|_| panic!("jpeg encode"));
        let meta = serde_json::json!({
            "name": "shot.jpg", "kind": "image", "mime": "image/jpeg",
            "bytes": jpeg.len(), "width": 4, "height": 2
        });
        let joined = preview_lines(&meta, &jpeg).join(" ");
        assert!(joined.contains("Cell-safe JPEG preview"), "{joined}");
        assert!(joined.contains("4x2"), "{joined}");
        let mut webp = Vec::new();
        let rgba: Vec<u8> = rgb
            .chunks(3)
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
            .collect();
        image::codecs::webp::WebPEncoder::new_lossless(&mut webp)
            .encode(&rgba, 4, 2, image::ExtendedColorType::Rgba8)
            .unwrap_or_else(|_| panic!("webp encode"));
        let meta = serde_json::json!({
            "name": "shot.webp", "kind": "image", "mime": "image/webp",
            "bytes": webp.len(), "width": 4, "height": 2
        });
        let joined = preview_lines(&meta, &webp).join(" ");
        assert!(joined.contains("Cell-safe WebP preview"), "{joined}");
    }

    #[test]
    fn video_poster_preview_extracts_a_bounded_frame_when_ffmpeg_exists() {
        let probe = std::process::Command::new("ffmpeg")
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if probe.is_err() {
            return;
        }
        let path = String::from("/tmp/opencode")
            + "/automata-preview-"
            + &std::process::id().to_string()
            + ".mp4";
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=32x24:d=0.2",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "frag_keyframe+empty_moov",
                "-y",
                &path,
            ])
            .status()
            .unwrap_or_else(|_| panic!("ffmpeg fixture"));
        assert!(status.success(), "ffmpeg generated fixture");
        let video = std::fs::read(&path).unwrap_or_else(|_| panic!("read fixture"));
        std::fs::remove_file(&path).unwrap_or_else(|_| panic!("remove fixture"));
        let meta = serde_json::json!({
            "name": "clip.mp4", "kind": "video", "mime": "video/mp4",
            "bytes": video.len(), "duration_ms": 200
        });
        let joined = preview_lines(&meta, &video).join(" ");
        assert!(
            joined.contains("Cell-safe video poster preview"),
            "{joined}"
        );
        assert!(joined.contains("poster 160x120"), "{joined}");
    }
}
