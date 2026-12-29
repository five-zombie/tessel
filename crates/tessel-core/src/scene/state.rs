use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

use crate::character::{BoneId, CharacterRig};
use crate::error::CoreError;
use crate::mesh::{
    EdgeId, FaceId, MeshEditMode, MeshSelection, PolyMesh, ProportionalFalloff, SubElementMode,
    VertexId,
};
use crate::palette::{Palette, PaletteIndex};
use crate::pixel::{
    PixelCanvas, PixelClipboard, PixelRect, PixelTool, Symmetry2D, MAX_PIXEL_BRUSH_SIZE,
};
use crate::voxel::{Symmetry3D, VoxelTool, VoxelVolume};

use super::nano::{AppMode, NodeId, NodeKind, Transform};
use super::studio::{
    GroupPath, GroupTypeFile, RenderRefEntry, StudioRenderConfig, ViewRendererState,
};
use super::transform_cache::{compute_node_local_matrix, WorldMatrixTable};

/// Maximum supported parent-child nesting depth for scene nodes.
pub const MAX_NODE_HIERARCHY_DEPTH: usize = 64;

/// Look-Dev viewport environment lighting preset (`v5.9`, preview-only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LookDevPreset {
    #[default]
    Daylight,
    Night,
    Indoor,
    Sunset,
}

/// Saved look-dev camera bookmark (`v5.9`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraBookmark {
    pub name: String,
    pub target: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
}

/// Maximum number of 3D viewport reference image planes allowed per scene (`DP-01`).
pub const MAX_REFERENCE_IMAGE_PLANES: usize = 16;

/// 3D viewport reference image plane for 2D->3D authoring (`E7`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReferenceImagePlane {
    pub name: String,
    pub path: String,
    pub position: [f32; 3],
    pub size: [f32; 2],
    pub opacity: f32,
}

/// Extended NPR / look-dev viewport parameters (`E8` / `v5.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NprLookParams {
    pub hatching_strength: f32,
    pub bloom_strength: f32,
    pub msaa_samples: u32,
}

impl Default for NprLookParams {
    fn default() -> Self {
        Self {
            hatching_strength: 0.0,
            bloom_strength: 0.0,
            msaa_samples: 1,
        }
    }
}

fn default_pp_true() -> bool {
    true
}
fn default_bloom_threshold() -> f32 {
    1.0
}
fn default_bloom_intensity() -> f32 {
    0.35
}
fn default_bloom_radius() -> f32 {
    1.0
}
fn default_exposure() -> f32 {
    1.0
}
fn default_fog_color() -> [f32; 3] {
    [0.08, 0.10, 0.14]
}
fn default_fog_density() -> f32 {
    0.02
}
fn default_fog_start() -> f32 {
    8.0
}
fn default_fog_height_falloff() -> f32 {
    0.25
}
fn default_ssao_radius() -> f32 {
    0.5
}
fn default_ssao_intensity() -> f32 {
    1.0
}
fn default_ssao_bias() -> f32 {
    0.025
}
fn default_pp_one() -> f32 {
    1.0
}
fn default_pp_white() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}
fn default_dof_focus_distance() -> f32 {
    8.0
}
fn default_dof_aperture() -> f32 {
    0.35
}
fn default_lut_intensity() -> f32 {
    1.0
}

/// Cinematic HDR post-processing, real-time SSAO (`C1c`), color grading / vignette / DoF (`C2c`),
/// & forward atmospheric fog settings (`H1`, extended in `S3`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PostProcessSettings {
    #[serde(default)]
    pub bloom_enabled: bool,
    #[serde(default = "default_bloom_threshold")]
    pub bloom_threshold: f32,
    #[serde(default = "default_bloom_intensity")]
    pub bloom_intensity: f32,
    #[serde(default = "default_bloom_radius")]
    pub bloom_radius: f32,
    #[serde(default)]
    pub allow_post_process_in_npr: bool,
    #[serde(default = "default_exposure")]
    pub exposure: f32,
    #[serde(default = "default_pp_true")]
    pub aces_enabled: bool,
    #[serde(default)]
    pub fog_enabled: bool,
    #[serde(default = "default_fog_color")]
    pub fog_color: [f32; 3],
    #[serde(default = "default_fog_density")]
    pub fog_density: f32,
    #[serde(default = "default_fog_start")]
    pub fog_start: f32,
    #[serde(default = "default_fog_height_falloff")]
    pub fog_height_falloff: f32,
    #[serde(default)]
    pub ssao_enabled: bool,
    #[serde(default = "default_ssao_radius")]
    pub ssao_radius: f32,
    #[serde(default = "default_ssao_intensity")]
    pub ssao_intensity: f32,
    #[serde(default = "default_ssao_bias")]
    pub ssao_bias: f32,
    /// Post-tonemap contrast multiplier around mid-gray (`0.5..=2.0`, default `1.0`, `C2c`).
    #[serde(default = "default_pp_one")]
    pub contrast: f32,
    /// Post-tonemap color saturation multiplier (`0.0..=2.0`, `0.0` = grayscale, default `1.0`, `C2c`).
    #[serde(default = "default_pp_one")]
    pub saturation: f32,
    /// Split-toning shadow tint sRGB color (`0.0..=1.0`, default `[1.0, 1.0, 1.0]` neutral, `C2c`).
    #[serde(default = "default_pp_white")]
    pub shadow_tint: [f32; 3],
    /// Split-toning highlight tint sRGB color (`0.0..=1.0`, default `[1.0, 1.0, 1.0]` neutral, `C2c`).
    #[serde(default = "default_pp_white")]
    pub highlight_tint: [f32; 3],
    /// Radial corner vignette darkening strength (`0.0..=1.0`, default `0.0` disabled, `C2c`).
    #[serde(default)]
    pub vignette_strength: f32,
    /// Enable lightweight depth-aware Depth of Field blur (`C2c`).
    #[serde(default)]
    pub dof_enabled: bool,
    /// Depth of Field focal plane distance from camera in world meters (`0.1..=500.0`, default `8.0`, `C2c`).
    #[serde(default = "default_dof_focus_distance")]
    pub dof_focus_distance: f32,
    /// Depth of Field normalized aperture / blur strength (`0.0..=1.0`, default `0.35`, `C2c`).
    #[serde(default = "default_dof_aperture")]
    pub dof_aperture: f32,
    /// Run SSAO kernel & separable blur at half resolution with depth/normal bilateral upsample (`AR3.2`).
    #[serde(default)]
    pub ssao_half_res: bool,
    /// Apply SSAO physically to ambient/hemisphere/IBL indirect light inside `mesh_3d.wgsl` rather than
    /// multiplying direct sunlight in post-composite (`AR3.2`, default `true`).
    #[serde(default = "default_pp_true")]
    pub ssao_ambient_only: bool,
    /// Run Depth of Field bokeh gather at half resolution with depth-aware bilateral upsample (`AR3.2`).
    #[serde(default)]
    pub dof_half_res: bool,
    /// Blend intensity for an active 3D `.cube` color grading LUT (`0.0..=1.0`, default `1.0`, `AR3.2`).
    #[serde(default = "default_lut_intensity")]
    pub lut_intensity: f32,
}

impl Default for PostProcessSettings {
    fn default() -> Self {
        Self {
            bloom_enabled: false,
            bloom_threshold: default_bloom_threshold(),
            bloom_intensity: default_bloom_intensity(),
            bloom_radius: default_bloom_radius(),
            allow_post_process_in_npr: false,
            exposure: default_exposure(),
            aces_enabled: true,
            fog_enabled: false,
            fog_color: default_fog_color(),
            fog_density: default_fog_density(),
            fog_start: default_fog_start(),
            fog_height_falloff: default_fog_height_falloff(),
            ssao_enabled: false,
            ssao_radius: default_ssao_radius(),
            ssao_intensity: default_ssao_intensity(),
            ssao_bias: default_ssao_bias(),
            contrast: default_pp_one(),
            saturation: default_pp_one(),
            shadow_tint: default_pp_white(),
            highlight_tint: default_pp_white(),
            vignette_strength: 0.0,
            dof_enabled: false,
            dof_focus_distance: default_dof_focus_distance(),
            dof_aperture: default_dof_aperture(),
            ssao_half_res: false,
            ssao_ambient_only: true,
            dof_half_res: false,
            lut_intensity: default_lut_intensity(),
        }
    }
}

impl PostProcessSettings {
    /// Validates finite values and clamps all fields to safe rendering bounds.
    pub fn validated(self) -> Result<Self, crate::error::CoreError> {
        if !self.bloom_threshold.is_finite()
            || !self.bloom_intensity.is_finite()
            || !self.bloom_radius.is_finite()
            || !self.exposure.is_finite()
            || self.fog_color.iter().any(|c| !c.is_finite())
            || !self.fog_density.is_finite()
            || !self.fog_start.is_finite()
            || !self.fog_height_falloff.is_finite()
            || !self.ssao_radius.is_finite()
            || !self.ssao_intensity.is_finite()
            || !self.ssao_bias.is_finite()
            || !self.contrast.is_finite()
            || !self.saturation.is_finite()
            || self.shadow_tint.iter().any(|c| !c.is_finite())
            || self.highlight_tint.iter().any(|c| !c.is_finite())
            || !self.vignette_strength.is_finite()
            || !self.dof_focus_distance.is_finite()
            || !self.dof_aperture.is_finite()
            || !self.lut_intensity.is_finite()
        {
            return Err(crate::error::CoreError::OutOfBounds);
        }
        let clamp_rgb = |c: [f32; 3]| {
            [
                c[0].clamp(0.0, 1.0),
                c[1].clamp(0.0, 1.0),
                c[2].clamp(0.0, 1.0),
            ]
        };
        Ok(Self {
            bloom_enabled: self.bloom_enabled,
            bloom_threshold: self.bloom_threshold.clamp(0.0, 10.0),
            bloom_intensity: self.bloom_intensity.clamp(0.0, 4.0),
            bloom_radius: self.bloom_radius.clamp(0.25, 4.0),
            allow_post_process_in_npr: self.allow_post_process_in_npr,
            exposure: self.exposure.clamp(0.05, 8.0),
            aces_enabled: self.aces_enabled,
            fog_enabled: self.fog_enabled,
            fog_color: clamp_rgb(self.fog_color),
            fog_density: self.fog_density.clamp(0.0, 1.0),
            fog_start: self.fog_start.clamp(0.0, 5000.0),
            fog_height_falloff: self.fog_height_falloff.clamp(0.0, 5.0),
            ssao_enabled: self.ssao_enabled,
            ssao_radius: self.ssao_radius.clamp(0.05, 5.0),
            ssao_intensity: self.ssao_intensity.clamp(0.0, 4.0),
            ssao_bias: self.ssao_bias.clamp(0.0, 0.5),
            contrast: self.contrast.clamp(0.5, 2.0),
            saturation: self.saturation.clamp(0.0, 2.0),
            shadow_tint: clamp_rgb(self.shadow_tint),
            highlight_tint: clamp_rgb(self.highlight_tint),
            vignette_strength: self.vignette_strength.clamp(0.0, 1.0),
            dof_enabled: self.dof_enabled,
            dof_focus_distance: self.dof_focus_distance.clamp(0.1, 500.0),
            dof_aperture: self.dof_aperture.clamp(0.0, 1.0),
            ssao_half_res: self.ssao_half_res,
            ssao_ambient_only: self.ssao_ambient_only,
            dof_half_res: self.dof_half_res,
            lut_intensity: self.lut_intensity.clamp(0.0, 1.0),
        })
    }
}

fn default_sumie_outline_width() -> f32 {
    0.014
}
fn default_sumie_paper_grain() -> f32 {
    0.06
}
fn default_sumie_ink_rim() -> f32 {
    0.45
}
fn default_sumie_specular() -> f32 {
    0.22
}
fn default_sumie_ink_color() -> [f32; 3] {
    [0.06, 0.055, 0.07]
}
fn default_sumie_band_thresholds() -> [f32; 2] {
    [0.22, 0.58]
}
fn default_sumie_paper_grain_scale() -> f32 {
    24.0
}
fn default_sumie_ink_rim_power() -> f32 {
    2.8
}
fn default_sumie_outline_distance_scale() -> f32 {
    0.08
}

/// Customizable NPR Sumi-e ink-wash preview settings (`S1`, extended in `S3`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SumieSettings {
    #[serde(default = "default_sumie_outline_width")]
    pub outline_width: f32,
    #[serde(default = "default_sumie_paper_grain")]
    pub paper_grain: f32,
    #[serde(default = "default_sumie_ink_rim")]
    pub ink_rim_strength: f32,
    #[serde(default = "default_sumie_specular")]
    pub specular_strength: f32,
    #[serde(default = "default_sumie_ink_color")]
    pub ink_color: [f32; 3],
    #[serde(default = "default_sumie_band_thresholds")]
    pub band_thresholds: [f32; 2],
    #[serde(default = "default_sumie_paper_grain_scale")]
    pub paper_grain_scale: f32,
    #[serde(default = "default_sumie_ink_rim_power")]
    pub ink_rim_power: f32,
    #[serde(default = "default_sumie_outline_distance_scale")]
    pub outline_distance_scale: f32,
}

impl Default for SumieSettings {
    fn default() -> Self {
        Self {
            outline_width: default_sumie_outline_width(),
            paper_grain: default_sumie_paper_grain(),
            ink_rim_strength: default_sumie_ink_rim(),
            specular_strength: default_sumie_specular(),
            ink_color: default_sumie_ink_color(),
            band_thresholds: default_sumie_band_thresholds(),
            paper_grain_scale: default_sumie_paper_grain_scale(),
            ink_rim_power: default_sumie_ink_rim_power(),
            outline_distance_scale: default_sumie_outline_distance_scale(),
        }
    }
}

impl SumieSettings {
    /// Validates finite values and clamps all fields to safe rendering bounds.
    pub fn validated(self) -> Result<Self, crate::error::CoreError> {
        if !self.outline_width.is_finite()
            || !self.paper_grain.is_finite()
            || !self.ink_rim_strength.is_finite()
            || !self.specular_strength.is_finite()
            || self.ink_color.iter().any(|c| !c.is_finite())
            || self.band_thresholds.iter().any(|t| !t.is_finite())
            || !self.paper_grain_scale.is_finite()
            || !self.ink_rim_power.is_finite()
            || !self.outline_distance_scale.is_finite()
        {
            return Err(crate::error::CoreError::OutOfBounds);
        }
        let band_lo = self.band_thresholds[0].clamp(0.0, 1.0);
        let band_hi = self.band_thresholds[1].clamp(band_lo, 1.0);
        Ok(Self {
            outline_width: self.outline_width.clamp(0.0, 0.06),
            paper_grain: self.paper_grain.clamp(0.0, 0.25),
            ink_rim_strength: self.ink_rim_strength.clamp(0.0, 1.0),
            specular_strength: self.specular_strength.clamp(0.0, 0.6),
            ink_color: [
                self.ink_color[0].clamp(0.0, 1.0),
                self.ink_color[1].clamp(0.0, 1.0),
                self.ink_color[2].clamp(0.0, 1.0),
            ],
            band_thresholds: [band_lo, band_hi],
            paper_grain_scale: self.paper_grain_scale.clamp(2.0, 120.0),
            ink_rim_power: self.ink_rim_power.clamp(0.5, 8.0),
            outline_distance_scale: self.outline_distance_scale.clamp(0.0, 0.5),
        })
    }
}

fn default_env_true() -> bool {
    true
}
fn default_env_background_color() -> [f32; 3] {
    [0.0431, 0.0549, 0.0784]
}
fn default_env_background_secondary_color() -> [f32; 3] {
    [0.09, 0.12, 0.18]
}
fn default_env_sky_horizon_color() -> [f32; 3] {
    [0.05, 0.08, 0.13]
}
fn default_env_sky_zenith_color() -> [f32; 3] {
    [0.45, 0.60, 0.85]
}
fn default_env_sky_sun_glow() -> f32 {
    0.35
}
fn default_env_grid_spacing() -> f32 {
    1.0
}
fn default_env_grid_opacity() -> f32 {
    1.0
}
fn default_env_grid_color() -> [f32; 3] {
    [0.24, 0.26, 0.31]
}
fn default_env_ground_shadow_opacity() -> f32 {
    0.88
}
fn default_env_pedestal_color() -> [f32; 3] {
    [0.065, 0.075, 0.095]
}
fn default_env_shadow_softness() -> f32 {
    1.0
}
fn default_env_shadow_bias() -> f32 {
    0.0005
}
fn default_env_shadow_normal_bias() -> f32 {
    1.0
}
fn default_env_ibl_intensity() -> f32 {
    0.45
}
fn default_env_ibl_rotation_deg() -> f32 {
    0.0
}
fn default_env_hemisphere_sky_color() -> [f32; 3] {
    [0.76, 0.84, 0.96]
}
fn default_env_hemisphere_ground_color() -> [f32; 3] {
    [0.54, 0.49, 0.45]
}
fn default_env_hemisphere_intensity() -> f32 {
    1.0
}
fn default_env_reflection_probe_intensity() -> f32 {
    1.0
}
fn default_env_planar_reflection_intensity() -> f32 {
    0.85
}
fn default_env_planar_reflection_roughness_cutoff() -> f32 {
    0.45
}
fn default_env_shadow_cascade_split_m() -> f32 {
    10.0
}
fn default_env_planar_reflection_normal() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}
fn default_env_planar_reflection_blur() -> f32 {
    1.0
}

/// Viewport background rendering mode (`B1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewportBackgroundMode {
    #[default]
    Solid,
    Gradient,
    Checkerboard,
    Sky,
}

/// Time-of-day procedural sky preset for `ViewportBackgroundMode::Sky` (`B1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyPreset {
    Morning,
    #[default]
    Daylight,
    Afternoon,
    Sunset,
    Night,
    Custom,
}

