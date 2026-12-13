use std::f32::consts::TAU;

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::palette::Rgba8;

use super::bake::{bake_mesh_maps, BakeMapKind, BakeParams};
use super::lowpoly::LowPolyMesh;
use super::texture::{MeshTexture, DEFAULT_MESH_TEX_SIZE, MAX_MESH_TEX_SIZE};

/// Procedural surface micro-noise type for `SmartMaterialParams` (`C3a`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmartMaterialNoiseKind {
    #[default]
    None,
    StoneGrain,
    Plaster,
    Wood,
    OrganicMuscle,
}

impl SmartMaterialNoiseKind {
    /// Parses a noise kind identifier case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "none" | "" => Some(Self::None),
            "stone_grain" | "stone" => Some(Self::StoneGrain),
            "plaster" | "stucco" => Some(Self::Plaster),
            "wood" | "wood_grain" => Some(Self::Wood),
            "organic_muscle" | "muscle" | "organic" => Some(Self::OrganicMuscle),
            _ => None,
        }
    }

    /// Canonical snake_case identifier matching the MCP JSON schema enum.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::StoneGrain => "stone_grain",
            Self::Plaster => "plaster",
            Self::Wood => "wood",
            Self::OrganicMuscle => "organic_muscle",
        }
    }
}

fn default_noise_scale() -> f32 {
    8.0
}

fn default_noise_strength() -> f32 {
    0.35
}

fn default_triplanar_sharpness() -> f32 {
    4.0
}

/// Parameters for procedural Smart Material texture generation
/// (base color + curvature-driven edge wear + AO/concavity cavity dirt + procedural surface noise,
/// auto-normal/bump map, and optional 3D triplanar projection).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmartMaterialParams {
    pub base_color: Rgba8,
    pub edge_wear_color: Rgba8,
    pub cavity_dirt_color: Rgba8,
    /// Blend strength of convex edge wear (`0.0..=1.0`).
    pub edge_strength: f32,
    /// Normalized curvature threshold above which edge wear begins (`0.5..=0.95`).
    pub edge_threshold: f32,
    /// Blend strength of AO/concave cavity dirt (`0.0..=1.0`).
    pub cavity_strength: f32,
    /// AO threshold below which cavity dirt accumulates (`0.05..=1.0`).
    pub cavity_threshold: f32,
    /// Multiplicative AO darkening factor baked into albedo (`0.0..=1.0`).
    pub ao_darken: f32,
    pub resolution: u32,
    pub samples: u32,
    pub dilation_px: u32,
    /// Procedural micro-surface noise kind (`C3a`).
    #[serde(default)]
    pub noise_kind: SmartMaterialNoiseKind,
    /// Spatial frequency of procedural noise (`0.25..=128.0`, default `8.0`, `C3a`).
    #[serde(default = "default_noise_scale")]
    pub noise_scale: f32,
    /// Albedo variation strength for procedural noise (`0.0..=1.0`, default `0.35`, `C3a`).
    #[serde(default = "default_noise_strength")]
    pub noise_strength: f32,
    /// Auto-normal/bump intensity (`0.0..=4.0`; `0.0` skips normal map generation, `C3a`).
    #[serde(default)]
    pub bump_strength: f32,
    /// When `true`, projects procedural noise in 3D mesh-local triplanar space to avoid UV stretching (`C3a`).
    #[serde(default)]
    pub triplanar: bool,
    /// Triplanar axis blend sharpness exponent (`1.0..=16.0`, default `4.0`, `C3a`).
    #[serde(default = "default_triplanar_sharpness")]
    pub triplanar_sharpness: f32,
    /// Deterministic procedural seed (`C3a`).
    #[serde(default)]
    pub seed: u32,
    /// Micro-roughness variation strength (`0.0..=0.5`, default `0.0`, `C3a`).
    #[serde(default)]
    pub roughness_variation: f32,
    /// Optional Polycount Guard triangle cap override (`D2c`).
    #[serde(default)]
    pub max_triangles: Option<usize>,
}

impl SmartMaterialParams {
    /// Builds default smart-material parameters derived from `base_color`
    /// (auto-lightened edge wear, auto-darkened cavity dirt).
    pub fn from_base(base_color: Rgba8) -> Self {
        let edge_wear_color = Rgba8::rgba(
            base_color.r.saturating_add(55),
            base_color.g.saturating_add(55),
            base_color.b.saturating_add(55),
            base_color.a,
        );
        let cavity_dirt_color = Rgba8::rgba(
            (f32::from(base_color.r) * 0.35).round() as u8,
            (f32::from(base_color.g) * 0.32).round() as u8,
            (f32::from(base_color.b) * 0.28).round() as u8,
            base_color.a,
        );
        Self {
            base_color,
            edge_wear_color,
            cavity_dirt_color,
            edge_strength: 0.65,
            edge_threshold: 0.58,
            cavity_strength: 0.6,
            cavity_threshold: 0.85,
            ao_darken: 0.25,
            resolution: DEFAULT_MESH_TEX_SIZE,
            samples: 16,
            dilation_px: 4,
            noise_kind: SmartMaterialNoiseKind::None,
            noise_scale: default_noise_scale(),
            noise_strength: default_noise_strength(),
            bump_strength: 0.0,
            triplanar: false,
            triplanar_sharpness: default_triplanar_sharpness(),
            seed: 0,
            roughness_variation: 0.0,
            max_triangles: None,
        }
    }
}

