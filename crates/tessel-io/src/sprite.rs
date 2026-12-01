use std::io::Cursor;

use image::{ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use tessel_core::{MeshTexture, Palette, PixelCanvas};

use crate::error::IoError;

/// Encodes a `MeshTexture` (RGBA8) into PNG bytes.
pub fn export_mesh_texture_png_bytes(tex: &MeshTexture) -> Result<Vec<u8>, IoError> {
    let img = RgbaImage::from_raw(tex.width, tex.height, tex.rgba.clone())
        .ok_or(IoError::InvalidDimensions(tex.width, tex.height))?;
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png)?;
    Ok(buf.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpriteFrameRect {
    pub index: usize,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpriteSheetMetadata {
    pub sheet_width: u32,
    pub sheet_height: u32,
    pub fps: u16,
    pub frames: Vec<SpriteFrameRect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SpriteSheetOptions {
    /// Transparent pixel spacing between adjacent frame cells (`0..=64`, default `0`).
    #[serde(default)]
    pub padding_px: u32,
    /// Optional fixed grid column count (`1..=128`). `None` packs all frames in a single horizontal strip.
    #[serde(default)]
    pub columns: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GifExportOptions {
    /// GIF color quantization quality `1..=100` (default `70`; `100` = highest quality / slowest, `1` = fastest).
    #[serde(default = "default_gif_quality")]
    pub quality: u8,
    /// Optional finite loop count (`None` or `Some(0)` = infinite repeat; `Some(n)` = repeat `n` times).
    #[serde(default)]
    pub loop_count: Option<u16>,
}

fn default_gif_quality() -> u8 {
    70
}

impl Default for GifExportOptions {
    fn default() -> Self {
        Self {
            quality: default_gif_quality(),
            loop_count: None,
        }
    }
}

impl GifExportOptions {
    /// Converts intuitive `quality` (`1..=100`) to `gif` crate NeuQuant `speed` (`1..=30`, lower = higher quality).
    pub fn neuquant_speed(self) -> i32 {
        let q = i32::from(self.quality.clamp(1, 100));
        // q=1 -> speed 30, q=70 -> speed 10, q=100 -> speed 1
        (30 - ((q - 1) * 29) / 99).clamp(1, 30)
    }
}

const MAX_SPRITE_DIM: u32 = tessel_core::MAX_PIXEL_CANVAS_DIM;
const MAX_SPRITE_FRAMES: usize = 128;
const MAX_SPRITE_PADDING_PX: u32 = 64;
const MAX_SPRITE_SHEET_DIM: u32 = 16_384;
const MAX_SPRITE_SHEET_BYTES: usize = 256 * 1024 * 1024;

/// Encodes a single frame of `PixelCanvas` to PNG bytes.
pub fn export_png_bytes(
    canvas: &PixelCanvas,
    frame_idx: usize,
    palette: &Palette,
) -> Result<Vec<u8>, IoError> {
    if canvas.width == 0
        || canvas.height == 0
        || canvas.width > MAX_SPRITE_DIM
        || canvas.height > MAX_SPRITE_DIM
    {
        return Err(IoError::InvalidDimensions(canvas.width, canvas.height));
    }
    if frame_idx >= canvas.frames.len() {
        return Err(IoError::EmptyCanvas);
    }
    let rgba = canvas.composite_frame_rgba(frame_idx, palette);
    let img = RgbaImage::from_raw(canvas.width, canvas.height, rgba)
        .ok_or(IoError::InvalidDimensions(canvas.width, canvas.height))?;
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png)?;
    Ok(buf.into_inner())
}

/// Packs all frames horizontally into a PNG sprite sheet and returns `(png_bytes, metadata)`.
pub fn export_sprite_sheet_bytes(
    canvas: &PixelCanvas,
    palette: &Palette,
) -> Result<(Vec<u8>, SpriteSheetMetadata), IoError> {
    export_sprite_sheet_bytes_with_options(canvas, palette, SpriteSheetOptions::default())
}

/// Packs all frames into a PNG sprite sheet with configurable padding and grid columns (`S4`).
pub fn export_sprite_sheet_bytes_with_options(
    canvas: &PixelCanvas,
    palette: &Palette,
    opts: SpriteSheetOptions,
) -> Result<(Vec<u8>, SpriteSheetMetadata), IoError> {
    if canvas.width == 0
        || canvas.height == 0
        || canvas.width > MAX_SPRITE_DIM
        || canvas.height > MAX_SPRITE_DIM
    {
        return Err(IoError::InvalidDimensions(canvas.width, canvas.height));
    }
    let frame_count = canvas.frames.len();
    if frame_count == 0 {
        return Err(IoError::EmptyCanvas);
    }
    if frame_count > MAX_SPRITE_FRAMES {
        return Err(IoError::PayloadTooLarge(format!(
            "sprite sheet frame count {frame_count} exceeds limit {MAX_SPRITE_FRAMES}"
        )));
    }
    let padding = opts.padding_px.min(MAX_SPRITE_PADDING_PX);
    let cols = match opts.columns {
        Some(c) => c.clamp(1, frame_count as u32),
        None => frame_count as u32,
    };
    let rows = (frame_count as u32).div_ceil(cols);

    let sheet_w = canvas
        .width
        .checked_mul(cols)
        .and_then(|w| w.checked_add(padding.saturating_mul(cols.saturating_sub(1))))
        .ok_or(IoError::InvalidDimensions(canvas.width, canvas.height))?;
    let sheet_h = canvas
        .height
        .checked_mul(rows)
        .and_then(|h| h.checked_add(padding.saturating_mul(rows.saturating_sub(1))))
        .ok_or(IoError::InvalidDimensions(canvas.width, canvas.height))?;
    if sheet_w > MAX_SPRITE_SHEET_DIM || sheet_h > MAX_SPRITE_SHEET_DIM {
        return Err(IoError::PayloadTooLarge(format!(
            "sprite sheet dimensions {sheet_w}x{sheet_h} exceed limit {MAX_SPRITE_SHEET_DIM}"
        )));
    }
    let total_bytes = (sheet_w as usize)
        .checked_mul(sheet_h as usize)
        .and_then(|p| p.checked_mul(4))
        .ok_or(IoError::InvalidDimensions(sheet_w, sheet_h))?;
    if total_bytes > MAX_SPRITE_SHEET_BYTES {
        return Err(IoError::PayloadTooLarge(format!(
            "sprite sheet buffer {total_bytes} bytes exceeds limit {MAX_SPRITE_SHEET_BYTES}"
        )));
    }
    let expected_frame_bytes = (canvas.width as usize)
        .checked_mul(canvas.height as usize)
        .and_then(|p| p.checked_mul(4))
        .ok_or(IoError::InvalidDimensions(canvas.width, canvas.height))?;
    let mut sheet = vec![0u8; total_bytes];
    let duration_ms = 1000u32 / u32::from(canvas.fps.max(1));
    let mut rects = Vec::with_capacity(frame_count);

    let cell_w = canvas.width + padding;
    let cell_h = canvas.height + padding;
    let row_bytes = (canvas.width as usize) * 4;
    for f in 0..frame_count {
        let frame_rgba = canvas.composite_frame_rgba(f, palette);
        if frame_rgba.len() < expected_frame_bytes {
            return Err(IoError::InvalidDimensions(canvas.width, canvas.height));
        }
        let col = (f as u32) % cols;
        let row = (f as u32) / cols;
        let x_offset = col * cell_w;
        let y_offset = row * cell_h;
        for y in 0..canvas.height {
            let src_start = (y as usize) * row_bytes;
            let src_end = src_start + row_bytes;
            let dst_y = (y_offset + y) as usize;
            let dst_start = (dst_y * (sheet_w as usize) + (x_offset as usize)) * 4;
            let dst_end = dst_start + row_bytes;
            sheet[dst_start..dst_end].copy_from_slice(&frame_rgba[src_start..src_end]);
        }
        rects.push(SpriteFrameRect {
            index: f,
            x: x_offset,
            y: y_offset,
            width: canvas.width,
            height: canvas.height,
            duration_ms,
        });
    }

    let img = RgbaImage::from_raw(sheet_w, sheet_h, sheet)
        .ok_or(IoError::InvalidDimensions(sheet_w, sheet_h))?;
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png)?;

    let meta = SpriteSheetMetadata {
        sheet_width: sheet_w,
        sheet_height: sheet_h,
        fps: canvas.fps,
        frames: rects,
    };
    Ok((buf.into_inner(), meta))
}

/// Encodes all frames of `PixelCanvas` into an animated looping GIF.
pub fn export_gif_bytes(canvas: &PixelCanvas, palette: &Palette) -> Result<Vec<u8>, IoError> {
    export_gif_bytes_with_options(canvas, palette, GifExportOptions::default())
}

/// Encodes all frames of `PixelCanvas` into an animated GIF with configurable quality & loop count (`S4`).
pub fn export_gif_bytes_with_options(
    canvas: &PixelCanvas,
    palette: &Palette,
    opts: GifExportOptions,
) -> Result<Vec<u8>, IoError> {
    if canvas.width == 0
        || canvas.height == 0
        || canvas.width > MAX_SPRITE_DIM
        || canvas.height > MAX_SPRITE_DIM
    {
        return Err(IoError::InvalidDimensions(canvas.width, canvas.height));
    }
    if canvas.frames.is_empty() {
        return Err(IoError::EmptyCanvas);
    }
    if canvas.frames.len() > MAX_SPRITE_FRAMES {
        return Err(IoError::PayloadTooLarge(format!(
            "GIF frame count {} exceeds limit {MAX_SPRITE_FRAMES}",
            canvas.frames.len()
        )));
    }
    let expected_frame_bytes = (canvas.width as usize)
        .checked_mul(canvas.height as usize)
        .and_then(|p| p.checked_mul(4))
        .ok_or(IoError::InvalidDimensions(canvas.width, canvas.height))?;
    let w = u16::try_from(canvas.width)
        .map_err(|_| IoError::InvalidDimensions(canvas.width, canvas.height))?;
    let h = u16::try_from(canvas.height)
        .map_err(|_| IoError::InvalidDimensions(canvas.width, canvas.height))?;
    let delay_cs = (100u16 / canvas.fps.max(1)).max(2);
    let speed = opts.neuquant_speed();
    let repeat = match opts.loop_count {
        None | Some(0) => gif::Repeat::Infinite,
        Some(n) => gif::Repeat::Finite(n),
    };

    let mut out = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut out, w, h, &[])?;
        encoder.set_repeat(repeat)?;
        for f in 0..canvas.frames.len() {
            let mut rgba = canvas.composite_frame_rgba(f, palette);
            if rgba.len() != expected_frame_bytes {
                return Err(IoError::InvalidDimensions(canvas.width, canvas.height));
            }
            let mut frame = gif::Frame::from_rgba_speed(w, h, &mut rgba, speed);
            frame.delay = delay_cs;
            frame.dispose = gif::DisposalMethod::Background;
            encoder.write_frame(&frame)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_core::{PaletteIndex, PixelCoord, PixelFrame};

    #[test]
    fn png_spritesheet_and_gif_export_succeed() {
        let palette = Palette::studio_default();
        let mut canvas = PixelCanvas::new(8, 8).unwrap();
        let amber = PaletteIndex::new(4).unwrap();
        canvas.frames[0].layers[0].set(PixelCoord::new(2, 2), Some(amber));
        let next_id = canvas.allocate_layer_id();
        let mut frame2 = PixelFrame::new(next_id, 8, 8);
        frame2.layers[0].set(PixelCoord::new(5, 5), Some(amber));
        canvas.frames.push(frame2);

        let png = export_png_bytes(&canvas, 0, &palette).unwrap();
        let decoded = image::load_from_memory(&png).unwrap();
        assert_eq!(decoded.width(), 8);
        assert_eq!(decoded.height(), 8);

        let (sheet_png, meta) = export_sprite_sheet_bytes(&canvas, &palette).unwrap();
        let decoded_sheet = image::load_from_memory(&sheet_png).unwrap();
        assert_eq!(decoded_sheet.width(), 16);
        assert_eq!(decoded_sheet.height(), 8);
        assert_eq!(meta.frames.len(), 2);

        let gif_bytes = export_gif_bytes(&canvas, &palette).unwrap();
        assert!(gif_bytes.starts_with(b"GIF89a"));
    }

    #[test]
    fn png_export_accepts_4k_and_rejects_oversized() {
        let palette = Palette::studio_default();
        let wide = PixelCanvas::new(MAX_SPRITE_DIM, 4).unwrap();
        let png = export_png_bytes(&wide, 0, &palette).unwrap();
        let decoded = image::load_from_memory(&png).unwrap();
        assert_eq!(decoded.width(), MAX_SPRITE_DIM);
        assert_eq!(decoded.height(), 4);

        let mut bad = PixelCanvas::new(4, 4).unwrap();
        bad.width = MAX_SPRITE_DIM + 1;
        assert!(matches!(
            export_png_bytes(&bad, 0, &palette),
            Err(IoError::InvalidDimensions(4097, 4))
        ));
        assert!(matches!(
            export_gif_bytes(&bad, &palette),
            Err(IoError::InvalidDimensions(4097, 4))
        ));

        // 4K canvas with 5 frames (sheet_w = 20480 > MAX_SPRITE_SHEET_DIM) must fail closed before OOM.
        let mut huge_sheet = PixelCanvas::new(MAX_SPRITE_DIM, MAX_SPRITE_DIM).unwrap();
        for _ in 0..4 {
            let lid = huge_sheet.allocate_layer_id();
            huge_sheet
                .frames
                .push(PixelFrame::new(lid, MAX_SPRITE_DIM, MAX_SPRITE_DIM));
        }
        assert!(matches!(
            export_sprite_sheet_bytes(&huge_sheet, &palette),
            Err(IoError::PayloadTooLarge(_))
        ));
    }

    #[test]
    fn s4_sprite_sheet_padding_grid_and_gif_options() {
        let palette = Palette::studio_default();
        let mut canvas = PixelCanvas::new(8, 8).unwrap();
        let c = PaletteIndex::new(4).unwrap();
        canvas.frames[0].layers[0].set(PixelCoord::new(1, 1), Some(c));
        for _ in 0..3 {
            let lid = canvas.allocate_layer_id();
            let mut f = PixelFrame::new(lid, 8, 8);
            f.layers[0].set(PixelCoord::new(2, 2), Some(c));
            canvas.frames.push(f);
        }
        // 4 frames, 2 columns, 2px padding => 2*8+2 = 18 wide, 2*8+2 = 18 tall
        let (png, meta) = export_sprite_sheet_bytes_with_options(
            &canvas,
            &palette,
            SpriteSheetOptions {
                padding_px: 2,
                columns: Some(2),
            },
        )
        .unwrap();
        let img = image::load_from_memory(&png).unwrap();
        assert_eq!((img.width(), img.height()), (18, 18));
        assert_eq!(meta.sheet_width, 18);
        assert_eq!(meta.sheet_height, 18);
        assert_eq!(meta.frames[0].x, 0);
        assert_eq!(meta.frames[0].y, 0);
        assert_eq!(meta.frames[1].x, 10);
        assert_eq!(meta.frames[1].y, 0);
        assert_eq!(meta.frames[2].x, 0);
        assert_eq!(meta.frames[2].y, 10);
        assert_eq!(meta.frames[3].x, 10);
        assert_eq!(meta.frames[3].y, 10);

        let gif_bytes = export_gif_bytes_with_options(
            &canvas,
            &palette,
            GifExportOptions {
                quality: 90,
                loop_count: Some(2),
            },
        )
        .unwrap();
        assert!(gif_bytes.starts_with(b"GIF89a"));
    }
}
