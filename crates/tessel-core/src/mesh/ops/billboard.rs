use std::f32::consts::PI;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::face::Face;
use crate::mesh::lowpoly::{LowPolyMesh, MeshMaterial};
use crate::mesh::nano::PrimitiveAnchor;
use crate::mesh::npr::AlphaMode;
use crate::mesh::texture::MeshTexture;
use crate::palette::{PaletteIndex, Rgba8};

/// Minimum & maximum billboard procedural texture resolution (pixels).
pub const MIN_BILLBOARD_TEX_SIZE: u32 = 32;
pub const MAX_BILLBOARD_TEX_SIZE: u32 = 512;
pub const DEFAULT_BILLBOARD_TEX_SIZE: u32 = 128;

/// GPU camera-facing orientation mode stored on [`MeshMaterial`] (`D2b`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BillboardMode {
    /// Regular 3D mesh (or static crossed-plane card) using standard world transform.
    #[default]
    None,
    /// Upright Y-axis locked camera-facing billboard (ideal for trees, foliage, fire, rising steam).
    Cylindrical,
    /// Full 3D camera-facing billboard (ideal for steam puffs, dust clouds, sparks, glows).
    Spherical,
}

impl BillboardMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "none" | "off" | "static" => Some(Self::None),
            "cylindrical" | "y_axis" | "upright" => Some(Self::Cylindrical),
            "spherical" | "full" | "camera" => Some(Self::Spherical),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Cylindrical => "cylindrical",
            Self::Spherical => "spherical",
        }
    }

    /// Numeric uniform code matching `MaterialUniform.billboard_params.x` in WGSL.
    pub const fn shader_code(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Cylindrical => 1.0,
            Self::Spherical => 2.0,
        }
    }
}

/// Geometry & orientation style for `mesh_create_billboard` (`D2b`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BillboardStyle {
    /// 2–4 intersecting vertical quads around local Y axis (engine-portable foliage/fire cards).
    #[default]
    Crossed,
    /// Single vertical quad dynamically facing the camera around world Y axis.
    CameraCylindrical,
    /// Single quad dynamically facing the camera in full 3D space.
    CameraSpherical,
}

impl BillboardStyle {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "crossed" | "crossed_plane" | "cross" => Some(Self::Crossed),
            "camera_cylindrical" | "cylindrical" | "upright" => Some(Self::CameraCylindrical),
            "camera_spherical" | "spherical" | "camera_facing" | "camera" => {
                Some(Self::CameraSpherical)
            }
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Crossed => "crossed",
            Self::CameraCylindrical => "camera_cylindrical",
            Self::CameraSpherical => "camera_spherical",
        }
    }

    pub const fn billboard_mode(self) -> BillboardMode {
        match self {
            Self::Crossed => BillboardMode::None,
            Self::CameraCylindrical => BillboardMode::Cylindrical,
            Self::CameraSpherical => BillboardMode::Spherical,
        }
    }
}

/// Procedural alpha-texture preset generated for billboard cards (`D2b`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BillboardTexturePreset {
    /// Soft wispy fBm steam/smoke/dust puff with feathered alpha falloff (`AlphaMode::Blend`).
    #[default]
    SoftPuff,
    /// Organic multi-leaf cluster silhouette with crisp alpha cutout (`AlphaMode::Mask`).
    Foliage,
    /// Tapered flickering flame teardrop with hot core (`AlphaMode::Blend`, unlit/emissive).
    Flame,
    /// Smooth radial light/ember glow disc (`AlphaMode::Blend`, unlit).
    RadialGlow,
    /// No generated texture (blank palette quad ready for `mesh_load_texture` / painting).
    Solid,
}

impl BillboardTexturePreset {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "soft_puff" | "steam" | "smoke" | "dust" | "cloud" => Some(Self::SoftPuff),
            "foliage" | "leaf" | "leaves" | "bush" => Some(Self::Foliage),
            "flame" | "fire" => Some(Self::Flame),
            "radial_glow" | "glow" | "spark" => Some(Self::RadialGlow),
            "solid" | "none" | "blank" => Some(Self::Solid),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SoftPuff => "soft_puff",
            Self::Foliage => "foliage",
            Self::Flame => "flame",
            Self::RadialGlow => "radial_glow",
            Self::Solid => "solid",
        }
    }
}

fn default_one() -> f32 {
    1.0
}

fn default_planes() -> u32 {
    2
}

fn default_tex_size() -> u32 {
    DEFAULT_BILLBOARD_TEX_SIZE
}

