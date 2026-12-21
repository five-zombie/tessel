use std::collections::{BTreeSet, VecDeque};

use crate::palette::PaletteIndex;

use super::layer::PixelLayer;
use super::nano::{
    PixelClipboard, PixelCoord, PixelEdit, PixelFlipAxis, PixelRect, PixelTileSnapshot, Symmetry2D,
    MAX_PIXEL_BRUSH_SIZE, PIXEL_TILE_SIZE,
};

/// Expands a coordinate according to active X/Y symmetry flags within `(width, height)`.
pub fn expand_symmetry(
    coord: PixelCoord,
    width: u32,
    height: u32,
    symmetry: Symmetry2D,
) -> Vec<PixelCoord> {
    let mut pts = Vec::with_capacity(4);
    if coord.x >= width || coord.y >= height {
        return pts;
    }
    pts.push(coord);

    let mx = width - 1 - coord.x;
    let my = height - 1 - coord.y;

    if symmetry.x && mx != coord.x {
        pts.push(PixelCoord::new(mx, coord.y));
    }
    if symmetry.y && my != coord.y {
        pts.push(PixelCoord::new(coord.x, my));
    }
    if symmetry.x && symmetry.y && (mx != coord.x || my != coord.y) {
        let diag = PixelCoord::new(mx, my);
        if !pts.contains(&diag) {
            pts.push(diag);
        }
    }
    pts
}

/// Hard safety ceiling on Bresenham line rasterization points (2× 4K canvas span).
const MAX_RASTER_LINE_POINTS: usize = (super::MAX_PIXEL_CANVAS_DIM as usize) * 2;
/// Hard safety ceiling on hollow rectangle / ellipse outline points (4× 4K canvas span).
const MAX_RASTER_OUTLINE_POINTS: usize = (super::MAX_PIXEL_CANVAS_DIM as usize) * 4;
/// Hard safety ceiling on filled rectangle / ellipse rasterization points (`1024×1024`).
const MAX_RASTER_FILL_POINTS: usize = 1_048_576;