/// Viewport environment, sky background & IBL reflection, hemisphere light, ground reference grid,
/// and shadow settings (`S3`, `B1`, `C2a`, `C1a`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentSettings {
    /// Viewport background mode (`Solid`, `Gradient`, `Checkerboard`, `Sky`; default `Solid`).
    #[serde(default)]
    pub background_mode: ViewportBackgroundMode,
    /// Viewport primary background color in sRGB `[r, g, b]` (`0.0..=1.0`, default Dark Studio `#0B0E14`).
    #[serde(default = "default_env_background_color")]
    pub background_color: [f32; 3],
    /// Secondary background color in sRGB `[r, g, b]` (`0.0..=1.0`) for `Gradient` (top) and `Checkerboard` (alt).
    #[serde(default = "default_env_background_secondary_color")]
    pub background_secondary_color: [f32; 3],
    /// Time-of-day sky preset used when `background_mode == Sky`.
    #[serde(default)]
    pub sky_preset: SkyPreset,
    /// Procedural sky sun disc & atmospheric glow intensity (`0.0..=2.0`, default `0.35`).
    #[serde(default = "default_env_sky_sun_glow")]
    pub sky_sun_glow: f32,
    /// Sky reflection & procedural sky horizon RGB (`0.0..=1.0`).
    #[serde(default = "default_env_sky_horizon_color")]
    pub sky_horizon_color: [f32; 3],
    /// Sky reflection & procedural sky zenith RGB (`0.0..=1.0`).
    #[serde(default = "default_env_sky_zenith_color")]
    pub sky_zenith_color: [f32; 3],
    /// Whether procedural Sky/HDRI IBL diffuse & specular environment reflections are enabled (`C1a`).
    #[serde(default = "default_env_true")]
    pub ibl_enabled: bool,
    /// Procedural Sky/HDRI IBL reflection & ambient irradiance intensity (`0.0..=3.0`, default `0.45`, `C1a`).
    #[serde(default = "default_env_ibl_intensity")]
    pub ibl_intensity: f32,
    /// Azimuthal Y-axis rotation of the procedural Sky/HDRI IBL environment in degrees (`-360.0..=360.0`, default `0.0`, `C1a`).
    #[serde(default = "default_env_ibl_rotation_deg")]
    pub ibl_rotation_deg: f32,
    /// Hemisphere light upper sky bounce color in sRGB `[r, g, b]` (`0.0..=1.0`, `C1a`).
    #[serde(default = "default_env_hemisphere_sky_color")]
    pub hemisphere_sky_color: [f32; 3],
    /// Hemisphere light lower ground bounce color in sRGB `[r, g, b]` (`0.0..=1.0`, `C1a`).
    #[serde(default = "default_env_hemisphere_ground_color")]
    pub hemisphere_ground_color: [f32; 3],
    /// Hemisphere sky-ground bounce intensity multiplier (`0.0..=3.0`, default `1.0`, `C1a`).
    #[serde(default = "default_env_hemisphere_intensity")]
    pub hemisphere_intensity: f32,
    /// Whether the 3D ground reference grid is drawn in edit view.
    #[serde(default = "default_env_true")]
    pub show_grid: bool,
    /// Minor grid spacing in world meters (`0.1..=10.0`, default `1.0`).
    #[serde(default = "default_env_grid_spacing")]
    pub grid_spacing: f32,
    /// Grid line opacity multiplier (`0.0..=1.0`, default `1.0`).
    #[serde(default = "default_env_grid_opacity")]
    pub grid_opacity: f32,
    /// Grid line RGB color (`0.0..=1.0`).
    #[serde(default = "default_env_grid_color")]
    pub grid_color: [f32; 3],
    /// Whether the soft studio ground shadow & pedestal pool is drawn.
    #[serde(default = "default_env_true")]
    pub show_ground_shadow: bool,
    /// Soft ground shadow opacity (`0.0..=1.0`, default `0.88`).
    #[serde(default = "default_env_ground_shadow_opacity")]
    pub ground_shadow_opacity: f32,
    /// Studio ground pedestal pool RGB color (`0.0..=1.0`).
    #[serde(default = "default_env_pedestal_color")]
    pub pedestal_color: [f32; 3],
    /// Directional shadow PCF/Poisson penumbra softness radius (`0.0..=4.0`, default `1.0`).
    #[serde(default = "default_env_shadow_softness")]
    pub shadow_softness: f32,
    /// Additional directional shadow depth bias (`0.0..=0.02`, default `0.0005`).
    #[serde(default = "default_env_shadow_bias")]
    pub shadow_bias: f32,
    /// Normal-offset shadow bias scale multiplier (`0.0..=4.0`, default `1.0`).
    #[serde(default = "default_env_shadow_normal_bias")]
    pub shadow_normal_bias: f32,
    /// Enable prefiltered Sky/Environment Cubemap reflection probe for glossy & metallic surfaces (`C2d`).
    #[serde(default = "default_env_true")]
    pub reflection_probe_enabled: bool,
    /// Cubemap reflection probe intensity multiplier (`0.0..=3.0`, default `1.0`, `C2d`).
    #[serde(default = "default_env_reflection_probe_intensity")]
    pub reflection_probe_intensity: f32,
    /// Enable real-time horizontal planar reflection pass for water and glossy floors (`C2d`).
    #[serde(default)]
    pub planar_reflection_enabled: bool,
    /// World-space Y elevation of the horizontal planar reflection plane (`-1000.0..=1000.0`, default `0.0`, `C2d`).
    #[serde(default)]
    pub planar_reflection_height: f32,
    /// Planar reflection blend strength on upward-facing smooth surfaces near `planar_reflection_height` (`0.0..=2.0`, default `0.85`, `C2d`).
    #[serde(default = "default_env_planar_reflection_intensity")]
    pub planar_reflection_intensity: f32,
    /// Maximum surface roughness receiving planar reflections (`0.05..=1.0`, default `0.45`, `C2d`).
    #[serde(default = "default_env_planar_reflection_roughness_cutoff")]
    pub planar_reflection_roughness_cutoff: f32,
    /// Enable optional 2-cascade directional shadow map split (Near `0..shadow_cascade_split_m` + Mid `0..45m`, `AR3.1`).
    #[serde(default)]
    pub shadow_cascade_enabled: bool,
    /// Near directional shadow cascade split distance in world meters (`2.0..=30.0`, default `10.0`, `AR3.1`).
    #[serde(default = "default_env_shadow_cascade_split_m")]
    pub shadow_cascade_split_m: f32,
    /// Unit normal `[nx, ny, nz]` of the planar reflection plane (default `[0, 1, 0]` horizontal; supports tilted/vertical mirrors, `AR3.2`).
    #[serde(default = "default_env_planar_reflection_normal")]
    pub planar_reflection_normal: [f32; 3],
    /// Multi-mip roughness blur multiplier for planar reflections (`0.0..=2.0`, default `1.0`, `AR3.2`).
    #[serde(default = "default_env_planar_reflection_blur")]
    pub planar_reflection_blur: f32,
}

impl Default for EnvironmentSettings {
    fn default() -> Self {
        Self::dark_studio()
    }
}

impl EnvironmentSettings {
    /// Dark Studio preset (`#0B0E14`, default Tessel look).
    pub fn dark_studio() -> Self {
        Self {
            background_mode: ViewportBackgroundMode::Solid,
            background_color: default_env_background_color(),
            background_secondary_color: default_env_background_secondary_color(),
            sky_preset: SkyPreset::Daylight,
            sky_sun_glow: default_env_sky_sun_glow(),
            sky_horizon_color: default_env_sky_horizon_color(),
            sky_zenith_color: default_env_sky_zenith_color(),
            ibl_enabled: true,
            ibl_intensity: default_env_ibl_intensity(),
            ibl_rotation_deg: default_env_ibl_rotation_deg(),
            hemisphere_sky_color: default_env_hemisphere_sky_color(),
            hemisphere_ground_color: default_env_hemisphere_ground_color(),
            hemisphere_intensity: default_env_hemisphere_intensity(),
            show_grid: true,
            grid_spacing: default_env_grid_spacing(),
            grid_opacity: default_env_grid_opacity(),
            grid_color: default_env_grid_color(),
            show_ground_shadow: true,
            ground_shadow_opacity: default_env_ground_shadow_opacity(),
            pedestal_color: default_env_pedestal_color(),
            shadow_softness: default_env_shadow_softness(),
            shadow_bias: default_env_shadow_bias(),
            shadow_normal_bias: default_env_shadow_normal_bias(),
            reflection_probe_enabled: true,
            reflection_probe_intensity: default_env_reflection_probe_intensity(),
            planar_reflection_enabled: false,
            planar_reflection_height: 0.0,
            planar_reflection_intensity: default_env_planar_reflection_intensity(),
            planar_reflection_roughness_cutoff: default_env_planar_reflection_roughness_cutoff(),
            shadow_cascade_enabled: false,
            shadow_cascade_split_m: default_env_shadow_cascade_split_m(),
            planar_reflection_normal: default_env_planar_reflection_normal(),
            planar_reflection_blur: default_env_planar_reflection_blur(),
        }
    }

    /// Neutral Gray studio look-dev preset (`#3D4045`).
    pub fn neutral_gray() -> Self {
        Self {
            background_mode: ViewportBackgroundMode::Solid,
            background_color: [0.24, 0.25, 0.27],
            background_secondary_color: [0.34, 0.36, 0.40],
            sky_preset: SkyPreset::Daylight,
            sky_sun_glow: default_env_sky_sun_glow(),
            sky_horizon_color: [0.20, 0.21, 0.23],
            sky_zenith_color: [0.55, 0.58, 0.62],
            ibl_enabled: true,
            ibl_intensity: 0.50,
            ibl_rotation_deg: default_env_ibl_rotation_deg(),
            hemisphere_sky_color: [0.80, 0.82, 0.86],
            hemisphere_ground_color: [0.52, 0.51, 0.50],
            hemisphere_intensity: default_env_hemisphere_intensity(),
            show_grid: true,
            grid_spacing: default_env_grid_spacing(),
            grid_opacity: 0.9,
            grid_color: [0.38, 0.40, 0.44],
            show_ground_shadow: true,
            ground_shadow_opacity: 0.72,
            pedestal_color: [0.12, 0.13, 0.14],
            shadow_softness: default_env_shadow_softness(),
            shadow_bias: default_env_shadow_bias(),
            shadow_normal_bias: default_env_shadow_normal_bias(),
            reflection_probe_enabled: true,
            reflection_probe_intensity: default_env_reflection_probe_intensity(),
            planar_reflection_enabled: false,
            planar_reflection_height: 0.0,
            planar_reflection_intensity: default_env_planar_reflection_intensity(),
            planar_reflection_roughness_cutoff: default_env_planar_reflection_roughness_cutoff(),
            shadow_cascade_enabled: false,
            shadow_cascade_split_m: default_env_shadow_cascade_split_m(),
            planar_reflection_normal: default_env_planar_reflection_normal(),
            planar_reflection_blur: default_env_planar_reflection_blur(),
        }
    }

    /// Warm Washi Paper preset (`#EDE6D6`, ideal for Sumi-e / NPR ink preview).
    pub fn washi_paper() -> Self {
        Self {
            background_mode: ViewportBackgroundMode::Solid,
            background_color: [0.93, 0.90, 0.84],
            background_secondary_color: [0.85, 0.81, 0.73],
            sky_preset: SkyPreset::Daylight,
            sky_sun_glow: default_env_sky_sun_glow(),
            sky_horizon_color: [0.82, 0.78, 0.70],
            sky_zenith_color: [0.96, 0.94, 0.89],
            ibl_enabled: true,
            ibl_intensity: 0.35,
            ibl_rotation_deg: default_env_ibl_rotation_deg(),
            hemisphere_sky_color: [0.96, 0.94, 0.89],
            hemisphere_ground_color: [0.68, 0.63, 0.55],
            hemisphere_intensity: default_env_hemisphere_intensity(),
            show_grid: true,
            grid_spacing: default_env_grid_spacing(),
            grid_opacity: 0.75,
            grid_color: [0.52, 0.49, 0.44],
            show_ground_shadow: true,
            ground_shadow_opacity: 0.55,
            pedestal_color: [0.76, 0.72, 0.65],
            shadow_softness: default_env_shadow_softness(),
            shadow_bias: default_env_shadow_bias(),
            shadow_normal_bias: default_env_shadow_normal_bias(),
            reflection_probe_enabled: true,
            reflection_probe_intensity: default_env_reflection_probe_intensity(),
            planar_reflection_enabled: false,
            planar_reflection_height: 0.0,
            planar_reflection_intensity: default_env_planar_reflection_intensity(),
            planar_reflection_roughness_cutoff: default_env_planar_reflection_roughness_cutoff(),
            shadow_cascade_enabled: false,
            shadow_cascade_split_m: default_env_shadow_cascade_split_m(),
            planar_reflection_normal: default_env_planar_reflection_normal(),
            planar_reflection_blur: default_env_planar_reflection_blur(),
        }
    }

    /// Builds an `EnvironmentSettings` configured with `ViewportBackgroundMode::Sky` and the
    /// requested time-of-day [`SkyPreset`] palette (`B1`).
    pub fn from_sky_preset(preset: SkyPreset) -> Self {
        let mut env = Self::dark_studio();
        env.apply_sky_preset(preset);
        env
    }

    /// Applies a [`SkyPreset`] to this environment, updating `background_mode`, `sky_preset`,
    /// `sky_horizon_color`, `sky_zenith_color`, `sky_sun_glow`, and harmonious IBL/hemisphere bounce
    /// colors & intensities (preserving custom values for `Custom`).
    pub fn apply_sky_preset(&mut self, preset: SkyPreset) {
        self.background_mode = ViewportBackgroundMode::Sky;
        self.sky_preset = preset;
        match preset {
            SkyPreset::Morning => {
                self.sky_horizon_color = [0.95, 0.76, 0.60];
                self.sky_zenith_color = [0.36, 0.58, 0.86];
                self.sky_sun_glow = 0.55;
                self.ibl_intensity = 0.60;
                self.hemisphere_sky_color = [0.72, 0.82, 0.96];
                self.hemisphere_ground_color = [0.64, 0.50, 0.40];
                self.hemisphere_intensity = 1.05;
            }
            SkyPreset::Daylight => {
                self.sky_horizon_color = [0.72, 0.85, 0.96];
                self.sky_zenith_color = [0.22, 0.48, 0.86];
                self.sky_sun_glow = 0.35;
                self.ibl_intensity = 0.65;
                self.hemisphere_sky_color = [0.68, 0.82, 0.98];
                self.hemisphere_ground_color = [0.54, 0.48, 0.41];
                self.hemisphere_intensity = 1.05;
            }
            SkyPreset::Afternoon => {
                self.sky_horizon_color = [0.94, 0.80, 0.58];
                self.sky_zenith_color = [0.28, 0.50, 0.78];
                self.sky_sun_glow = 0.50;
                self.ibl_intensity = 0.60;
                self.hemisphere_sky_color = [0.80, 0.84, 0.92];
                self.hemisphere_ground_color = [0.62, 0.50, 0.36];
                self.hemisphere_intensity = 1.0;
            }
            SkyPreset::Sunset => {
                self.sky_horizon_color = [0.95, 0.44, 0.24];
                self.sky_zenith_color = [0.16, 0.18, 0.42];
                self.sky_sun_glow = 0.85;
                self.ibl_intensity = 0.70;
                self.hemisphere_sky_color = [0.88, 0.54, 0.44];
                self.hemisphere_ground_color = [0.46, 0.28, 0.22];
                self.hemisphere_intensity = 0.95;
            }
            SkyPreset::Night => {
                self.sky_horizon_color = [0.06, 0.09, 0.18];
                self.sky_zenith_color = [0.015, 0.025, 0.07];
                self.sky_sun_glow = 0.12;
                self.ibl_intensity = 0.40;
                self.hemisphere_sky_color = [0.26, 0.34, 0.56];
                self.hemisphere_ground_color = [0.12, 0.14, 0.20];
                self.hemisphere_intensity = 0.65;
            }
            SkyPreset::Custom => {}
        }
    }