/// Parameters for creating a crossed-plane or camera-facing alpha billboard card (`D2b`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BillboardParams {
    #[serde(default = "default_one")]
    pub width: f32,
    #[serde(default = "default_one")]
    pub height: f32,
    #[serde(default)]
    pub style: BillboardStyle,
    /// Number of intersecting vertical planes for `Crossed` style (`2..=4`, default `2`).
    #[serde(default = "default_planes")]
    pub planes: u32,
    #[serde(default)]
    pub anchor: PrimitiveAnchor,
    pub material: PaletteIndex,
    /// Optional secondary RGBA tint (e.g. bright core for flame, highlight tip for foliage).
    #[serde(default)]
    pub secondary_color: Option<Rgba8>,
    #[serde(default)]
    pub preset: BillboardTexturePreset,
    #[serde(default = "default_tex_size")]
    pub texture_size: u32,
    #[serde(default)]
    pub alpha_mode: Option<AlphaMode>,
    #[serde(default = "default_one")]
    pub opacity: f32,
    #[serde(default)]
    pub unlit: Option<bool>,
    #[serde(default)]
    pub cast_shadow: Option<bool>,
    #[serde(default)]
    pub seed: u32,
}

impl Default for BillboardParams {
    fn default() -> Self {
        Self {
            width: 1.0,
            height: 1.0,
            style: BillboardStyle::Crossed,
            planes: 2,
            anchor: PrimitiveAnchor::Bottom,
            material: PaletteIndex::DEFAULT_ACTIVE,
            secondary_color: None,
            preset: BillboardTexturePreset::SoftPuff,
            texture_size: DEFAULT_BILLBOARD_TEX_SIZE,
            alpha_mode: None,
            opacity: 1.0,
            unlit: None,
            cast_shadow: None,
            seed: 0,
        }
    }
}

/// Creates a crossed-plane or camera-facing alpha-textured billboard `LowPolyMesh` (`D2b`).
pub fn create_billboard_mesh(
    params: &BillboardParams,
    base_color: Rgba8,
) -> Result<LowPolyMesh, CoreError> {
    if !params.width.is_finite()
        || !params.height.is_finite()
        || !params.opacity.is_finite()
        || !(0.01..=100.0).contains(&params.width)
        || !(0.01..=100.0).contains(&params.height)
        || !(0.01..=1.0).contains(&params.opacity)
    {
        return Err(CoreError::OutOfBounds);
    }

    let half_w = params.width * 0.5;
    let (y_min, y_max) = match params.anchor {
        PrimitiveAnchor::Bottom => (0.0, params.height),
        PrimitiveAnchor::Center => (-params.height * 0.5, params.height * 0.5),
        PrimitiveAnchor::Top => (-params.height, 0.0),
    };

    let plane_count = match params.style {
        BillboardStyle::Crossed => params.planes.clamp(2, 4),
        BillboardStyle::CameraCylindrical | BillboardStyle::CameraSpherical => 1,
    };

    let mut vertices = Vec::with_capacity((plane_count as usize) * 4);
    let mut faces = Vec::with_capacity(plane_count as usize);

    for k in 0..plane_count {
        let angle = if plane_count == 1 {
            0.0_f32
        } else {
            (k as f32) * (PI / (plane_count as f32))
        };
        let ca = angle.cos();
        let sa = angle.sin();
        let base = vertices.len();
        // Local XY quad rotated around Y by `angle`, CCW facing +Z when angle == 0.
        vertices.push(Vec3::new(-half_w * ca, y_min, half_w * sa));
        vertices.push(Vec3::new(half_w * ca, y_min, -half_w * sa));
        vertices.push(Vec3::new(half_w * ca, y_max, -half_w * sa));
        vertices.push(Vec3::new(-half_w * ca, y_max, half_w * sa));

        let mut face = Face::new(vec![base, base + 1, base + 2, base + 3], params.material);
        // Row 0 of MeshTexture is top (`v = 0.0`), bottom is `v = 1.0`.
        face.uvs = vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        faces.push(face);
    }

    let mut mesh = LowPolyMesh::from_geometry(vertices, faces);

    let default_alpha_mode = match params.preset {
        BillboardTexturePreset::SoftPuff
        | BillboardTexturePreset::Flame
        | BillboardTexturePreset::RadialGlow => AlphaMode::Blend,
        BillboardTexturePreset::Foliage => AlphaMode::Mask { cutoff: 0.45 },
        BillboardTexturePreset::Solid => AlphaMode::Opaque,
    };
    let alpha_mode = params.alpha_mode.unwrap_or(default_alpha_mode);
    let unlit = params.unlit.unwrap_or(matches!(
        params.preset,
        BillboardTexturePreset::Flame | BillboardTexturePreset::RadialGlow
    ));
    let cast_shadow = params.cast_shadow.unwrap_or(
        params.style == BillboardStyle::Crossed
            && matches!(alpha_mode, AlphaMode::Opaque | AlphaMode::Mask { .. }),
    );
    let (emissive, emissive_intensity) = if params.preset == BillboardTexturePreset::Flame {
        (
            [
                f32::from(base_color.r) / 255.0,
                (f32::from(base_color.g) / 255.0).max(0.35),
                (f32::from(base_color.b) / 255.0) * 0.5,
            ],
            1.4,
        )
    } else {
        ([0.0, 0.0, 0.0], 1.0)
    };

    mesh.material = MeshMaterial {
        double_sided: true,
        cast_shadow,
        receive_shadow: !unlit && alpha_mode != AlphaMode::Blend,
        alpha_mode,
        unlit,
        emissive,
        emissive_intensity,
        roughness: 0.92,
        metallic: 0.0,
        billboard_mode: params.style.billboard_mode(),
        ..MeshMaterial::default()
    };

    if params.preset != BillboardTexturePreset::Solid {
        let tex_size = params
            .texture_size
            .clamp(MIN_BILLBOARD_TEX_SIZE, MAX_BILLBOARD_TEX_SIZE);
        mesh.texture = Some(generate_billboard_texture(
            tex_size,
            params.preset,
            base_color,
            params.secondary_color,
            params.opacity,
            params.seed,
        ));
    }

    mesh.mark_dirty();
    Ok(mesh)
}