/// Bresenham integer line algorithm between two pixel coordinates.
/// Bounded to `MAX_RASTER_LINE_POINTS` to prevent unbounded loops on extreme coordinates.
pub fn line_points(start: PixelCoord, end: PixelCoord) -> Vec<PixelCoord> {
    let mut x0 = start.x as i64;
    let mut y0 = start.y as i64;
    let x1 = end.x as i64;
    let y1 = end.y as i64;

    let dx = (x1 - x0).abs();
    let dy = -(y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;

    let mut out = Vec::new();
    loop {
        if x0 >= 0 && y0 >= 0 {
            out.push(PixelCoord::new(x0 as u32, y0 as u32));
            if out.len() >= MAX_RASTER_LINE_POINTS {
                break;
            }
        }
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
    out
}

/// Hollow rectangle outline points between two opposite corners.
/// Bounded to `MAX_RASTER_OUTLINE_POINTS` to prevent unbounded loops on extreme coordinates.
pub fn rect_outline_points(start: PixelCoord, end: PixelCoord) -> Vec<PixelCoord> {
    let min_x = start.x.min(end.x);
    let max_x = start.x.max(end.x);
    let min_y = start.y.min(end.y);
    let max_y = start.y.max(end.y);

    let mut out = Vec::new();
    for x in min_x..=max_x {
        if out.len() >= MAX_RASTER_OUTLINE_POINTS {
            return out;
        }
        out.push(PixelCoord::new(x, min_y));
        if max_y != min_y {
            if out.len() >= MAX_RASTER_OUTLINE_POINTS {
                return out;
            }
            out.push(PixelCoord::new(x, max_y));
        }
    }
    for y in min_y.saturating_add(1)..max_y {
        if out.len() >= MAX_RASTER_OUTLINE_POINTS {
            return out;
        }
        out.push(PixelCoord::new(min_x, y));
        if max_x != min_x {
            if out.len() >= MAX_RASTER_OUTLINE_POINTS {
                return out;
            }
            out.push(PixelCoord::new(max_x, y));
        }
    }
    out
}

/// Filled axis-aligned rectangle points between two opposite corners (inclusive).
/// Bounded to `MAX_RASTER_FILL_POINTS` to prevent OOM on extreme coordinates.
pub fn rect_filled_points(start: PixelCoord, end: PixelCoord) -> Vec<PixelCoord> {
    let min_x = start.x.min(end.x);
    let max_x = start.x.max(end.x);
    let min_y = start.y.min(end.y);
    let max_y = start.y.max(end.y);

    let w = max_x.saturating_sub(min_x).saturating_add(1) as usize;
    let h = max_y.saturating_sub(min_y).saturating_add(1) as usize;
    let cap = w.saturating_mul(h).min(MAX_RASTER_FILL_POINTS);
    let mut out = Vec::with_capacity(cap);
    'outer: for y in min_y..=max_y {
        for x in min_x..=max_x {
            if out.len() >= MAX_RASTER_FILL_POINTS {
                break 'outer;
            }
            out.push(PixelCoord::new(x, y));
        }
    }
    out
}

/// Integer Bresenham/Zingl ellipse rasterizer inscribed in the bounding box `[start, end]`.
/// Produces exact 4-way symmetric pixel-art outlines (`filled = false`) or scanline-filled
/// ellipses (`filled = true`), deduplicated in deterministic coordinate order.
pub fn ellipse_points(start: PixelCoord, end: PixelCoord, filled: bool) -> Vec<PixelCoord> {
    let orig_x0 = start.x.min(end.x) as i64;
    let orig_x1 = start.x.max(end.x) as i64;
    let orig_y0 = start.y.min(end.y) as i64;
    let orig_y1 = start.y.max(end.y) as i64;

    // Degenerate 1px or 2px thin boxes: all points are boundary pixels.
    if orig_x1 - orig_x0 <= 1 || orig_y1 - orig_y0 <= 1 {
        return rect_filled_points(start, end);
    }
    // Reject spans exceeding the 4K canvas ceiling to prevent unbounded scanline buffers.
    let max_span = i64::from(super::MAX_PIXEL_CANVAS_DIM);
    if orig_x1 - orig_x0 > max_span || orig_y1 - orig_y0 > max_span {
        return Vec::new();
    }

    let mut x0 = orig_x0;
    let mut x1 = orig_x1;
    let a = x1 - x0;
    let b = orig_y1 - orig_y0;
    let b1 = b & 1;

    let mut dx: i128 = 4 * (1 - a as i128) * (b as i128) * (b as i128);
    let mut dy: i128 = 4 * ((b1 + 1) as i128) * (a as i128) * (a as i128);
    let mut err: i128 = dx + dy + (b1 as i128) * (a as i128) * (a as i128);

    let mut y0 = orig_y0 + (b + 1) / 2;
    let mut y1 = y0 - b1;
    let step_x: i128 = 8 * (b as i128) * (b as i128);
    let step_y: i128 = 8 * (a as i128) * (a as i128);

    let mut outline: BTreeSet<PixelCoord> = BTreeSet::new();
    let mut plot = |px: i64, py: i64| {
        if px >= orig_x0 && px <= orig_x1 && py >= orig_y0 && py <= orig_y1 && px >= 0 && py >= 0 {
            outline.insert(PixelCoord::new(px as u32, py as u32));
        }
    };

    loop {
        plot(x1, y0);
        plot(x0, y0);
        plot(x0, y1);
        plot(x1, y1);

        let e2 = 2 * err;
        if e2 <= dy {
            y0 += 1;
            y1 -= 1;
            dy += step_y;
            err += dy;
        }
        if e2 >= dx || 2 * err > dy {
            x0 += 1;
            x1 -= 1;
            dx += step_x;
            err += dx;
        }
        if x0 > x1 {
            break;
        }
    }

    while y0 - y1 < b {
        plot(x0 - 1, y0);
        plot(x1 + 1, y0);
        y0 += 1;
        plot(x0 - 1, y1);
        plot(x1 + 1, y1);
        y1 -= 1;
    }

    if !filled {
        return outline.into_iter().collect();
    }

    // Scanline fill between leftmost and rightmost outline pixel per row so filled matches outline exactly.
    let height = (orig_y1 - orig_y0 + 1) as usize;
    let mut row_min = vec![u32::MAX; height];
    let mut row_max = vec![0u32; height];
    for p in &outline {
        let row = (p.y as i64 - orig_y0) as usize;
        if row < height {
            row_min[row] = row_min[row].min(p.x);
            row_max[row] = row_max[row].max(p.x);
        }
    }
    let mut out = Vec::with_capacity(outline.len().saturating_mul(2));
    'fill: for (row, (&min_x, &max_x)) in row_min.iter().zip(row_max.iter()).enumerate() {
        if min_x <= max_x {
            let y = (orig_y0 + row as i64) as u32;
            for x in min_x..=max_x {
                if out.len() >= MAX_RASTER_FILL_POINTS {
                    break 'fill;
                }
                out.push(PixelCoord::new(x, y));
            }
        }
    }
    out
}

