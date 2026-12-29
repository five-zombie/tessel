use std::borrow::Cow;
use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder, RgbaImage};

use crate::error::RenderError;

/// Supported screenshot image encoding formats for MCP & viewport capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageOutputFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
}

impl ImageOutputFormat {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw.contains(|c: char| {
            (c.is_control() && c != '\t')
                || matches!(
                    c,
                    '\u{00A0}' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'
                )
        }) {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::Webp),
            _ => None,
        }
    }

    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Webp => "webp",
        }
    }
}

/// Encodes raw sRGB RGBA8 pixels into PNG, JPEG (lossy `quality` 1..=100), or WebP
/// (lossy VP8 for `quality` 1..=99, lossless VP8L for `quality == 100`).
pub fn encode_rgba_image(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ImageOutputFormat,
    quality: u8,
) -> Result<Vec<u8>, RenderError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| RenderError::PreviewEncode("image dimensions overflow".into()))?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return Err(RenderError::PreviewEncode(
            "invalid RGBA image buffer dimensions".into(),
        ));
    }
    let q = quality.clamp(1, 100);
    let mut out = Vec::new();
    match format {
        ImageOutputFormat::Png => {
            let compression = if q <= 40 {
                CompressionType::Fast
            } else if q <= 85 {
                CompressionType::Default
            } else {
                CompressionType::Best
            };
            let encoder = PngEncoder::new_with_quality(&mut out, compression, FilterType::Adaptive);
            encoder
                .write_image(rgba, width, height, ExtendedColorType::Rgba8)
                .map_err(|e| RenderError::PreviewEncode(e.to_string()))?;
        }
        ImageOutputFormat::Jpeg => {
            // Convert RGBA8 -> RGB8 (viewport background is opaque)
            let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
            for px in rgba.as_chunks::<4>().0 {
                rgb.extend_from_slice(&px[..3]);
            }
            let mut cursor = Cursor::new(&mut out);
            let mut encoder = JpegEncoder::new_with_quality(&mut cursor, q);
            encoder
                .encode(&rgb, width, height, ExtendedColorType::Rgb8)
                .map_err(|e| RenderError::PreviewEncode(e.to_string()))?;
        }
        ImageOutputFormat::Webp => {
            let encoder = webp::Encoder::from_rgba(rgba, width, height);
            let encoded = if q >= 100 {
                encoder.encode_lossless()
            } else {
                encoder.encode(f32::from(q))
            };
            if encoded.is_empty() {
                return Err(RenderError::PreviewEncode(
                    "failed to encode WebP image".into(),
                ));
            }
            out.extend_from_slice(&encoded);
        }
    }
    Ok(out)
}

/// Resizes an RGBA8 pixel buffer to `(dst_w, dst_h)` using bilinear filtering.
pub fn resize_rgba_image(
    width: u32,
    height: u32,
    rgba: &[u8],
    dst_w: u32,
    dst_h: u32,
) -> Result<Vec<u8>, RenderError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| RenderError::PreviewEncode("image dimensions overflow".into()))?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return Err(RenderError::PreviewEncode(
            "invalid RGBA buffer for resize".into(),
        ));
    }
    if width == dst_w && height == dst_h {
        return Ok(rgba.to_vec());
    }
    let img = RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| RenderError::PreviewEncode("invalid RGBA buffer for resize".into()))?;
    let resized = image::imageops::resize(
        &img,
        dst_w.max(1),
        dst_h.max(1),
        image::imageops::FilterType::Triangle,
    );
    Ok(resized.into_raw())
}

/// Composes up to 4 RGBA8 cell images into a deterministic 2×2 contact sheet (`2*cell_w` × `2*cell_h`)
/// with a 2px dark divider border between quadrants.
pub fn compose_rgba_grid_2x2(
    cells: &[(u32, u32, Vec<u8>)],
    cell_w: u32,
    cell_h: u32,
) -> Result<(u32, u32, Vec<u8>), RenderError> {
    compose_rgba_grid_2x2_labeled(cells, None, cell_w, cell_h)
}