    /// Validates finite values and clamps all fields to safe rendering bounds.
    pub fn validated(self) -> Result<Self, crate::error::CoreError> {
        if self.background_color.iter().any(|c| !c.is_finite())
            || self
                .background_secondary_color
                .iter()
                .any(|c| !c.is_finite())
            || !self.sky_sun_glow.is_finite()
            || self.sky_horizon_color.iter().any(|c| !c.is_finite())
            || self.sky_zenith_color.iter().any(|c| !c.is_finite())
            || !self.ibl_intensity.is_finite()
            || !self.ibl_rotation_deg.is_finite()
            || self.hemisphere_sky_color.iter().any(|c| !c.is_finite())
            || self.hemisphere_ground_color.iter().any(|c| !c.is_finite())
            || !self.hemisphere_intensity.is_finite()
            || !self.grid_spacing.is_finite()
            || !self.grid_opacity.is_finite()
            || self.grid_color.iter().any(|c| !c.is_finite())
            || !self.ground_shadow_opacity.is_finite()
            || self.pedestal_color.iter().any(|c| !c.is_finite())
            || !self.shadow_softness.is_finite()
            || !self.shadow_bias.is_finite()
            || !self.shadow_normal_bias.is_finite()
            || !self.reflection_probe_intensity.is_finite()
            || !self.planar_reflection_height.is_finite()
            || !self.planar_reflection_intensity.is_finite()
            || !self.planar_reflection_roughness_cutoff.is_finite()
            || !self.shadow_cascade_split_m.is_finite()
            || self.planar_reflection_normal.iter().any(|c| !c.is_finite())
            || !self.planar_reflection_blur.is_finite()
        {
            return Err(crate::error::CoreError::OutOfBounds);
        }
        let planar_n_raw = glam::Vec3::from_array(self.planar_reflection_normal);
        let planar_n = if planar_n_raw.length_squared() > 1e-6 {
            planar_n_raw.normalize().to_array()
        } else {
            default_env_planar_reflection_normal()
        };
        let clamp_rgb = |c: [f32; 3]| {
            [
                c[0].clamp(0.0, 1.0),
                c[1].clamp(0.0, 1.0),
                c[2].clamp(0.0, 1.0),
            ]
        };
        Ok(Self {
            background_mode: self.background_mode,
            background_color: clamp_rgb(self.background_color),
            background_secondary_color: clamp_rgb(self.background_secondary_color),
            sky_preset: self.sky_preset,
            sky_sun_glow: self.sky_sun_glow.clamp(0.0, 2.0),
            sky_horizon_color: clamp_rgb(self.sky_horizon_color),
            sky_zenith_color: clamp_rgb(self.sky_zenith_color),
            ibl_enabled: self.ibl_enabled,
            ibl_intensity: self.ibl_intensity.clamp(0.0, 3.0),
            ibl_rotation_deg: self.ibl_rotation_deg.clamp(-360.0, 360.0),
            hemisphere_sky_color: clamp_rgb(self.hemisphere_sky_color),
            hemisphere_ground_color: clamp_rgb(self.hemisphere_ground_color),
            hemisphere_intensity: self.hemisphere_intensity.clamp(0.0, 3.0),
            show_grid: self.show_grid,
            grid_spacing: self.grid_spacing.clamp(0.1, 10.0),
            grid_opacity: self.grid_opacity.clamp(0.0, 1.0),
            grid_color: clamp_rgb(self.grid_color),
            show_ground_shadow: self.show_ground_shadow,
            ground_shadow_opacity: self.ground_shadow_opacity.clamp(0.0, 1.0),
            pedestal_color: clamp_rgb(self.pedestal_color),
            shadow_softness: self.shadow_softness.clamp(0.0, 4.0),
            shadow_bias: self.shadow_bias.clamp(0.0, 0.02),
            shadow_normal_bias: self.shadow_normal_bias.clamp(0.0, 4.0),
            reflection_probe_enabled: self.reflection_probe_enabled,
            reflection_probe_intensity: self.reflection_probe_intensity.clamp(0.0, 3.0),
            planar_reflection_enabled: self.planar_reflection_enabled,
            planar_reflection_height: self.planar_reflection_height.clamp(-1000.0, 1000.0),
            planar_reflection_intensity: self.planar_reflection_intensity.clamp(0.0, 2.0),
            planar_reflection_roughness_cutoff: self
                .planar_reflection_roughness_cutoff
                .clamp(0.05, 1.0),
            shadow_cascade_enabled: self.shadow_cascade_enabled,
            shadow_cascade_split_m: self.shadow_cascade_split_m.clamp(2.0, 30.0),
            planar_reflection_normal: planar_n,
            planar_reflection_blur: self.planar_reflection_blur.clamp(0.0, 2.0),
        })
    }
}

fn default_light_shadow_strength() -> f32 {
    0.55
}
fn default_light_key_color() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}
fn default_light_one() -> f32 {
    1.0
}
fn default_light_fill_intensity() -> f32 {
    0.28
}
fn default_light_rim_intensity() -> f32 {
    0.12
}

/// Dynamic 3-point studio lighting & directional shadow tuning (`S3`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LightingSettings {
    /// Directional shadow darkness (`0.0..=1.0`, default `0.55`).
    #[serde(default = "default_light_shadow_strength")]
    pub shadow_strength: f32,
    /// Directional key light sRGB tint (`0.0..=1.0`, default `[1.0, 1.0, 1.0]`; brightness via `key_intensity`).
    #[serde(default = "default_light_key_color")]
    pub key_light_color: [f32; 3],
    /// Key light intensity multiplier (`0.0..=3.0`, default `1.0`).
    #[serde(default = "default_light_one")]
    pub key_intensity: f32,
    /// Ambient hemisphere intensity multiplier (`0.0..=2.0`, default `1.0`).
    #[serde(default = "default_light_one")]
    pub ambient_intensity: f32,
    /// Opposite fill light intensity (`0.0..=2.0`, default `0.28`).
    #[serde(default = "default_light_fill_intensity")]
    pub fill_intensity: f32,
    /// Back-rim highlight intensity (`0.0..=2.0`, default `0.12`).
    #[serde(default = "default_light_rim_intensity")]
    pub rim_intensity: f32,
}

impl Default for LightingSettings {
    fn default() -> Self {
        Self {
            shadow_strength: default_light_shadow_strength(),
            key_light_color: default_light_key_color(),
            key_intensity: default_light_one(),
            ambient_intensity: default_light_one(),
            fill_intensity: default_light_fill_intensity(),
            rim_intensity: default_light_rim_intensity(),
        }
    }
}

impl LightingSettings {
    /// Validates finite values and clamps all fields to safe rendering bounds.
    pub fn validated(self) -> Result<Self, crate::error::CoreError> {
        if !self.shadow_strength.is_finite()
            || self.key_light_color.iter().any(|c| !c.is_finite())
            || !self.key_intensity.is_finite()
            || !self.ambient_intensity.is_finite()
            || !self.fill_intensity.is_finite()
            || !self.rim_intensity.is_finite()
        {
            return Err(crate::error::CoreError::OutOfBounds);
        }
        Ok(Self {
            shadow_strength: self.shadow_strength.clamp(0.0, 1.0),
            key_light_color: [
                self.key_light_color[0].clamp(0.0, 1.0),
                self.key_light_color[1].clamp(0.0, 1.0),
                self.key_light_color[2].clamp(0.0, 1.0),
            ],
            key_intensity: self.key_intensity.clamp(0.0, 3.0),
            ambient_intensity: self.ambient_intensity.clamp(0.0, 2.0),
            fill_intensity: self.fill_intensity.clamp(0.0, 2.0),
            rim_intensity: self.rim_intensity.clamp(0.0, 2.0),
        })
    }
}

/// Sub-Unit: Single scene graph node metadata.
/// Viewport shading & NPR preview mode (shared by live GUI, headless screenshots, and turntables).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewportShadingMode {
    #[default]
    Pbr,
    NprSumie,
    SilhouetteCheck,
    LuminanceValueCheck,
}

fn default_tint_white() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

fn default_node_sss_tint() -> [f32; 3] {
    [1.0, 0.35, 0.2]
}

fn default_node_dissolve_noise_scale() -> f32 {
    6.0
}

fn default_node_dissolve_edge_color() -> [f32; 3] {
    [1.0, 0.45, 0.08]
}

fn default_node_dissolve_edge_intensity() -> f32 {
    3.0
}

/// Per-node visual tint, roughness offset, wrap/SSS, and Fresnel/noise dissolve override
/// applied at render time without duplicating palette slots (`C3b`, extended in `C2b`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NodeMaterialOverride {
    /// Linear/sRGB RGB color multiplier (`0.0..=2.0`, default `[1.0, 1.0, 1.0]`).
    #[serde(default = "default_tint_white")]
    pub color_tint: [f32; 3],
    /// Additive roughness offset (`-1.0..=1.0`, default `0.0`).
    #[serde(default)]
    pub roughness_offset: f32,
    /// Wrap lighting / cheap subsurface scattering strength (`0.0..=1.0`, default `0.0`, `C2b`).
    #[serde(default)]
    pub wrap_sss_strength: f32,
    /// Subsurface warm-shift tint RGB (`0.0..=1.0`, default `[1.0, 0.35, 0.2]`, `C2b`).
    #[serde(default = "default_node_sss_tint")]
    pub sss_tint: [f32; 3],
    /// Alpha-blend Fresnel soft-edge falloff power (`0.0..=8.0`, default `0.0`, `C2b`).
    #[serde(default)]
    pub fresnel_fade_power: f32,
    /// 3D procedural value-noise scale for dissolve (`0.5..=64.0`, default `6.0`, `C2b`).
    #[serde(default = "default_node_dissolve_noise_scale")]
    pub dissolve_noise_scale: f32,
    /// Procedural noise dissolve clip threshold (`0.0..=1.0`, default `0.0`, `C2b`).
    #[serde(default)]
    pub dissolve_threshold: f32,
    /// Emissive dissolve burn-edge band width above `dissolve_threshold` (`0.0..=0.5`, default `0.0`, `AR3.2`).
    #[serde(default)]
    pub dissolve_edge_width: f32,
    /// Emissive dissolve burn-edge sRGB color (`0.0..=1.0`, default `[1.0, 0.45, 0.08]`, `AR3.2`).
    #[serde(default = "default_node_dissolve_edge_color")]
    pub dissolve_edge_color: [f32; 3],
    /// Emissive dissolve burn-edge HDR intensity multiplier (`0.0..=20.0`, default `3.0`, `AR3.2`).
    #[serde(default = "default_node_dissolve_edge_intensity")]
    pub dissolve_edge_intensity: f32,
}

impl Default for NodeMaterialOverride {
    fn default() -> Self {
        Self {
            color_tint: default_tint_white(),
            roughness_offset: 0.0,
            wrap_sss_strength: 0.0,
            sss_tint: default_node_sss_tint(),
            fresnel_fade_power: 0.0,
            dissolve_noise_scale: default_node_dissolve_noise_scale(),
            dissolve_threshold: 0.0,
            dissolve_edge_width: 0.0,
            dissolve_edge_color: default_node_dissolve_edge_color(),
            dissolve_edge_intensity: default_node_dissolve_edge_intensity(),
        }
    }
}

impl NodeMaterialOverride {
    /// Validates finite values and clamps tint, roughness, wrap/SSS, and dissolve fields to safe bounds.
    pub fn validated(self) -> Result<Self, crate::error::CoreError> {
        if self.color_tint.iter().any(|c| !c.is_finite())
            || !self.roughness_offset.is_finite()
            || !self.wrap_sss_strength.is_finite()
            || self.sss_tint.iter().any(|c| !c.is_finite())
            || !self.fresnel_fade_power.is_finite()
            || !self.dissolve_noise_scale.is_finite()
            || !self.dissolve_threshold.is_finite()
            || !self.dissolve_edge_width.is_finite()
            || self.dissolve_edge_color.iter().any(|c| !c.is_finite())
            || !self.dissolve_edge_intensity.is_finite()
        {
            return Err(crate::error::CoreError::OutOfBounds);
        }
        Ok(Self {
            color_tint: [
                self.color_tint[0].clamp(0.0, 2.0),
                self.color_tint[1].clamp(0.0, 2.0),
                self.color_tint[2].clamp(0.0, 2.0),
            ],
            roughness_offset: self.roughness_offset.clamp(-1.0, 1.0),
            wrap_sss_strength: self.wrap_sss_strength.clamp(0.0, 1.0),
            sss_tint: [
                self.sss_tint[0].clamp(0.0, 1.0),
                self.sss_tint[1].clamp(0.0, 1.0),
                self.sss_tint[2].clamp(0.0, 1.0),
            ],
            fresnel_fade_power: self.fresnel_fade_power.clamp(0.0, 8.0),
            dissolve_noise_scale: self.dissolve_noise_scale.clamp(0.5, 64.0),
            dissolve_threshold: self.dissolve_threshold.clamp(0.0, 1.0),
            dissolve_edge_width: self.dissolve_edge_width.clamp(0.0, 0.5),
            dissolve_edge_color: [
                self.dissolve_edge_color[0].clamp(0.0, 1.0),
                self.dissolve_edge_color[1].clamp(0.0, 1.0),
                self.dissolve_edge_color[2].clamp(0.0, 1.0),
            ],
            dissolve_edge_intensity: self.dissolve_edge_intensity.clamp(0.0, 20.0),
        })
    }

    /// Returns `true` when wrap/SSS, Fresnel soft-edge fade, or procedural noise dissolve is active (`C2b`, `AR3.2`).
    pub fn has_c2b_shading(&self) -> bool {
        self.wrap_sss_strength > 1e-4
            || self.fresnel_fade_power > 1e-4
            || self.dissolve_threshold > 1e-4
            || self.dissolve_edge_width > 1e-4
    }

    /// Returns `true` when this override has no visual effect.
    pub fn is_identity(&self) -> bool {
        (self.color_tint[0] - 1.0).abs() <= 1e-5
            && (self.color_tint[1] - 1.0).abs() <= 1e-5
            && (self.color_tint[2] - 1.0).abs() <= 1e-5
            && self.roughness_offset.abs() <= 1e-5
            && !self.has_c2b_shading()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneNode {
    pub id: NodeId,
    pub name: String,
    pub kind: NodeKind,
    pub visible: bool,
    #[serde(default)]
    pub parent: Option<NodeId>,
    pub transform: Transform,
}

/// Self-contained reusable scene node entry stored inside a local prefab library file (`D3a`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrefabSubtreeNode {
    pub local_id: u64,
    pub name: String,
    pub kind: NodeKind,
    #[serde(default = "default_env_true")]
    pub visible: bool,
    #[serde(default)]
    pub parent_local_id: Option<u64>,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default)]
    pub lowpoly_mesh: Option<PolyMesh>,
    #[serde(default)]
    pub voxel_volume: Option<VoxelVolume>,
    #[serde(default)]
    pub pixel_canvas: Option<PixelCanvas>,
    #[serde(default)]
    pub material_override: Option<NodeMaterialOverride>,
    #[serde(default)]
    pub extras: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub collision_hull: Option<crate::mesh::CollisionHull>,
    #[serde(default)]
    pub mesh_instances: Option<Vec<Transform>>,
    #[serde(default)]
    pub scene_light: Option<super::light::SceneLight>,
    #[serde(default)]
    pub decal: Option<super::decal::DecalNode>,
}

/// Remaps every `PaletteIndex` referenced by a [`PrefabSubtreeNode`] (mesh faces, voxels, and
/// pixel canvas layers) according to `remap` (`MF3`).
pub fn remap_prefab_node_palette(
    node: &mut PrefabSubtreeNode,
    remap: &BTreeMap<PaletteIndex, PaletteIndex>,
) {
    if remap.is_empty() {
        return;
    }
    if let Some(mesh) = node.lowpoly_mesh.as_mut() {
        let mut touched = false;
        for face in &mut mesh.faces {
            if let Some(&mapped) = remap.get(&face.material) {
                if mapped != face.material {
                    face.material = mapped;
                    touched = true;
                }
            }
        }
        if touched {
            mesh.mark_dirty();
        }
    }
    if let Some(vol) = node.voxel_volume.as_mut() {
        let updates: Vec<_> = vol
            .iter_voxels()
            .into_iter()
            .filter_map(|(coord, idx)| {
                remap
                    .get(&idx)
                    .copied()
                    .filter(|&mapped| mapped != idx)
                    .map(|mapped| (coord, mapped))
            })
            .collect();
        for (coord, mapped) in updates {
            let _ = vol.set(coord, Some(mapped));
        }
    }
    if let Some(canvas) = node.pixel_canvas.as_mut() {
        let mut touched = false;
        for frame in &mut canvas.frames {
            for layer in &mut frame.layers {
                for cell in layer.pixels_mut().iter_mut() {
                    if let Some(idx) = *cell {
                        if let Some(&mapped) = remap.get(&idx) {
                            if mapped != idx {
                                *cell = Some(mapped);
                                touched = true;
                            }
                        }
                    }
                }
            }
        }
        if touched {
            canvas.mark_full_dirty();
        }
    }
}

/// Maximum character length allowed for a `SceneNode` name.
pub const MAX_NODE_NAME_LEN: usize = 128;

/// Trims and validates a `SceneNode` name against `1..=MAX_NODE_NAME_LEN` characters.
pub fn validate_node_name(raw: &str) -> Result<String, crate::error::CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_NODE_NAME_LEN {
        return Err(crate::error::CoreError::OutOfBounds);
    }
    Ok(trimmed.to_string())
}