#[inline]
fn hash2(ix: i32, iy: i32, seed: u32) -> f32 {
    let mut h = (ix.wrapping_mul(374_761_393) as u32)
        ^ (iy.wrapping_mul(668_265_263) as u32)
        ^ seed.wrapping_mul(2_246_822_519);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0x00FF_FFFF) as f32 / 16_777_215.0
}

fn value_noise_2d(x: f32, y: f32, seed: u32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2(ix, iy, seed);
    let b = hash2(ix + 1, iy, seed);
    let c = hash2(ix, iy + 1, seed);
    let d = hash2(ix + 1, iy + 1, seed);
    let x0 = a + (b - a) * ux;
    let x1 = c + (d - c) * ux;
    x0 + (x1 - x0) * uy
}

fn fbm_2d(x: f32, y: f32, seed: u32) -> f32 {
    let mut sum = 0.0_f32;
    let mut amp = 0.5_f32;
    let mut freq = 1.0_f32;
    let mut norm = 0.0_f32;
    for oct in 0..4u32 {
        sum += value_noise_2d(x * freq, y * freq, seed.wrapping_add(oct * 1013)) * amp;
        norm += amp;
        amp *= 0.5;
        freq *= 2.05;
    }
    sum / norm.max(1e-6)
}

#[inline]
fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let k = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * k,
        a[1] + (b[1] - a[1]) * k,
        a[2] + (b[2] - a[2]) * k,
    ]
}

