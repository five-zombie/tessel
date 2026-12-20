use std::f32::consts::PI;

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::palette::Rgba8;

use super::lowpoly::LowPolyMesh;
use super::smart_material::{
    dilate_f32_field, dilate_rgb_f32_field, fbm_2d, float_to_u8, hash_u32_to_unit,
    heightfield_to_normal_map, lerp_rgb, rasterize_mesh_pos_normal, to_rgb_f32, triplanar_weights,
    value_noise_2d,
};
use super::texture::{MeshTexture, DEFAULT_MESH_TEX_SIZE, MAX_MESH_TEX_SIZE};

/// Built-in procedural architectural & surface pattern kinds (`C3a`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProceduralPatternKind {
    #[default]
    Brick,
    Shingles,
    Cobblestone,
    Stripes,
}

impl ProceduralPatternKind {
    /// Parses a pattern identifier case-insensitively (`brick`, `shingles`, `cobblestone`, `stripes`).
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = super::normalize_strict_enum_token(raw)?;
        match norm.as_str() {
            "brick" | "bricks" => Some(Self::Brick),
            "shingles" | "shingle" | "roof_tiles" | "tiles" => Some(Self::Shingles),
            "cobblestone" | "cobble" | "stones" => Some(Self::Cobblestone),
            "stripes" | "stripe" | "planks" => Some(Self::Stripes),
            _ => None,
        }
    }

    /// Canonical snake_case identifier matching the MCP JSON schema enum.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Brick => "brick",
            Self::Shingles => "shingles",
            Self::Cobblestone => "cobblestone",
            Self::Stripes => "stripes",
        }
    }
}

/// Parameters for procedural mesh texture pattern generation (`C3a`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatternFillParams {
    pub pattern: ProceduralPatternKind,
    pub primary_color: Rgba8,
    pub secondary_color: Rgba8,
    pub mortar_color: Rgba8,
    /// Horizontal repeat count across `[0, 1]` UV or per-unit triplanar space (`1.0..=64.0`).
    pub repeat_x: f32,
    /// Vertical repeat count across `[0, 1]` UV or per-unit triplanar space (`1.0..=64.0`).
    pub repeat_y: f32,
    /// Mortar / gap seam width fraction (`0.0..=0.45`, default `0.08`).
    pub mortar_width: f32,
    /// Deterministic per-tile color jitter (`0.0..=1.0`, default `0.25`).
    pub color_variation: f32,
    /// Surface micro-grain noise amplitude (`0.0..=1.0`, default `0.15`).
    pub grain_strength: f32,
    /// Auto-normal/bump intensity (`0.0..=4.0`; `0.0` skips normal generation, default `1.2`).
    pub bump_strength: f32,
    /// Output texture resolution in pixels (`16..=4096`, default `256`).
    pub resolution: u32,
    /// Deterministic variation seed.
    pub seed: u32,
    /// Pattern rotation angle in degrees (`-360..=360`, default `0.0`).
    pub angle_deg: f32,
    /// When `true` and a mesh is supplied, bakes pattern in 3D mesh-local triplanar space.
    pub triplanar: bool,
    /// Triplanar blend sharpness exponent (`1.0..=16.0`, default `4.0`).
    pub triplanar_sharpness: f32,
    /// UV island dilation iterations when `triplanar == true` (`0..=16`, default `4`).
    pub dilation_px: u32,
}

