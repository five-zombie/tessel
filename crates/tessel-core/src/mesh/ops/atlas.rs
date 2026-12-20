use serde::{Deserialize, Serialize};

use crate::error::CoreError;

use super::super::lowpoly::LowPolyMesh;
use super::super::texture::MeshTexture;

/// Minimum allowed texture atlas side length in pixels (`D3b`).
pub const MIN_ATLAS_SIZE: u32 = 128;

/// Default maximum texture atlas side length in pixels (`D3b`).
pub const DEFAULT_ATLAS_MAX_SIZE: u32 = 2048;

/// Absolute maximum texture atlas side length in pixels (`D3b`).
pub const MAX_ATLAS_SIZE: u32 = 4096;

/// Default gutter padding extruded around each atlas tile in pixels (`D3b`).
pub const DEFAULT_ATLAS_PADDING_PX: u32 = 2;

/// Maximum gutter padding extruded around each atlas tile in pixels (`D3b`).
pub const MAX_ATLAS_PADDING_PX: u32 = 16;

/// Configuration for deterministic export-time texture atlas packing (`D3b`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtlasOptions {
    /// Maximum atlas width and height in pixels (`128..=4096`, default `2048`).
    #[serde(default = "default_atlas_max_size")]
    pub max_size: u32,
    /// Border pixels extruded outward on each side of a packed tile (`0..=16`, default `2`).
    #[serde(default = "default_atlas_padding_px")]
    pub padding_px: u32,
}

fn default_atlas_max_size() -> u32 {
    DEFAULT_ATLAS_MAX_SIZE
}

fn default_atlas_padding_px() -> u32 {
    DEFAULT_ATLAS_PADDING_PX
}

impl Default for AtlasOptions {
    fn default() -> Self {
        Self {
            max_size: DEFAULT_ATLAS_MAX_SIZE,
            padding_px: DEFAULT_ATLAS_PADDING_PX,
        }
    }
}

impl AtlasOptions {
    pub fn validated(self) -> Self {
        Self {
            max_size: self.max_size.clamp(MIN_ATLAS_SIZE, MAX_ATLAS_SIZE),
            padding_px: self.padding_px.min(MAX_ATLAS_PADDING_PX),
        }
    }
}

/// UV sub-rectangle assigned to one input texture inside a [`PackedAtlas`] (`D3b`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AtlasUvRect {
    /// Normalized `(u_min, v_min)` offset in `[0.0, 1.0]`.
    pub offset: [f32; 2],
    /// Normalized `(u_width, v_height)` scale in `(0.0, 1.0]`.
    pub scale: [f32; 2],
    /// Pixel top-left X coordinate of the content area (excluding extruded gutter padding).
    pub px_x: u32,
    /// Pixel top-left Y coordinate of the content area (excluding extruded gutter padding).
    pub px_y: u32,
    /// Packed content width in pixels.
    pub px_w: u32,
    /// Packed content height in pixels.
    pub px_h: u32,
}

/// Result of packing multiple [`MeshTexture`]s into a single RGBA8 texture atlas (`D3b`).
#[derive(Debug, Clone)]
pub struct PackedAtlas {
    pub texture: MeshTexture,
    /// One [`AtlasUvRect`] per input texture in original slice order.
    pub placements: Vec<AtlasUvRect>,
}

/// Returns `true` when every face UV on `mesh` is finite and lies within `[-0.01, 1.01]`,
/// ensuring repeating/tiling meshes are not distorted by atlas remapping.
pub fn mesh_uvs_in_unit_square(mesh: &LowPolyMesh) -> bool {
    if mesh.faces.is_empty() {
        return false;
    }
    for face in &mesh.faces {
        if face.uvs.len() != face.vertices.len() {
            return false;
        }
        for uv in &face.uvs {
            if !uv[0].is_finite()
                || !uv[1].is_finite()
                || uv[0] < -0.01
                || uv[0] > 1.01
                || uv[1] < -0.01
                || uv[1] > 1.01
            {
                return false;
            }
        }
    }
    true
}