/// Square pixel brush footprint (`size × size`, clamped to `1..=MAX_PIXEL_BRUSH_SIZE`)
/// centered on `center` and clipped to `(canvas_w, canvas_h)`.
pub fn brush_stamp_points(
    center: PixelCoord,
    brush_size: u8,
    canvas_w: u32,
    canvas_h: u32,
) -> Vec<PixelCoord> {
    if canvas_w == 0 || canvas_h == 0 {
        return Vec::new();
    }
    let size = i64::from(brush_size.clamp(1, MAX_PIXEL_BRUSH_SIZE));
    if size == 1 {
        return if center.x < canvas_w && center.y < canvas_h {
            vec![center]
        } else {
            Vec::new()
        };
    }
    let half = (size - 1) / 2;
    let x0 = (i64::from(center.x) - half).max(0);
    let y0 = (i64::from(center.y) - half).max(0);
    let x1 = (i64::from(center.x) - half + size - 1).min(i64::from(canvas_w) - 1);
    let y1 = (i64::from(center.y) - half + size - 1).min(i64::from(canvas_h) - 1);
    if x0 > x1 || y0 > y1 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(((x1 - x0 + 1) * (y1 - y0 + 1)) as usize);
    for y in y0..=y1 {
        for x in x0..=x1 {
            out.push(PixelCoord::new(x as u32, y as u32));
        }
    }
    out
}

/// Copies a clamped rectangular area from `layer` into a [`PixelClipboard`].
pub fn copy_pixel_rect(layer: &PixelLayer, rect: PixelRect) -> Option<PixelClipboard> {
    let clamped = rect.clamp_to(layer.width(), layer.height())?;
    let total = (clamped.width as usize).checked_mul(clamped.height as usize)?;
    let mut pixels = Vec::with_capacity(total);
    for dy in 0..clamped.height {
        for dx in 0..clamped.width {
            pixels.push(layer.get(PixelCoord::new(clamped.x + dx, clamped.y + dy)));
        }
    }
    Some(PixelClipboard {
        width: clamped.width,
        height: clamped.height,
        pixels,
    })
}

/// Generates [`PixelEdit`]s to clear every pixel in `rect` (clamped to canvas bounds) to `None`.
pub fn clear_pixel_rect_edits(rect: PixelRect, canvas_w: u32, canvas_h: u32) -> Vec<PixelEdit> {
    let Some(clamped) = rect.clamp_to(canvas_w, canvas_h) else {
        return Vec::new();
    };
    let mut edits =
        Vec::with_capacity((clamped.width as usize).saturating_mul(clamped.height as usize));
    for dy in 0..clamped.height {
        for dx in 0..clamped.width {
            edits.push(PixelEdit {
                coord: PixelCoord::new(clamped.x + dx, clamped.y + dy),
                color: None,
            });
        }
    }
    edits
}

