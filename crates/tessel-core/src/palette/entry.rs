use serde::{Deserialize, Serialize};

use super::nano::Rgba8;

fn default_ior() -> f32 {
    1.5
}

fn default_sss_tint() -> [f32; 3] {
    [1.0, 0.35, 0.2]
}

fn default_dissolve_noise_scale() -> f32 {
    6.0
}

fn default_dissolve_edge_color() -> [f32; 3] {
    [1.0, 0.45, 0.08]
}

fn default_dissolve_edge_intensity() -> f32 {
    3.0
}

/// Sub-Unit: Single palette color with lightweight PBR, optical, wrap/SSS & Fresnel dissolve hints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaletteEntry {
    pub name: String,
    pub color: Rgba8,
    pub roughness: f32,
    pub metallic: f32,
    pub emissive: f32,
    /// Glass/dielectric transmission factor (`0.0..=1.0`, default `0.0`).
    #[serde(default)]
    pub transmission: f32,
    /// Index of Refraction (`1.0..=2.5`, default `1.5`).
    #[serde(default = "default_ior")]
    pub ior: f32,
    /// When `true`, renders transmissive glass as a thin architectural sheet (`#35`).
    #[serde(default)]
    pub thin_walled: bool,
    /// Wrap lighting / cheap subsurface scattering strength (`0.0..=1.0`, default `0.0`, `C2b`).
    #[serde(default)]
    pub wrap_sss_strength: f32,
    /// Subsurface warm-shift tint RGB (`0.0..=1.0`, default `[1.0, 0.35, 0.2]`, `C2b`).
    #[serde(default = "default_sss_tint")]
    pub sss_tint: [f32; 3],
    /// Alpha-blend Fresnel soft-edge falloff power (`0.0..=8.0`, default `0.0` = disabled, `C2b`).
    #[serde(default)]
    pub fresnel_fade_power: f32,
    /// 3D procedural value-noise scale for dissolve (`0.5..=64.0`, default `6.0`, `C2b`).
    #[serde(default = "default_dissolve_noise_scale")]
    pub dissolve_noise_scale: f32,
    /// Procedural noise dissolve clip threshold (`0.0..=1.0`, default `0.0` = disabled, `C2b`).
    #[serde(default)]
    pub dissolve_threshold: f32,
    /// Emissive dissolve burn-edge band width above `dissolve_threshold` (`0.0..=0.5`, default `0.0`, `AR3.2`).
    #[serde(default)]
    pub dissolve_edge_width: f32,
    /// Emissive dissolve burn-edge sRGB color (`0.0..=1.0`, default `[1.0, 0.45, 0.08]`, `AR3.2`).
    #[serde(default = "default_dissolve_edge_color")]
    pub dissolve_edge_color: [f32; 3],
    /// Emissive dissolve burn-edge HDR intensity multiplier (`0.0..=20.0`, default `3.0`, `AR3.2`).
    #[serde(default = "default_dissolve_edge_intensity")]
    pub dissolve_edge_intensity: f32,
}

impl PaletteEntry {
    pub fn matte(name: impl Into<String>, color: Rgba8) -> Self {
        Self {
            name: name.into(),
            color,
            roughness: 0.85,
            metallic: 0.0,
            emissive: 0.0,
            transmission: 0.0,
            ior: default_ior(),
            thin_walled: false,
            wrap_sss_strength: 0.0,
            sss_tint: default_sss_tint(),
            fresnel_fade_power: 0.0,
            dissolve_noise_scale: default_dissolve_noise_scale(),
            dissolve_threshold: 0.0,
            dissolve_edge_width: 0.0,
            dissolve_edge_color: default_dissolve_edge_color(),
            dissolve_edge_intensity: default_dissolve_edge_intensity(),
        }
    }

    /// Returns `true` when wrap/SSS, Fresnel soft-edge fade, or procedural noise dissolve is active (`C2b`, `AR3.2`).
    pub fn has_c2b_shading(&self) -> bool {
        self.wrap_sss_strength > 1e-4
            || self.fresnel_fade_power > 1e-4
            || self.dissolve_threshold > 1e-4
            || self.dissolve_edge_width > 1e-4
    }
}