/// Remaps every face corner UV on `mesh` from `[0, 1]^2` into `rect`.
pub fn remap_mesh_uvs_to_atlas(mesh: &mut LowPolyMesh, rect: &AtlasUvRect) {
    for face in &mut mesh.faces {
        for uv in &mut face.uvs {
            let u = uv[0].clamp(0.0, 1.0);
            let v = uv[1].clamp(0.0, 1.0);
            uv[0] = rect.offset[0] + u * rect.scale[0];
            uv[1] = rect.offset[1] + v * rect.scale[1];
        }
    }
    mesh.mark_dirty();
}

/// Bilinearly resamples an RGBA8 texture to `(dst_w, dst_h)` (pure headless `tessel-core`).
fn resample_rgba_bilinear(src_w: u32, src_h: u32, src: &[u8], dst_w: u32, dst_h: u32) -> Vec<u8> {
    if src_w == dst_w && src_h == dst_h && src.len() == (src_w as usize) * (src_h as usize) * 4 {
        return src.to_vec();
    }
    let sw = src_w.max(1) as usize;
    let sh = src_h.max(1) as usize;
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    let mut out = vec![0u8; dw * dh * 4];

    for y in 0..dh {
        let fy = if dh > 1 {
            (y as f32 + 0.5) * (sh as f32 / dh as f32) - 0.5
        } else {
            0.0
        };
        let y0 = (fy.floor() as isize).clamp(0, (sh - 1) as isize) as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = (fy - y0 as f32).clamp(0.0, 1.0);

        for x in 0..dw {
            let fx = if dw > 1 {
                (x as f32 + 0.5) * (sw as f32 / dw as f32) - 0.5
            } else {
                0.0
            };
            let x0 = (fx.floor() as isize).clamp(0, (sw - 1) as isize) as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = (fx - x0 as f32).clamp(0.0, 1.0);

            let idx00 = (y0 * sw + x0) * 4;
            let idx10 = (y0 * sw + x1) * 4;
            let idx01 = (y1 * sw + x0) * 4;
            let idx11 = (y1 * sw + x1) * 4;
            let dst_idx = (y * dw + x) * 4;

            for c in 0..4 {
                let c00 = f32::from(src.get(idx00 + c).copied().unwrap_or(0));
                let c10 = f32::from(src.get(idx10 + c).copied().unwrap_or(0));
                let c01 = f32::from(src.get(idx01 + c).copied().unwrap_or(0));
                let c11 = f32::from(src.get(idx11 + c).copied().unwrap_or(0));
                let top = c00 + (c10 - c00) * wx;
                let bot = c01 + (c11 - c01) * wx;
                let val = top + (bot - top) * wy;
                out[dst_idx + c] = val.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Attempts deterministic shelf packing of `sizes` `(w, h)` with `padding` into `(cap_w, cap_h)`.
/// Returns pixel coordinates `(px_x, px_y)` of each content rect (already inset by `padding`) if all fit.
fn try_shelf_pack(
    order: &[usize],
    sizes: &[(u32, u32)],
    padding: u32,
    cap_w: u32,
    cap_h: u32,
) -> Option<Vec<(u32, u32)>> {
    let mut coords = vec![(0u32, 0u32); sizes.len()];
    let mut cur_x = 0u32;
    let mut cur_y = 0u32;
    let mut shelf_h = 0u32;

    for &orig_idx in order {
        let (w, h) = sizes[orig_idx];
        let tile_w = w.checked_add(padding.saturating_mul(2))?;
        let tile_h = h.checked_add(padding.saturating_mul(2))?;
        if tile_w > cap_w || tile_h > cap_h {
            return None;
        }
        if cur_x + tile_w > cap_w {
            cur_y = cur_y.checked_add(shelf_h)?;
            cur_x = 0;
            shelf_h = 0;
        }
        if cur_y + tile_h > cap_h {
            return None;
        }
        coords[orig_idx] = (cur_x + padding, cur_y + padding);
        cur_x += tile_w;
        shelf_h = shelf_h.max(tile_h);
    }

    Some(coords)
}

/// Blits `tile_rgba` `(tw, th)` into `atlas` `(aw, ah)` at `(px_x, px_y)` and extrudes edge
/// pixels outward by `padding` on all 4 edges + 4 corners to prevent atlas filtering bleed.
#[allow(clippy::too_many_arguments)]
fn blit_tile_with_gutter(
    atlas: &mut [u8],
    aw: u32,
    ah: u32,
    px_x: u32,
    px_y: u32,
    tw: u32,
    th: u32,
    tile_rgba: &[u8],
    padding: u32,
) {
    let aw_u = aw as usize;
    let tw_u = tw as usize;
    let th_u = th as usize;
    let x0 = px_x as isize;
    let y0 = px_y as isize;
    let pad = padding as isize;

    let min_x = (x0 - pad).max(0);
    let max_x = (x0 + tw as isize + pad).min(aw as isize);
    let min_y = (y0 - pad).max(0);
    let max_y = (y0 + th as isize + pad).min(ah as isize);

    for dy in min_y..max_y {
        let sy = (dy - y0).clamp(0, (th_u.saturating_sub(1)) as isize) as usize;
        for dx in min_x..max_x {
            let sx = (dx - x0).clamp(0, (tw_u.saturating_sub(1)) as isize) as usize;
            let src_i = (sy * tw_u + sx) * 4;
            let dst_i = (dy as usize * aw_u + dx as usize) * 4;
            if src_i + 4 <= tile_rgba.len() && dst_i + 4 <= atlas.len() {
                atlas[dst_i..dst_i + 4].copy_from_slice(&tile_rgba[src_i..src_i + 4]);
            }
        }
    }
}

struct AtlasLayoutChoice {
    width: u32,
    height: u32,
    scaled_sizes: Vec<(u32, u32)>,
    coords: Vec<(u32, u32)>,
}

/// Packs `inputs` into a single power-of-two RGBA8 texture atlas with deterministic shelf packing
/// and border gutter extrusion (`D3b`). Automatically downscales tiles uniformly if total area
/// exceeds `opts.max_size x opts.max_size`.
pub fn pack_texture_atlas(
    inputs: &[&MeshTexture],
    opts: AtlasOptions,
) -> Result<PackedAtlas, CoreError> {
    if inputs.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let opts = opts.validated();
    for tex in inputs {
        if tex.width == 0
            || tex.height == 0
            || tex.rgba.len() != (tex.width as usize) * (tex.height as usize) * 4
        {
            return Err(CoreError::OutOfBounds);
        }
    }

    // Deterministic descending order by (height, width, original index).
    let mut order: Vec<usize> = (0..inputs.len()).collect();
    order.sort_by(|&a, &b| {
        inputs[b]
            .height
            .cmp(&inputs[a].height)
            .then_with(|| inputs[b].width.cmp(&inputs[a].width))
            .then_with(|| a.cmp(&b))
    });

    // Try progressively smaller uniform scale factors if inputs do not fit at 1.0 inside max_size.
    let mut chosen: Option<AtlasLayoutChoice> = None;
    let mut scale = 1.0f32;
    for _attempt in 0..8 {
        let scaled_sizes: Vec<(u32, u32)> = inputs
            .iter()
            .map(|t| {
                let w = ((t.width as f32) * scale).round().max(1.0) as u32;
                let h = ((t.height as f32) * scale).round().max(1.0) as u32;
                (w, h)
            })
            .collect();

        // Candidate power-of-two dimensions from smallest viable up to opts.max_size.
        let mut pot_candidates: Vec<(u32, u32)> = Vec::new();
        let mut h = 64u32;
        while h <= opts.max_size {
            let mut w = 64u32;
            while w <= opts.max_size {
                pot_candidates.push((w, h));
                if w == opts.max_size {
                    break;
                }
                w = (w * 2).min(opts.max_size);
            }
            if h == opts.max_size {
                break;
            }
            h = (h * 2).min(opts.max_size);
        }
        // Prefer smallest total area, then squarish aspect ratio.
        pot_candidates.sort_by_key(|&(w, h)| {
            let area = u64::from(w) * u64::from(h);
            let aspect_diff = w.abs_diff(h);
            (area, aspect_diff, w, h)
        });

        for &(aw, ah) in &pot_candidates {
            if let Some(coords) = try_shelf_pack(&order, &scaled_sizes, opts.padding_px, aw, ah) {
                chosen = Some(AtlasLayoutChoice {
                    width: aw,
                    height: ah,
                    scaled_sizes,
                    coords,
                });
                break;
            }
        }
        if chosen.is_some() {
            break;
        }
        scale *= 0.5;
    }

    let Some(AtlasLayoutChoice {
        width: atlas_w,
        height: atlas_h,
        scaled_sizes,
        coords,
    }) = chosen
    else {
        return Err(CoreError::OutOfBounds);
    };

    let mut atlas_rgba = vec![0u8; (atlas_w as usize) * (atlas_h as usize) * 4];
    let mut placements = Vec::with_capacity(inputs.len());

    for (i, tex) in inputs.iter().enumerate() {
        let (tw, th) = scaled_sizes[i];
        let (px_x, px_y) = coords[i];
        let resampled = resample_rgba_bilinear(tex.width, tex.height, &tex.rgba, tw, th);
        blit_tile_with_gutter(
            &mut atlas_rgba,
            atlas_w,
            atlas_h,
            px_x,
            px_y,
            tw,
            th,
            &resampled,
            opts.padding_px,
        );
        placements.push(AtlasUvRect {
            offset: [px_x as f32 / atlas_w as f32, px_y as f32 / atlas_h as f32],
            scale: [tw as f32 / atlas_w as f32, th as f32 / atlas_h as f32],
            px_x,
            px_y,
            px_w: tw,
            px_h: th,
        });
    }

    let texture = MeshTexture {
        width: atlas_w,
        height: atlas_h,
        rgba: atlas_rgba,
    };
    Ok(PackedAtlas {
        texture,
        placements,
    })
}

/// Packs companion maps (normal, AO, or lightmap) into the exact `placements` generated by
/// [`pack_texture_atlas`], filling missing slots with `fallback_rgba` (e.g. `[128, 128, 255, 255]`
/// for flat tangent normals or `[255, 255, 255, 255]` for white AO).
pub fn pack_companion_atlas(
    inputs: &[Option<&MeshTexture>],
    placements: &[AtlasUvRect],
    width: u32,
    height: u32,
    padding_px: u32,
    fallback_rgba: [u8; 4],
) -> Result<MeshTexture, CoreError> {
    if inputs.len() != placements.len() || width == 0 || height == 0 {
        return Err(CoreError::OutOfBounds);
    }
    let pad = padding_px.min(MAX_ATLAS_PADDING_PX);
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or(CoreError::OutOfBounds)?;
    let mut atlas_rgba = vec![0u8; pixel_count * 4];
    for px in atlas_rgba.as_chunks_mut::<4>().0 {
        *px = fallback_rgba;
    }

    for (opt_tex, rect) in inputs.iter().zip(placements.iter()) {
        if let Some(tex) = opt_tex {
            let resampled =
                resample_rgba_bilinear(tex.width, tex.height, &tex.rgba, rect.px_w, rect.px_h);
            blit_tile_with_gutter(
                &mut atlas_rgba,
                width,
                height,
                rect.px_x,
                rect.px_y,
                rect.px_w,
                rect.px_h,
                &resampled,
                pad,
            );
        }
    }

    Ok(MeshTexture {
        width,
        height,
        rgba: atlas_rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_tex(w: u32, h: u32, rgba: [u8; 4]) -> MeshTexture {
        let mut buf = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            buf.extend_from_slice(&rgba);
        }
        MeshTexture {
            width: w,
            height: h,
            rgba: buf,
        }
    }

    #[test]
    fn pack_texture_atlas_packs_four_tiles_without_overlap_and_extrudes_gutter() {
        let t0 = solid_tex(32, 32, [255, 0, 0, 255]);
        let t1 = solid_tex(32, 32, [0, 255, 0, 255]);
        let t2 = solid_tex(32, 32, [0, 0, 255, 255]);
        let t3 = solid_tex(32, 32, [255, 255, 0, 255]);
        let packed = pack_texture_atlas(
            &[&t0, &t1, &t2, &t3],
            AtlasOptions {
                max_size: 512,
                padding_px: 2,
            },
        )
        .unwrap();

        assert_eq!(packed.placements.len(), 4);
        assert!(packed.texture.width.is_power_of_two());
        assert!(packed.texture.height.is_power_of_two());
        assert!(packed.texture.width <= 128 && packed.texture.height <= 128);

        // No pair of placements overlaps (including 2px gutter padding).
        for i in 0..4 {
            for j in (i + 1)..4 {
                let a = packed.placements[i];
                let b = packed.placements[j];
                let sep_x = a.px_x + a.px_w + 2 <= b.px_x || b.px_x + b.px_w + 2 <= a.px_x;
                let sep_y = a.px_y + a.px_h + 2 <= b.px_y || b.px_y + b.px_h + 2 <= a.px_y;
                assert!(sep_x || sep_y, "tiles {i} and {j} overlap: {a:?} vs {b:?}");
            }
        }

        // Verify center pixel and 1px gutter outside top-left match tile 0 red.
        let r0 = packed.placements[0];
        let aw = packed.texture.width as usize;
        let center_idx = ((r0.px_y + 16) as usize * aw + (r0.px_x + 16) as usize) * 4;
        assert_eq!(
            &packed.texture.rgba[center_idx..center_idx + 4],
            &[255, 0, 0, 255]
        );
        let gutter_idx = ((r0.px_y - 1) as usize * aw + (r0.px_x - 1) as usize) * 4;
        assert_eq!(
            &packed.texture.rgba[gutter_idx..gutter_idx + 4],
            &[255, 0, 0, 255]
        );
    }

    #[test]
    fn pack_companion_atlas_fills_missing_with_flat_normal_and_downscales_oversized() {
        let t0 = solid_tex(256, 256, [200, 100, 50, 255]);
        let t1 = solid_tex(256, 256, [50, 100, 200, 255]);
        let packed = pack_texture_atlas(
            &[&t0, &t1],
            AtlasOptions {
                max_size: 256,
                padding_px: 2,
            },
        )
        .unwrap();
        assert!(packed.texture.width <= 256 && packed.texture.height <= 256);

        let n0 = solid_tex(256, 256, [180, 140, 240, 255]);
        let norm_atlas = pack_companion_atlas(
            &[Some(&n0), None],
            &packed.placements,
            packed.texture.width,
            packed.texture.height,
            2,
            [128, 128, 255, 255],
        )
        .unwrap();
        let aw = norm_atlas.width as usize;
        let r0 = packed.placements[0];
        let r1 = packed.placements[1];
        let i0 = ((r0.px_y + 2) as usize * aw + (r0.px_x + 2) as usize) * 4;
        let i1 = ((r1.px_y + 2) as usize * aw + (r1.px_x + 2) as usize) * 4;
        assert_eq!(&norm_atlas.rgba[i0..i0 + 4], &[180, 140, 240, 255]);
        assert_eq!(&norm_atlas.rgba[i1..i1 + 4], &[128, 128, 255, 255]);
    }
}