impl PatternFillParams {
    /// Builds default pattern parameters derived from `primary_color`.
    pub fn from_primary(pattern: ProceduralPatternKind, primary_color: Rgba8) -> Self {
        let secondary_color = Rgba8::rgba(
            (f32::from(primary_color.r) * 0.86).round() as u8,
            (f32::from(primary_color.g) * 0.84).round() as u8,
            (f32::from(primary_color.b) * 0.82).round() as u8,
            primary_color.a,
        );
        let mortar_color = Rgba8::rgba(
            (f32::from(primary_color.r) * 0.42).round() as u8,
            (f32::from(primary_color.g) * 0.41).round() as u8,
            (f32::from(primary_color.b) * 0.39).round() as u8,
            primary_color.a,
        );
        Self {
            pattern,
            primary_color,
            secondary_color,
            mortar_color,
            repeat_x: 6.0,
            repeat_y: 6.0,
            mortar_width: 0.08,
            color_variation: 0.25,
            grain_strength: 0.15,
            bump_strength: 1.2,
            resolution: DEFAULT_MESH_TEX_SIZE,
            seed: 0,
            angle_deg: 0.0,
            triplanar: false,
            triplanar_sharpness: 4.0,
            dilation_px: 4,
        }
    }
}

/// Output of `generate_pattern_texture`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternFillOutput {
    pub albedo: MeshTexture,
    pub normal_map: Option<MeshTexture>,
}

/// Deterministically generates a procedural pattern albedo texture (`brick`, `shingles`,
/// `cobblestone`, or `stripes`) and optional auto-generated tangent-space normal/bump map (`C3a`).
pub fn generate_pattern_texture(
    mesh: Option<&LowPolyMesh>,
    params: &PatternFillParams,
) -> Result<PatternFillOutput, CoreError> {
    if !params.repeat_x.is_finite()
        || !params.repeat_y.is_finite()
        || !params.mortar_width.is_finite()
        || !params.color_variation.is_finite()
        || !params.grain_strength.is_finite()
        || !params.bump_strength.is_finite()
        || !params.angle_deg.is_finite()
        || !params.triplanar_sharpness.is_finite()
    {
        return Err(CoreError::OutOfBounds);
    }

    let res = params.resolution.clamp(16, MAX_MESH_TEX_SIZE);
    let rx = params.repeat_x.clamp(1.0, 64.0);
    let ry = params.repeat_y.clamp(1.0, 64.0);
    let mortar = params.mortar_width.clamp(0.0, 0.45);
    let color_var = params.color_variation.clamp(0.0, 1.0);
    let grain = params.grain_strength.clamp(0.0, 1.0);
    let bump_strength = params.bump_strength.clamp(0.0, 4.0);
    let angle_rad = params.angle_deg.clamp(-360.0, 360.0).to_radians();
    let (sin_a, cos_a) = angle_rad.sin_cos();

    let c1 = to_rgb_f32(params.primary_color);
    let c2 = to_rgb_f32(params.secondary_color);
    let cm = to_rgb_f32(params.mortar_color);

    let pixel_count = (res as usize).saturating_mul(res as usize);
    let mut rgb_buf = vec![c1; pixel_count];
    let mut height_buf = vec![0.5f32; pixel_count];

    let use_triplanar = params.triplanar && mesh.is_some();
    if use_triplanar {
        let Some(target_mesh) = mesh else {
            return Err(CoreError::OutOfBounds);
        };
        if target_mesh.triangle_count() == 0 {
            return Err(CoreError::OutOfBounds);
        }
        let (covered, pos_buf, norm_buf) = rasterize_mesh_pos_normal(target_mesh, res);
        let sharpness = params.triplanar_sharpness.clamp(1.0, 16.0);
        for idx in 0..pixel_count {
            if !covered[idx] {
                continue;
            }
            let pos = pos_buf[idx];
            let w = triplanar_weights(norm_buf[idx], sharpness);
            let (col_x, h_x) = eval_pattern_sample(
                params.pattern,
                rotate_uv(pos.z, pos.y, cos_a, sin_a),
                rx,
                ry,
                mortar,
                color_var,
                grain,
                params.seed,
                false,
                c1,
                c2,
                cm,
            );
            let (col_y, h_y) = eval_pattern_sample(
                params.pattern,
                rotate_uv(pos.x, pos.z, cos_a, sin_a),
                rx,
                ry,
                mortar,
                color_var,
                grain,
                params.seed.wrapping_add(17),
                false,
                c1,
                c2,
                cm,
            );
            let (col_z, h_z) = eval_pattern_sample(
                params.pattern,
                rotate_uv(pos.x, pos.y, cos_a, sin_a),
                rx,
                ry,
                mortar,
                color_var,
                grain,
                params.seed.wrapping_add(37),
                false,
                c1,
                c2,
                cm,
            );
            rgb_buf[idx] = [
                col_x[0] * w.x + col_y[0] * w.y + col_z[0] * w.z,
                col_x[1] * w.x + col_y[1] * w.y + col_z[1] * w.z,
                col_x[2] * w.x + col_y[2] * w.y + col_z[2] * w.z,
            ];
            height_buf[idx] = (h_x * w.x + h_y * w.y + h_z * w.z).clamp(0.0, 1.0);
        }
        let dilate = params.dilation_px.clamp(0, 16);
        if dilate > 0 {
            dilate_rgb_f32_field(&mut rgb_buf, &covered, res, dilate);
            dilate_f32_field(&mut height_buf, &covered, res, dilate);
        }
    } else {
        let res_f = res as f32;
        let periodic = angle_rad.abs() < 1e-4;
        for py in 0..res {
            let tv = (py as f32 + 0.5) / res_f;
            for px in 0..res {
                let tu = (px as f32 + 0.5) / res_f;
                let uv = rotate_uv(tu - 0.5, tv - 0.5, cos_a, sin_a);
                let (col, h_val) = eval_pattern_sample(
                    params.pattern,
                    [uv[0] + 0.5, uv[1] + 0.5],
                    rx,
                    ry,
                    mortar,
                    color_var,
                    grain,
                    params.seed,
                    periodic,
                    c1,
                    c2,
                    cm,
                );
                let idx = (py as usize) * (res as usize) + (px as usize);
                rgb_buf[idx] = col;
                height_buf[idx] = h_val;
            }
        }
    }

    let mut rgba = Vec::with_capacity(pixel_count * 4);
    for rgb in &rgb_buf {
        rgba.push(float_to_u8(rgb[0]));
        rgba.push(float_to_u8(rgb[1]));
        rgba.push(float_to_u8(rgb[2]));
        rgba.push(params.primary_color.a);
    }

    let normal_map = if bump_strength > 1e-4 {
        let tile_wrap = !use_triplanar && angle_rad.abs() < 1e-4;
        Some(heightfield_to_normal_map(
            &height_buf,
            res,
            bump_strength,
            tile_wrap,
        ))
    } else {
        None
    };

    Ok(PatternFillOutput {
        albedo: MeshTexture {
            width: res,
            height: res,
            rgba,
        },
        normal_map,
    })
}