/// Output of `generate_smart_material_texture`.
#[derive(Debug, Clone, PartialEq)]
pub struct SmartMaterialOutput {
    pub albedo: MeshTexture,
    pub ao_map: Option<MeshTexture>,
    /// Auto-generated tangent-space normal/bump map when `bump_strength > 0.0` (`C3a`).
    pub normal_map: Option<MeshTexture>,
    /// Auto-generated per-texel roughness map when `roughness_variation > 0.0` (`AR4.1`, glTF ORM green channel).
    pub roughness_map: Option<MeshTexture>,
    /// Deterministic micro-roughness offset suggestion (`-0.25..=0.25`) derived from surface noise (`C3a`).
    pub suggested_roughness_offset: f32,
    pub covered_texels: usize,
}

/// Deterministically generates a Smart Material RGBA texture (plus AO and optional auto-normal map)
/// by combining `base_color`, curvature-driven edge wear, AO/concavity cavity dirt, and optional
/// 2D/3D triplanar procedural surface noise (`stone_grain`, `plaster`, `wood`, `organic_muscle`).
pub fn generate_smart_material_texture(
    mesh: &LowPolyMesh,
    params: &SmartMaterialParams,
) -> Result<SmartMaterialOutput, CoreError> {
    let res = params.resolution.clamp(16, MAX_MESH_TEX_SIZE);
    let dilation_px = params.dilation_px.clamp(0, 16);
    let bake_params = BakeParams {
        resolution: res,
        samples: params.samples.clamp(4, 64),
        max_distance: 0.0,
        bias: 1e-3,
        dilation_px,
        maps: vec![BakeMapKind::Ao, BakeMapKind::Curvature],
        max_triangles: params.max_triangles,
    };
    let baked = bake_mesh_maps(mesh, &bake_params)?;
    let mut ao_tex = baked.ao.ok_or(CoreError::OutOfBounds)?;
    let curv_tex = baked.curvature.as_ref().ok_or(CoreError::OutOfBounds)?;

    let w = ao_tex.width;
    let h = ao_tex.height;
    let pixel_count = (w as usize).saturating_mul(h as usize);
    let mut rgba = Vec::with_capacity(pixel_count * 4);

    let base = to_rgb_f32(params.base_color);
    let edge = to_rgb_f32(params.edge_wear_color);
    let dirt = to_rgb_f32(params.cavity_dirt_color);

    let finite_clamp = |v: f32, min: f32, max: f32, fallback: f32| -> f32 {
        if v.is_finite() {
            v.clamp(min, max)
        } else {
            fallback
        }
    };
    let edge_strength = finite_clamp(params.edge_strength, 0.0, 1.0, 0.65);
    let edge_threshold = finite_clamp(params.edge_threshold, 0.5, 0.95, 0.58);
    let edge_denom = (1.0 - edge_threshold).max(1e-4);

    let cavity_strength = finite_clamp(params.cavity_strength, 0.0, 1.0, 0.6);
    let cavity_threshold = finite_clamp(params.cavity_threshold, 0.05, 1.0, 0.85);
    let ao_darken = finite_clamp(params.ao_darken, 0.0, 1.0, 0.25);
    let noise_scale = finite_clamp(params.noise_scale, 0.25, 128.0, 8.0);
    let noise_strength = finite_clamp(params.noise_strength, 0.0, 1.0, 0.35);
    let bump_strength = finite_clamp(params.bump_strength, 0.0, 4.0, 0.0);
    let tri_sharpness = finite_clamp(params.triplanar_sharpness, 1.0, 16.0, 4.0);
    let roughness_var = finite_clamp(params.roughness_variation, 0.0, 0.5, 0.0);

    let use_noise = params.noise_kind != SmartMaterialNoiseKind::None;
    let want_bump = bump_strength > 1e-4;
    let want_roughness_map = roughness_var > 1e-4;

    // Evaluate optional procedural surface noise & heightfield (either triplanar 3D or UV 2D).
    let (height_field, noise_rgb_shift, covered_mask) =
        if use_noise || want_bump || want_roughness_map {
            let (covered, pos_buf, norm_buf) = rasterize_mesh_pos_normal(mesh, w);
            let mut heights = vec![0.5f32; pixel_count];
            let mut shifts = vec![[0.0f32; 3]; pixel_count];
            let wf = w as f32;
            let hf = h as f32;
            for py in 0..h {
                let tv = (py as f32 + 0.5) / hf;
                for px in 0..w {
                    let idx = (py as usize) * (w as usize) + (px as usize);
                    if params.triplanar && !covered[idx] {
                        continue;
                    }
                    let (h_val, rgb_shift) = if use_noise {
                        if params.triplanar {
                            eval_triplanar_noise(
                                params.noise_kind,
                                pos_buf[idx],
                                norm_buf[idx],
                                noise_scale,
                                tri_sharpness,
                                params.seed,
                            )
                        } else {
                            eval_smart_noise_2d(
                                params.noise_kind,
                                [((px as f32 + 0.5) / wf) * noise_scale, tv * noise_scale],
                                params.seed,
                            )
                        }
                    } else {
                        (0.5, [0.0, 0.0, 0.0])
                    };
                    heights[idx] = h_val;
                    shifts[idx] = rgb_shift;
                }
            }
            if params.triplanar && dilation_px > 0 {
                dilate_f32_field(&mut heights, &covered, w, dilation_px);
                dilate_rgb_f32_field(&mut shifts, &covered, w, dilation_px);
            }
            (Some(heights), Some(shifts), Some(covered))
        } else {
            (None, None, None)
        };

    let mut composite_heights = want_bump.then(|| vec![0.5f32; pixel_count]);
    let base_roughness = finite_clamp(mesh.material.roughness, 0.05, 1.0, 0.85);
    let mut roughness_field = want_roughness_map.then(|| vec![base_roughness; pixel_count]);
    let mut height_dev_accum = 0.0f64;
    let mut height_dev_count = 0u64;

    for i in 0..pixel_count {
        let ao = f32::from(ao_tex.rgba[i * 4]) / 255.0;
        let curv = f32::from(curv_tex.rgba[i * 4]) / 255.0;

        let mut rgb = base;

        // Apply procedural surface noise modulation before wear/cavity blending so macro features read clearly.
        let mut micro_h = 0.5f32;
        if let (Some(hf), Some(sf)) = (height_field.as_ref(), noise_rgb_shift.as_ref()) {
            micro_h = hf[i];
            let s = sf[i];
            if use_noise && noise_strength > 1e-4 {
                rgb[0] = (rgb[0] + s[0] * noise_strength).clamp(0.0, 1.0);
                rgb[1] = (rgb[1] + s[1] * noise_strength).clamp(0.0, 1.0);
                rgb[2] = (rgb[2] + s[2] * noise_strength).clamp(0.0, 1.0);
                // Micro-cavity AO break-up in pitted crevices.
                let micro_pit = ((0.5 - micro_h).max(0.0) * 2.0) * (noise_strength * 0.25);
                let mod_ao = (ao * (1.0 - micro_pit)).clamp(0.0, 1.0);
                let v = float_to_u8(mod_ao);
                ao_tex.rgba[i * 4] = v;
                ao_tex.rgba[i * 4 + 1] = v;
                ao_tex.rgba[i * 4 + 2] = v;
            }
            if covered_mask.as_ref().is_none_or(|c| c[i]) {
                height_dev_accum += f64::from((micro_h - 0.5).abs());
                height_dev_count += 1;
            }
        }

        // Cavity dirt from low AO + concave curvature (< 0.45).
        let ao_dirt = ((cavity_threshold - ao) / cavity_threshold).clamp(0.0, 1.0);
        let concave_dirt = ((0.45 - curv) / 0.45).clamp(0.0, 1.0) * 0.5;
        let dirt_mask = ((ao_dirt + concave_dirt) * cavity_strength).clamp(0.0, 1.0);
        rgb = lerp_rgb(rgb, dirt, dirt_mask);

        // Convex edge wear from curvature > edge_threshold.
        let edge_mask = (((curv - edge_threshold) / edge_denom).clamp(0.0, 1.0) * edge_strength)
            .clamp(0.0, 1.0);
        rgb = lerp_rgb(rgb, edge, edge_mask);

        // Subtle multiplicative AO darkening.
        let ao_mul = 1.0 - ao_darken * (1.0 - ao);
        rgba.push(float_to_u8(rgb[0] * ao_mul));
        rgba.push(float_to_u8(rgb[1] * ao_mul));
        rgba.push(float_to_u8(rgb[2] * ao_mul));
        rgba.push(params.base_color.a);

        if let Some(ch) = composite_heights.as_mut() {
            // Combine procedural height with subtle cavity recess & edge wear bevel relief.
            let combined = (micro_h - dirt_mask * 0.14 + edge_mask * 0.08).clamp(0.0, 1.0);
            ch[i] = combined;
        }
        if let Some(rf) = roughness_field.as_mut() {
            // Per-texel micro-roughness map (`AR4.1`): micro-height variation + rougher cavity dirt
            // + slightly polished convex edge wear.
            let delta = (micro_h - 0.5) * roughness_var * 2.0 + dirt_mask * (roughness_var * 0.4)
                - edge_mask * (roughness_var * 0.35);
            rf[i] = (base_roughness + delta).clamp(0.05, 1.0);
        }
    }

    let normal_map = composite_heights.map(|mut ch| {
        if let Some(covered) = covered_mask.as_ref() {
            if dilation_px > 0 {
                dilate_f32_field(&mut ch, covered, w, dilation_px);
            }
        }
        heightfield_to_normal_map(&ch, w, bump_strength, false)
    });

    let roughness_map = roughness_field.map(|mut rf| {
        if let Some(covered) = covered_mask.as_ref() {
            if dilation_px > 0 {
                dilate_f32_field(&mut rf, covered, w, dilation_px);
            }
        }
        let mut r_rgba = Vec::with_capacity(pixel_count * 4);
        for v in rf {
            let b = float_to_u8(v);
            r_rgba.extend_from_slice(&[b, b, b, 255]);
        }
        MeshTexture {
            width: w,
            height: h,
            rgba: r_rgba,
        }
    });

    let suggested_roughness_offset = if roughness_var > 1e-4 && height_dev_count > 0 {
        let mean_dev = (height_dev_accum / height_dev_count as f64) as f32;
        ((mean_dev - 0.12) * roughness_var * 1.5).clamp(-0.25, 0.25)
    } else {
        0.0
    };

    Ok(SmartMaterialOutput {
        albedo: MeshTexture {
            width: w,
            height: h,
            rgba,
        },
        ao_map: Some(ao_tex),
        normal_map,
        roughness_map,
        suggested_roughness_offset,
        covered_texels: baked.covered_texels,
    })
}