/// Generates [`PixelEdit`]s to flip a rectangular selection in-place along `axis`.
pub fn flip_pixel_rect_edits(
    layer: &PixelLayer,
    rect: PixelRect,
    axis: PixelFlipAxis,
) -> Vec<PixelEdit> {
    let Some(clamped) = rect.clamp_to(layer.width(), layer.height()) else {
        return Vec::new();
    };
    let Some(clip) = copy_pixel_rect(layer, clamped) else {
        return Vec::new();
    };
    let mut edits = Vec::with_capacity(clip.pixels.len());
    for dy in 0..clip.height {
        for dx in 0..clip.width {
            let src_x = match axis {
                PixelFlipAxis::Horizontal => clip.width - 1 - dx,
                PixelFlipAxis::Vertical => dx,
            };
            let src_y = match axis {
                PixelFlipAxis::Horizontal => dy,
                PixelFlipAxis::Vertical => clip.height - 1 - dy,
            };
            let color = clip.pixels[(src_y as usize) * (clip.width as usize) + (src_x as usize)];
            edits.push(PixelEdit {
                coord: PixelCoord::new(clamped.x + dx, clamped.y + dy),
                color,
            });
        }
    }
    edits
}

/// Generates atomic [`PixelEdit`]s that clear `src` and stamp its non-transparent pixels at `dest`.
/// Handles overlapping `src`/`dest` cleanly because pixels are sampled before emitting clears.
pub fn move_pixel_rect_edits(
    layer: &PixelLayer,
    src: PixelRect,
    dest: PixelCoord,
) -> Vec<PixelEdit> {
    let (w, h) = (layer.width(), layer.height());
    let Some(clamped) = src.clamp_to(w, h) else {
        return Vec::new();
    };
    if clamped.x == dest.x && clamped.y == dest.y {
        return Vec::new();
    }
    let Some(clip) = copy_pixel_rect(layer, clamped) else {
        return Vec::new();
    };
    let mut edits = clear_pixel_rect_edits(clamped, w, h);
    edits.extend(paste_pixel_clipboard_edits(&clip, dest, w, h));
    edits
}

/// Generates [`PixelEdit`]s to stamp non-transparent pixels of `clip` at `dest` (clipped to canvas bounds).
pub fn paste_pixel_clipboard_edits(
    clip: &PixelClipboard,
    dest: PixelCoord,
    canvas_w: u32,
    canvas_h: u32,
) -> Vec<PixelEdit> {
    if clip.width == 0 || clip.height == 0 || canvas_w == 0 || canvas_h == 0 {
        return Vec::new();
    }
    let expected = (clip.width as usize).saturating_mul(clip.height as usize);
    if clip.pixels.len() < expected {
        return Vec::new();
    }
    let mut edits = Vec::new();
    for dy in 0..clip.height {
        let Some(ty) = dest.y.checked_add(dy) else {
            continue;
        };
        if ty >= canvas_h {
            continue;
        }
        for dx in 0..clip.width {
            let Some(tx) = dest.x.checked_add(dx) else {
                continue;
            };
            if tx >= canvas_w {
                continue;
            }
            if let Some(color) = clip.pixels[(dy as usize) * (clip.width as usize) + (dx as usize)]
            {
                edits.push(PixelEdit {
                    coord: PixelCoord::new(tx, ty),
                    color: Some(color),
                });
            }
        }
    }
    edits
}

const MAX_FLOOD_FILL_DIM: u32 = super::MAX_PIXEL_CANVAS_DIM;