#[inline]
fn rotate_uv(u: f32, v: f32, cos_a: f32, sin_a: f32) -> [f32; 2] {
    [u * cos_a - v * sin_a, u * sin_a + v * cos_a]
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn wrap_cell_id(id: i32, period: i32, periodic: bool) -> i32 {
    if periodic && period > 0 {
        id.rem_euclid(period)
    } else {
        id
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_pattern_sample(
    pattern: ProceduralPatternKind,
    uv: [f32; 2],
    rx: f32,
    ry: f32,
    mortar: f32,
    color_var: f32,
    grain_strength: f32,
    seed: u32,
    periodic: bool,
    c1: [f32; 3],
    c2: [f32; 3],
    cm: [f32; 3],
) -> ([f32; 3], f32) {
    let px = rx.round().max(1.0) as i32;
    let py = ry.round().max(1.0) as i32;
    let sx = if periodic { px as f32 } else { rx };
    let sy = if periodic { py as f32 } else { ry };

    match pattern {
        ProceduralPatternKind::Brick => {
            let gy = uv[1] * sy;
            let row = gy.floor() as i32;
            let row_wrapped = wrap_cell_id(row, py, periodic);
            let stagger = if row_wrapped.rem_euclid(2) == 1 {
                0.5
            } else {
                0.0
            };
            let gx = uv[0] * sx + stagger;
            let col = gx.floor() as i32;
            let col_wrapped = wrap_cell_id(col, px, periodic);

            let fx = gx - col as f32;
            let fy = gy - row as f32;
            let half_m = (mortar * 0.5).clamp(0.0, 0.22);
            let bevel = (half_m + 0.04).min(0.45);
            let dx = fx.min(1.0 - fx);
            let dy = fy.min(1.0 - fy);
            let mask_x = smoothstep(half_m, bevel, dx);
            let mask_y = smoothstep(half_m, bevel, dy);
            let brick_mask = mask_x * mask_y;

            let rnd = hash_u32_to_unit(col_wrapped, row_wrapped, seed);
            let tone = (hash_u32_to_unit(col_wrapped, row_wrapped, seed.wrapping_add(79)) - 0.5)
                * 0.24
                * color_var;
            let micro = (fbm_2d(uv[0] * sx * 3.0, uv[1] * sy * 3.0, 2, seed.wrapping_add(23))
                - 0.5)
                * grain_strength;

            let base = lerp_rgb(c1, c2, rnd * color_var);
            let brick_rgb = [
                (base[0] + tone + micro * 0.45).clamp(0.0, 1.0),
                (base[1] + tone + micro * 0.45).clamp(0.0, 1.0),
                (base[2] + tone + micro * 0.45).clamp(0.0, 1.0),
            ];
            let mortar_rgb = [
                (cm[0] + micro * 0.22).clamp(0.0, 1.0),
                (cm[1] + micro * 0.22).clamp(0.0, 1.0),
                (cm[2] + micro * 0.22).clamp(0.0, 1.0),
            ];
            let rgb = lerp_rgb(mortar_rgb, brick_rgb, brick_mask);
            let height = (0.14 + brick_mask * 0.78 + micro * 0.14).clamp(0.0, 1.0);
            (rgb, height)
        }
        ProceduralPatternKind::Shingles => {
            let gy = uv[1] * sy;
            let row = gy.floor() as i32;
            let row_wrapped = wrap_cell_id(row, py, periodic);
            let stagger = if row_wrapped.rem_euclid(2) == 1 {
                0.5
            } else {
                0.0
            };
            let gx = uv[0] * sx + stagger;
            let col = gx.floor() as i32;
            let col_wrapped = wrap_cell_id(col, px, periodic);

            let fx = gx - col as f32;
            let fy = gy - row as f32;
            // Scalloped lower lip curve + vertical side seams.
            let scallop = ((fx * PI).sin().max(0.0)) * 0.14;
            let bottom_dist = (1.0 - fy) + scallop;
            let side_dist = fx.min(1.0 - fx);
            let seam_w = (mortar * 0.65).clamp(0.0, 0.22);
            let side_mask = smoothstep(seam_w * 0.5, seam_w * 0.5 + 0.04, side_dist);
            let lip_mask = smoothstep(seam_w, seam_w + 0.06, bottom_dist);
            let shingle_mask = side_mask * lip_mask;

            // Sloped overlap ramp: higher at exposed lower edge, slightly darker/lower under upper row lip.
            let overlap_ramp = (0.35 + fy * 0.65).clamp(0.0, 1.0);
            let rnd = hash_u32_to_unit(col_wrapped, row_wrapped, seed);
            let tone = (hash_u32_to_unit(col_wrapped, row_wrapped, seed.wrapping_add(113)) - 0.5)
                * 0.22
                * color_var;
            let micro = (value_noise_2d(uv[0] * sx * 4.0, uv[1] * sy * 4.0, seed.wrapping_add(53))
                - 0.5)
                * grain_strength;

            let base = lerp_rgb(c1, c2, rnd * color_var);
            let shade = 0.78 + 0.28 * overlap_ramp;
            let tile_rgb = [
                (base[0] * shade + tone + micro * 0.35).clamp(0.0, 1.0),
                (base[1] * shade + tone + micro * 0.35).clamp(0.0, 1.0),
                (base[2] * shade + tone + micro * 0.35).clamp(0.0, 1.0),
            ];
            let rgb = lerp_rgb(cm, tile_rgb, shingle_mask);
            let height =
                (0.12 + shingle_mask * (0.30 + 0.58 * overlap_ramp) + micro * 0.12).clamp(0.0, 1.0);
            (rgb, height)
        }
        ProceduralPatternKind::Cobblestone => {
            let gx = uv[0] * sx;
            let gy = uv[1] * sy;
            let ix = gx.floor() as i32;
            let iy = gy.floor() as i32;
            let fx = gx - ix as f32;
            let fy = gy - iy as f32;

            let mut d1 = f32::INFINITY;
            let mut d2 = f32::INFINITY;
            let mut best_cell = (0i32, 0i32);

            for oy in -1..=1 {
                for ox in -1..=1 {
                    let cx = wrap_cell_id(ix + ox, px, periodic);
                    let cy = wrap_cell_id(iy + oy, py, periodic);
                    let jx = 0.16 + 0.68 * hash_u32_to_unit(cx, cy, seed);
                    let jy = 0.16 + 0.68 * hash_u32_to_unit(cx, cy, seed.wrapping_add(193));
                    let dx = ox as f32 + jx - fx;
                    let dy = oy as f32 + jy - fy;
                    let dist = (dx * dx + dy * dy).sqrt();
                    if dist < d1 {
                        d2 = d1;
                        d1 = dist;
                        best_cell = (cx, cy);
                    } else if dist < d2 {
                        d2 = dist;
                    }
                }
            }

            // Distance to closest Voronoi cell boundary (`edge_dist == 0` at seam).
            let edge_dist = (d2 - d1).max(0.0);
            let gap = (mortar * 1.15).clamp(0.0, 0.42);
            let stone_mask = smoothstep(gap, gap + 0.10, edge_dist);
            let dome = (1.0 - (d1 * 1.25).clamp(0.0, 1.0)).powf(0.65);

            let rnd = hash_u32_to_unit(best_cell.0, best_cell.1, seed.wrapping_add(41));
            let tone = (hash_u32_to_unit(best_cell.0, best_cell.1, seed.wrapping_add(271)) - 0.5)
                * 0.28
                * color_var;
            let micro = (fbm_2d(uv[0] * sx * 3.5, uv[1] * sy * 3.5, 3, seed.wrapping_add(67))
                - 0.5)
                * grain_strength;

            let base = lerp_rgb(c1, c2, rnd * color_var);
            let stone_rgb = [
                (base[0] * (0.86 + 0.18 * dome) + tone + micro * 0.42).clamp(0.0, 1.0),
                (base[1] * (0.86 + 0.18 * dome) + tone + micro * 0.42).clamp(0.0, 1.0),
                (base[2] * (0.86 + 0.18 * dome) + tone + micro * 0.42).clamp(0.0, 1.0),
            ];
            let rgb = lerp_rgb(cm, stone_rgb, stone_mask);
            let height = (0.10 + stone_mask * (0.45 + 0.43 * dome) + micro * 0.14).clamp(0.0, 1.0);
            (rgb, height)
        }
        ProceduralPatternKind::Stripes => {
            let gx = uv[0] * sx;
            let band = gx.floor() as i32;
            let band_wrapped = wrap_cell_id(band, px, periodic);
            let fx = gx - band as f32;
            let half_m = (mortar * 0.5).clamp(0.0, 0.22);
            let edge_d = fx.min(1.0 - fx);
            let stripe_mask = smoothstep(half_m, half_m + 0.03, edge_d);

            let is_alt = band_wrapped.rem_euclid(2) == 1;
            let base = if is_alt { c2 } else { c1 };
            let tone = (hash_u32_to_unit(band_wrapped, 0, seed.wrapping_add(157)) - 0.5)
                * 0.18
                * color_var;
            let micro = (value_noise_2d(uv[0] * sx * 4.0, uv[1] * sy * 2.0, seed.wrapping_add(89))
                - 0.5)
                * grain_strength;
            let band_rgb = [
                (base[0] + tone + micro * 0.35).clamp(0.0, 1.0),
                (base[1] + tone + micro * 0.35).clamp(0.0, 1.0),
                (base[2] + tone + micro * 0.35).clamp(0.0, 1.0),
            ];
            let rgb = lerp_rgb(cm, band_rgb, stripe_mask);
            let height = (0.18 + stripe_mask * 0.74 + micro * 0.10).clamp(0.0, 1.0);
            (rgb, height)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::nano::PrimitiveKind;
    use crate::mesh::ops::create_primitive;
    use crate::palette::PaletteIndex;

    fn channel_stddev(tex: &MeshTexture, ch: usize) -> f32 {
        let count = (tex.width as f32) * (tex.height as f32);
        let mean: f32 = tex
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| f32::from(px[ch]) / 255.0)
            .sum::<f32>()
            / count;
        let var: f32 = tex
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| {
                let d = f32::from(px[ch]) / 255.0 - mean;
                d * d
            })
            .sum::<f32>()
            / count;
        var.sqrt()
    }

    #[test]
    fn all_four_procedural_patterns_generate_distinct_albedo_and_auto_normals() {
        let mut previous = Vec::new();
        for kind in [
            ProceduralPatternKind::Brick,
            ProceduralPatternKind::Shingles,
            ProceduralPatternKind::Cobblestone,
            ProceduralPatternKind::Stripes,
        ] {
            assert_eq!(ProceduralPatternKind::parse(kind.as_str()), Some(kind));
            let mut params = PatternFillParams::from_primary(kind, Rgba8::rgb(176, 98, 72));
            params.secondary_color = Rgba8::rgb(122, 68, 52);
            params.mortar_color = Rgba8::rgb(48, 44, 42);
            params.resolution = 64;
            params.repeat_x = 4.0;
            params.repeat_y = 4.0;
            params.bump_strength = 1.5;

            let out = generate_pattern_texture(None, &params).unwrap();
            let out2 = generate_pattern_texture(None, &params).unwrap();
            assert_eq!(out, out2, "{kind:?} must be deterministic");
            assert_eq!(out.albedo.width, 64);
            assert_eq!(out.albedo.height, 64);
            assert!(
                channel_stddev(&out.albedo, 0) > 0.04,
                "{kind:?} must produce strong pattern contrast"
            );

            let nm = out
                .normal_map
                .as_ref()
                .expect("normal map generated when bump_strength > 0");
            assert_eq!(nm.width, 64);
            let sloped = nm
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| {
                    (i32::from(px[0]) - 128).abs() > 8 || (i32::from(px[1]) - 128).abs() > 8
                })
                .count();
            assert!(
                sloped > 64,
                "{kind:?} normal map should encode edge/grout slopes (got {sloped})"
            );
            for prev in &previous {
                assert_ne!(&out.albedo.rgba, prev, "{kind:?} must be distinct");
            }
            previous.push(out.albedo.rgba);
        }
    }

    #[test]
    fn pattern_fill_triplanar_bake_succeeds_and_rejects_non_finite() {
        let mat = PaletteIndex::new(3).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 2.0, mat);
        let mut params =
            PatternFillParams::from_primary(ProceduralPatternKind::Brick, Rgba8::rgb(160, 88, 66));
        params.resolution = 64;
        params.triplanar = true;
        params.repeat_x = 3.0;
        params.repeat_y = 3.0;
        let out = generate_pattern_texture(Some(&cube), &params).unwrap();
        assert!(out.normal_map.is_some());
        assert!(channel_stddev(&out.albedo, 0) > 0.03);

        params.repeat_x = f32::NAN;
        assert!(generate_pattern_texture(Some(&cube), &params).is_err());
    }
}