/// Evaluates deterministic 2D procedural surface noise returning `(height in 0..=1, rgb_shift in -0.5..=0.5)`.
fn eval_smart_noise_2d(kind: SmartMaterialNoiseKind, uv: [f32; 2], seed: u32) -> (f32, [f32; 3]) {
    let (u, v) = (uv[0], uv[1]);
    match kind {
        SmartMaterialNoiseKind::None => (0.5, [0.0, 0.0, 0.0]),
        SmartMaterialNoiseKind::StoneGrain => {
            let macro_n = fbm_2d(u, v, 4, seed);
            let grit = value_noise_2d(u * 4.5, v * 4.5, seed.wrapping_add(131));
            let pit_raw = value_noise_2d(u * 2.2 + 7.3, v * 2.2 - 4.1, seed.wrapping_add(577));
            let pit = if pit_raw < 0.22 {
                (0.22 - pit_raw) / 0.22
            } else {
                0.0
            };
            let height = (macro_n * 0.62 + grit * 0.38 - pit * 0.35).clamp(0.0, 1.0);
            let tone = (height - 0.5) * 0.72;
            let mineral = (value_noise_2d(u * 3.1, v * 3.1, seed.wrapping_add(991)) - 0.5) * 0.16;
            (height, [tone + mineral * 0.5, tone, tone - mineral * 0.45])
        }
        SmartMaterialNoiseKind::Plaster => {
            let warp_x = (fbm_2d(u * 0.65, v * 0.65, 2, seed.wrapping_add(19)) - 0.5) * 1.4;
            let warp_y =
                (fbm_2d(u * 0.65 + 5.1, v * 0.65 + 2.7, 2, seed.wrapping_add(47)) - 0.5) * 1.4;
            let trowel = fbm_2d(u * 0.8 + warp_x, v * 0.8 + warp_y, 3, seed.wrapping_add(83));
            let chalk = value_noise_2d(u * 5.0, v * 5.0, seed.wrapping_add(211));
            let height = (0.28 + trowel * 0.52 + chalk * 0.20).clamp(0.0, 1.0);
            let delta = (height - 0.52) * 0.48;
            // Slight warm stucco lift on raised trowel ridges.
            (height, [delta * 1.06, delta * 1.0, delta * 0.90])
        }
        SmartMaterialNoiseKind::Wood => {
            let stretch_u = u * 1.15;
            let stretch_v = v * 0.22;
            let warp =
                (fbm_2d(stretch_u * 0.7, stretch_v * 1.4, 3, seed.wrapping_add(31)) - 0.5) * 2.2;
            let ring_phase = (stretch_u * 2.4 + warp) * TAU;
            let rings = ring_phase.sin() * 0.5 + 0.5;
            let sharp_rings = rings.powf(0.65);
            let fibers = value_noise_2d(u * 9.0, v * 1.3, seed.wrapping_add(409));
            let height = (sharp_rings * 0.72 + fibers * 0.28).clamp(0.0, 1.0);
            let delta = (height - 0.5) * 0.68;
            // Warm timber contrast: darker walnut grooves, warmer amber ridges.
            (height, [delta * 1.12, delta * 0.92, delta * 0.65])
        }
        SmartMaterialNoiseKind::OrganicMuscle => {
            let flow_warp = (fbm_2d(u * 0.85, v * 0.45, 3, seed.wrapping_add(73)) - 0.5) * 1.85;
            let bundle = ((u * 2.8 + flow_warp) * TAU).sin() * 0.5 + 0.5;
            let striation = ((u * 8.5 + flow_warp * 1.6) * TAU).sin() * 0.5 + 0.5;
            let tendon = fbm_2d(u * 0.5, v * 1.6, 3, seed.wrapping_add(313));
            let height = (bundle * 0.55 + striation * 0.30 + tendon * 0.15).clamp(0.0, 1.0);
            let delta = (height - 0.5) * 0.66;
            // Deep fibrous red-ochre troughs, lighter sinew/fascia highlights.
            let fascia = ((tendon - 0.62).max(0.0) * 1.4).clamp(0.0, 0.35);
            (
                height,
                [
                    delta * 1.05 + fascia * 0.55,
                    delta * 0.72 + fascia * 0.48,
                    delta * 0.68 + fascia * 0.42,
                ],
            )
        }
    }
}