/// Composes up to 4 RGBA8 cell images into a deterministic 2×2 contact sheet (`2*cell_w` × `2*cell_h`)
/// with a 2px dark divider border between quadrants and optional crisp top-left label badges
/// when `labels` is `Some` (`ER3`, `#11`).
pub fn compose_rgba_grid_2x2_labeled(
    cells: &[(u32, u32, Vec<u8>)],
    labels: Option<&[&str]>,
    cell_w: u32,
    cell_h: u32,
) -> Result<(u32, u32, Vec<u8>), RenderError> {
    let cw = cell_w.max(16);
    let ch = cell_h.max(16);
    let total_w = cw
        .checked_mul(2)
        .ok_or_else(|| RenderError::PreviewEncode("grid width overflow".into()))?;
    let total_h = ch
        .checked_mul(2)
        .ok_or_else(|| RenderError::PreviewEncode("grid height overflow".into()))?;
    let canvas_len = (total_w as usize)
        .checked_mul(total_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| RenderError::PreviewEncode("grid buffer size overflow".into()))?;
    let mut canvas = vec![0u8; canvas_len];
    // Fill opaque dark neutral backdrop for any unused cell
    for px in canvas.as_chunks_mut::<4>().0 {
        px[0] = 18;
        px[1] = 20;
        px[2] = 24;
        px[3] = 255;
    }

    let expected_cell_len = (cw as usize)
        .checked_mul(ch as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| RenderError::PreviewEncode("cell buffer size overflow".into()))?;
    let offsets = [(0u32, 0u32), (cw, 0u32), (0u32, ch), (cw, ch)];
    for (idx, (sw, sh, src)) in cells.iter().take(4).enumerate() {
        let fitted: Cow<'_, [u8]> = if *sw == cw && *sh == ch {
            if src.len() != expected_cell_len {
                return Err(RenderError::PreviewEncode(
                    "invalid RGBA cell buffer dimensions".into(),
                ));
            }
            Cow::Borrowed(src.as_slice())
        } else {
            Cow::Owned(resize_rgba_image(*sw, *sh, src, cw, ch)?)
        };
        let (ox, oy) = offsets[idx];
        for y in 0..ch {
            let dst_row = ((oy + y) as usize) * (total_w as usize) * 4 + (ox as usize) * 4;
            let src_row = (y as usize) * (cw as usize) * 4;
            let row_bytes = (cw as usize) * 4;
            canvas[dst_row..dst_row + row_bytes]
                .copy_from_slice(&fitted[src_row..src_row + row_bytes]);
        }
        if let Some(label_list) = labels {
            if let Some(label) = label_list.get(idx) {
                draw_quadrant_label_badge(&mut canvas, total_w, total_h, ox, oy, cw, ch, label);
            }
        }
    }

    // Draw subtle 2px divider cross between quadrants
    let divider = [42u8, 46, 54, 255];
    for y in 0..total_h {
        for x in [cw.saturating_sub(1), cw.min(total_w.saturating_sub(1))] {
            let idx = ((y as usize) * (total_w as usize) + (x as usize)) * 4;
            canvas[idx..idx + 4].copy_from_slice(&divider);
        }
    }
    for x in 0..total_w {
        for y in [ch.saturating_sub(1), ch.min(total_h.saturating_sub(1))] {
            let idx = ((y as usize) * (total_w as usize) + (x as usize)) * 4;
            canvas[idx..idx + 4].copy_from_slice(&divider);
        }
    }

    Ok((total_w, total_h, canvas))
}