/// Root Anchor: Single source of truth for the entire Tessel workspace state.
///
/// # Mutation Discipline
/// External crates (`tessel-app`, `tessel-ai`, `tessel-io`) must mutate scene state exclusively
/// through [`crate::Command`] and [`crate::HistoryStack`] so every edit remains deterministic and
/// undoable. `pub` fields are exposed for read-only rendering, inspection, and serialization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneState {
    pub active_mode: AppMode,
    pub unit_scale: f32,
    #[serde(default = "default_light_azimuth")]
    pub light_azimuth: f32,
    #[serde(default = "default_light_elevation")]
    pub light_elevation: f32,
    #[serde(default)]
    pub shading_mode: ViewportShadingMode,
    /// Lightweight 3D modeling Draft/Solid mode bypassing 4× MSAA, shadow map, glass refraction & bloom (`A3`).
    #[serde(default)]
    pub draft_mode: bool,
    pub palette: Palette,
    /// Per-`MainGroup` namespaced palettes preventing 255-slot collisions across assembled modules (`TS4`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub group_palettes: BTreeMap<GroupPath, Palette>,
    /// Non-destructive Studio Scenarios / Variants (lighting, sky, group visibility & material overlays, `TS4`).
    #[serde(
        default,
        skip_serializing_if = "super::scenario::StudioScenarioState::is_empty"
    )]
    pub studio_scenarios: super::scenario::StudioScenarioState,
    pub active_color: PaletteIndex,
    pub pixel_tool: PixelTool,
    pub pixel_symmetry: Symmetry2D,
    #[serde(default = "default_pixel_brush_size")]
    pub pixel_brush_size: u8,
    #[serde(default)]
    pub pixel_shape_filled: bool,
    #[serde(default)]
    pub pixel_fill_global: bool,
    #[serde(skip)]
    pub pixel_selection: Option<PixelRect>,
    #[serde(skip)]
    pub pixel_clipboard: Option<PixelClipboard>,
    pub voxel_tool: VoxelTool,
    pub voxel_symmetry: Symmetry3D,
    #[serde(default = "default_voxel_ellipsoid_radius")]
    pub voxel_ellipsoid_radius: u8,
    #[serde(default)]
    pub lowpoly_paint_mode: bool,
    #[serde(default)]
    pub lowpoly_mirror_x: bool,
    #[serde(default = "default_lowpoly_brush_radius")]
    pub lowpoly_brush_radius: f32,
    #[serde(default)]
    pub mesh_edit_mode: MeshEditMode,
    #[serde(default)]
    pub mesh_sub_element_mode: SubElementMode,
    #[serde(default)]
    pub mesh_selection: MeshSelection,
    #[serde(default)]
    pub proportional_edit_enabled: bool,
    #[serde(default = "default_proportional_edit_radius")]
    pub proportional_edit_radius: f32,
    #[serde(default)]
    pub proportional_edit_falloff: ProportionalFalloff,
    #[serde(default)]
    pub sculpt_mode: bool,
    #[serde(default)]
    pub sculpt_brush: crate::mesh::SculptBrushKind,
    #[serde(default)]
    pub sculpt_falloff: crate::mesh::SculptFalloff,
    #[serde(default = "default_sculpt_radius")]
    pub sculpt_radius: f32,
    #[serde(default = "default_sculpt_strength")]
    pub sculpt_strength: f32,
    #[serde(default)]
    pub weight_paint_mode: bool,
    #[serde(default = "default_weight_brush_radius")]
    pub weight_brush_radius: f32,
    #[serde(default = "default_weight_brush_strength")]
    pub weight_brush_strength: f32,
    #[serde(default)]
    pub stick_gizmo: crate::character::StickGizmoSettings,
    #[serde(default)]
    pub lookdev_preset: LookDevPreset,
    #[serde(default)]
    pub camera_bookmarks: Vec<CameraBookmark>,
    #[serde(default)]
    pub reference_planes: Vec<ReferenceImagePlane>,
    #[serde(default)]
    pub node_extras: BTreeMap<NodeId, BTreeMap<String, String>>,
    #[serde(default)]
    pub collision_hulls: BTreeMap<NodeId, crate::mesh::CollisionHull>,
    #[serde(default)]
    pub mesh_instances: BTreeMap<NodeId, Vec<Transform>>,
    /// Optional per-instance RGBA color tints aligned with `mesh_instances` (`AR4.2`, forwarded to `InstanceRaw::inst_color_tint`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mesh_instance_tints: BTreeMap<NodeId, Vec<[f32; 4]>>,
    #[serde(default)]
    pub node_material_overrides: BTreeMap<NodeId, NodeMaterialOverride>,
    #[serde(default)]
    pub npr_look: NprLookParams,
    #[serde(default)]
    pub post_process: PostProcessSettings,
    /// Optional 3D `.cube` color grading LUT applied during HDR post-composite (`AR3.2`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_grading_lut: Option<Arc<super::lut3d::ColorGradingLut3D>>,
    #[serde(default)]
    pub sumie: SumieSettings,
    #[serde(default)]
    pub environment: EnvironmentSettings,
    #[serde(default)]
    pub lighting: LightingSettings,
    /// Studio-wide lightweight render pipeline, 3-ring view-range, and V-Fog settings (`studio/config`).
    #[serde(default)]
    pub studio_render_config: StudioRenderConfig,
    /// Explicit `.tesselstudio` workspace flag enabling strict `MainGroup -> ChildGroup -> Object`
    /// domain invariants even while the scene is empty or Clay Pass is toggled off.
    #[serde(default)]
    pub studio_workspace: bool,
    /// Non-serialized flag marking an isolated Virtual Studio editing tab where single-group
    /// authoring is temporarily relaxed until merged back into Main Studio.
    #[serde(skip)]
    pub(crate) virtual_studio_isolated: bool,
    /// Internal non-serialized guard bypass used exclusively by managed core commands
    /// (`Command::CreateInStudioChildGroup`) during atomic child insertion.
    #[serde(skip)]
    pub(crate) bypass_studio_create_guard: bool,
    /// Reentrancy depth counter for the centralized Studio Invariant Gate so post-invariant checks
    /// run atomically at the outermost command/transaction boundary (`TS1`).
    #[serde(skip)]
    pub(crate) studio_gate_depth: usize,
    /// Node IDs explicitly locked against edits, reparenting, transforms, and deletion (`TS1`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub locked_nodes: BTreeSet<NodeId>,
    /// Modular per-group render, occlusion, batching, collision, and `type_file` index (`studio/ref`).
    #[serde(default)]
    pub render_refs: BTreeMap<GroupPath, RenderRefEntry>,
    /// Strict read-only `View Renderer` walkthrough lock state (`§5.1`).
    #[serde(default)]
    pub view_renderer: ViewRendererState,
    /// Optional non-destructive solo group filter for `View Renderer` review (`TS7`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solo_group: Option<GroupPath>,
    /// Real-time GPU architectural section clipping plane (`TS7`).
    #[serde(default)]
    pub section_plane: super::studio::SectionPlaneState,
    pub nodes: BTreeMap<NodeId, SceneNode>,
    pub pixel_canvases: BTreeMap<NodeId, PixelCanvas>,
    pub voxel_volumes: BTreeMap<NodeId, VoxelVolume>,
    /// Optional multi-frame Voxel Flipbook / Frame-Swap animations keyed by `VoxelVolume` `NodeId` (`RV-02`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub voxel_flipbooks: BTreeMap<NodeId, crate::voxel::VoxelFlipbook>,
    pub lowpoly_meshes: BTreeMap<NodeId, Arc<PolyMesh>>,
    #[serde(default)]
    pub scene_lights: BTreeMap<NodeId, super::light::SceneLight>,
    #[serde(default)]
    pub decals: BTreeMap<NodeId, super::decal::DecalNode>,
    /// Reusable named custom RGBA albedo textures for projected decals keyed by `DecalNode::texture_id` (`AR3.3`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub decal_textures: BTreeMap<String, crate::mesh::MeshTexture>,
    /// Reusable named custom tangent-space normal maps for projected decals keyed by `DecalNode::texture_id` (`AR3.3`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub decal_normal_maps: BTreeMap<String, crate::mesh::MeshTexture>,
    pub character_rig: Option<CharacterRig>,
    /// Group-scoped isolated `CharacterRig`s keyed by unique `rig_id` (`TS5`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub scoped_rigs: BTreeMap<String, super::sequencer::ScopedRig>,
    /// Synchronized multi-rig & `SceneClip` Master Sequencer timeline (`TS5`).
    #[serde(
        default,
        skip_serializing_if = "super::sequencer::MasterSequencerState::is_empty"
    )]
    pub master_sequencer: super::sequencer::MasterSequencerState,
    /// Standalone scene-level animation clips (node transforms, visibility, morphs, camera, events)
    /// independent of [`CharacterRig`] (`CH-01`).
    #[serde(
        default,
        skip_serializing_if = "super::animation::SceneAnimationState::is_empty"
    )]
    pub scene_animation: super::animation::SceneAnimationState,
    pub selected_node: Option<NodeId>,
    pub selected_face: Option<FaceId>,
    pub selected_bone: Option<BoneId>,
    next_node_id: u64,
    pub revision: u64,
    pub dirty_viewport: bool,
    #[serde(skip, default = "SceneUid::next")]
    scene_uid: SceneUid,
    #[serde(skip, default = "SceneGenerationCounters::new")]
    generations: SceneGenerationCounters,
    #[serde(skip, default)]
    cached_world_matrices: CachedWorldMatrices,
}

/// Transparent cached world-matrix table excluded from serialization and logical equality (`A5`).
#[derive(Debug, Default)]
struct CachedWorldMatrices(OnceLock<WorldMatrixTable>);

impl Clone for CachedWorldMatrices {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for CachedWorldMatrices {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

/// Monotonic domain generation counters (`A3`) excluded from serialization and logical equality,
/// enabling O(1) idle frame & subsystem cache checks without per-frame FNV hashing.
#[derive(Debug, Clone, Copy)]
struct SceneGenerationCounters {
    render_settings: u64,
    geometry: u64,
    transform: u64,
    lighting: u64,
}

impl SceneGenerationCounters {
    pub const fn new() -> Self {
        Self {
            render_settings: 1,
            geometry: 1,
            transform: 1,
            lighting: 1,
        }
    }