/// Evaluates `eval_smart_noise_2d` via 3D triplanar projection using mesh-local position and normal.
fn eval_triplanar_noise(
    kind: SmartMaterialNoiseKind,
    pos: Vec3,
    normal: Vec3,
    scale: f32,
    sharpness: f32,
    seed: u32,
) -> (f32, [f32; 3]) {
    let w = triplanar_weights(normal, sharpness);
    let (hx, sx) = eval_smart_noise_2d(kind, [pos.z * scale, pos.y * scale], seed);
    let (hy, sy) = eval_smart_noise_2d(kind, [pos.x * scale, pos.z * scale], seed.wrapping_add(17));
    let (hz, sz) = eval_smart_noise_2d(kind, [pos.x * scale, pos.y * scale], seed.wrapping_add(37));
    let height = (hx * w.x + hy * w.y + hz * w.z).clamp(0.0, 1.0);
    let shift = [
        sx[0] * w.x + sy[0] * w.y + sz[0] * w.z,
        sx[1] * w.x + sy[1] * w.y + sz[1] * w.z,
        sx[2] * w.x + sy[2] * w.y + sz[2] * w.z,
    ];
    (height, shift)
}

/// Computes normalized triplanar blend weights from a 3D surface normal and sharpness exponent.
pub(super) fn triplanar_weights(normal: Vec3, sharpness: f32) -> Vec3 {
    let n = normal.abs();
    let exp = sharpness.clamp(1.0, 16.0);
    let wx = n.x.max(1e-4).powf(exp);
    let wy = n.y.max(1e-4).powf(exp);
    let wz = n.z.max(1e-4).powf(exp);
    let sum = (wx + wy + wz).max(1e-6);
    Vec3::new(wx / sum, wy / sum, wz / sum)
}

/// Deterministic integer hash in `[0.0, 1.0]`.
#[inline]
pub(super) fn hash_u32_to_unit(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x27d4_eb2d)
        ^ (y as u32).wrapping_mul(0x1656_67b1)
        ^ seed.wrapping_mul(0x9e37_79b9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    (h & 0x00ff_ffff) as f32 / 16_777_215.0
}