/// Contiguous 4-way flood fill returning `PixelEdit`s without mutating the layer directly.
pub fn flood_fill_edits(
    layer: &PixelLayer,
    start: PixelCoord,
    replacement: Option<PaletteIndex>,
) -> Vec<PixelEdit> {
    let w = layer.width();
    let h = layer.height();
    if w == 0
        || h == 0
        || w > MAX_FLOOD_FILL_DIM
        || h > MAX_FLOOD_FILL_DIM
        || start.x >= w
        || start.y >= h
    {
        return Vec::new();
    }
    let Some(total_pixels) = (w as usize).checked_mul(h as usize) else {
        return Vec::new();
    };
    let pixels = layer.pixels();
    if pixels.len() < total_pixels {
        return Vec::new();
    }

    let w_usize = w as usize;
    let start_idx = (start.y as usize) * w_usize + (start.x as usize);
    let target = pixels[start_idx];
    if target == replacement {
        return Vec::new();
    }

    let mut visited = vec![0u64; total_pixels.div_ceil(64)];
    let mut queue = VecDeque::new();
    let mut edits = Vec::new();

    visited[start_idx / 64] |= 1u64 << (start_idx % 64);
    queue.push_back(start);

    while let Some(c) = queue.pop_front() {
        edits.push(PixelEdit {
            coord: c,
            color: replacement,
        });

        let neighbors = [
            c.x.checked_sub(1).map(|nx| PixelCoord::new(nx, c.y)),
            (c.x + 1 < w).then(|| PixelCoord::new(c.x + 1, c.y)),
            c.y.checked_sub(1).map(|ny| PixelCoord::new(c.x, ny)),
            (c.y + 1 < h).then(|| PixelCoord::new(c.x, c.y + 1)),
        ];

        for next in neighbors.into_iter().flatten() {
            let idx = (next.y as usize) * w_usize + (next.x as usize);
            let word = idx / 64;
            let mask = 1u64 << (idx % 64);
            if (visited[word] & mask) == 0 && pixels[idx] == target {
                visited[word] |= mask;
                queue.push_back(next);
            }
        }
    }

    edits
}

/// Contiguous 4-way flood fill mutating `layer` in-place with a packed `u64` bitset (`<= 2 MiB` at 4K)
/// and lazy per-tile (`256×256`) RLE Undo snapshots (`A2`).
/// Returns `(filled_count, dirty_rect, previous_tile_snapshots)`.
pub fn flood_fill_layer_with_tile_diff(
    layer: &mut PixelLayer,
    start: PixelCoord,
    replacement: Option<PaletteIndex>,
) -> (usize, Option<PixelRect>, Vec<PixelTileSnapshot>) {
    let w = layer.width();
    let h = layer.height();
    if w == 0
        || h == 0
        || w > MAX_FLOOD_FILL_DIM
        || h > MAX_FLOOD_FILL_DIM
        || start.x >= w
        || start.y >= h
    {
        return (0, None, Vec::new());
    }
    let Some(total_pixels) = (w as usize).checked_mul(h as usize) else {
        return (0, None, Vec::new());
    };
    if layer.pixels().len() < total_pixels {
        return (0, None, Vec::new());
    }

    let w_usize = w as usize;
    let start_idx = (start.y as usize) * w_usize + (start.x as usize);
    let target = layer.pixels()[start_idx];
    if target == replacement {
        return (0, None, Vec::new());
    }

    let mut visited = vec![0u64; total_pixels.div_ceil(64)];
    let mut queue = VecDeque::new();
    let mut filled: usize = 0;
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut captured_tiles: BTreeSet<(u16, u16)> = BTreeSet::new();
    let mut tile_snapshots: Vec<PixelTileSnapshot> = Vec::new();

    visited[start_idx / 64] |= 1u64 << (start_idx % 64);
    queue.push_back(start);

    while let Some(c) = queue.pop_front() {
        let tx = (c.x / PIXEL_TILE_SIZE) as u16;
        let ty = (c.y / PIXEL_TILE_SIZE) as u16;
        if captured_tiles.insert((tx, ty)) {
            if let Some(snap) = layer.encode_tile_rle(tx, ty) {
                tile_snapshots.push(snap);
            }
        }
        let cur_idx = (c.y as usize) * w_usize + (c.x as usize);
        layer.pixels_mut()[cur_idx] = replacement;
        filled += 1;
        min_x = min_x.min(c.x);
        min_y = min_y.min(c.y);
        max_x = max_x.max(c.x);
        max_y = max_y.max(c.y);

        let neighbors = [
            c.x.checked_sub(1).map(|nx| PixelCoord::new(nx, c.y)),
            (c.x + 1 < w).then(|| PixelCoord::new(c.x + 1, c.y)),
            c.y.checked_sub(1).map(|ny| PixelCoord::new(c.x, ny)),
            (c.y + 1 < h).then(|| PixelCoord::new(c.x, c.y + 1)),
        ];

        let pixels = layer.pixels();
        for next in neighbors.into_iter().flatten() {
            let idx = (next.y as usize) * w_usize + (next.x as usize);
            let word = idx / 64;
            let mask = 1u64 << (idx % 64);
            if (visited[word] & mask) == 0 && pixels[idx] == target {
                visited[word] |= mask;
                queue.push_back(next);
            }
        }
    }

    let dirty_rect = if filled > 0 {
        Some(PixelRect::new(
            min_x,
            min_y,
            max_x.saturating_sub(min_x).saturating_add(1),
            max_y.saturating_sub(min_y).saturating_add(1),
        ))
    } else {
        None
    };
    (filled, dirty_rect, tile_snapshots)
}