    fn advance_past(&mut self, other: &Self) {
        self.render_settings = self
            .render_settings
            .max(other.render_settings)
            .saturating_add(1);
        self.geometry = self.geometry.max(other.geometry).saturating_add(1);
        self.transform = self.transform.max(other.transform).saturating_add(1);
        self.lighting = self.lighting.max(other.lighting).saturating_add(1);
    }
}

impl PartialEq for SceneGenerationCounters {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

/// Process-unique monotonic scene identity excluded from serialization and logical equality,
/// used by renderer caches to distinguish freshly created or loaded scenes sharing `revision`.
#[derive(Debug)]
struct SceneUid(u64);

impl Clone for SceneUid {
    fn clone(&self) -> Self {
        Self::next()
    }
}

impl SceneUid {
    pub fn next() -> Self {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self(COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl PartialEq for SceneUid {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

fn default_light_azimuth() -> f32 {
    0.72
}

fn default_light_elevation() -> f32 {
    0.92
}

fn default_pixel_brush_size() -> u8 {
    1
}

fn default_voxel_ellipsoid_radius() -> u8 {
    2
}

fn default_lowpoly_brush_radius() -> f32 {
    10.0
}

fn default_proportional_edit_radius() -> f32 {
    0.75
}

fn default_sculpt_radius() -> f32 {
    0.35
}

fn default_sculpt_strength() -> f32 {
    0.5
}

fn default_weight_brush_radius() -> f32 {
    0.35
}

fn default_weight_brush_strength() -> f32 {
    0.5
}

impl SceneState {
    pub fn new() -> Self {
        let active_color = PaletteIndex::DEFAULT_ACTIVE;
        Self {
            active_mode: AppMode::Voxel,
            unit_scale: 0.1,
            light_azimuth: default_light_azimuth(),
            light_elevation: default_light_elevation(),
            shading_mode: ViewportShadingMode::Pbr,
            draft_mode: false,
            palette: Palette::studio_default(),
            group_palettes: BTreeMap::new(),
            studio_scenarios: super::scenario::StudioScenarioState::default(),
            active_color,
            pixel_tool: PixelTool::Pencil,
            pixel_symmetry: Symmetry2D::default(),
            pixel_brush_size: default_pixel_brush_size(),
            pixel_shape_filled: false,
            pixel_fill_global: false,
            pixel_selection: None,
            pixel_clipboard: None,
            voxel_tool: VoxelTool::Place,
            voxel_symmetry: Symmetry3D::default(),
            voxel_ellipsoid_radius: default_voxel_ellipsoid_radius(),
            lowpoly_paint_mode: false,
            lowpoly_mirror_x: false,
            lowpoly_brush_radius: default_lowpoly_brush_radius(),
            mesh_edit_mode: MeshEditMode::Object,
            mesh_sub_element_mode: SubElementMode::Face,
            mesh_selection: MeshSelection::default(),
            proportional_edit_enabled: false,
            proportional_edit_radius: default_proportional_edit_radius(),
            proportional_edit_falloff: ProportionalFalloff::Smooth,
            sculpt_mode: false,
            sculpt_brush: crate::mesh::SculptBrushKind::Smooth,
            sculpt_falloff: crate::mesh::SculptFalloff::Smooth,
            sculpt_radius: default_sculpt_radius(),
            sculpt_strength: default_sculpt_strength(),
            weight_paint_mode: false,
            weight_brush_radius: default_weight_brush_radius(),
            weight_brush_strength: default_weight_brush_strength(),
            stick_gizmo: crate::character::StickGizmoSettings::default(),
            lookdev_preset: LookDevPreset::Daylight,
            camera_bookmarks: Vec::new(),
            reference_planes: Vec::new(),
            node_extras: BTreeMap::new(),
            collision_hulls: BTreeMap::new(),
            mesh_instances: BTreeMap::new(),
            mesh_instance_tints: BTreeMap::new(),
            node_material_overrides: BTreeMap::new(),
            npr_look: NprLookParams::default(),
            post_process: PostProcessSettings::default(),
            color_grading_lut: None,
            sumie: SumieSettings::default(),
            environment: EnvironmentSettings::default(),
            lighting: LightingSettings::default(),
            studio_render_config: StudioRenderConfig::default(),
            studio_workspace: false,
            virtual_studio_isolated: false,
            bypass_studio_create_guard: false,
            studio_gate_depth: 0,
            locked_nodes: BTreeSet::new(),
            render_refs: BTreeMap::new(),
            view_renderer: ViewRendererState::default(),
            solo_group: None,
            section_plane: super::studio::SectionPlaneState::default(),
            nodes: BTreeMap::new(),
            pixel_canvases: BTreeMap::new(),
            voxel_volumes: BTreeMap::new(),
            voxel_flipbooks: BTreeMap::new(),
            lowpoly_meshes: BTreeMap::new(),
            scene_lights: BTreeMap::new(),
            decals: BTreeMap::new(),
            decal_textures: BTreeMap::new(),
            decal_normal_maps: BTreeMap::new(),
            character_rig: None,
            scoped_rigs: BTreeMap::new(),
            master_sequencer: super::sequencer::MasterSequencerState::default(),
            scene_animation: super::animation::SceneAnimationState::default(),
            selected_node: None,
            selected_face: None,
            selected_bone: None,
            next_node_id: 1,
            revision: 0,
            dirty_viewport: true,
            scene_uid: SceneUid::next(),
            generations: SceneGenerationCounters::new(),
            cached_world_matrices: CachedWorldMatrices::default(),
        }
    }

    /// Process-unique monotonic identifier distinguishing independent `SceneState` instances.
    pub const fn scene_uid(&self) -> u64 {
        self.scene_uid.0
    }

    /// Resolves the effective [`Palette`] for `group_path` (checking its enclosing `MainGroup`'s
    /// dedicated namespace in `group_palettes`, falling back to global `self.palette`, `TS4`).
    pub fn palette_for_group(&self, group_path: &GroupPath) -> &Palette {
        group_path
            .studio_main_group()
            .and_then(|main_gp| self.group_palettes.get(&main_gp))
            .unwrap_or(&self.palette)
    }

    /// Resolves the effective [`super::studio::GroupLoadState`] for `group_path`, inheriting
    /// restrictive `Unloaded` / `ProxyBbox` states from its enclosing `MainGroup` (`TS6`).
    pub fn effective_group_load_state(
        &self,
        group_path: &GroupPath,
    ) -> super::studio::GroupLoadState {
        let own = self
            .render_refs
            .get(group_path)
            .map(|e| e.load_state)
            .unwrap_or_default();
        let parent_state = group_path
            .studio_main_group()
            .filter(|main_gp| main_gp != group_path)
            .and_then(|main_gp| self.render_refs.get(&main_gp))
            .map(|e| e.load_state)
            .unwrap_or_default();
        super::studio::GroupLoadState::combine_effective(parent_state, own)
    }

    /// Resolves the effective [`super::studio::GroupLoadState`] for `node_id` via its owning group (`TS6`).
    pub fn effective_node_load_state(&self, node_id: NodeId) -> super::studio::GroupLoadState {
        self.group_path_for_node(node_id)
            .map(|gp| self.effective_group_load_state(gp))
            .unwrap_or_default()
    }

    /// Returns `true` when `node_id`'s owning group is in `GroupLoadState::Loaded` (`TS6`).
    pub fn is_node_payload_loaded(&self, node_id: NodeId) -> bool {
        self.effective_node_load_state(node_id).is_loaded()
    }

    /// Returns `true` when `group_path` passes the active non-destructive `solo_group` filter (`TS7`).
    /// Soloing a `MainGroup` keeps all of its descendant `ChildGroup`s visible.
    pub fn is_group_visible_under_solo(&self, group_path: &GroupPath) -> bool {
        let Some(ref solo) = self.solo_group else {
            return true;
        };
        if group_path == solo {
            return true;
        }
        solo.is_studio_main_group() && group_path.studio_main_group().as_ref() == Some(solo)
    }

    /// Returns `true` when `node_id` passes the active non-destructive `solo_group` filter (`TS7`).
    pub fn is_node_visible_under_solo(&self, node_id: NodeId) -> bool {
        if self.solo_group.is_none() {
            return true;
        }
        self.group_path_for_node(node_id)
            .is_some_and(|gp| self.is_group_visible_under_solo(gp))
    }

    /// Returns `true` when `group_path` has at least one geometry/voxel/pixel node whose heavy
    /// in-memory payload has been evicted (`TS6`).
    pub fn group_has_evicted_payloads(&self, group_path: &GroupPath) -> bool {
        let Some(entry) = self.render_refs.get(group_path) else {
            return false;
        };
        entry.member_node_ids.iter().any(|nid| {
            let Some(node) = self.nodes.get(nid) else {
                return false;
            };
            match node.kind {
                NodeKind::PolyMesh => !self.lowpoly_meshes.contains_key(nid),
                NodeKind::VoxelVolume => !self.voxel_volumes.contains_key(nid),
                NodeKind::PixelCanvas => !self.pixel_canvases.contains_key(nid),
                _ => false,
            }
        })
    }

    /// Evicts heavy geometry/voxel/pixel payloads from RAM for `group_path` (and its ChildGroups
    /// when `group_path` is a `MainGroup`) whenever its effective load state is `ProxyBbox` or
    /// `Unloaded`, while preserving `nodes`, `render_refs`, `world_aabb`, and `CausalGraph` metadata (`TS6`).
    pub fn evict_unloaded_group_payloads(&mut self, group_path: &GroupPath) -> usize {
        let target_groups: Vec<GroupPath> = self
            .render_refs
            .keys()
            .filter(|gp| {
                (*gp == group_path
                    || (group_path.is_studio_main_group()
                        && gp.studio_main_group().as_ref() == Some(group_path)))
                    && !self.effective_group_load_state(gp).is_loaded()
            })
            .cloned()
            .collect();
        let mut evicted = 0usize;
        for gp in target_groups {
            let member_ids: Vec<NodeId> = self
                .render_refs
                .get(&gp)
                .map(|e| e.member_node_ids.iter().copied().collect())
                .unwrap_or_default();
            for nid in member_ids {
                if self.lowpoly_meshes.remove(&nid).is_some() {
                    evicted += 1;
                }
                if self.voxel_volumes.remove(&nid).is_some() {
                    evicted += 1;
                }
                self.voxel_flipbooks.remove(&nid);
                if self.pixel_canvases.remove(&nid).is_some() {
                    evicted += 1;
                }
            }
        }
        if evicted > 0 {
            self.bump_geometry_gen();
            self.dirty_viewport = true;
        }
        evicted
    }

    /// Resolves the effective [`Palette`] for `node_id` based on its owning `MainGroup` (`TS4`).
    pub fn palette_for_node(&self, node_id: NodeId) -> &Palette {
        self.group_path_for_node(node_id)
            .map(|gp| self.palette_for_group(gp))
            .unwrap_or(&self.palette)
    }

    /// Returns `true` when `node_id` belongs to a `MainGroup` with a dedicated `group_palettes` namespace (`TS4`).
    pub fn has_group_palette_override(&self, node_id: NodeId) -> bool {
        self.group_path_for_node(node_id)
            .and_then(GroupPath::studio_main_group)
            .is_some_and(|main_gp| self.group_palettes.contains_key(&main_gp))
    }

    /// Looks up a single [`crate::palette::PaletteEntry`] for `node_id`, checking the node's
    /// `MainGroup` namespace first and falling back to global `self.palette` (`TS4`).
    pub fn palette_entry_for_node(
        &self,
        node_id: NodeId,
        index: PaletteIndex,
    ) -> Option<&crate::palette::PaletteEntry> {
        if let Some(main_gp) = self
            .group_path_for_node(node_id)
            .and_then(GroupPath::studio_main_group)
        {
            if let Some(gpal) = self.group_palettes.get(&main_gp) {
                if let Some(entry) = gpal.get(index) {
                    return Some(entry);
                }
            }
        }
        self.palette.get(index)
    }

    /// Resolves non-destructive visibility override for `node_id` from the active Studio Scenario
    /// (ChildGroup override takes precedence over enclosing MainGroup override, `TS4`).
    pub fn effective_scenario_visibility_for_node(&self, node_id: NodeId) -> Option<bool> {
        let sc = self.studio_scenarios.active()?;
        if sc.group_visibility.is_empty() {
            return None;
        }
        let gp = self.group_path_for_node(node_id)?;
        if let Some(&vis) = sc.group_visibility.get(gp) {
            return Some(vis);
        }
        gp.studio_main_group()
            .and_then(|main_gp| sc.group_visibility.get(&main_gp).copied())
    }

    /// Computes effective [`NodeMaterialOverride`] for `node_id`, non-destructively composing base
    /// `node_material_overrides` with any active Studio Scenario group override (`TS4`).
    pub fn effective_node_material_override(&self, node_id: NodeId) -> NodeMaterialOverride {
        let base = self
            .node_material_overrides
            .get(&node_id)
            .copied()
            .unwrap_or_default();
        let Some(sc) = self.studio_scenarios.active() else {
            return base;
        };
        if sc.group_material_overrides.is_empty() {
            return base;
        }
        let Some(gp) = self.group_path_for_node(node_id) else {
            return base;
        };
        let group_ov = sc.group_material_overrides.get(gp).copied().or_else(|| {
            gp.studio_main_group()
                .and_then(|mg| sc.group_material_overrides.get(&mg).copied())
        });
        let Some(gov) = group_ov else {
            return base;
        };
        NodeMaterialOverride {
            color_tint: [
                (base.color_tint[0] * gov.color_tint[0]).clamp(0.0, 2.0),
                (base.color_tint[1] * gov.color_tint[1]).clamp(0.0, 2.0),
                (base.color_tint[2] * gov.color_tint[2]).clamp(0.0, 2.0),
            ],
            roughness_offset: (base.roughness_offset + gov.roughness_offset).clamp(-1.0, 1.0),
            wrap_sss_strength: if gov.wrap_sss_strength > 1e-4 {
                gov.wrap_sss_strength
            } else {
                base.wrap_sss_strength
            },
            sss_tint: if gov.wrap_sss_strength > 1e-4 {
                gov.sss_tint
            } else {
                base.sss_tint
            },
            fresnel_fade_power: if gov.fresnel_fade_power > 1e-4 {
                gov.fresnel_fade_power
            } else {
                base.fresnel_fade_power
            },
            dissolve_noise_scale: if gov.dissolve_threshold > 1e-4 {
                gov.dissolve_noise_scale
            } else {
                base.dissolve_noise_scale
            },
            dissolve_threshold: base.dissolve_threshold.max(gov.dissolve_threshold),
            dissolve_edge_width: if gov.dissolve_edge_width > 1e-4 {
                gov.dissolve_edge_width
            } else {
                base.dissolve_edge_width
            },
            dissolve_edge_color: if gov.dissolve_edge_width > 1e-4 {
                gov.dissolve_edge_color
            } else {
                base.dissolve_edge_color
            },
            dissolve_edge_intensity: if gov.dissolve_edge_width > 1e-4 {
                gov.dissolve_edge_intensity
            } else {
                base.dissolve_edge_intensity
            },
        }
    }

    /// Resolves effective `(light_azimuth, light_elevation, lighting, environment, post_process)`
    /// overlaying the active Studio Scenario non-destructively on top of base scene settings (`TS4`).
    pub fn effective_lighting_and_env(
        &self,
    ) -> (
        f32,
        f32,
        LightingSettings,
        EnvironmentSettings,
        PostProcessSettings,
    ) {
        if let Some(sc) = self.studio_scenarios.active() {
            (
                sc.light_azimuth.unwrap_or(self.light_azimuth),
                sc.light_elevation.unwrap_or(self.light_elevation),
                sc.lighting.unwrap_or(self.lighting),
                sc.environment.unwrap_or(self.environment),
                sc.post_process.unwrap_or(self.post_process),
            )
        } else {
            (
                self.light_azimuth,
                self.light_elevation,
                self.lighting,
                self.environment,
                self.post_process,
            )
        }
    }

    /// Resolves `(custom_albedo, normal_map)` textures for a projected decal (`AR3.3`), preferring
    /// inline `DecalNode::{custom_texture, normal_map}` over shared `SceneState::{decal_textures, decal_normal_maps}`
    /// entries keyed by `DecalNode::texture_id`.
    pub fn resolve_decal_textures<'a>(
        &'a self,
        decal: &'a super::decal::DecalNode,
    ) -> (
        Option<&'a crate::mesh::MeshTexture>,
        Option<&'a crate::mesh::MeshTexture>,
    ) {
        let albedo = decal.custom_texture.as_ref().or_else(|| {
            decal
                .texture_id
                .as_deref()
                .and_then(|id| self.decal_textures.get(id))
        });
        let normal = decal.normal_map.as_ref().or_else(|| {
            decal
                .texture_id
                .as_deref()
                .and_then(|id| self.decal_normal_maps.get(id))
        });
        (albedo, normal)
    }

    /// Monotonic generation counter for environment, lighting, post-process, Sumi-e, look-dev,
    /// shading/draft mode, and scene light nodes (`A3`).
    pub const fn render_settings_gen(&self) -> u64 {
        self.generations.render_settings
    }

    /// Monotonic generation counter for node graph, meshes, voxels, canvases, palette, and rig (`A3`).
    pub const fn geometry_gen(&self) -> u64 {
        self.generations.geometry
    }

    /// Monotonic generation counter for node transforms and parent hierarchy changes (`A3`).
    pub const fn transform_gen(&self) -> u64 {
        self.generations.transform
    }

    /// Monotonic generation counter for directional sun angles, studio lighting, environment, and lights (`A3`).
    pub const fn lighting_gen(&self) -> u64 {
        self.generations.lighting
    }

    pub(crate) fn bump_render_settings_gen(&mut self) {
        self.generations.render_settings = self.generations.render_settings.saturating_add(1);
    }

    pub(crate) fn bump_geometry_gen(&mut self) {
        self.generations.geometry = self.generations.geometry.saturating_add(1);
    }

    pub(crate) fn bump_transform_gen(&mut self) {
        self.generations.transform = self.generations.transform.saturating_add(1);
        self.cached_world_matrices = CachedWorldMatrices::default();
    }

    pub(crate) fn bump_lighting_gen(&mut self) {
        self.generations.lighting = self.generations.lighting.saturating_add(1);
    }

    /// Invalidates the lazy cached world-matrix table after direct `nodes` field mutations (`A5`).
    pub fn invalidate_world_matrix_cache(&mut self) {
        self.cached_world_matrices = CachedWorldMatrices::default();
    }

    /// Returns a lazily-populated, memoized world-matrix table for live node transforms (`A5`).
    ///
    /// Automatically invalidated whenever `transform_gen` advances via the Command Bus,
    /// `preview_node_transform`, `advance_animation_playback`, or `mark_modified`.
    pub fn cached_world_matrices(&self) -> &WorldMatrixTable {
        self.cached_world_matrices
            .0
            .get_or_init(|| WorldMatrixTable::build(self, true))
    }

    /// Builds a fresh standalone [`WorldMatrixTable`] for either live or rest-pose transforms (`A5`).
    pub fn build_world_matrix_table(&self, apply_anim_overrides: bool) -> WorldMatrixTable {
        WorldMatrixTable::build(self, apply_anim_overrides)
    }

    /// Returns `true` when strict read-only `View Renderer` walkthrough mode is active (`§5.1`).
    pub const fn is_view_renderer_locked(&self) -> bool {
        self.view_renderer.active
    }

    /// Returns `true` when `node_id` itself is explicitly locked (`TS1`).
    pub fn is_node_locked(&self, node_id: NodeId) -> bool {
        self.locked_nodes.contains(&node_id)
    }

    /// Returns `true` when `group_path` (or its enclosing studio `MainGroup`, or their anchor root
    /// nodes) is locked against mutations (`TS1`).
    pub fn is_group_effectively_locked(&self, group_path: &GroupPath) -> bool {
        if let Some(entry) = self.render_refs.get(group_path) {
            if entry.locked
                || entry
                    .root_node_id
                    .is_some_and(|rid| self.locked_nodes.contains(&rid))
            {
                return true;
            }
        }
        if let Some(main_gp) = group_path.studio_main_group() {
            if &main_gp != group_path {
                if let Some(main_entry) = self.render_refs.get(&main_gp) {
                    if main_entry.locked
                        || main_entry
                            .root_node_id
                            .is_some_and(|rid| self.locked_nodes.contains(&rid))
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Returns `true` when `node_id`, any ancestor in its parent chain, or its owning studio
    /// `ChildGroup`/`MainGroup` is locked against mutations (`TS1`).
    pub fn is_node_effectively_locked(&self, node_id: NodeId) -> bool {
        let mut curr = Some(node_id);
        let mut hops = 0usize;
        while let Some(nid) = curr {
            if hops >= MAX_NODE_HIERARCHY_DEPTH {
                break;
            }
            if self.locked_nodes.contains(&nid) {
                return true;
            }
            curr = self.nodes.get(&nid).and_then(|n| n.parent);
            hops += 1;
        }
        if let Some(gp) = self.group_path_for_node(node_id) {
            if self.is_group_effectively_locked(gp) {
                return true;
            }
        }
        false
    }

    /// Returns `true` if any node or registered studio group in the scene is currently locked (`TS1`).
    pub fn has_any_locked_node_or_group(&self) -> bool {
        !self.locked_nodes.is_empty() || self.render_refs.values().any(|e| e.locked)
    }

    /// Returns `true` when this scene is a `.tesselstudio` assembly workspace governed by strict
    /// `MainGroup -> ChildGroup -> Object` hierarchy invariants (excluding isolated Virtual Studio tabs).
    pub fn is_studio_workspace(&self) -> bool {
        if self.virtual_studio_isolated {
            return false;
        }
        self.studio_workspace || self.render_refs.keys().any(GroupPath::is_studio_group)
    }

    /// Updates `View Renderer` walkthrough state without polluting Undo/Redo (ephemeral viewport toggle).
    pub fn set_view_renderer_state(&mut self, state: ViewRendererState) {
        self.view_renderer = state;
        self.bump_render_settings_gen();
        self.dirty_viewport = true;
    }

    /// Validates whether `kind` is allowed under `group_path`'s registered `type_file` contract.
    pub fn validate_node_for_group(
        &self,
        group_path: &GroupPath,
        kind: NodeKind,
    ) -> Result<(), CoreError> {
        let entry = self
            .render_refs
            .get(group_path)
            .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
        if !entry.type_file.allows_node_kind(kind) {
            return Err(CoreError::GroupTypeMismatch {
                group_path: group_path.to_string(),
                expected: entry.type_file.to_string(),
                kind,
            });
        }
        Ok(())
    }

    /// Resolves the most specific modular [`GroupPath`] owning `node_id`, checking direct
    /// membership first and then walking `parent` ancestors up to [`MAX_NODE_HIERARCHY_DEPTH`].
    pub fn group_path_for_node(&self, node_id: NodeId) -> Option<&GroupPath> {
        let mut curr = Some(node_id);
        let mut hops = 0usize;
        while let Some(nid) = curr {
            if hops >= MAX_NODE_HIERARCHY_DEPTH {
                break;
            }
            if let Some((path, _)) = self
                .render_refs
                .iter()
                .filter(|(_, entry)| {
                    entry.member_node_ids.contains(&nid) || entry.root_node_id == Some(nid)
                })
                .max_by(|(pa, _), (pb, _)| {
                    pa.depth()
                        .cmp(&pb.depth())
                        .then_with(|| pa.as_str().cmp(pb.as_str()))
                })
            {
                return Some(path);
            }
            curr = self.nodes.get(&nid).and_then(|n| n.parent);
            hops += 1;
        }
        None
    }

    /// Resolves the [`RenderRefEntry`] owning `node_id`, if any.
    pub fn render_ref_for_node(&self, node_id: NodeId) -> Option<&RenderRefEntry> {
        let path = self.group_path_for_node(node_id)?;
        self.render_refs.get(path)
    }

    /// Resolves the active `GroupTypeFile` for this scene without silently downgrading
    /// medium/high polygonal scenes to `LowPoly` (`PE-01`, `PE-05`).
    ///
    /// Resolution order:
    /// 1. Owning group of `selected_node`, if registered in `render_refs`.
    /// 2. Standalone asset root (`group-scene`), if present in `render_refs`.
    /// 3. Highest compatible tier among registered `render_refs` (preserving `LowMidPoly` /
    ///    `MidPoly` / `MidHighPoly` in `.tesselstudio` scenes where `group-scene` is absent).
    /// 4. Mode default (`default_type_file_for_mode(self.active_mode)`) only when `render_refs` is empty.
    pub fn active_type_file(&self) -> GroupTypeFile {
        if let Some(entry) = self
            .selected_node
            .and_then(|nid| self.render_ref_for_node(nid))
        {
            return entry.type_file;
        }
        if let Some(entry) = self.render_refs.get(&GroupPath::single_asset_root()) {
            return entry.type_file;
        }
        if !self.render_refs.is_empty() {
            match self.active_mode {
                AppMode::Poly | AppMode::Character => {
                    if let Some(highest_poly) = self
                        .render_refs
                        .values()
                        .map(|e| e.type_file)
                        .filter(|tf| tf.is_poly())
                        .max()
                    {
                        return highest_poly;
                    }
                }
                AppMode::Pixel => {
                    return GroupTypeFile::Pixel;
                }
                AppMode::Voxel => {
                    return GroupTypeFile::Voxel;
                }
            }
            if let Some(highest) = self.render_refs.values().map(|e| e.type_file).max() {
                return highest;
            }
        }
        super::studio::default_type_file_for_mode(self.active_mode)
    }

    /// Resolves the active `type_file` for a standalone `.tessel` asset scene (`group-scene`),
    /// preserving any registered group tier before falling back to `active_mode` (`MF5d`, `PE-05`).
    pub fn single_asset_type_file(&self) -> GroupTypeFile {
        if let Some(entry) = self.render_refs.get(&GroupPath::single_asset_root()) {
            return entry.type_file;
        }
        if !self.render_refs.is_empty() {
            return self.active_type_file();
        }
        super::studio::default_type_file_for_mode(self.active_mode)
    }

    /// Resolves the [`GroupTypeFile`] governing `node_id` (its owning group, or the scene's active tier).
    pub fn resolve_node_type_file(&self, node_id: NodeId) -> GroupTypeFile {
        self.render_ref_for_node(node_id)
            .map(|entry| entry.type_file)
            .unwrap_or_else(|| self.active_type_file())
    }

    /// Tier-aware display label for `self.active_mode` (`PE-01`, `PE-02`).
    pub fn active_mode_label(&self) -> &'static str {
        self.active_mode
            .label_for_tier(Some(self.active_type_file()))
    }

    /// Resolves the default preflight triangle budget for the current scene based on its active
    /// polygonal tier(s) (`10k` / `30k` / `100k` / `250k`), never defaulting higher tiers down to
    /// `10_000` (`PE-05`, `RA-04`).
    pub fn active_preflight_max_triangles(&self) -> usize {
        if let Some(max_poly_cap) = self
            .render_refs
            .values()
            .filter(|e| e.type_file.is_poly())
            .map(|e| e.type_file.max_triangles_per_mesh())
            .max()
        {
            if max_poly_cap > 0 {
                return max_poly_cap;
            }
        }
        self.active_type_file().preflight_default_max_triangles()
    }

    /// Returns `Some(type_file)` when this scene is explicitly locked as a standalone `.tessel`
    /// single-group asset (`render_refs` contains exclusively `group-scene`) (`MF6`).
    pub fn standalone_asset_type_file_lock(&self) -> Option<GroupTypeFile> {
        if self.render_refs.len() == 1 {
            self.render_refs
                .get(&GroupPath::single_asset_root())
                .map(|entry| entry.type_file)
        } else {
            None
        }
    }

    /// Marks every [`RenderRefEntry`] owning any node in `node_ids` dirty and recomputes only
    /// those touched groups' accumulative `world_aabb` (`MF6`).
    pub fn mark_render_refs_dirty_for_nodes(&mut self, node_ids: &[NodeId]) -> Vec<GroupPath> {
        if self.render_refs.is_empty() || node_ids.is_empty() {
            return Vec::new();
        }
        let mut touched = std::collections::BTreeSet::new();
        for &nid in node_ids {
            if let Some(gp) = self.group_path_for_node(nid) {
                touched.insert(gp.clone());
            }
        }
        let touched_vec: Vec<GroupPath> = touched.into_iter().collect();
        for gp in &touched_vec {
            if let Some(entry) = self.render_refs.get_mut(gp) {
                entry.dirty = true;
            }
            let _ = self.recompute_render_ref_bounds(gp);
        }
        touched_vec
    }

    /// Recomputes and stores the accumulative `world_aabb` for `group_path` using cached world matrices.
    pub fn recompute_render_ref_bounds(
        &mut self,
        group_path: &GroupPath,
    ) -> Option<(glam::Vec3, glam::Vec3)> {
        let (root_id, members) = {
            let entry = self.render_refs.get(group_path)?;
            (entry.root_node_id, entry.member_node_ids.clone())
        };
        let table = WorldMatrixTable::build(self, true);
        let mut wmin = glam::Vec3::splat(f32::INFINITY);
        let mut wmax = glam::Vec3::splat(f32::NEG_INFINITY);
        let mut any = false;
        let mut visit = |nid: NodeId| {
            if let Some((nmin, nmax)) = self.node_world_bounds_with_table(nid, &table) {
                wmin = wmin.min(nmin);
                wmax = wmax.max(nmax);
                any = true;
            }
        };
        if let Some(rid) = root_id {
            visit(rid);
        }
        for mid in members {
            visit(mid);
        }
        let bounds = (any && wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax))?;
        if let Some(entry) = self.render_refs.get_mut(group_path) {
            entry.set_world_aabb(bounds.0, bounds.1);
        }
        Some(bounds)
    }

    /// Replaces this scene's contents with `next` while preserving `self.scene_uid` and ensuring
    /// `revision` and domain generation counters never move backward (used by in-project checkpoint
    /// restore & undo so live GUI keeps its open file path, camera, and dirty tracking intact).
    pub(crate) fn replace_preserving_uid(&mut self, mut next: SceneState) {
        let preserved_uid = SceneUid(self.scene_uid.0);
        let floor_rev = self.revision;
        let mut merged_gens = self.generations;
        merged_gens.advance_past(&next.generations);
        next.scene_uid = preserved_uid;
        next.revision = floor_rev.max(next.revision);
        next.generations = merged_gens;
        next.dirty_viewport = true;
        next.cached_world_matrices = CachedWorldMatrices::default();
        *self = next;
    }

    pub const fn next_node_id(&self) -> u64 {
        self.next_node_id
    }

    /// Synchronizes `next_node_id` after modular bundle deserialization so newly allocated IDs
    /// never collide with any existing node in the scene.
    pub fn sync_next_node_id(&mut self, min_next: u64) {
        let max_existing = self
            .nodes
            .keys()
            .chain(self.pixel_canvases.keys())
            .chain(self.voxel_volumes.keys())
            .chain(self.lowpoly_meshes.keys())
            .chain(self.scene_lights.keys())
            .chain(self.decals.keys())
            .map(|id| id.0)
            .max()
            .unwrap_or(0);
        self.next_node_id = min_next.max(max_existing.saturating_add(1)).max(1);
    }

    pub fn allocate_node_id(&mut self) -> NodeId {
        let id = NodeId(self.next_node_id);
        self.next_node_id = self.next_node_id.saturating_add(1);
        id
    }

    /// Rewinds `next_node_id` when undoing the most recently allocated node so Redo reproduces the exact ID.
    pub(crate) fn rollback_node_id(&mut self, id: NodeId) {
        if self.next_node_id == id.0.saturating_add(1) {
            self.next_node_id = id.0;
        }
    }

    pub fn mark_modified(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.bump_render_settings_gen();
        self.bump_geometry_gen();
        self.bump_transform_gen();
        self.bump_lighting_gen();
        self.dirty_viewport = true;
    }

    /// Advances `revision` and `dirty_viewport` after Command Bus mutations that already
    /// bumped exact domain generation counters via `bump_generation_counters_for_delta`.
    pub(crate) fn mark_command_revision(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.dirty_viewport = true;
    }

    // --- Ephemeral UI & Viewport Preview Mutators (non-undoable by design) ---

    pub fn set_pixel_tool(&mut self, tool: PixelTool) {
        self.pixel_tool = tool;
    }

    pub fn toggle_pixel_symmetry_x(&mut self) {
        self.pixel_symmetry.x = !self.pixel_symmetry.x;
    }

    pub fn toggle_pixel_symmetry_y(&mut self) {
        self.pixel_symmetry.y = !self.pixel_symmetry.y;
    }

    pub fn set_pixel_brush_size(&mut self, size: u8) {
        self.pixel_brush_size = size.clamp(1, MAX_PIXEL_BRUSH_SIZE);
    }

    pub fn set_pixel_shape_filled(&mut self, filled: bool) {
        self.pixel_shape_filled = filled;
    }

    pub fn set_pixel_fill_global(&mut self, global: bool) {
        self.pixel_fill_global = global;
    }

    pub fn set_pixel_selection(&mut self, rect: Option<PixelRect>) {
        self.pixel_selection = rect.filter(|r| !r.is_empty());
    }

    pub fn set_active_color(&mut self, color: PaletteIndex) {
        self.active_color = color;
    }

    pub fn select_face_ui(&mut self, face: Option<FaceId>) {
        self.selected_face = face;
        self.mesh_selection.set_single_face(face);
        self.dirty_viewport = true;
    }

    /// Returns the active edited [`NodeId`] when Low-Poly Edit Mode is active on a valid mesh node (`UX3`).
    pub fn edit_mode_mesh_node(&self) -> Option<NodeId> {
        if self.active_mode != AppMode::Poly
            || self.mesh_edit_mode != MeshEditMode::Edit
            || self.is_view_renderer_locked()
        {
            return None;
        }
        self.selected_node
            .filter(|id| self.lowpoly_meshes.contains_key(id))
    }

    /// Returns `true` when Low-Poly sub-element Edit Mode (`Vertex`/`Edge`/`Face`) is active (`UX3`).
    pub fn is_mesh_edit_active(&self) -> bool {
        self.edit_mode_mesh_node().is_some()
    }

    /// Switches Low-Poly between [`MeshEditMode::Object`] and [`MeshEditMode::Edit`] (`UX3`).
    /// Entering Edit Mode requires a selected `PolyMesh` node (returns `false` if unavailable).
    pub fn set_mesh_edit_mode(&mut self, mode: MeshEditMode) -> bool {
        match mode {
            MeshEditMode::Object => {
                self.mesh_edit_mode = MeshEditMode::Object;
                self.dirty_viewport = true;
                false
            }
            MeshEditMode::Edit => {
                if self.active_mode != AppMode::Poly || self.is_view_renderer_locked() {
                    self.mesh_edit_mode = MeshEditMode::Object;
                    return false;
                }
                let Some(nid) = self
                    .selected_node
                    .filter(|id| self.lowpoly_meshes.contains_key(id))
                else {
                    self.mesh_edit_mode = MeshEditMode::Object;
                    return false;
                };
                self.mesh_edit_mode = MeshEditMode::Edit;
                self.lowpoly_paint_mode = false;
                self.sculpt_mode = false;
                if self.mesh_sub_element_mode == SubElementMode::Face
                    && self.mesh_selection.faces.is_empty()
                {
                    if let Some(fid) = self.selected_face {
                        self.mesh_selection.set_single_face(Some(fid));
                    }
                }
                if let Some(mesh) = self.lowpoly_meshes.get(&nid) {
                    self.mesh_selection.prune_for_mesh(mesh);
                }
                self.selected_face = self.mesh_selection.active_face;
                self.dirty_viewport = true;
                true
            }
        }
    }

    /// Switches active sub-element granularity (`Vertex` / `Edge` / `Face`) in Edit Mode,
    /// converting any active sub-element selection across domains (`UX3`).
    pub fn set_sub_element_mode(&mut self, mode: SubElementMode) {
        let prev = self.mesh_sub_element_mode;
        if prev != mode {
            if let Some(nid) = self
                .selected_node
                .filter(|id| self.lowpoly_meshes.contains_key(id))
            {
                if let Some(mesh) = self.lowpoly_meshes.get(&nid) {
                    self.mesh_selection.convert_mode(mesh, prev, mode);
                    self.mesh_selection.prune_for_mesh(mesh);
                }
            }
            self.mesh_sub_element_mode = mode;
            self.selected_face = self.mesh_selection.active_face;
            self.dirty_viewport = true;
        }
    }

    /// Selects or toggles (`additive == true`) a vertex in Edit Mode (`UX3`).
    pub fn select_vertex_ui(&mut self, vertex: VertexId, additive: bool) {
        if let Some(nid) = self.edit_mode_mesh_node() {
            if self
                .lowpoly_meshes
                .get(&nid)
                .is_some_and(|m| vertex.0 < m.vertices.len())
            {
                self.mesh_selection.select_vertex(vertex, additive);
                self.selected_face = None;
                self.dirty_viewport = true;
            }
        }
    }

    /// Selects or toggles (`additive == true`) a canonical edge in Edit Mode (`UX3`).
    pub fn select_edge_ui(&mut self, edge: EdgeId, additive: bool) {
        if let Some(nid) = self.edit_mode_mesh_node() {
            if self.lowpoly_meshes.get(&nid).is_some_and(|m| {
                edge.0 < m.vertices.len() && edge.1 < m.vertices.len() && edge.0 != edge.1
            }) {
                self.mesh_selection.select_edge(edge, additive);
                self.selected_face = None;
                self.dirty_viewport = true;
            }
        }
    }

    /// Selects or toggles (`additive == true`) a face in Edit Mode (`UX3`).
    pub fn select_face_multi_ui(&mut self, face: FaceId, additive: bool) {
        if let Some(nid) = self.edit_mode_mesh_node() {
            if self
                .lowpoly_meshes
                .get(&nid)
                .is_some_and(|m| face.0 < m.faces.len())
            {
                self.mesh_selection.select_face(face, additive);
                self.selected_face = self.mesh_selection.active_face;
                self.dirty_viewport = true;
            }
        }
    }

    /// Clears all sub-element selections (`Vertex`, `Edge`, `Face`) and `selected_face` (`UX3`).
    pub fn clear_mesh_selection_ui(&mut self) {
        self.mesh_selection.clear();
        self.selected_face = None;
        self.dirty_viewport = true;
    }

    /// Selects every valid sub-element on the active Edit Mode mesh for the current [`SubElementMode`] (`UX3`).
    pub fn select_all_sub_elements_ui(&mut self) {
        if let Some(nid) = self.edit_mode_mesh_node() {
            if let Some(mesh) = self.lowpoly_meshes.get(&nid) {
                self.mesh_selection
                    .select_all_for_mode(mesh, self.mesh_sub_element_mode);
                self.selected_face = self.mesh_selection.active_face;
                self.dirty_viewport = true;
            }
        }
    }

    /// Toggles Select All / Clear All for the active [`SubElementMode`] (`UX3`).
    pub fn toggle_select_all_sub_elements_ui(&mut self) {
        let all_selected = self.edit_mode_mesh_node().is_some_and(|nid| {
            self.lowpoly_meshes.get(&nid).is_some_and(|m| {
                self.mesh_selection
                    .is_all_selected_for_mode(m, self.mesh_sub_element_mode)
            })
        });
        if all_selected {
            self.clear_mesh_selection_ui();
        } else {
            self.select_all_sub_elements_ui();
        }
    }

    /// Prunes out-of-bounds sub-element indices against the currently selected mesh (`UX3`).
    pub fn prune_mesh_selection(&mut self) {
        if let Some(mesh) = self
            .selected_node
            .and_then(|nid| self.lowpoly_meshes.get(&nid))
        {
            self.mesh_selection.prune_for_mesh(mesh);
            if let Some(sf) = self.selected_face {
                if sf.0 >= mesh.faces.len() {
                    self.selected_face = self.mesh_selection.active_face;
                }
            }
        } else {
            self.mesh_selection.clear();
            self.selected_face = None;
            if self.mesh_edit_mode == MeshEditMode::Edit {
                self.mesh_edit_mode = MeshEditMode::Object;
            }
        }
    }

    /// Computes the world-space pivot centroid for the 3D Transform Gizmo while Edit Mode is active (`UX3`).
    /// Returns `None` when not in Edit Mode or when zero valid sub-elements are selected.
    pub fn active_edit_gizmo_origin(&self) -> Option<glam::Vec3> {
        let nid = self.edit_mode_mesh_node()?;
        let mesh = self.lowpoly_meshes.get(&nid)?;
        let local_centroid = self
            .mesh_selection
            .local_centroid(mesh, self.mesh_sub_element_mode)?;
        let world_origin = self.node_world_matrix(nid).transform_point3(local_centroid);
        world_origin.is_finite().then_some(world_origin)
    }

    /// Ephemeral sub-element gizmo drag preview: updates `PolyMesh::vertices` in place without
    /// bumping `revision` so the caller can restore and commit a single atomic `Command` on release (`UX3`).
    /// Strictly blocked while `View Renderer` read-only mode is active.
    pub fn preview_mesh_vertices(&mut self, id: NodeId, vertices: &[glam::Vec3]) {
        if self.view_renderer.active || self.is_node_effectively_locked(id) {
            return;
        }
        let Some(mesh_arc) = self.lowpoly_meshes.get_mut(&id) else {
            return;
        };
        if mesh_arc.vertices.len() != vertices.len() || !vertices.iter().all(|v| v.is_finite()) {
            return;
        }
        let mesh = PolyMesh::cow_mut(mesh_arc);
        mesh.vertices.copy_from_slice(vertices);
        mesh.mark_dirty();
        self.bump_geometry_gen();
        self.dirty_viewport = true;
    }

    pub fn select_bone_ui(&mut self, bone: Option<BoneId>) {
        self.selected_bone = bone;
        self.dirty_viewport = true;
    }

    pub fn set_viewport_dirty(&mut self, dirty: bool) {
        self.dirty_viewport = dirty;
    }

    pub const fn render_settings_generation(&self) -> u64 {
        self.generations.render_settings
    }

    pub const fn geometry_generation(&self) -> u64 {
        self.generations.geometry
    }

    pub const fn transform_generation(&self) -> u64 {
        self.generations.transform
    }

    pub const fn lighting_generation(&self) -> u64 {
        self.generations.lighting
    }

    /// Ephemeral gizmo-drag preview: mutates a node's transform without bumping `revision`
    /// so the caller can restore and commit a single `Command::SetNodeTransform` on drag release.
    /// Strictly blocked while `View Renderer` read-only mode is active (`§5.1`).
    pub fn preview_node_transform(&mut self, id: NodeId, transform: Transform) {
        if self.view_renderer.active || self.is_node_effectively_locked(id) {
            return;
        }
        if let Some(node) = self.nodes.get_mut(&id) {
            node.transform = transform;
            self.bump_transform_gen();
            self.bump_lighting_gen();
            self.bump_render_settings_gen();
            self.dirty_viewport = true;
        }
    }

    /// Ephemeral sun-gizmo preview: updates light angles without bumping `revision`
    /// so the caller can restore and commit a single `Command::SetLighting` on drag release.
    pub fn preview_lighting(&mut self, azimuth: f32, elevation: f32) {
        self.light_azimuth = azimuth;
        self.light_elevation = elevation;
        self.bump_lighting_gen();
        self.bump_render_settings_gen();
        self.dirty_viewport = true;
    }

    /// Resolves the most specific [`super::sequencer::ScopedRig`] governing `group_path` (`TS5`).
    /// Exact `ChildGroup` ownership takes precedence over enclosing `MainGroup` ownership.
    pub fn scoped_rig_for_group(
        &self,
        group_path: &GroupPath,
    ) -> Option<&super::sequencer::ScopedRig> {
        self.scoped_rigs
            .values()
            .filter(|sr| sr.owns_group(group_path))
            .max_by(|a, b| {
                a.group_path
                    .depth()
                    .cmp(&b.group_path.depth())
                    .then_with(|| a.rig_id.cmp(&b.rig_id))
            })
    }

    /// Resolves the governing `(Option<&str /* rig_id */>, &CharacterRig)` for `node_id` (`TS5`).
    ///
    /// Guarantees strict group isolation:
    /// 1. If `node_id` resides inside a group owned by a [`super::sequencer::ScopedRig`], ONLY that
    ///    scoped rig can govern it (never another scoped rig or the legacy global `character_rig`).
    /// 2. Otherwise, falls back to legacy `self.character_rig` if present.
    pub fn rig_for_node(&self, node_id: NodeId) -> Option<(Option<&str>, &CharacterRig)> {
        if let Some(gp) = self.group_path_for_node(node_id) {
            if let Some(sr) = self.scoped_rig_for_group(gp) {
                return Some((Some(sr.rig_id.as_str()), &sr.rig));
            }
        }
        self.character_rig.as_ref().map(|r| (None, r))
    }

    /// Resolves the active rig skinning `node_id` if and only if that rig permits skinning `node_id`
    /// within its isolated group boundary (`TS5`).
    pub fn should_skin_node_with_active_rig(
        &self,
        node_id: NodeId,
    ) -> Option<(Option<&str>, &CharacterRig)> {
        let (rig_id, rig) = self.rig_for_node(node_id)?;
        if rig_id.is_some() {
            let gp = self.group_path_for_node(node_id)?;
            let sr = rig_id.and_then(|id| self.scoped_rigs.get(id))?;
            if !sr.owns_group(gp) {
                return None;
            }
        }
        rig.should_skin_node_in_scene(self, node_id)
            .then_some((rig_id, rig))
    }

    /// Evaluates [`Self::master_sequencer`] at `time_secs`, synchronizing playback time and poses
    /// across all non-muted bound `ScopedRig`, global `CharacterRig`, and `SceneClip` tracks (`TS5`).
    /// Returns the number of tracks evaluated.
    pub fn evaluate_master_sequencer(&mut self, time_secs: f32) -> usize {
        let dur = if self.master_sequencer.duration_secs.is_finite() {
            self.master_sequencer.duration_secs.max(0.05)
        } else {
            2.0
        };
        let t = if !time_secs.is_finite() || time_secs < 0.0 {
            0.0
        } else if self.master_sequencer.looping {
            crate::character::CharacterRig::normalized_playback_time(time_secs, dur)
        } else {
            time_secs.min(dur)
        };
        self.master_sequencer.playback_time = t;

        let tracks = self.master_sequencer.tracks.clone();
        let mut evaluated = 0usize;
        for track in &tracks {
            if track.muted {
                continue;
            }
            let rel = (t - track.start_offset_secs) * track.time_scale;
            if !rel.is_finite() || rel < 0.0 {
                continue;
            }
            match &track.target {
                super::sequencer::MasterSequencerTarget::ScopedRig { rig_id, clip_index } => {
                    if let Some(sr) = self.scoped_rigs.get_mut(rig_id) {
                        if let Some(clip) = sr.rig.animations.get(*clip_index) {
                            let clip_dur = clip.duration_secs.max(0.05);
                            let local_t = if track.looping {
                                crate::character::CharacterRig::normalized_playback_time(
                                    rel, clip_dur,
                                )
                            } else {
                                rel.min(clip_dur)
                            };
                            sr.rig.active_animation = *clip_index;
                            sr.rig.playback_time = local_t;
                            sr.rig.apply_active_animation();
                            evaluated += 1;
                        }
                    }
                }
                super::sequencer::MasterSequencerTarget::GlobalRig { clip_index } => {
                    if let Some(rig) = self.character_rig.as_mut() {
                        if let Some(clip) = rig.animations.get(*clip_index) {
                            let clip_dur = clip.duration_secs.max(0.05);
                            let local_t = if track.looping {
                                crate::character::CharacterRig::normalized_playback_time(
                                    rel, clip_dur,
                                )
                            } else {
                                rel.min(clip_dur)
                            };
                            rig.active_animation = *clip_index;
                            rig.playback_time = local_t;
                            rig.apply_active_animation();
                            evaluated += 1;
                        }
                    }
                }
                super::sequencer::MasterSequencerTarget::SceneClip { clip_index } => {
                    if let Some(clip) = self.scene_animation.clips.get(*clip_index) {
                        let clip_dur = clip.duration_secs.max(0.05);
                        let local_t = if track.looping {
                            crate::character::CharacterRig::normalized_playback_time(rel, clip_dur)
                        } else {
                            rel.min(clip_dur)
                        };
                        self.scene_animation.active_clip = *clip_index;
                        self.scene_animation.playback_time = local_t;
                        self.scene_animation.apply_active_clip();
                        evaluated += 1;
                    }
                }
            }
        }
        if evaluated > 0 {
            self.bump_geometry_gen();
            self.bump_transform_gen();
            self.bump_lighting_gen();
            self.bump_render_settings_gen();
            self.dirty_viewport = true;
        }
        evaluated
    }

    /// Ephemeral live-playback tick (non-undoable by design): advances `playback_time`
    /// wrapped within the active clip duration and evaluates Master Sequencer, group-scoped rigs,
    /// legacy `character_rig`, and standalone [`SceneAnimationState`] clips without bumping
    /// `revision` or polluting `HistoryStack`.
    /// Returns `true` when the viewport needs a repaint.
    pub fn advance_animation_playback(&mut self, dt_secs: f32) -> bool {
        let mut updated = false;
        let mut driven_scoped: BTreeSet<String> = BTreeSet::new();
        let mut driven_global = false;
        let mut driven_scene_anim = false;

        if self.master_sequencer.playing
            && !self.master_sequencer.tracks.is_empty()
            && dt_secs.is_finite()
            && dt_secs >= 0.0
        {
            let dur = self.master_sequencer.duration_secs.max(0.05);
            let next_t = if self.master_sequencer.looping {
                (self.master_sequencer.playback_time + dt_secs).rem_euclid(dur)
            } else {
                let clamped = (self.master_sequencer.playback_time + dt_secs).min(dur);
                if clamped >= dur - 1e-5 {
                    self.master_sequencer.playing = false;
                }
                clamped
            };
            for track in &self.master_sequencer.tracks {
                if track.muted {
                    continue;
                }
                match &track.target {
                    super::sequencer::MasterSequencerTarget::ScopedRig { rig_id, .. } => {
                        driven_scoped.insert(rig_id.clone());
                    }
                    super::sequencer::MasterSequencerTarget::GlobalRig { .. } => {
                        driven_global = true;
                    }
                    super::sequencer::MasterSequencerTarget::SceneClip { .. } => {
                        driven_scene_anim = true;
                    }
                }
            }
            let _ = self.evaluate_master_sequencer(next_t);
            updated = true;
        }

        for (rig_id, sr) in &mut self.scoped_rigs {
            if driven_scoped.contains(rig_id) {
                continue;
            }
            if sr.rig.animations.is_empty() {
                sr.rig.playing = false;
            } else if sr.rig.playing && dt_secs.is_finite() && dt_secs >= 0.0 {
                let dur = sr
                    .rig
                    .animations
                    .get(sr.rig.active_animation)
                    .map_or(1.0, |c| c.duration_secs.max(0.05));
                sr.rig.playback_time = (sr.rig.playback_time + dt_secs).rem_euclid(dur);
                sr.rig.apply_active_animation();
                updated = true;
            }
        }

        if !driven_global {
            if let Some(rig) = self.character_rig.as_mut() {
                if rig.animations.is_empty() {
                    rig.playing = false;
                } else if rig.playing && dt_secs.is_finite() && dt_secs >= 0.0 {
                    let dur = rig
                        .animations
                        .get(rig.active_animation)
                        .map_or(1.0, |c| c.duration_secs.max(0.05));
                    rig.playback_time = (rig.playback_time + dt_secs).rem_euclid(dur);
                    rig.apply_active_animation();
                    updated = true;
                }
            }
        }
        if !driven_scene_anim && self.scene_animation.advance_playback(dt_secs) {
            updated = true;
        }
        if !updated {
            return false;
        }
        self.bump_geometry_gen();
        self.bump_transform_gen();
        self.bump_lighting_gen();
        self.bump_render_settings_gen();
        self.dirty_viewport = true;
        true
    }

    /// Steps the active frame of a `PixelCanvas` during live timeline playback without recording
    /// an undo entry (`PX2`). Returns `true` when the active frame changed and viewport needs repaint.
    pub fn set_pixel_playback_frame(&mut self, node_id: NodeId, frame: usize) -> bool {
        if self.view_renderer.active {
            return false;
        }
        let Some(canvas) = self.pixel_canvases.get_mut(&node_id) else {
            return false;
        };
        if frame >= canvas.frames.len() || canvas.active_frame == frame {
            return false;
        }
        canvas.active_frame = frame;
        canvas.mark_full_dirty();
        self.bump_geometry_gen();
        self.dirty_viewport = true;
        true
    }

    /// Returns the live per-node transform delta override from the node's governing rig
    /// (`ScopedRig` or legacy `CharacterRig`) or standalone [`SceneAnimationState`] (`CH-01`, `TS5`).
    pub fn effective_node_transform_override(
        &self,
        id: NodeId,
    ) -> Option<crate::character::Keyframe> {
        self.rig_for_node(id)
            .and_then(|(_, r)| r.node_transform_overrides.get(&id).copied())
            .or_else(|| {
                self.scene_animation
                    .node_transform_overrides
                    .get(&id)
                    .copied()
            })
    }

    /// Returns the live per-node visibility override from the node's governing rig
    /// (`ScopedRig` or legacy `CharacterRig`) or standalone [`SceneAnimationState`] (`CH-01`, `TS5`).
    pub fn effective_node_visibility_override(&self, id: NodeId) -> Option<bool> {
        self.rig_for_node(id)
            .and_then(|(_, r)| r.node_visibility.get(&id).copied())
            .or_else(|| self.scene_animation.node_visibility.get(&id).copied())
    }

    /// Returns the live morph target weight override from the node's governing rig
    /// (`ScopedRig` or legacy `CharacterRig`) or standalone [`SceneAnimationState`] (`CH-01`, `TS5`).
    pub fn effective_morph_weight(&self, node_id: NodeId, target: &str) -> Option<f32> {
        let key = (node_id, target.to_string());
        self.rig_for_node(node_id)
            .and_then(|(_, r)| r.morph_weights.get(&key).copied())
            .or_else(|| self.scene_animation.morph_weights.get(&key).copied())
    }

    /// Returns `true` when any active rig (`ScopedRig` or `CharacterRig`) or [`SceneAnimationState`] has live morph weights.
    pub fn has_live_morph_weights(&self) -> bool {
        self.character_rig
            .as_ref()
            .is_some_and(|r| !r.morph_weights.is_empty())
            || self
                .scoped_rigs
                .values()
                .any(|sr| !sr.rig.morph_weights.is_empty())
            || !self.scene_animation.morph_weights.is_empty()
    }

    pub fn active_pixel_node(&self) -> Option<NodeId> {
        if let Some(id) = self.selected_node {
            if self.pixel_canvases.contains_key(&id) {
                return Some(id);
            }
        }
        self.pixel_canvases.keys().next().copied()
    }

    pub fn active_voxel_node(&self) -> Option<NodeId> {
        if let Some(id) = self.selected_node {
            if self.voxel_volumes.contains_key(&id) {
                return Some(id);
            }
        }
        self.voxel_volumes.keys().next().copied()
    }

    pub fn active_lowpoly_node(&self) -> Option<NodeId> {
        if let Some(id) = self.selected_node {
            if self.lowpoly_meshes.contains_key(&id) {
                return Some(id);
            }
        }
        self.lowpoly_meshes.keys().next().copied()
    }

    /// Returns `true` when the workspace contains any authored objects or painted content
    /// (non-empty low-poly meshes, occupied voxels, painted pixels, or rigged character bones).
    pub fn has_authored_content(&self) -> bool {
        if self.lowpoly_meshes.values().any(|m| !m.vertices.is_empty()) {
            return true;
        }
        if self.voxel_volumes.values().any(|v| !v.is_empty()) {
            return true;
        }
        if self.pixel_canvases.values().any(|canvas| {
            canvas.frames.iter().any(|f| {
                f.layers
                    .iter()
                    .any(|l| l.pixels().iter().any(Option::is_some))
            })
        }) {
            return true;
        }
        if self
            .character_rig
            .as_ref()
            .is_some_and(|rig| !rig.bones.is_empty())
            || self.scoped_rigs.values().any(|sr| !sr.rig.bones.is_empty())
        {
            return true;
        }
        if !self.scene_lights.is_empty() || !self.decals.is_empty() {
            return true;
        }
        false
    }

    /// Computes the live world-space transform matrix for `id` by walking its `parent` hierarchy
    /// and applying any active per-node transform animation overrides (`node_transform_overrides`).
    pub fn node_world_matrix(&self, id: NodeId) -> glam::Mat4 {
        self.compute_node_world_matrix(id, true)
    }

    /// Computes the rest-pose world-space transform matrix for `id` ignoring live animation overrides
    /// (used by exporters and rest-pose skinning).
    pub fn node_rest_world_matrix(&self, id: NodeId) -> glam::Mat4 {
        self.compute_node_world_matrix(id, false)
    }

    fn compute_node_world_matrix(&self, id: NodeId, apply_anim_overrides: bool) -> glam::Mat4 {
        // Fast path for root nodes: zero stack-walk loop, zero heap allocation.
        let Some(first_node) = self.nodes.get(&id) else {
            return glam::Mat4::IDENTITY;
        };
        if first_node.parent.is_none() {
            return compute_node_local_matrix(self, id, apply_anim_overrides)
                .unwrap_or(glam::Mat4::IDENTITY);
        }

        let mut chain = [NodeId(0); MAX_NODE_HIERARCHY_DEPTH];
        let mut chain_len = 0usize;
        let mut curr = Some(id);
        while let Some(nid) = curr {
            if chain_len >= MAX_NODE_HIERARCHY_DEPTH || chain[..chain_len].contains(&nid) {
                break;
            }
            let Some(node) = self.nodes.get(&nid) else {
                break;
            };
            chain[chain_len] = nid;
            chain_len += 1;
            curr = node.parent;
        }
        let mut mat = glam::Mat4::IDENTITY;
        for idx in (0..chain_len).rev() {
            if let Some(local) = compute_node_local_matrix(self, chain[idx], apply_anim_overrides) {
                mat *= local;
            }
        }
        mat
    }

    /// Collects `root` and all of its descendants in deterministic post-order
    /// (deepest children first, `root` last) with cycle protection.
    /// Returns an empty vector if `root` does not exist in `self.nodes`.
    pub fn collect_subtree_postorder(&self, root: NodeId) -> Vec<NodeId> {
        if !self.nodes.contains_key(&root) {
            return Vec::new();
        }
        let mut visited = std::collections::BTreeSet::new();
        let mut stack: Vec<(NodeId, bool)> = vec![(root, false)];
        let mut out = Vec::new();
        while let Some((nid, expanded)) = stack.pop() {
            if expanded {
                out.push(nid);
                continue;
            }
            if !visited.insert(nid) {
                continue;
            }
            stack.push((nid, true));
            // Push children in reverse BTreeMap order so lower NodeIds are popped first.
            let children: Vec<NodeId> = self
                .nodes
                .iter()
                .filter_map(|(&cid, node)| (node.parent == Some(nid)).then_some(cid))
                .collect();
            for cid in children.into_iter().rev() {
                if !visited.contains(&cid) {
                    stack.push((cid, false));
                }
            }
        }
        out
    }

    /// Computes the world-space AABB `(min, max)` of `id` accounting for its full parent
    /// hierarchy (position, rotation, and scale). For `Group` nodes, returns the union of
    /// its descendants' world bounds. Returns `None` for non-3D or empty nodes.
    pub fn node_world_bounds(&self, id: NodeId) -> Option<(glam::Vec3, glam::Vec3)> {
        let mut visited = std::collections::BTreeSet::new();
        self.node_world_bounds_inner(id, 0, None, &mut visited)
    }

    /// Computes the world-space AABB `(min, max)` of `id` using a precomputed [`WorldMatrixTable`] (`A5`).
    pub fn node_world_bounds_with_table(
        &self,
        id: NodeId,
        table: &WorldMatrixTable,
    ) -> Option<(glam::Vec3, glam::Vec3)> {
        let mut visited = std::collections::BTreeSet::new();
        self.node_world_bounds_inner(id, 0, Some(table), &mut visited)
    }

    fn node_world_bounds_inner(
        &self,
        id: NodeId,
        depth: usize,
        table: Option<&WorldMatrixTable>,
        visited: &mut std::collections::BTreeSet<NodeId>,
    ) -> Option<(glam::Vec3, glam::Vec3)> {
        if depth >= MAX_NODE_HIERARCHY_DEPTH || !visited.insert(id) {
            return None;
        }
        let node = self.nodes.get(&id)?;
        let mat = match table {
            Some(t) => t.matrix_or_identity(id),
            None => self.node_world_matrix(id),
        };
        match node.kind {
            NodeKind::PolyMesh => {
                let mesh = self.lowpoly_meshes.get(&id)?;
                if mesh.vertices.is_empty() {
                    return None;
                }
                let (lmin, lmax) = mesh.bounds();
                transform_aabb_finite(mat, lmin, lmax)
            }
            NodeKind::VoxelVolume => {
                let vol = self.voxel_volumes.get(&id)?;
                let (bmin, bmax) = vol.bounds()?;
                let s = self.unit_scale;
                let lmin = glam::Vec3::new(bmin.x as f32, bmin.y as f32, bmin.z as f32) * s;
                let lmax = glam::Vec3::new(
                    (bmax.x + 1) as f32,
                    (bmax.y + 1) as f32,
                    (bmax.z + 1) as f32,
                ) * s;
                transform_aabb_finite(mat, lmin, lmax)
            }
            NodeKind::Group => {
                let mut wmin = glam::Vec3::splat(f32::INFINITY);
                let mut wmax = glam::Vec3::splat(f32::NEG_INFINITY);
                let mut any = false;
                let children: Vec<NodeId> = self
                    .nodes
                    .iter()
                    .filter_map(|(&cid, child)| (child.parent == Some(id)).then_some(cid))
                    .collect();
                for cid in children {
                    if let Some((cmin, cmax)) =
                        self.node_world_bounds_inner(cid, depth + 1, table, visited)
                    {
                        wmin = wmin.min(cmin);
                        wmax = wmax.max(cmax);
                        any = true;
                    }
                }
                any.then_some((wmin, wmax))
            }
            NodeKind::Decal => {
                let decal = self.decals.get(&id)?;
                let (lmin, lmax) = decal.local_aabb();
                transform_aabb_finite(mat, lmin, lmax)
            }
            NodeKind::PixelCanvas | NodeKind::RigRoot | NodeKind::Light => None,
        }
    }

    /// Collects all palette indices referenced by a single node's geometry, voxels, or pixel layers.
    pub fn collect_node_palette_indices(
        &self,
        id: NodeId,
        out: &mut std::collections::BTreeSet<PaletteIndex>,
    ) {
        if let Some(mesh) = self.lowpoly_meshes.get(&id) {
            for face in &mesh.faces {
                out.insert(face.material);
            }
        }
        if let Some(vol) = self.voxel_volumes.get(&id) {
            for (_, idx) in vol.iter_voxels() {
                out.insert(idx);
            }
        }
        if let Some(canvas) = self.pixel_canvases.get(&id) {
            for frame in &canvas.frames {
                for layer in &frame.layers {
                    for idx in layer.pixels().iter().flatten() {
                        out.insert(*idx);
                    }
                }
            }
        }
    }

    /// Collects all palette indices referenced anywhere in the scene (including `active_color`).
    pub fn collect_used_palette_indices(&self) -> std::collections::BTreeSet<PaletteIndex> {
        let mut used = std::collections::BTreeSet::new();
        used.insert(self.active_color);
        for &id in self.nodes.keys() {
            self.collect_node_palette_indices(id, &mut used);
        }
        used
    }
}

use crate::math::transform_aabb_finite;

impl Default for SceneState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_state_new_uses_default_active_palette_and_validates_node_names() {
        let state = SceneState::new();
        assert_eq!(state.active_color, PaletteIndex::DEFAULT_ACTIVE);
        assert_eq!(state.active_color.get(), 4);

        assert!(validate_node_name("").is_err());
        assert!(validate_node_name("   \t\n ").is_err());
        let max_name = "a".repeat(MAX_NODE_NAME_LEN);
        assert_eq!(
            validate_node_name(&format!("  {max_name}  ")).unwrap(),
            max_name
        );
        let too_long = "a".repeat(MAX_NODE_NAME_LEN + 1);
        assert!(validate_node_name(&too_long).is_err());
    }

    #[test]
    fn has_authored_content_detects_pixels_voxels_meshes_and_rig() {
        let mut state = SceneState::new();
        assert!(!state.has_authored_content());

        // Empty pixel canvas and empty voxel volume do not count as authored content.
        let px_id = state.allocate_node_id();
        state
            .pixel_canvases
            .insert(px_id, PixelCanvas::new(8, 8).unwrap());
        let vx_id = state.allocate_node_id();
        state.voxel_volumes.insert(vx_id, VoxelVolume::new());
        assert!(!state.has_authored_content());

        // Painting a single pixel marks the scene as having authored content.
        state.pixel_canvases.get_mut(&px_id).unwrap().frames[0].layers[0].set(
            crate::pixel::PixelCoord::new(0, 0),
            Some(state.active_color),
        );
        assert!(state.has_authored_content());

        // Clearing pixel returns to false, placing a voxel marks true.
        state.pixel_canvases.get_mut(&px_id).unwrap().frames[0].layers[0]
            .set(crate::pixel::PixelCoord::new(0, 0), None);
        assert!(!state.has_authored_content());

        state.voxel_volumes.get_mut(&vx_id).unwrap().set(
            crate::voxel::VoxelCoord::new(0, 0, 0),
            Some(state.active_color),
        );
        assert!(state.has_authored_content());

        // Clearing voxel and adding a low-poly primitive mesh marks true.
        state
            .voxel_volumes
            .get_mut(&vx_id)
            .unwrap()
            .set(crate::voxel::VoxelCoord::new(0, 0, 0), None);
        assert!(!state.has_authored_content());

        let mesh_id = state.allocate_node_id();
        let mut mesh = PolyMesh::new();
        state.lowpoly_meshes.insert(mesh_id, Arc::new(mesh.clone()));
        assert!(!state.has_authored_content());
        mesh.vertices.push(glam::Vec3::ZERO);
        state.lowpoly_meshes.insert(mesh_id, Arc::new(mesh));
        assert!(state.has_authored_content());
    }

    #[test]
    fn collect_subtree_postorder_and_world_bounds_respect_hierarchy() {
        let mut state = SceneState::new();
        let root_id = state.allocate_node_id();
        let child_id = state.allocate_node_id();
        let grand_id = state.allocate_node_id();

        state.nodes.insert(
            root_id,
            SceneNode {
                id: root_id,
                name: "RootGroup".into(),
                kind: NodeKind::Group,
                visible: true,
                parent: None,
                transform: Transform {
                    translation: glam::Vec3::new(10.0, 0.0, 0.0),
                    rotation: glam::Quat::IDENTITY,
                    scale: glam::Vec3::splat(2.0),
                },
            },
        );
        state.nodes.insert(
            child_id,
            SceneNode {
                id: child_id,
                name: "ChildGroup".into(),
                kind: NodeKind::Group,
                visible: true,
                parent: Some(root_id),
                transform: Transform::default(),
            },
        );
        state.nodes.insert(
            grand_id,
            SceneNode {
                id: grand_id,
                name: "Box".into(),
                kind: NodeKind::PolyMesh,
                visible: true,
                parent: Some(child_id),
                transform: Transform {
                    translation: glam::Vec3::new(1.0, 0.0, 0.0),
                    rotation: glam::Quat::IDENTITY,
                    scale: glam::Vec3::ONE,
                },
            },
        );
        let mesh = crate::mesh::ops::create_primitive(
            crate::mesh::PrimitiveKind::Cube,
            1.0,
            PaletteIndex::DEFAULT_ACTIVE,
        );
        state.lowpoly_meshes.insert(grand_id, Arc::new(mesh));

        // Post-order: grandchild -> child -> root
        assert_eq!(
            state.collect_subtree_postorder(root_id),
            vec![grand_id, child_id, root_id]
        );
        assert!(state.collect_subtree_postorder(NodeId(999)).is_empty());

        // World bounds: local cube [-0.5..0.5] + child offset (1,0,0) = [0.5..1.5],
        // scaled by 2 = [1.0..3.0], translated by +10 = [11.0..13.0] on X.
        let (wmin, wmax) = state.node_world_bounds(grand_id).unwrap();
        assert!((wmin.x - 11.0).abs() < 1e-4, "wmin.x = {}", wmin.x);
        assert!((wmax.x - 13.0).abs() < 1e-4, "wmax.x = {}", wmax.x);

        // Group world bounds equals union of its descendants.
        assert_eq!(state.node_world_bounds(root_id), Some((wmin, wmax)));
    }

    #[test]
    fn environment_b1_c2a_sky_presets_and_validation() {
        let def = EnvironmentSettings::default();
        assert_eq!(def.background_mode, ViewportBackgroundMode::Solid);
        assert_eq!(def.sky_preset, SkyPreset::Daylight);
        assert!((def.shadow_softness - 1.0).abs() < 1e-6);
        assert!((def.shadow_bias - 0.0005).abs() < 1e-6);
        assert!((def.shadow_normal_bias - 1.0).abs() < 1e-6);

        for preset in [
            SkyPreset::Morning,
            SkyPreset::Daylight,
            SkyPreset::Afternoon,
            SkyPreset::Sunset,
            SkyPreset::Night,
            SkyPreset::Custom,
        ] {
            let env = EnvironmentSettings::from_sky_preset(preset)
                .validated()
                .unwrap();
            assert_eq!(env.background_mode, ViewportBackgroundMode::Sky);
            assert_eq!(env.sky_preset, preset);
        }

        let bad = EnvironmentSettings {
            shadow_softness: f32::NAN,
            ..Default::default()
        };
        assert!(bad.validated().is_err());
    }

    #[test]
    fn environment_b4_serde_defaults_backward_compat() {
        use serde::de::value::{BoolDeserializer, Error as ValueError, MapDeserializer};
        use serde::Deserialize;

        // Legacy payload omitting all B1 fields (`background_mode`, `background_secondary_color`,
        // `sky_preset`, `sky_sun_glow`, and even `background_color`) must default to Solid + Dark Studio.
        let empty_de = MapDeserializer::<_, ValueError>::new(std::iter::empty::<(
            &str,
            BoolDeserializer<ValueError>,
        )>());
        let from_empty = EnvironmentSettings::deserialize(empty_de).unwrap();
        assert_eq!(from_empty, EnvironmentSettings::dark_studio());
        assert_eq!(from_empty.background_mode, ViewportBackgroundMode::Solid);
        assert_eq!(from_empty.sky_preset, SkyPreset::Daylight);
        assert_eq!(from_empty.background_color, [0.0431, 0.0549, 0.0784]);

        // Legacy payload with only pre-B1 field (`show_grid = false`) preserves legacy field
        // while backfilling Solid + Dark Studio defaults for all new fields.
        let partial_de = MapDeserializer::<_, ValueError>::new(
            [("show_grid", BoolDeserializer::<ValueError>::new(false))].into_iter(),
        );
        let from_partial = EnvironmentSettings::deserialize(partial_de).unwrap();
        assert!(!from_partial.show_grid);
        assert_eq!(from_partial.background_mode, ViewportBackgroundMode::Solid);
        assert_eq!(from_partial.sky_preset, SkyPreset::Daylight);
        assert_eq!(
            from_partial.background_color,
            EnvironmentSettings::dark_studio().background_color
        );
        assert_eq!(
            from_partial.background_secondary_color,
            EnvironmentSettings::dark_studio().background_secondary_color
        );
        assert!(
            (from_partial.sky_sun_glow - EnvironmentSettings::dark_studio().sky_sun_glow).abs()
                < 1e-6
        );
        assert_eq!(
            from_partial.ibl_enabled,
            EnvironmentSettings::dark_studio().ibl_enabled
        );
        assert!(
            (from_partial.ibl_intensity - EnvironmentSettings::dark_studio().ibl_intensity).abs()
                < 1e-6
        );
        assert!(
            (from_partial.ibl_rotation_deg - EnvironmentSettings::dark_studio().ibl_rotation_deg)
                .abs()
                < 1e-6
        );
        assert_eq!(
            from_partial.hemisphere_sky_color,
            EnvironmentSettings::dark_studio().hemisphere_sky_color
        );
        assert_eq!(
            from_partial.hemisphere_ground_color,
            EnvironmentSettings::dark_studio().hemisphere_ground_color
        );
        assert!(
            (from_partial.hemisphere_intensity
                - EnvironmentSettings::dark_studio().hemisphere_intensity)
                .abs()
                < 1e-6
        );
    }

    #[test]
    fn environment_c1a_ibl_hemisphere_validation_clamping_and_presets() {
        let def = EnvironmentSettings::default();
        assert!(def.ibl_enabled);
        assert!((def.ibl_intensity - 0.45).abs() < 1e-6);
        assert!((def.ibl_rotation_deg - 0.0).abs() < 1e-6);
        assert!((def.hemisphere_intensity - 1.0).abs() < 1e-6);

        // Non-finite C1a fields must be rejected.
        for bad in [
            EnvironmentSettings {
                ibl_intensity: f32::NAN,
                ..def
            },
            EnvironmentSettings {
                ibl_rotation_deg: f32::INFINITY,
                ..def
            },
            EnvironmentSettings {
                hemisphere_sky_color: [f32::NEG_INFINITY, 0.5, 0.5],
                ..def
            },
            EnvironmentSettings {
                hemisphere_ground_color: [0.5, f32::NAN, 0.5],
                ..def
            },
            EnvironmentSettings {
                hemisphere_intensity: f32::INFINITY,
                ..def
            },
        ] {
            assert!(bad.validated().is_err());
        }

        // Out-of-range finite C1a values must clamp deterministically.
        let clamped = EnvironmentSettings {
            ibl_enabled: false,
            ibl_intensity: 99.0,
            ibl_rotation_deg: -720.0,
            hemisphere_sky_color: [-0.2, 1.5, 0.4],
            hemisphere_ground_color: [2.0, -1.0, 0.3],
            hemisphere_intensity: -5.0,
            ..def
        }
        .validated()
        .unwrap();
        assert!(!clamped.ibl_enabled);
        assert!((clamped.ibl_intensity - 3.0).abs() < 1e-6);
        assert!((clamped.ibl_rotation_deg - (-360.0)).abs() < 1e-6);
        assert_eq!(clamped.hemisphere_sky_color, [0.0, 1.0, 0.4]);
        assert_eq!(clamped.hemisphere_ground_color, [1.0, 0.0, 0.3]);
        assert!((clamped.hemisphere_intensity - 0.0).abs() < 1e-6);

        // Sky presets synchronize harmonious hemisphere/IBL values while Custom preserves overrides.
        let sunset = EnvironmentSettings::from_sky_preset(SkyPreset::Sunset);
        let night = EnvironmentSettings::from_sky_preset(SkyPreset::Night);
        assert!(sunset.hemisphere_sky_color[0] > sunset.hemisphere_sky_color[2]);
        assert!(night.hemisphere_sky_color[2] > night.hemisphere_sky_color[0]);
        assert!(sunset.ibl_intensity > night.ibl_intensity);

        let mut custom = sunset;
        custom.hemisphere_sky_color = [0.1, 0.9, 0.2];
        custom.apply_sky_preset(SkyPreset::Custom);
        assert_eq!(custom.hemisphere_sky_color, [0.1, 0.9, 0.2]);
    }

    #[test]
    fn ux3_edit_mode_selection_pivot_preview_and_view_renderer_lock() {
        let mut scene = SceneState::new();
        let mut history = crate::HistoryStack::new();
        history
            .execute(&mut scene, crate::Command::SetMode(AppMode::Poly))
            .unwrap();
        history
            .execute(
                &mut scene,
                crate::Command::CreatePrimitiveMesh {
                    name: "EditCube".into(),
                    kind: crate::PrimitiveKind::Cube,
                    size: 2.0,
                    material: PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let nid = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                crate::Command::SetNodeTransform {
                    node_id: nid,
                    transform: Transform {
                        translation: glam::Vec3::new(4.0, 0.0, 0.0),
                        ..Default::default()
                    },
                },
            )
            .unwrap();

        assert!(!scene.is_mesh_edit_active());
        assert!(scene.active_edit_gizmo_origin().is_none());

        assert!(scene.set_mesh_edit_mode(MeshEditMode::Edit));
        assert!(scene.is_mesh_edit_active());
        assert!(scene.active_edit_gizmo_origin().is_none());

        // Multi-select two faces -> gizmo pivot sits at world centroid of their vertices.
        scene.select_face_multi_ui(FaceId(0), false);
        scene.select_face_multi_ui(FaceId(1), true);
        assert_eq!(scene.mesh_selection.faces.len(), 2);
        assert_eq!(scene.selected_face, Some(FaceId(1)));
        let origin = scene.active_edit_gizmo_origin().unwrap();
        assert!((origin.x - 4.0).abs() <= 1.1);

        // Preview vertices must NOT bump scene.revision, and must be blocked under View Renderer.
        let rev_before = scene.revision;
        let orig_verts = scene.lowpoly_meshes[&nid].vertices.clone();
        let shifted: Vec<glam::Vec3> = orig_verts
            .iter()
            .map(|&v| v + glam::Vec3::new(0.0, 0.5, 0.0))
            .collect();
        scene.preview_mesh_vertices(nid, &shifted);
        assert_eq!(scene.revision, rev_before);
        assert!((scene.lowpoly_meshes[&nid].vertices[0].y - shifted[0].y).abs() < 1e-5);

        // Restore preview before activating View Renderer lock.
        scene.preview_mesh_vertices(nid, &orig_verts);
        scene.view_renderer.active = true;
        assert!(!scene.is_mesh_edit_active());
        scene.preview_mesh_vertices(nid, &shifted);
        assert!((scene.lowpoly_meshes[&nid].vertices[0].y - orig_verts[0].y).abs() < 1e-5);
    }

    #[test]
    fn px01_set_pixel_playback_frame_respects_view_renderer_and_preserves_revision() {
        let mut scene = SceneState::new();
        let mut history = crate::HistoryStack::new();
        history
            .execute(
                &mut scene,
                crate::Command::CreatePixelCanvas {
                    name: "AnimSprite".into(),
                    width: 8,
                    height: 8,
                },
            )
            .unwrap();
        let nid = scene.selected_node.unwrap();
        history
            .execute(&mut scene, crate::Command::AddPixelFrame { node_id: nid })
            .unwrap();
        assert_eq!(scene.pixel_canvases[&nid].frames.len(), 2);

        // Live playback step must not bump command revision, must dirty viewport & bump geometry_gen.
        scene.dirty_viewport = false;
        let rev_before = scene.revision;
        let geom_before = scene.geometry_gen();
        assert!(scene.set_pixel_playback_frame(nid, 0));
        assert_eq!(scene.pixel_canvases[&nid].active_frame, 0);
        assert_eq!(scene.revision, rev_before);
        assert!(scene.geometry_gen() > geom_before);
        assert!(scene.dirty_viewport);

        // View Renderer read-only lock must block playback frame stepping.
        scene.view_renderer.active = true;
        scene.dirty_viewport = false;
        assert!(!scene.set_pixel_playback_frame(nid, 1));
        assert_eq!(scene.pixel_canvases[&nid].active_frame, 0);
        assert!(!scene.dirty_viewport);
    }

    #[test]
    fn te08_active_type_file_respects_voxel_and_pixel_modes_without_selection() {
        let mut scene = SceneState::new();
        let gp = GroupPath::new("group-scenes/main/props").unwrap();
        scene
            .render_refs
            .insert(gp.clone(), RenderRefEntry::new(gp, GroupTypeFile::MidPoly));
        scene.selected_node = None;

        scene.active_mode = AppMode::Voxel;
        assert_eq!(scene.active_type_file(), GroupTypeFile::Voxel);

        scene.active_mode = AppMode::Pixel;
        assert_eq!(scene.active_type_file(), GroupTypeFile::Pixel);

        scene.active_mode = AppMode::Poly;
        assert_eq!(scene.active_type_file(), GroupTypeFile::MidPoly);
    }
}