/// Deterministic bilinear smoothstep 2D value noise in `[0.0, 1.0]`.
pub(super) fn value_noise_2d(x: f32, y: f32, seed: u32) -> f32 {
    let xi = x.floor() as i32;
    let yi = y.floor() as i32;
    let fx = x - xi as f32;
    let fy = y - yi as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let n00 = hash_u32_to_unit(xi, yi, seed);
    let n10 = hash_u32_to_unit(xi + 1, yi, seed);
    let n01 = hash_u32_to_unit(xi, yi + 1, seed);
    let n11 = hash_u32_to_unit(xi + 1, yi + 1, seed);
    let nx0 = n00 + (n10 - n00) * ux;
    let nx1 = n01 + (n11 - n01) * ux;
    nx0 + (nx1 - nx0) * uy
}

/// Deterministic multi-octave 2D fractal Brownian motion in `[0.0, 1.0]`.
pub(super) fn fbm_2d(x: f32, y: f32, octaves: u32, seed: u32) -> f32 {
    let mut total = 0.0f32;
    let mut amp = 0.5f32;
    let mut freq = 1.0f32;
    let mut norm = 0.0f32;
    for oct in 0..octaves.clamp(1, 6) {
        total += value_noise_2d(x * freq, y * freq, seed.wrapping_add(oct.wrapping_mul(97))) * amp;
        norm += amp;
        amp *= 0.5;
        freq *= 2.03;
    }
    if norm > 1e-6 {
        total / norm
    } else {
        0.5
    }
}

/// Rasterizes mesh-local positions and normals into UV space (`res × res`) with automatic `[0, 1]` UV clamping.
pub(super) fn rasterize_mesh_pos_normal(
    mesh: &LowPolyMesh,
    res: u32,
) -> (Vec<bool>, Vec<Vec3>, Vec<Vec3>) {
    let pixel_count = (res as usize).saturating_mul(res as usize);
    let mut covered = vec![false; pixel_count];
    let mut pos_buf = vec![Vec3::ZERO; pixel_count];
    let mut norm_buf = vec![Vec3::Y; pixel_count];

    let tri_mesh = mesh.to_triangulated_flat();
    let tri_count = tri_mesh.indices.len() / 3;
    let res_f = res as f32;
    let max_coord = (res - 1) as i32;

    for t in 0..tri_count {
        let i0 = tri_mesh.indices[t * 3] as usize;
        let i1 = tri_mesh.indices[t * 3 + 1] as usize;
        let i2 = tri_mesh.indices[t * 3 + 2] as usize;
        let v0 = tri_mesh.vertices[i0];
        let v1 = tri_mesh.vertices[i1];
        let v2 = tri_mesh.vertices[i2];

        let uv0_raw = Vec2::from_array(v0.uv);
        let uv1_raw = Vec2::from_array(v1.uv);
        let uv2_raw = Vec2::from_array(v2.uv);
        if !uv0_raw.is_finite() || !uv1_raw.is_finite() || !uv2_raw.is_finite() {
            continue;
        }
        let uv0 = uv0_raw.clamp(Vec2::ZERO, Vec2::ONE);
        let uv1 = uv1_raw.clamp(Vec2::ZERO, Vec2::ONE);
        let uv2 = uv2_raw.clamp(Vec2::ZERO, Vec2::ONE);

        let area = edge_fn_2d(uv0, uv1, uv2);
        if !area.is_finite() || area.abs() < 1e-10 {
            continue;
        }
        let inv_area = 1.0 / area;

        let min_px = ((uv0.x.min(uv1.x).min(uv2.x) * res_f).floor() as i32).clamp(0, max_coord);
        let max_px = ((uv0.x.max(uv1.x).max(uv2.x) * res_f).ceil() as i32).clamp(0, max_coord);
        let min_py = ((uv0.y.min(uv1.y).min(uv2.y) * res_f).floor() as i32).clamp(0, max_coord);
        let max_py = ((uv0.y.max(uv1.y).max(uv2.y) * res_f).ceil() as i32).clamp(0, max_coord);

        let p0 = Vec3::from_array(v0.position);
        let p1 = Vec3::from_array(v1.position);
        let p2 = Vec3::from_array(v2.position);
        let geo_n = (p1 - p0).cross(p2 - p0).normalize_or_zero();
        let n0 = Vec3::from_array(v0.normal);
        let n1 = Vec3::from_array(v1.normal);
        let n2 = Vec3::from_array(v2.normal);

        for py in min_py..=max_py {
            let tv = (py as f32 + 0.5) / res_f;
            for px in min_px..=max_px {
                let tu = (px as f32 + 0.5) / res_f;
                let p_uv = Vec2::new(tu, tv);
                let w0 = edge_fn_2d(uv1, uv2, p_uv) * inv_area;
                let w1 = edge_fn_2d(uv2, uv0, p_uv) * inv_area;
                let w2 = 1.0 - w0 - w1;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let idx = (py as usize) * (res as usize) + (px as usize);
                covered[idx] = true;
                pos_buf[idx] = p0 * w0 + p1 * w1 + p2 * w2;
                let sn = (n0 * w0 + n1 * w1 + n2 * w2).normalize_or_zero();
                norm_buf[idx] = if sn.length_squared() > 1e-6 {
                    sn
                } else if geo_n.length_squared() > 1e-6 {
                    geo_n
                } else {
                    Vec3::Y
                };
            }
        }
    }

    (covered, pos_buf, norm_buf)
}