fn generate_billboard_texture(
    size: u32,
    preset: BillboardTexturePreset,
    base_color: Rgba8,
    secondary_color: Option<Rgba8>,
    opacity: f32,
    seed: u32,
) -> MeshTexture {
    let w = size as usize;
    let mut rgba = vec![0u8; w * w * 4];
    let base_rgb = [
        f32::from(base_color.r) / 255.0,
        f32::from(base_color.g) / 255.0,
        f32::from(base_color.b) / 255.0,
    ];
    let sec_rgb = secondary_color.map(|c| {
        [
            f32::from(c.r) / 255.0,
            f32::from(c.g) / 255.0,
            f32::from(c.b) / 255.0,
        ]
    });
    let eff_opacity = opacity.clamp(0.01, 1.0);

    // Deterministic leaf cluster lobes for Foliage preset.
    let mut leaves = [(0.0_f32, 0.0_f32, 0.25_f32, 0.14_f32, 0.0_f32); 14];
    if preset == BillboardTexturePreset::Foliage {
        for (i, leaf) in leaves.iter_mut().enumerate() {
            let fi = i as f32;
            let ring_angle = fi * 2.399_963_1 + hash2(i as i32, 1, seed) * 0.5;
            let ring_r = if i < 4 {
                0.14 + hash2(i as i32, 2, seed) * 0.14
            } else {
                0.28 + hash2(i as i32, 2, seed) * 0.24
            };
            let lx = ring_angle.cos() * ring_r;
            let ly = ring_angle.sin() * ring_r * 0.95;
            let rx = 0.22 + hash2(i as i32, 3, seed) * 0.12;
            let ry = 0.12 + hash2(i as i32, 4, seed) * 0.08;
            let rot = ring_angle + (hash2(i as i32, 5, seed) - 0.5) * 0.7;
            *leaf = (lx, ly, rx, ry, rot);
        }
    }

    for py in 0..w {
        let v = (py as f32 + 0.5) / (w as f32);
        let ny = (v - 0.5) * 2.0; // -1 at top, +1 at bottom
        for px in 0..w {
            let u = (px as f32 + 0.5) / (w as f32);
            let nx = (u - 0.5) * 2.0;
            let r = (nx * nx + ny * ny).sqrt();

            let (rgb, alpha) = match preset {
                BillboardTexturePreset::SoftPuff => {
                    let edge_fade = if r >= 0.96 {
                        0.0
                    } else {
                        let t = (1.0 - (r / 0.96)).clamp(0.0, 1.0);
                        t * t * (3.0 - 2.0 * t)
                    };
                    let n = fbm_2d(u * 4.5 + 1.3, v * 4.5 + 2.7, seed);
                    let wisp = (edge_fade * (0.45 + 0.85 * n)).clamp(0.0, 1.0);
                    let hi = sec_rgb.unwrap_or([
                        (base_rgb[0] * 1.12).min(1.0),
                        (base_rgb[1] * 1.12).min(1.0),
                        (base_rgb[2] * 1.12).min(1.0),
                    ]);
                    let lo = [base_rgb[0] * 0.82, base_rgb[1] * 0.82, base_rgb[2] * 0.82];
                    let shade = ((1.0 - v) * 0.45 + n * 0.55).clamp(0.0, 1.0);
                    (lerp_rgb(lo, hi, shade), wisp * eff_opacity)
                }
                BillboardTexturePreset::Foliage => {
                    let mut best_d = f32::INFINITY;
                    let mut best_leaf_idx = 0usize;
                    let jitter = (fbm_2d(u * 8.0, v * 8.0, seed) - 0.5) * 0.14;
                    for (idx, &(lx, ly, rx, ry, rot)) in leaves.iter().enumerate() {
                        let dx = nx - lx;
                        let dy = ny - ly;
                        let cr = rot.cos();
                        let sr = rot.sin();
                        let tx = (dx * cr + dy * sr) / rx;
                        let ty = (-dx * sr + dy * cr) / ry;
                        let d = (tx * tx + ty * ty).sqrt() + jitter;
                        if d < best_d {
                            best_d = d;
                            best_leaf_idx = idx;
                        }
                    }
                    let inside = best_d <= 1.0 && nx.abs() < 0.95 && ny.abs() < 0.95;
                    let a = if inside {
                        ((1.0 - (best_d - 0.78).max(0.0) / 0.22).clamp(0.0, 1.0)) * eff_opacity
                    } else {
                        0.0
                    };
                    let tip_col = sec_rgb.unwrap_or([
                        (base_rgb[0] * 1.25).min(1.0),
                        (base_rgb[1] * 1.25).min(1.0),
                        (base_rgb[2] * 1.10).min(1.0),
                    ]);
                    let inner_col = [base_rgb[0] * 0.65, base_rgb[1] * 0.72, base_rgb[2] * 0.65];
                    let leaf_var = hash2(best_leaf_idx as i32, 9, seed);
                    let shade = (0.35 + (1.0 - v) * 0.35 + leaf_var * 0.30).clamp(0.0, 1.0);
                    (lerp_rgb(inner_col, tip_col, shade), a)
                }
                BillboardTexturePreset::Flame => {
                    // Teardrop centered horizontally, anchored near bottom (`v = 0.85`), tapering toward top (`v = 0.08`).
                    let h = ((0.92 - v) / 0.84).clamp(0.0, 1.0); // 0 at base, 1 at tip
                    let half_profile = (h.powf(0.45) * (1.0 - h).powf(0.75) * 2.1).max(0.0);
                    let sway = (fbm_2d(u * 4.0, v * 5.0, seed) - 0.5) * 0.35 * h;
                    let x_norm = if half_profile > 1e-4 {
                        ((nx - sway) / half_profile).abs()
                    } else {
                        2.0
                    };
                    let n = fbm_2d(u * 6.0, v * 7.0, seed.wrapping_add(77));
                    let raw = if v < 0.04 || v > 0.96 || x_norm >= 1.0 {
                        0.0
                    } else {
                        let edge = (1.0 - x_norm).clamp(0.0, 1.0);
                        (edge * edge * (0.65 + 0.55 * n)).clamp(0.0, 1.0)
                    };
                    let core_col = sec_rgb.unwrap_or([1.0, 0.92, 0.55]);
                    let heat = (raw * (1.0 - h * 0.45)).clamp(0.0, 1.0);
                    (lerp_rgb(base_rgb, core_col, heat), raw * eff_opacity)
                }
                BillboardTexturePreset::RadialGlow => {
                    let g = if r >= 0.98 {
                        0.0
                    } else {
                        let t = (1.0 - r / 0.98).clamp(0.0, 1.0);
                        (t * t * (-3.2 * r * r).exp()).clamp(0.0, 1.0)
                    };
                    let hi = sec_rgb.unwrap_or([1.0, 1.0, 1.0]);
                    (lerp_rgb(base_rgb, hi, g * 0.6), g * eff_opacity)
                }
                BillboardTexturePreset::Solid => (base_rgb, eff_opacity),
            };

            let off = (py * w + px) * 4;
            rgba[off] = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[off + 1] = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[off + 2] = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[off + 3] = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    MeshTexture {
        width: size,
        height: size,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn d2b_billboard_crossed_foliage_and_camera_facing_steam_generate_expected_geometry_and_alpha()
    {
        let green = Rgba8::rgb(68, 142, 62);
        let foliage = create_billboard_mesh(
            &BillboardParams {
                width: 1.5,
                height: 2.0,
                style: BillboardStyle::Crossed,
                planes: 3,
                anchor: PrimitiveAnchor::Bottom,
                material: PaletteIndex::new(5).unwrap(),
                preset: BillboardTexturePreset::Foliage,
                texture_size: 64,
                ..BillboardParams::default()
            },
            green,
        )
        .unwrap();

        assert_eq!(foliage.faces.len(), 3);
        assert_eq!(foliage.vertices.len(), 12);
        assert!(foliage.material.double_sided);
        assert_eq!(foliage.material.billboard_mode, BillboardMode::None);
        assert!(matches!(
            foliage.material.alpha_mode,
            AlphaMode::Mask { .. }
        ));
        let (mn, mx) = foliage.bounds();
        assert!((mn.y - 0.0).abs() < 1e-5 && (mx.y - 2.0).abs() < 1e-5);
        let tex = foliage.texture.as_ref().unwrap();
        assert_eq!(tex.width, 64);
        let transparent_px = tex
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 0)
            .count();
        let opaque_px = tex
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 200)
            .count();
        assert!(transparent_px > 100 && opaque_px > 100);

        let steam = create_billboard_mesh(
            &BillboardParams {
                width: 2.0,
                height: 2.0,
                style: BillboardStyle::CameraSpherical,
                anchor: PrimitiveAnchor::Center,
                material: PaletteIndex::new(2).unwrap(),
                preset: BillboardTexturePreset::SoftPuff,
                texture_size: 64,
                opacity: 0.8,
                ..BillboardParams::default()
            },
            Rgba8::rgb(235, 240, 248),
        )
        .unwrap();

        assert_eq!(steam.faces.len(), 1);
        assert_eq!(steam.vertices.len(), 4);
        assert_eq!(steam.material.billboard_mode, BillboardMode::Spherical);
        assert_eq!(steam.material.alpha_mode, AlphaMode::Blend);
        assert!(!steam.material.cast_shadow);
        let stex = steam.texture.as_ref().unwrap();
        // Corner pixel must be fully transparent (no square quad halo), center must be visible.
        assert_eq!(stex.rgba[3], 0);
        let center_off = (32 * 64 + 32) * 4;
        assert!(stex.rgba[center_off + 3] > 80);
    }

    #[test]
    fn d2b_billboard_rejects_invalid_dimensions() {
        let bad = create_billboard_mesh(
            &BillboardParams {
                width: 0.0,
                ..BillboardParams::default()
            },
            Rgba8::rgb(255, 255, 255),
        );
        assert!(bad.is_err());
    }
}
