//! Image conversion and formatting helpers bridging the Rust core to Slint.

use artefact::RenderedImage;
use chrono::{DateTime, Local, TimeZone};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// Rotate a premultiplied RGBA8 `RenderedImage` by `degrees` clockwise (snapped to 0/90/180/270).
pub fn rotate_rendered_image(img: RenderedImage, degrees: i32) -> RenderedImage {
    let deg = degrees.rem_euclid(360);
    let (w, h) = (img.width as usize, img.height as usize);
    let expected = w.saturating_mul(h).saturating_mul(4);
    if deg == 0 || w == 0 || h == 0 || img.rgba.len() < expected {
        return img;
    }
    let src = &img.rgba[..expected];
    match deg {
        90 => {
            let mut dst = vec![0u8; expected];
            for y in 0..h {
                let dx = h - 1 - y;
                for x in 0..w {
                    let s_i = (y * w + x) * 4;
                    let d_i = (x * h + dx) * 4;
                    dst[d_i..d_i + 4].copy_from_slice(&src[s_i..s_i + 4]);
                }
            }
            RenderedImage {
                width: img.height,
                height: img.width,
                rgba: dst,
            }
        }
        180 => {
            let mut dst = vec![0u8; expected];
            for y in 0..h {
                let dy = h - 1 - y;
                for x in 0..w {
                    let dx = w - 1 - x;
                    let s_i = (y * w + x) * 4;
                    let d_i = (dy * w + dx) * 4;
                    dst[d_i..d_i + 4].copy_from_slice(&src[s_i..s_i + 4]);
                }
            }
            RenderedImage {
                width: img.width,
                height: img.height,
                rgba: dst,
            }
        }
        270 => {
            let mut dst = vec![0u8; expected];
            for y in 0..h {
                for x in 0..w {
                    let dy = w - 1 - x;
                    let s_i = (y * w + x) * 4;
                    let d_i = (dy * h + y) * 4;
                    dst[d_i..d_i + 4].copy_from_slice(&src[s_i..s_i + 4]);
                }
            }
            RenderedImage {
                width: img.height,
                height: img.width,
                rgba: dst,
            }
        }
        _ => img,
    }
}

/// Wrap premultiplied RGBA8 pixels from `artefact` into a `slint::Image`.
pub fn to_slint_image(img: RenderedImage) -> Image {
    let expected = (img.width as usize).saturating_mul(img.height as usize).saturating_mul(4);
    if img.width == 0 || img.height == 0 || img.rgba.len() < expected {
        return Image::default();
    }
    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        &img.rgba[..expected],
        img.width,
        img.height,
    );
    Image::from_rgba8_premultiplied(buf)
}

/// A human-friendly file kind badge matching Artefact's Android badges.
pub fn file_kind_badge(path_or_name: &str) -> &'static str {
    let ext = std::path::Path::new(path_or_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => "PDF",
        "docx" | "docm" | "dotx" | "dotm" => "DOCX",
        "doc" | "dot" => "DOC",
        "odt" | "ott" => "ODT",
        "rtf" => "RTF",
        "pptx" | "pptm" | "ppsx" => "PPTX",
        "ppt" => "PPT",
        "xlsx" | "xlsm" | "xltx" => "XLSX",
        "xlsb" => "XLSB",
        "xls" => "XLS",
        "ods" => "ODS",
        "csv" => "CSV",
        "tsv" => "TSV",
        "md" | "markdown" => "MD",
        "txt" => "TXT",
        "png" | "jpg" | "jpeg" | "webp" | "tiff" | "tif" => "IMG",
        _ => "FILE",
    }
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_date_ms(ts_ms: i64) -> String {
    let dt: Option<DateTime<Local>> = Local.timestamp_millis_opt(ts_ms).single();
    match dt {
        Some(d) => d.format("%b %-d, %Y").to_string(),
        None => String::new(),
    }
}

pub fn format_relative_ms(ts_ms: i64) -> String {
    let now = chrono::Utc::now().timestamp_millis();
    let diff_s = (now - ts_ms).max(0) / 1000;
    if diff_s < 60 {
        "Just now".into()
    } else if diff_s < 3600 {
        format!("{}m ago", diff_s / 60)
    } else if diff_s < 86400 {
        format!("{}h ago", diff_s / 3600)
    } else if diff_s < 86400 * 7 {
        format!("{}d ago", diff_s / 86400)
    } else {
        format_date_ms(ts_ms)
    }
}