/// Converts a scalar heightfield (`res × res`, values `0.0..=1.0`) into a tangent-space RGBA8 normal map
/// via a 3×3 Sobel derivative kernel. Set `tile_wrap = true` for seamless tileable textures.
pub(super) fn heightfield_to_normal_map(
    height: &[f32],
    res: u32,
    bump_strength: f32,
    tile_wrap: bool,
) -> MeshTexture {
    let w = res as usize;
    let wi = res as i32;
    let strength = bump_strength.clamp(0.0, 4.0) * 2.0;
    let mut rgba = Vec::with_capacity(w.saturating_mul(w).saturating_mul(4));

    let sample = |x: i32, y: i32| -> f32 {
        let sx = if tile_wrap {
            x.rem_euclid(wi) as usize
        } else {
            x.clamp(0, wi - 1) as usize
        };
        let sy = if tile_wrap {
            y.rem_euclid(wi) as usize
        } else {
            y.clamp(0, wi - 1) as usize
        };
        height[sy * w + sx]
    };

    for y in 0..wi {
        for x in 0..wi {
            let tl = sample(x - 1, y - 1);
            let t = sample(x, y - 1);
            let tr = sample(x + 1, y - 1);
            let l = sample(x - 1, y);
            let r = sample(x + 1, y);
            let bl = sample(x - 1, y + 1);
            let b = sample(x, y + 1);
            let br = sample(x + 1, y + 1);

            let dx = ((tr + 2.0 * r + br) - (tl + 2.0 * l + bl)) * 0.25 * strength;
            let dy = ((bl + 2.0 * b + br) - (tl + 2.0 * t + tr)) * 0.25 * strength;
            let n = Vec3::new(-dx, -dy, 1.0).normalize_or_zero();
            let unit = if n.length_squared() > 1e-6 {
                n
            } else {
                Vec3::Z
            };
            rgba.push(float_to_u8(unit.x * 0.5 + 0.5));
            rgba.push(float_to_u8(unit.y * 0.5 + 0.5));
            rgba.push(float_to_u8(unit.z * 0.5 + 0.5));
            rgba.push(255);
        }
    }

    MeshTexture {
        width: res,
        height: res,
        rgba,
    }
}

const DILATE_OFFSETS: [(i32, i32); 8] = [
    (-1, 0),
    (1, 0),
    (0, -1),
    (0, 1),
    (-1, -1),
    (1, -1),
    (-1, 1),
    (1, 1),
];

/// Multi-source BFS frontier dilation for a scalar heightfield around covered UV islands.
pub(super) fn dilate_f32_field(buf: &mut [f32], covered: &[bool], res: u32, iterations: u32) {
    if iterations == 0 || res == 0 {
        return;
    }
    let w = res as usize;
    let size = res as i32;
    let mut mask = covered.to_vec();
    let mut queued = covered.to_vec();
    let mut frontier = Vec::new();
    for y in 0..w {
        for x in 0..w {
            let idx = y * w + x;
            if !covered[idx] {
                continue;
            }
            for (dx, dy) in DILATE_OFFSETS {
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx >= 0 && nx < size && ny >= 0 && ny < size {
                    let nidx = (ny as usize) * w + (nx as usize);
                    if !queued[nidx] {
                        queued[nidx] = true;
                        frontier.push(nidx);
                    }
                }
            }
        }
    }
    let mut next_frontier = Vec::new();
    let mut updates: Vec<(usize, f32)> = Vec::new();
    for _ in 0..iterations {
        if frontier.is_empty() {
            break;
        }
        updates.clear();
        next_frontier.clear();
        for &idx in &frontier {
            let x = (idx % w) as i32;
            let y = (idx / w) as i32;
            let mut sum = 0.0f32;
            let mut count = 0u32;
            for (dx, dy) in DILATE_OFFSETS {
                let nx = x + dx;
                let ny = y + dy;
                if nx >= 0 && nx < size && ny >= 0 && ny < size {
                    let nidx = (ny as usize) * w + (nx as usize);
                    if mask[nidx] {
                        sum += buf[nidx];
                        count += 1;
                    } else if !queued[nidx] {
                        queued[nidx] = true;
                        next_frontier.push(nidx);
                    }
                }
            }
            if count > 0 {
                updates.push((idx, sum / count as f32));
            }
        }
        for &(idx, val) in &updates {
            buf[idx] = val;
            mask[idx] = true;
        }
        std::mem::swap(&mut frontier, &mut next_frontier);
    }
}

/// Multi-source BFS frontier dilation for an RGB `[f32; 3]` field around covered UV islands.
pub(super) fn dilate_rgb_f32_field(
    buf: &mut [[f32; 3]],
    covered: &[bool],
    res: u32,
    iterations: u32,
) {
    if iterations == 0 || res == 0 {
        return;
    }
    let w = res as usize;
    let size = res as i32;
    let mut mask = covered.to_vec();
    let mut queued = covered.to_vec();
    let mut frontier = Vec::new();
    for y in 0..w {
        for x in 0..w {
            let idx = y * w + x;
            if !covered[idx] {
                continue;
            }
            for (dx, dy) in DILATE_OFFSETS {
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx >= 0 && nx < size && ny >= 0 && ny < size {
                    let nidx = (ny as usize) * w + (nx as usize);
                    if !queued[nidx] {
                        queued[nidx] = true;
                        frontier.push(nidx);
                    }
                }
            }
        }
    }
    let mut next_frontier = Vec::new();
    let mut updates: Vec<(usize, [f32; 3])> = Vec::new();
    for _ in 0..iterations {
        if frontier.is_empty() {
            break;
        }
        updates.clear();
        next_frontier.clear();
        for &idx in &frontier {
            let x = (idx % w) as i32;
            let y = (idx / w) as i32;
            let mut sum = [0.0f32; 3];
            let mut count = 0u32;
            for (dx, dy) in DILATE_OFFSETS {
                let nx = x + dx;
                let ny = y + dy;
                if nx >= 0 && nx < size && ny >= 0 && ny < size {
                    let nidx = (ny as usize) * w + (nx as usize);
                    if mask[nidx] {
                        sum[0] += buf[nidx][0];
                        sum[1] += buf[nidx][1];
                        sum[2] += buf[nidx][2];
                        count += 1;
                    } else if !queued[nidx] {
                        queued[nidx] = true;
                        next_frontier.push(nidx);
                    }
                }
            }
            if count > 0 {
                let inv = 1.0 / count as f32;
                updates.push((idx, [sum[0] * inv, sum[1] * inv, sum[2] * inv]));
            }
        }
        for &(idx, val) in &updates {
            buf[idx] = val;
            mask[idx] = true;
        }
        std::mem::swap(&mut frontier, &mut next_frontier);
    }
}

