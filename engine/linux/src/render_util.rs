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