/// Convert a 0-based column index into Excel column letters (0 -> "A", 26 -> "AA").
pub fn col_label(mut col: u32) -> String {
    let mut out = Vec::new();
    loop {
        let rem = (col % 26) as u8;
        out.push((b'A' + rem) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    out.into_iter().rev().collect()
}

/// Format RGB triple (0..=1) or `0xRRGGBB` into `#RRGGBB`.
pub fn rgb_hex(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0x00FF_FFFF)
}

/// Detect whether the file at `path` is a Markdown file.
pub fn is_markdown(path: &str) -> bool {
    matches!(
        std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("md" | "markdown")
    )
}

/// Render the opening lines of a `.md` or `.txt` file onto a portrait white page thumbnail.
/// Uses an embedded 5x7 ASCII bitmap font with zero external dependencies and a bounded 16 KB read.
pub fn render_text_thumbnail(path: &str, max_side: u32) -> Option<RenderedImage> {
    use std::io::Read;

    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(4096);
    file.take(16 * 1024).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);

    let h = max_side.clamp(160, 480);
    let w = ((h as f32 * 0.81).round() as u32).clamp(130, 388);
    let (wi, hi) = (w as usize, h as usize);
    let mut rgba = vec![255u8; wi * hi * 4]; // Solid white paper, opaque a=255

    let fill_rect = |pixels: &mut [u8], x0: i32, y0: i32, rw: i32, rh: i32, col: [u8; 3]| {
        let sx = x0.max(0) as usize;
        let sy = y0.max(0) as usize;
        let ex = (x0 + rw).min(wi as i32).max(0) as usize;
        let ey = (y0 + rh).min(hi as i32).max(0) as usize;
        for y in sy..ey {
            let row = y * wi;
            for x in sx..ex {
                let i = (row + x) * 4;
                pixels[i] = col[0];
                pixels[i + 1] = col[1];
                pixels[i + 2] = col[2];
                pixels[i + 3] = 255;
            }
        }
    };

    let md = is_markdown(path);
    let accent = if md { [0x5E, 0x5C, 0xE6] } else { [0x64, 0x74, 0x8B] };
    // Subtle top document bar for quick visual distinction
    fill_rect(&mut rgba, 0, 0, w as i32, 4, accent);

    let pad_x = (w as i32 / 14).max(12);
    let mut y = (h as i32 / 14).max(16);
    let max_y = h as i32 - (h as i32 / 18).max(12);
    let char_w = 6i32;
    let max_cols = ((w as i32 - pad_x * 2) / char_w).max(12) as usize;

    let draw_text = |pixels: &mut [u8],
                     mut x: i32,
                     y_top: i32,
                     line: &str,
                     col: [u8; 3],
                     bold: bool,
                     limit: usize| {
        for ch in line.chars().take(limit) {
            let ascii = normalize_thumb_char(ch);
            if ascii != ' ' {
                let rows = glyph_5x7(ascii);
                for (ry, bits) in rows.iter().enumerate() {
                    let py = y_top + ry as i32;
                    if py < 0 || py >= hi as i32 {
                        continue;
                    }
                    for rx in 0..5i32 {
                        if (bits >> (4 - rx)) & 1 == 1 {
                            let px = x + rx;
                            if px >= 0 && px < wi as i32 {
                                let i = (py as usize * wi + px as usize) * 4;
                                pixels[i] = col[0];
                                pixels[i + 1] = col[1];
                                pixels[i + 2] = col[2];
                                pixels[i + 3] = 255;
                                if bold && px + 1 < wi as i32 {
                                    let j = i + 4;
                                    pixels[j] = col[0];
                                    pixels[j + 1] = col[1];
                                    pixels[j + 2] = col[2];
                                    pixels[j + 3] = 255;
                                }
                            }
                        }
                    }
                }
            }
            x += char_w;
        }
    };

    for raw in text.lines() {
        if y + 10 > max_y {
            break;
        }
        let line = raw.trim_end();
        if line.trim().is_empty() {
            y += 6;
            continue;
        }
        if md {
            let trimmed = line.trim_start();
            if trimmed.starts_with("---") || trimmed.starts_with("***") {
                fill_rect(&mut rgba, pad_x, y + 4, w as i32 - pad_x * 2, 1, [0xCB, 0xD5, 0xE1]);
                y += 10;
                continue;
            }
            if trimmed.starts_with("# ") || trimmed.starts_with("## ") || trimmed.starts_with("### ") {
                let heading = trimmed.trim_start_matches('#').trim();
                let is_h1 = trimmed.starts_with("# ");
                draw_text(&mut rgba, pad_x, y, heading, [0x17, 0x20, 0x33], true, max_cols);
                y += 10;
                if is_h1 {
                    fill_rect(&mut rgba, pad_x, y - 1, (w as i32 - pad_x * 2) * 3 / 4, 1, [0xCB, 0xD5, 0xE1]);
                    y += 4;
                } else {
                    y += 2;
                }
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
                fill_rect(&mut rgba, pad_x + 1, y + 2, 3, 3, accent);
                for chunk in wrap_thumb_line(rest, max_cols.saturating_sub(2)) {
                    if y + 10 > max_y {
                        break;
                    }
                    draw_text(&mut rgba, pad_x + 8, y, &chunk, [0x33, 0x41, 0x55], false, max_cols);
                    y += 10;
                }
                continue;
            }
            let cleaned = trimmed.trim_start_matches('>').trim();
            if trimmed.starts_with('>') {
                fill_rect(&mut rgba, pad_x, y, 2, 8, [0x94, 0xA3, 0xB8]);
                for chunk in wrap_thumb_line(cleaned, max_cols.saturating_sub(2)) {
                    if y + 10 > max_y {
                        break;
                    }
                    draw_text(&mut rgba, pad_x + 6, y, &chunk, [0x47, 0x55, 0x69], false, max_cols);
                    y += 10;
                }
                continue;
            }
        }
        for chunk in wrap_thumb_line(line, max_cols) {
            if y + 10 > max_y {
                break;
            }
            draw_text(&mut rgba, pad_x, y, &chunk, [0x33, 0x41, 0x55], false, max_cols);
            y += 10;
        }
    }

    // Subtle bottom fade into paper white
    let fade_h = 20usize.min(hi / 8);
    for dy in 0..fade_h {
        let py = hi - fade_h + dy;
        let t = dy as f32 / fade_h.max(1) as f32;
        for px in 0..wi {
            let i = (py * wi + px) * 4;
            for c in 0..3 {
                let v = rgba[i + c] as f32;
                rgba[i + c] = (v + (255.0 - v) * t).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    Some(RenderedImage {
        width: w,
        height: h,
        rgba,
    })
}

fn wrap_thumb_line(line: &str, max_cols: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in line.split_whitespace() {
        let wlen = word.chars().count();
        if cur.is_empty() {
            if wlen <= max_cols {
                cur.push_str(word);
            } else {
                let truncated: String = word.chars().take(max_cols).collect();
                out.push(truncated);
            }
        } else if cur.chars().count() + 1 + wlen <= max_cols {
            cur.push(' ');
            cur.push_str(word);
        } else {
            out.push(std::mem::take(&mut cur));
            if wlen <= max_cols {
                cur.push_str(word);
            } else {
                let truncated: String = word.chars().take(max_cols).collect();
                out.push(truncated);
            }
        }
        if out.len() >= 4 {
            break;
        }
    }
    if !cur.is_empty() && out.len() < 4 {
        out.push(cur);
    }
    out
}

fn normalize_thumb_char(ch: char) -> char {
    if (' '..='~').contains(&ch) {
        ch
    } else {
        match ch {
            '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2022}' | '\u{00B7}' => '*',
            '\u{2026}' => '.',
            '\t' => ' ',
            _ => '.',
        }
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '"' => [0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '$' => [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '\'' => [0x04, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '*' => [0x00, 0x04, 0x15, 0x0E, 0x15, 0x04, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        ':' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00],
        ';' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x04, 0x08],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        '\\' => [0x10, 0x10, 0x08, 0x04, 0x02, 0x01, 0x01],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '^' => [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '`' => [0x08, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00],
        'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        'b' => [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x1E],
        'c' => [0x00, 0x00, 0x0E, 0x10, 0x10, 0x11, 0x0E],
        'd' => [0x01, 0x01, 0x0D, 0x13, 0x11, 0x11, 0x0F],
        'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        'f' => [0x06, 0x09, 0x08, 0x1C, 0x08, 0x08, 0x08],
        'g' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x0E],
        'h' => [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x11],
        'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E],
        'j' => [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C],
        'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        'l' => [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x11, 0x11],
        'n' => [0x00, 0x00, 0x16, 0x19, 0x11, 0x11, 0x11],
        'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'p' => [0x00, 0x00, 0x1E, 0x11, 0x1E, 0x10, 0x10],
        'q' => [0x00, 0x00, 0x0D, 0x13, 0x0F, 0x01, 0x01],
        'r' => [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10],
        's' => [0x00, 0x00, 0x0E, 0x10, 0x0E, 0x01, 0x1E],
        't' => [0x08, 0x08, 0x1C, 0x08, 0x08, 0x09, 0x06],
        'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D],
        'v' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A],
        'x' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11],
        'y' => [0x00, 0x00, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        '{' => [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02],
        '|' => [0x04, 0x04, 0x04, 0x00, 0x04, 0x04, 0x04],
        '}' => [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08],
        '~' => [0x00, 0x08, 0x15, 0x02, 0x00, 0x00, 0x00],
        _ => [0x00; 7],
    }
}