fn edge_fn_2d(a: Vec2, b: Vec2, c: Vec2) -> f32 {
    (c.x - a.x) * (b.y - a.y) - (c.y - a.y) * (b.x - a.x)
}

pub(super) fn to_rgb_f32(c: Rgba8) -> [f32; 3] {
    [
        f32::from(c.r) / 255.0,
        f32::from(c.g) / 255.0,
        f32::from(c.b) / 255.0,
    ]
}

pub(super) fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

pub(super) fn float_to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::mesh::face::Face;
    use crate::mesh::nano::PrimitiveKind;
    use crate::mesh::ops::create_primitive;
    use crate::palette::PaletteIndex;

    fn avg_channel(tex: &MeshTexture, ch: usize) -> f32 {
        let sum: u64 = tex
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| u64::from(px[ch]))
            .sum();
        sum as f32 / (tex.width as f32 * tex.height as f32 * 255.0)
    }

    fn channel_stddev(tex: &MeshTexture, ch: usize) -> f32 {
        let mean = avg_channel(tex, ch);
        let var: f32 = tex
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| {
                let v = f32::from(px[ch]) / 255.0 - mean;
                v * v
            })
            .sum::<f32>()
            / (tex.width as f32 * tex.height as f32);
        var.sqrt()
    }

    #[test]
    fn smart_material_deterministic_and_valid_dimensions() {
        let mat = PaletteIndex::new(3).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        let mut params = SmartMaterialParams::from_base(Rgba8::rgb(120, 110, 100));
        params.resolution = 32;
        params.samples = 8;
        let a = generate_smart_material_texture(&cube, &params).unwrap();
        let b = generate_smart_material_texture(&cube, &params).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.albedo.width, 32);
        assert_eq!(a.albedo.height, 32);
        assert!(a.ao_map.is_some());
        assert!(a.normal_map.is_none());
        assert!(a.covered_texels > 0);
    }

    #[test]
    fn smart_material_applies_edge_wear_on_convex_ridge() {
        let mat = PaletteIndex::new(3).unwrap();
        let plane = create_primitive(PrimitiveKind::Plane, 2.0, mat);
        let mut ridge = LowPolyMesh::new();
        ridge.vertices = vec![
            Vec3::new(-1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, -1.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(-1.0, 1.0, 0.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(-1.0, 0.0, 1.0),
        ];
        ridge.faces = vec![
            Face::new(vec![0, 3, 2, 1], mat),
            Face::new(vec![3, 5, 4, 2], mat),
        ];
        let params = SmartMaterialParams {
            base_color: Rgba8::rgb(40, 40, 40),
            edge_wear_color: Rgba8::rgb(255, 255, 255),
            cavity_dirt_color: Rgba8::rgb(0, 0, 0),
            edge_strength: 1.0,
            edge_threshold: 0.55,
            cavity_strength: 0.0,
            cavity_threshold: 0.85,
            ao_darken: 0.0,
            resolution: 32,
            samples: 8,
            dilation_px: 0,
            ..SmartMaterialParams::from_base(Rgba8::rgb(40, 40, 40))
        };
        let plane_out = generate_smart_material_texture(&plane, &params).unwrap();
        let ridge_out = generate_smart_material_texture(&ridge, &params).unwrap();
        let plane_r = avg_channel(&plane_out.albedo, 0);
        let ridge_r = avg_channel(&ridge_out.albedo, 0);
        assert!(
            ridge_r > plane_r + 0.02,
            "expected convex ridge ({ridge_r:.3}) brighter from edge wear than flat plane ({plane_r:.3})"
        );
    }

    #[test]
    fn smart_material_applies_cavity_dirt_in_concave_corner() {
        let mat = PaletteIndex::new(3).unwrap();
        let plane = create_primitive(PrimitiveKind::Plane, 2.0, mat);
        let mut l_corner = LowPolyMesh::new();
        l_corner.vertices = vec![
            Vec3::new(-1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(-1.0, 0.0, 1.0),
            Vec3::new(-1.0, 2.0, 1.0),
            Vec3::new(1.0, 2.0, 1.0),
        ];
        l_corner.faces = vec![
            Face::new(vec![0, 3, 2, 1], mat),
            Face::new(vec![3, 4, 5, 2], mat),
        ];
        let params = SmartMaterialParams {
            base_color: Rgba8::rgb(220, 220, 220),
            edge_wear_color: Rgba8::rgb(255, 255, 255),
            cavity_dirt_color: Rgba8::rgb(20, 15, 10),
            edge_strength: 0.0,
            edge_threshold: 0.6,
            cavity_strength: 1.0,
            cavity_threshold: 0.9,
            ao_darken: 0.2,
            resolution: 32,
            samples: 16,
            dilation_px: 0,
            ..SmartMaterialParams::from_base(Rgba8::rgb(220, 220, 220))
        };
        let plane_out = generate_smart_material_texture(&plane, &params).unwrap();
        let corner_out = generate_smart_material_texture(&l_corner, &params).unwrap();
        let plane_r = avg_channel(&plane_out.albedo, 0);
        let corner_r = avg_channel(&corner_out.albedo, 0);
        assert!(
            corner_r < plane_r - 0.03,
            "expected concave corner ({corner_r:.3}) darker from cavity dirt than flat plane ({plane_r:.3})"
        );
    }

    #[test]
    fn smart_material_clamps_out_of_range_uvs_and_sculpted_mesh_succeeds() {
        let mat = PaletteIndex::new(3).unwrap();
        let mut cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        for face in &mut cube.faces {
            face.uvs = vec![[-0.35, -0.2], [1.4, -0.1], [1.3, 1.25], [-0.2, 1.35]];
        }
        let mut params = SmartMaterialParams::from_base(Rgba8::rgb(140, 130, 120));
        params.resolution = 32;
        params.samples = 8;
        let out = generate_smart_material_texture(&cube, &params).unwrap();
        assert_eq!(out.albedo.width, 32);
        assert_eq!(out.albedo.height, 32);
        assert!(
            out.covered_texels > 0,
            "clamped out-of-range UVs should still rasterize texels"
        );
    }

    #[test]
    fn smart_material_c3a_noise_modes_auto_normal_and_triplanar_projection() {
        let mat = PaletteIndex::new(3).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 2.0, mat);

        let mut flat_params = SmartMaterialParams::from_base(Rgba8::rgb(140, 132, 124));
        flat_params.resolution = 64;
        flat_params.samples = 8;
        flat_params.edge_strength = 0.0;
        flat_params.cavity_strength = 0.0;
        flat_params.ao_darken = 0.0;
        let flat_out = generate_smart_material_texture(&cube, &flat_params).unwrap();
        let flat_std = channel_stddev(&flat_out.albedo, 0);
        assert!(flat_std < 1e-4, "expected flat albedo without noise");

        let mut prev_albedos = Vec::new();
        for kind in [
            SmartMaterialNoiseKind::StoneGrain,
            SmartMaterialNoiseKind::Plaster,
            SmartMaterialNoiseKind::Wood,
            SmartMaterialNoiseKind::OrganicMuscle,
        ] {
            let mut p = flat_params.clone();
            p.noise_kind = kind;
            p.noise_scale = 6.0;
            p.noise_strength = 0.65;
            p.bump_strength = 1.4;
            p.triplanar = true;
            p.triplanar_sharpness = 4.0;
            p.roughness_variation = 0.25;
            p.seed = 42;

            let out = generate_smart_material_texture(&cube, &p).unwrap();
            let out2 = generate_smart_material_texture(&cube, &p).unwrap();
            assert_eq!(out, out2, "{kind:?} must be deterministic");

            let std_r = channel_stddev(&out.albedo, 0);
            assert!(
                std_r > 0.02,
                "{kind:?} should add visible albedo variation (stddev={std_r:.4})"
            );

            let nm = out
                .normal_map
                .as_ref()
                .expect("auto-normal map must be generated when bump_strength > 0");
            assert_eq!(nm.width, 64);
            assert_eq!(nm.height, 64);
            let non_flat_normals = nm
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| {
                    (i32::from(px[0]) - 128).abs() > 4 || (i32::from(px[1]) - 128).abs() > 4
                })
                .count();
            assert!(
                non_flat_normals > 64,
                "{kind:?} auto-normal map must contain surface relief gradients (got {non_flat_normals})"
            );
            // Every normal pixel must have positive tangent-space Z (> 127) and full alpha.
            for px in nm.rgba.as_chunks::<4>().0 {
                assert!(px[2] >= 128, "tangent normal Z must point outward");
                assert_eq!(px[3], 255);
            }

            // Verify each noise preset produces a distinct visual pattern.
            for prev in &prev_albedos {
                assert_ne!(
                    &out.albedo.rgba, prev,
                    "{kind:?} should differ from prior noise kinds"
                );
            }
            prev_albedos.push(out.albedo.rgba);
        }
    }

    #[test]
    fn ar4_1_roughness_variation_generates_per_texel_roughness_map() {
        let mat = PaletteIndex::new(1).unwrap();
        let mesh = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        let mut params = SmartMaterialParams::from_base(Rgba8::rgb(130, 125, 118));
        params.resolution = 32;
        params.samples = 8;
        params.noise_kind = SmartMaterialNoiseKind::StoneGrain;
        params.roughness_variation = 0.0;
        let without = generate_smart_material_texture(&mesh, &params).unwrap();
        assert!(without.roughness_map.is_none());

        params.roughness_variation = 0.35;
        let with = generate_smart_material_texture(&mesh, &params).unwrap();
        let rm = with
            .roughness_map
            .as_ref()
            .expect("roughness_variation > 0 must generate per-texel roughness_map");
        assert_eq!((rm.width, rm.height), (32, 32));
        let mut min_g = 255u8;
        let mut max_g = 0u8;
        for px in rm.rgba.as_chunks::<4>().0 {
            min_g = min_g.min(px[1]);
            max_g = max_g.max(px[1]);
            assert_eq!(px[3], 255);
        }
        assert!(
            max_g > min_g + 10,
            "roughness_map green channel must vary across texels (min={min_g}, max={max_g})"
        );
    }
}