/// 5×7 monochrome bitmap glyph table (row-major, bit 4 = leftmost pixel) for zero-dependency
/// contact-sheet quadrant labels (`ER3`, `#11`).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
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
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        _ => [0x0E, 0x11, 0x02, 0x04, 0x04, 0x00, 0x04],
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_quadrant_label_badge(
    canvas: &mut [u8],
    canvas_w: u32,
    canvas_h: u32,
    cell_x: u32,
    cell_y: u32,
    cell_w: u32,
    cell_h: u32,
    label: &str,
) {
    let trimmed = label.trim();
    if trimmed.is_empty() || cell_w < 24 || cell_h < 18 {
        return;
    }
    let scale: u32 = if cell_w >= 200 && cell_h >= 120 { 2 } else { 1 };
    let pad_x: u32 = 4 * scale;
    let pad_y: u32 = 3 * scale;
    let margin: u32 = 4 * scale;
    let char_adv: u32 = 6 * scale;
    let glyph_h: u32 = 7 * scale;
    let max_text_w = cell_w.saturating_sub(margin * 2 + pad_x * 2);
    let max_chars = (max_text_w / char_adv).max(1) as usize;
    let chars: Vec<char> = trimmed.chars().take(max_chars).collect();
    if chars.is_empty() {
        return;
    }

    let text_w = (chars.len() as u32) * char_adv - scale;
    let badge_w = (text_w + pad_x * 2).min(cell_w.saturating_sub(margin));
    let badge_h = (glyph_h + pad_y * 2).min(cell_h.saturating_sub(margin));
    let bx0 = cell_x + margin;
    let by0 = cell_y + margin;
    let bx1 = (bx0 + badge_w).min(cell_x + cell_w).min(canvas_w);
    let by1 = (by0 + badge_h).min(cell_y + cell_h).min(canvas_h);

    // Alpha-blend a dark translucent badge backdrop (alpha ~0.78) for readability over any sky/mesh.
    let bg = [14u16, 16u16, 22u16];
    let alpha = 200u16;
    let inv_alpha = 255u16 - alpha;
    for y in by0..by1 {
        for x in bx0..bx1 {
            let idx = ((y as usize) * (canvas_w as usize) + (x as usize)) * 4;
            canvas[idx] = ((u16::from(canvas[idx]) * inv_alpha + bg[0] * alpha) / 255) as u8;
            canvas[idx + 1] =
                ((u16::from(canvas[idx + 1]) * inv_alpha + bg[1] * alpha) / 255) as u8;
            canvas[idx + 2] =
                ((u16::from(canvas[idx + 2]) * inv_alpha + bg[2] * alpha) / 255) as u8;
            canvas[idx + 3] = 255;
        }
    }

    let fg = [245u8, 248, 255, 255];
    let text_x0 = bx0 + pad_x;
    let text_y0 = by0 + pad_y;
    for (ci, ch) in chars.iter().enumerate() {
        let rows = glyph_5x7(*ch);
        let gx0 = text_x0 + (ci as u32) * char_adv;
        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..5u32 {
                if (bits & (1u8 << (4 - rx))) == 0 {
                    continue;
                }
                for sy in 0..scale {
                    let py = text_y0 + (ry as u32) * scale + sy;
                    if py >= by1 {
                        continue;
                    }
                    for sx in 0..scale {
                        let px = gx0 + rx * scale + sx;
                        if px >= bx1 {
                            continue;
                        }
                        let idx = ((py as usize) * (canvas_w as usize) + (px as usize)) * 4;
                        canvas[idx..idx + 4].copy_from_slice(&fg);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_png_jpeg_and_webp_with_valid_magic_bytes() {
        let rgba = [180u8, 90, 45, 255].repeat(16 * 16);

        let png = encode_rgba_image(16, 16, &rgba, ImageOutputFormat::Png, 85).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

        let jpg = encode_rgba_image(16, 16, &rgba, ImageOutputFormat::Jpeg, 75).unwrap();
        assert!(jpg.starts_with(&[0xFF, 0xD8, 0xFF]));

        let webp = encode_rgba_image(16, 16, &rgba, ImageOutputFormat::Webp, 85).unwrap();
        assert!(webp.starts_with(b"RIFF") && &webp[8..12] == b"WEBP");
    }

    #[test]
    fn ar5_lossy_webp_respects_quality_and_compresses_smaller_than_lossless() {
        // Generate a smooth 3D-like shaded gradient with subtle dithering (realistic viewport frame)
        let width = 128u32;
        let height = 128u32;
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        let mut rng: u32 = 0x9E37_79B9;
        for y in 0..height {
            for x in 0..width {
                rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let jitter = ((rng >> 24) as i32 % 15) - 7;
                let r = ((x * 2) as i32 + jitter).clamp(0, 255) as u8;
                let g = ((y * 2) as i32 + jitter).clamp(0, 255) as u8;
                let b = (((x + y) as i32) + jitter).clamp(0, 255) as u8;
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        let lossy_low =
            encode_rgba_image(width, height, &rgba, ImageOutputFormat::Webp, 25).unwrap();
        let lossy_high =
            encode_rgba_image(width, height, &rgba, ImageOutputFormat::Webp, 85).unwrap();
        let lossless =
            encode_rgba_image(width, height, &rgba, ImageOutputFormat::Webp, 100).unwrap();
        assert!(lossy_low.starts_with(b"RIFF") && &lossy_low[8..12] == b"WEBP");
        assert!(lossy_high.starts_with(b"RIFF") && &lossy_high[8..12] == b"WEBP");
        assert!(lossless.starts_with(b"RIFF") && &lossless[8..12] == b"WEBP");
        // Verify true VP8 lossy chunk for q < 100 vs VP8L lossless chunk for q == 100
        assert!(
            &lossy_low[12..16] == b"VP8 " || &lossy_low[12..16] == b"VP8X",
            "expected lossy VP8/VP8X chunk for q=25, got {:?}",
            &lossy_low[12..16]
        );
        assert_eq!(
            &lossless[12..16],
            b"VP8L",
            "expected lossless VP8L chunk for q=100"
        );
        assert!(
            lossy_low.len() < lossless.len(),
            "lossy q=25 ({}) should be smaller than lossless q=100 ({})",
            lossy_low.len(),
            lossless.len()
        );
        assert!(
            lossy_low.len() < lossy_high.len(),
            "lossy q=25 ({}) should be smaller than lossy q=85 ({})",
            lossy_low.len(),
            lossy_high.len()
        );
    }

    #[test]
    fn composes_2x2_grid_with_expected_dimensions() {
        let cell = [100u8, 150, 200, 255].repeat(32 * 24);
        let cells = vec![
            (32, 24, cell.clone()),
            (32, 24, cell.clone()),
            (32, 24, cell.clone()),
            (32, 24, cell),
        ];
        let (w, h, out) = compose_rgba_grid_2x2(&cells, 32, 24).unwrap();
        assert_eq!((w, h), (64, 48));
        assert_eq!(out.len(), 64 * 48 * 4);

        // Malformed same-size buffer must be rejected instead of cloned blindly
        assert!(resize_rgba_image(32, 24, &[0u8; 8], 32, 24).is_err());
    }

    #[test]
    fn er3_labeled_2x2_grid_draws_distinct_quadrant_badges_without_bleed() {
        let cell = [120u8, 140, 160, 255].repeat(120 * 80);
        let cells = vec![
            (120, 80, cell.clone()),
            (120, 80, cell.clone()),
            (120, 80, cell.clone()),
            (120, 80, cell),
        ];
        let (uw, uh, unlabeled) = compose_rgba_grid_2x2(&cells, 120, 80).unwrap();
        let (lw, lh, labeled) = compose_rgba_grid_2x2_labeled(
            &cells,
            Some(&["front", "right", "iso_3_4", "top"]),
            120,
            80,
        )
        .unwrap();
        assert_eq!((uw, uh), (lw, lh));
        assert_ne!(
            unlabeled, labeled,
            "draw_labels must render visible badges onto the contact sheet"
        );
        // Verify bright glyph pixels (245, 248, 255, 255) appear in all 4 quadrants.
        let offsets = [(0u32, 0u32), (120, 0), (0, 80), (120, 80)];
        for (ox, oy) in offsets {
            let mut fg_count = 0usize;
            for y in oy..(oy + 24) {
                for x in ox..(ox + 80) {
                    let idx = ((y as usize) * (lw as usize) + (x as usize)) * 4;
                    if labeled[idx..idx + 4] == [245, 248, 255, 255] {
                        fg_count += 1;
                    }
                }
            }
            assert!(
                fg_count >= 15,
                "expected glyph pixels in quadrant ({ox},{oy}), got {fg_count}"
            );
        }
        // Bottom-right interior corner of each cell must remain untouched by label badge.
        let untouched_idx = ((75usize) * (lw as usize) + 110usize) * 4;
        assert_eq!(
            &labeled[untouched_idx..untouched_idx + 4],
            &[120, 140, 160, 255]
        );
    }

    #[test]
    fn d15_02_image_output_format_parse_rejects_control_and_invisible_chars() {
        assert_eq!(
            ImageOutputFormat::parse(" png\t"),
            Some(ImageOutputFormat::Png)
        );
        assert_eq!(
            ImageOutputFormat::parse("JPEG"),
            Some(ImageOutputFormat::Jpeg)
        );
        assert_eq!(
            ImageOutputFormat::parse(" webp "),
            Some(ImageOutputFormat::Webp)
        );
        for bad in [
            "png\n",
            "jpeg\r\n",
            "\u{00A0}png",
            "\u{FEFF}webp",
            "png\u{200B}",
        ] {
            assert_eq!(ImageOutputFormat::parse(bad), None);
        }
    }
}