/// Non-contiguous global color replace mutating `layer` in-place with lazy per-tile (`256×256`)
/// RLE Undo snapshots (`PX3`). Replaces every pixel matching the color at `start` with `replacement`.
/// Returns `(replaced_count, dirty_rect, previous_tile_snapshots)`.
pub fn global_color_replace_layer_with_tile_diff(
    layer: &mut PixelLayer,
    start: PixelCoord,
    replacement: Option<PaletteIndex>,
) -> (usize, Option<PixelRect>, Vec<PixelTileSnapshot>) {
    let w = layer.width();
    let h = layer.height();
    if w == 0
        || h == 0
        || w > MAX_FLOOD_FILL_DIM
        || h > MAX_FLOOD_FILL_DIM
        || start.x >= w
        || start.y >= h
    {
        return (0, None, Vec::new());
    }
    let Some(total_pixels) = (w as usize).checked_mul(h as usize) else {
        return (0, None, Vec::new());
    };
    if layer.pixels().len() < total_pixels {
        return (0, None, Vec::new());
    }

    let w_usize = w as usize;
    let start_idx = (start.y as usize) * w_usize + (start.x as usize);
    let target = layer.pixels()[start_idx];
    if target == replacement {
        return (0, None, Vec::new());
    }

    let mut replaced: usize = 0;
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut captured_tiles: BTreeSet<(u16, u16)> = BTreeSet::new();
    let mut tile_snapshots: Vec<PixelTileSnapshot> = Vec::new();

    for y in 0..h {
        let row_base = (y as usize) * w_usize;
        for x in 0..w {
            let idx = row_base + (x as usize);
            if layer.pixels()[idx] == target {
                let tx = (x / PIXEL_TILE_SIZE) as u16;
                let ty = (y / PIXEL_TILE_SIZE) as u16;
                if captured_tiles.insert((tx, ty)) {
                    if let Some(snap) = layer.encode_tile_rle(tx, ty) {
                        tile_snapshots.push(snap);
                    }
                }
                layer.pixels_mut()[idx] = replacement;
                replaced += 1;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    let dirty_rect = if replaced > 0 {
        Some(PixelRect::new(
            min_x,
            min_y,
            max_x.saturating_sub(min_x).saturating_add(1),
            max_y.saturating_sub(min_y).saturating_add(1),
        ))
    } else {
        None
    };
    (replaced, dirty_rect, tile_snapshots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::LayerId;

    #[test]
    fn symmetry_expands_four_quadrants() {
        let pts = expand_symmetry(
            PixelCoord::new(1, 2),
            16,
            16,
            Symmetry2D { x: true, y: true },
        );
        assert_eq!(pts.len(), 4);
        assert!(pts.contains(&PixelCoord::new(14, 2)));
        assert!(pts.contains(&PixelCoord::new(1, 13)));
        assert!(pts.contains(&PixelCoord::new(14, 13)));
    }

    #[test]
    fn flood_fill_stays_within_enclosed_region() {
        let mut layer = PixelLayer::new(LayerId(1), "L1", 5, 5);
        let wall = PaletteIndex::new(1).unwrap();
        let fill = PaletteIndex::new(4).unwrap();
        for p in rect_outline_points(PixelCoord::new(0, 0), PixelCoord::new(4, 4)) {
            layer.set(p, Some(wall));
        }
        let edits = flood_fill_edits(&layer, PixelCoord::new(2, 2), Some(fill));
        assert_eq!(edits.len(), 9);
    }

    #[test]
    fn flood_fill_non_square_crosses_u64_word_boundaries() {
        let mut layer = PixelLayer::new(LayerId(1), "L1", 17, 13);
        let wall = PaletteIndex::new(1).unwrap();
        let fill = PaletteIndex::new(2).unwrap();

        // Enclose a 3x3 island at top-right so 9 pixels (8 walls + 1 interior) are excluded.
        for p in rect_outline_points(PixelCoord::new(14, 0), PixelCoord::new(16, 2)) {
            layer.set(p, Some(wall));
        }

        let edits = flood_fill_edits(&layer, PixelCoord::new(0, 0), Some(fill));
        assert_eq!(edits.len(), 17 * 13 - 9);

        let coords: std::collections::HashSet<PixelCoord> = edits
            .iter()
            .map(|e| {
                assert_eq!(e.color, Some(fill));
                e.coord
            })
            .collect();
        assert_eq!(coords.len(), edits.len());

        // Verify coordinates straddling 64-bit word boundaries (63/64, 127/128, 191/192) are visited.
        for boundary_coord in [
            PixelCoord::new(12, 3),
            PixelCoord::new(13, 3),
            PixelCoord::new(8, 7),
            PixelCoord::new(9, 7),
            PixelCoord::new(4, 11),
            PixelCoord::new(5, 11),
        ] {
            assert!(coords.contains(&boundary_coord));
        }
        assert!(!coords.contains(&PixelCoord::new(15, 1)));
    }

    #[test]
    fn flood_fill_empty_when_target_equals_replacement_or_start_oob() {
        let mut layer = PixelLayer::new(LayerId(1), "L1", 5, 5);
        let color = PaletteIndex::new(3).unwrap();
        layer.set(PixelCoord::new(2, 2), Some(color));

        assert!(flood_fill_edits(&layer, PixelCoord::new(0, 0), None).is_empty());
        assert!(flood_fill_edits(&layer, PixelCoord::new(2, 2), Some(color)).is_empty());
        assert!(flood_fill_edits(&layer, PixelCoord::new(5, 0), Some(color)).is_empty());
        assert!(flood_fill_edits(&layer, PixelCoord::new(0, 5), Some(color)).is_empty());
        assert!(flood_fill_edits(&layer, PixelCoord::new(10, 10), Some(color)).is_empty());
    }

    #[test]
    fn px3_ellipse_outline_and_filled_are_symmetric_and_consistent() {
        // 3x3 circle: 4 cardinal pixels for outline, 5 for filled
        let out3 = ellipse_points(PixelCoord::new(0, 0), PixelCoord::new(2, 2), false);
        assert_eq!(out3.len(), 4);
        assert!(out3.contains(&PixelCoord::new(1, 0)));
        assert!(out3.contains(&PixelCoord::new(1, 2)));
        assert!(out3.contains(&PixelCoord::new(0, 1)));
        assert!(out3.contains(&PixelCoord::new(2, 1)));
        let fill3 = ellipse_points(PixelCoord::new(0, 0), PixelCoord::new(2, 2), true);
        assert_eq!(fill3.len(), 5);
        assert!(fill3.contains(&PixelCoord::new(1, 1)));

        // 4x4 even circle: exact 8 outline pixels, 12 filled pixels
        let out4 = ellipse_points(PixelCoord::new(10, 10), PixelCoord::new(13, 13), false);
        assert_eq!(out4.len(), 8);
        let fill4 = ellipse_points(PixelCoord::new(10, 10), PixelCoord::new(13, 13), true);
        assert_eq!(fill4.len(), 12);

        // Non-square ellipse (11x7) reversed corners matches forward corners and has 4-way symmetry
        let e_fwd = ellipse_points(PixelCoord::new(2, 3), PixelCoord::new(12, 9), false);
        let e_rev = ellipse_points(PixelCoord::new(12, 9), PixelCoord::new(2, 3), false);
        assert_eq!(e_fwd, e_rev);
        for p in &e_fwd {
            assert!(e_fwd.contains(&PixelCoord::new(14 - p.x, p.y)));
            assert!(e_fwd.contains(&PixelCoord::new(p.x, 12 - p.y)));
        }
        let e_fill = ellipse_points(PixelCoord::new(2, 3), PixelCoord::new(12, 9), true);
        assert!(e_fill.len() > e_fwd.len());
        for p in &e_fwd {
            assert!(e_fill.contains(p));
        }
    }

    #[test]
    fn px3_brush_stamp_global_replace_and_selection_ops() {
        // Brush stamp sizing and boundary clipping
        assert_eq!(brush_stamp_points(PixelCoord::new(4, 4), 1, 8, 8).len(), 1);
        assert_eq!(brush_stamp_points(PixelCoord::new(4, 4), 2, 8, 8).len(), 4);
        assert_eq!(brush_stamp_points(PixelCoord::new(4, 4), 3, 8, 8).len(), 9);
        assert_eq!(brush_stamp_points(PixelCoord::new(0, 0), 3, 8, 8).len(), 4);

        // Global replace hits disconnected islands of the same color
        let mut layer = PixelLayer::new(LayerId(1), "L1", 6, 6);
        let c1 = PaletteIndex::new(1).unwrap();
        let c2 = PaletteIndex::new(2).unwrap();
        layer.set(PixelCoord::new(0, 0), Some(c1));
        layer.set(PixelCoord::new(5, 5), Some(c1));
        let (count, rect, tiles) =
            global_color_replace_layer_with_tile_diff(&mut layer, PixelCoord::new(0, 0), Some(c2));
        assert_eq!(count, 2);
        assert_eq!(rect, Some(PixelRect::new(0, 0, 6, 6)));
        assert_eq!(tiles.len(), 1);
        assert_eq!(layer.get(PixelCoord::new(0, 0)), Some(c2));
        assert_eq!(layer.get(PixelCoord::new(5, 5)), Some(c2));

        // Copy / flip / move selection helpers
        let sel = PixelRect::new(0, 0, 2, 2);
        layer.set(PixelCoord::new(1, 0), Some(c1));
        let flipped = flip_pixel_rect_edits(&layer, sel, PixelFlipAxis::Horizontal);
        assert_eq!(flipped.len(), 4);
        assert!(flipped.contains(&PixelEdit {
            coord: PixelCoord::new(0, 0),
            color: Some(c1),
        }));
        assert!(flipped.contains(&PixelEdit {
            coord: PixelCoord::new(1, 0),
            color: Some(c2),
        }));
    }

    #[test]
    fn d01_01_rasterizers_are_strictly_bounded_on_extreme_coordinates() {
        let lo = PixelCoord::new(0, 0);
        let hi = PixelCoord::new(u32::MAX, u32::MAX);

        let line = line_points(lo, hi);
        assert_eq!(line.len(), MAX_RASTER_LINE_POINTS);

        let outline = rect_outline_points(lo, hi);
        assert_eq!(outline.len(), MAX_RASTER_OUTLINE_POINTS);

        let filled = rect_filled_points(lo, hi);
        assert_eq!(filled.len(), MAX_RASTER_FILL_POINTS);

        let ell = ellipse_points(lo, hi, true);
        assert!(ell.is_empty());
    }

    #[test]
    fn px03_ellipse_points_allows_exact_max_canvas_span() {
        let max_dim = crate::MAX_PIXEL_CANVAS_DIM;
        let outline = ellipse_points(
            PixelCoord::new(0, 0),
            PixelCoord::new(max_dim, max_dim),
            false,
        );
        assert!(!outline.is_empty());

        let too_wide = ellipse_points(
            PixelCoord::new(0, 0),
            PixelCoord::new(max_dim + 1, max_dim),
            false,
        );
        assert!(too_wide.is_empty());
    }
}
