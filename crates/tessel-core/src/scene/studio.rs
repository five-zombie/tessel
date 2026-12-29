use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::scene::{AppMode, NodeId, NodeKind, PostProcessSettings, SceneState};

/// Maximum character length allowed for a canonical modular [`GroupPath`].
pub const MAX_GROUP_PATH_LEN: usize = 256;

/// Maximum slash-delimited segment depth allowed for a [`GroupPath`].
pub const MAX_GROUP_PATH_DEPTH: usize = 16;

/// Canonical root group path inside a standalone `.tessel` asset bundle (1 group, no child-groups).
pub const SINGLE_ASSET_GROUP_PATH: &str = "group-scene";

/// Canonical parent prefix for groups inside a modular `.tesselstudio` assembly bundle.
pub const STUDIO_GROUPS_PREFIX: &str = "group-scenes";

/// Nano-Unit: Explicit per-tier polygonal contract profile (`PE-04`, `TE2`).
///
/// Defines the triangle ceiling, default generator tessellation, and default shading contract
/// for each of the four polygonal entity tiers (`low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PolyTierProfile {
    pub type_file: GroupTypeFile,
    pub entity_kind: &'static str,
    pub max_triangles_per_mesh: usize,
    pub default_radial_segments: u32,
    pub default_sphere_rings: u32,
    pub default_smooth_shading: bool,
    pub default_auto_smooth_angle_deg: f32,
}

/// Authoritative capability & limit specification for a single [`GroupTypeFile`] (`DT1`, `#21`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TierCapabilitySpec {
    pub type_file: GroupTypeFile,
    pub label: String,
    pub domain: String,
    pub is_poly: bool,
    pub entity_kind: String,
    pub allowed_node_kinds: Vec<String>,
    pub max_triangles_per_mesh: usize,
    pub preflight_default_max_triangles: usize,
    pub allows_dense_sculpt_or_smooth_subdivide: bool,
    pub max_smooth_subdivide_levels: u32,
    pub allows_volumetric_sdf_remesh: bool,
    pub allows_sdf_cutout: bool,
    pub allows_morph_targets: bool,
    pub allows_cloth_bone_grid: bool,
    pub allows_advanced_weight_paint: bool,
    pub max_skin_influences: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upgrade_target: Option<GroupTypeFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_radial_segments: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_sphere_rings: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_smooth_shading: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_auto_smooth_angle_deg: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_canvas_dim: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_voxel_coord_abs: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_vox_export_dim: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_greedy_mesh_span: Option<i32>,
}

/// Authoritative matrix covering all 6 canonical [`GroupTypeFile`] contracts (`DT1`, `#21`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TierCapabilityMatrix {
    pub schema_version: u32,
    pub poly_entry_tiers: Vec<GroupTypeFile>,
    pub rejected_type_files: Vec<String>,
    pub tiers: Vec<TierCapabilitySpec>,
}

/// Nano-Unit: Cross-medium and geometry-tier contract stored in each group's `type_file`.
///
/// Locks a `group-scene` or `child-group` to exactly one medium/tier and explicitly excludes
/// `high-poly` (million-polygon sculpting is a non-goal for Tessel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GroupTypeFile {
    Pixel,
    Voxel,
    LowPoly,
    LowMidPoly,
    MidPoly,
    MidHighPoly,
}

impl GroupTypeFile {
    pub const ALL: [Self; 6] = [
        Self::Pixel,
        Self::Voxel,
        Self::LowPoly,
        Self::LowMidPoly,
        Self::MidPoly,
        Self::MidHighPoly,
    ];

    /// The 2 starting polygonal tiers exposed in the standalone Tessel `Poly ▾` dropdown (`MF5d`).
    pub const POLY_ENTRY_TIERS: [Self; 2] = [Self::LowPoly, Self::MidPoly];

    /// Canonical kebab-case string written to `type_file` on disk.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pixel => "pixel",
            Self::Voxel => "voxel",
            Self::LowPoly => "low-poly",
            Self::LowMidPoly => "low-mid-poly",
            Self::MidPoly => "mid-poly",
            Self::MidHighPoly => "mid-high-poly",
        }
    }

    /// Human-readable display label for GUI menus and inspector badges (`MF5d`).
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pixel => "Pixel",
            Self::Voxel => "Voxel",
            Self::LowPoly => "Low-Poly",
            Self::LowMidPoly => "Low-Mid-Poly",
            Self::MidPoly => "Mid-Poly",
            Self::MidHighPoly => "Mid-High-Poly",
        }
    }

    /// Parses a `type_file` value, explicitly rejecting `high-poly`, unknown identifiers,
    /// and control/invisible characters (`D03-03`).
    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        if raw.contains(|c: char| {
            (c.is_control() && c != '\t')
                || matches!(
                    c,
                    '\u{00A0}' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'
                )
        }) {
            return Err(CoreError::InvalidGroupTypeFile(raw.trim().to_string()));
        }
        let normalized = raw.trim_matches([' ', '\t']).to_ascii_lowercase();
        match normalized.as_str() {
            "pixel" => Ok(Self::Pixel),
            "voxel" => Ok(Self::Voxel),
            "low-poly" | "low_poly" => Ok(Self::LowPoly),
            "low-mid-poly" | "low_mid_poly" => Ok(Self::LowMidPoly),
            "mid-poly" | "mid_poly" => Ok(Self::MidPoly),
            "mid-high-poly" | "mid_high_poly" => Ok(Self::MidHighPoly),
            _ => Err(CoreError::InvalidGroupTypeFile(raw.trim().to_string())),
        }
    }

    /// Returns `true` for the four polygonal 3D mesh tiers (`low-poly` through `mid-high-poly`).
    pub const fn is_poly(self) -> bool {
        matches!(
            self,
            Self::LowPoly | Self::LowMidPoly | Self::MidPoly | Self::MidHighPoly
        )
    }

    /// Returns `true` when `kind` is permitted inside a group locked to this `type_file`.
    pub const fn allows_node_kind(self, kind: NodeKind) -> bool {
        match self {
            Self::Pixel => matches!(kind, NodeKind::Group | NodeKind::PixelCanvas),
            Self::Voxel => matches!(
                kind,
                NodeKind::Group
                    | NodeKind::VoxelVolume
                    | NodeKind::RigRoot
                    | NodeKind::Light
                    | NodeKind::Decal
            ),
            Self::LowPoly | Self::LowMidPoly | Self::MidPoly | Self::MidHighPoly => matches!(
                kind,
                NodeKind::Group
                    | NodeKind::PolyMesh
                    | NodeKind::RigRoot
                    | NodeKind::Light
                    | NodeKind::Decal
            ),
        }
    }

    /// One-click polygon tier upgrade path exposed in the standalone Tessel asset editor (`MF5d`).
    pub const fn upgrade_target(self) -> Option<Self> {
        match self {
            Self::LowPoly => Some(Self::LowMidPoly),
            Self::MidPoly => Some(Self::MidHighPoly),
            Self::Pixel | Self::Voxel | Self::LowMidPoly | Self::MidHighPoly => None,
        }
    }

    /// Button label for the 1-click polygon tier upgrade in the standalone Tessel inspector (`MF5d`).
    pub const fn upgrade_button_label(self) -> Option<&'static str> {
        match self {
            Self::LowPoly => Some("Upgrade to Low-Mid-Poly"),
            Self::MidPoly => Some("Upgrade to Mid-High-Poly"),
            Self::Pixel | Self::Voxel | Self::LowMidPoly | Self::MidHighPoly => None,
        }
    }

    /// Maximum triangle ceiling per mesh enforced for this `type_file` tier (`MF6`, `§3`).
    /// Returns `0` for non-polygonal mediums (`pixel` and `voxel`).
    pub const fn max_triangles_per_mesh(self) -> usize {
        match self {
            Self::Pixel | Self::Voxel => 0,
            Self::LowPoly => 10_000,
            Self::LowMidPoly => 30_000,
            Self::MidPoly => 100_000,
            Self::MidHighPoly => 250_000,
        }
    }

    /// Returns `true` when dense sculpting or smooth subdivision is permitted on this tier (`MF6`, `§3`).
    /// Pure `low-poly` strictly rejects dense sculpting and smooth subdivision to preserve crisp silhouettes.
    pub const fn allows_dense_sculpt_or_smooth_subdivide(self) -> bool {
        matches!(self, Self::LowMidPoly | Self::MidPoly | Self::MidHighPoly)
    }

    /// Maximum `mesh_smooth_subdivide` levels allowed per invocation for this tier (`MF6`, `§3`).
    pub const fn max_smooth_subdivide_levels(self) -> u32 {
        match self {
            Self::Pixel | Self::Voxel | Self::LowPoly => 0,
            Self::LowMidPoly => 1,
            Self::MidPoly | Self::MidHighPoly => 2,
        }
    }

    /// Maximum vertex skinning bone influences per vertex for this tier (`RV-04`).
    /// `Voxel` defaults to 1-bone rigid segment binding; `LowPoly` uses hard 1–2 bone skinning;
    /// `LowMidPoly`..`MidHighPoly` support full smooth 4-bone Linear Blend Skinning.
    pub const fn max_skin_influences(self) -> usize {
        match self {
            Self::Pixel => 0,
            Self::Voxel => 1,
            Self::LowPoly => 2,
            Self::LowMidPoly | Self::MidPoly | Self::MidHighPoly => 4,
        }
    }

    /// Returns `true` when advanced smooth weight-paint tools (`Mirror X`, `Smooth`, 4-bone
    /// `Normalize`) are permitted (`RV-04`).
    pub const fn allows_advanced_weight_paint(self) -> bool {
        matches!(self, Self::LowMidPoly | Self::MidPoly | Self::MidHighPoly)
    }

    /// Returns `true` when Morph Targets / Facial Blend Shapes are supported (`RV-04`).
    pub const fn allows_morph_targets(self) -> bool {
        matches!(self, Self::LowMidPoly | Self::MidPoly | Self::MidHighPoly)
    }

    /// Returns `true` when dense Cloth Bone Grid secondary rigs are permitted (`RV-04`).
    pub const fn allows_cloth_bone_grid(self) -> bool {
        matches!(self, Self::LowMidPoly | Self::MidPoly | Self::MidHighPoly)
    }

    /// Returns `true` when volumetric SDF remeshing (`MeshBridgeMode::VoxelRemesh`)
    /// is permitted in this Poly tier (`PL-06`, `#17`). Pure `LowPoly` uses topological `EdgeLoop` only
    /// for `mesh_bridge`, while allowing `mesh_sdf_cutout` within its `10,000`-triangle ceiling.
    pub const fn allows_volumetric_sdf_remesh(self) -> bool {
        matches!(self, Self::LowMidPoly | Self::MidPoly | Self::MidHighPoly)
    }

    /// Tier-explicit entity kind label for mesh/content nodes owned by this `type_file` (`PE-01`, `PE-04`).
    pub const fn mesh_entity_kind(self) -> &'static str {
        match self {
            Self::Pixel => "PixelCanvas",
            Self::Voxel => "VoxelVolume",
            Self::LowPoly => "LowPolyMesh",
            Self::LowMidPoly => "LowMidPolyMesh",
            Self::MidPoly => "MidPolyMesh",
            Self::MidHighPoly => "MidHighPolyMesh",
        }
    }

    /// Full per-tier polygonal contract profile (`PE-04`, `TE2`).
    /// Returns `None` for non-polygonal mediums (`Pixel`, `Voxel`).
    pub const fn poly_tier_profile(self) -> Option<PolyTierProfile> {
        match self {
            Self::Pixel | Self::Voxel => None,
            Self::LowPoly => Some(PolyTierProfile {
                type_file: Self::LowPoly,
                entity_kind: "LowPolyMesh",
                max_triangles_per_mesh: 10_000,
                default_radial_segments: 8,
                default_sphere_rings: 8,
                default_smooth_shading: false,
                default_auto_smooth_angle_deg: 0.0,
            }),
            Self::LowMidPoly => Some(PolyTierProfile {
                type_file: Self::LowMidPoly,
                entity_kind: "LowMidPolyMesh",
                max_triangles_per_mesh: 30_000,
                default_radial_segments: 16,
                default_sphere_rings: 12,
                default_smooth_shading: true,
                default_auto_smooth_angle_deg: 35.0,
            }),
            Self::MidPoly => Some(PolyTierProfile {
                type_file: Self::MidPoly,
                entity_kind: "MidPolyMesh",
                max_triangles_per_mesh: 100_000,
                default_radial_segments: 24,
                default_sphere_rings: 16,
                default_smooth_shading: true,
                default_auto_smooth_angle_deg: 40.0,
            }),
            Self::MidHighPoly => Some(PolyTierProfile {
                type_file: Self::MidHighPoly,
                entity_kind: "MidHighPolyMesh",
                max_triangles_per_mesh: 250_000,
                default_radial_segments: 32,
                default_sphere_rings: 24,
                default_smooth_shading: true,
                default_auto_smooth_angle_deg: 45.0,
            }),
        }
    }

    /// Default scene preflight triangle budget for this `type_file` (`PE-05`, `RA-04`).
    /// Polygonal tiers use their exact tier ceiling (`10k` / `30k` / `100k` / `250k`);
    /// non-polygonal mediums (`Pixel` / `Voxel`) fall back to [`crate::mesh::DEFAULT_POLYGUARD_HARD_MAX_TRIANGLES`].
    pub const fn preflight_default_max_triangles(self) -> usize {
        let cap = self.max_triangles_per_mesh();
        if cap > 0 {
            cap
        } else {
            crate::mesh::DEFAULT_POLYGUARD_HARD_MAX_TRIANGLES
        }
    }

    /// Canonical domain bucket for this `type_file` (`"pixel"`, `"voxel"`, or `"poly"`) (`DT1`, `#21`).
    pub const fn domain(self) -> &'static str {
        match self {
            Self::Pixel => "pixel",
            Self::Voxel => "voxel",
            Self::LowPoly | Self::LowMidPoly | Self::MidPoly | Self::MidHighPoly => "poly",
        }
    }

    /// Node kinds permitted inside a group locked to this `type_file` (`DT1`, `#21`).
    pub const fn allowed_node_kind_names(self) -> &'static [&'static str] {
        match self {
            Self::Pixel => &["Group", "PixelCanvas"],
            Self::Voxel => &["Group", "VoxelVolume", "RigRoot", "Light", "Decal"],
            Self::LowPoly | Self::LowMidPoly | Self::MidPoly | Self::MidHighPoly => {
                &["Group", "PolyMesh", "RigRoot", "Light", "Decal"]
            }
        }
    }

    /// Builds the authoritative [`TierCapabilitySpec`] for this `type_file` (`DT1`, `#21`).
    pub fn capability_spec(self) -> TierCapabilitySpec {
        let poly = self.poly_tier_profile();
        TierCapabilitySpec {
            type_file: self,
            label: self.label().to_string(),
            domain: self.domain().to_string(),
            is_poly: self.is_poly(),
            entity_kind: self.mesh_entity_kind().to_string(),
            allowed_node_kinds: self
                .allowed_node_kind_names()
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            max_triangles_per_mesh: self.max_triangles_per_mesh(),
            preflight_default_max_triangles: self.preflight_default_max_triangles(),
            allows_dense_sculpt_or_smooth_subdivide: self.allows_dense_sculpt_or_smooth_subdivide(),
            max_smooth_subdivide_levels: self.max_smooth_subdivide_levels(),
            allows_volumetric_sdf_remesh: self.allows_volumetric_sdf_remesh(),
            allows_sdf_cutout: self.is_poly(),
            allows_morph_targets: self.allows_morph_targets(),
            allows_cloth_bone_grid: self.allows_cloth_bone_grid(),
            allows_advanced_weight_paint: self.allows_advanced_weight_paint(),
            max_skin_influences: self.max_skin_influences(),
            upgrade_target: self.upgrade_target(),
            default_radial_segments: poly.map(|p| p.default_radial_segments),
            default_sphere_rings: poly.map(|p| p.default_sphere_rings),
            default_smooth_shading: poly.map(|p| p.default_smooth_shading),
            default_auto_smooth_angle_deg: poly.map(|p| p.default_auto_smooth_angle_deg),
            max_canvas_dim: (self == Self::Pixel).then_some(crate::pixel::MAX_PIXEL_CANVAS_DIM),
            max_voxel_coord_abs: (self == Self::Voxel).then_some(crate::voxel::MAX_VOXEL_COORD_ABS),
            max_vox_export_dim: (self == Self::Voxel).then_some(crate::voxel::VOX_MAX_DIM),
            max_greedy_mesh_span: (self == Self::Voxel)
                .then_some(crate::voxel::GREEDY_MESH_MAX_SPAN),
        }
    }

    /// Builds the authoritative [`TierCapabilityMatrix`] for all 6 canonical `type_file`s (`DT1`, `#21`).
    pub fn capability_matrix() -> TierCapabilityMatrix {
        TierCapabilityMatrix {
            schema_version: 1,
            poly_entry_tiers: Self::POLY_ENTRY_TIERS.to_vec(),
            rejected_type_files: vec!["high-poly".to_string()],
            tiers: Self::ALL.iter().map(|t| t.capability_spec()).collect(),
        }
    }
}

impl fmt::Display for GroupTypeFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for GroupTypeFile {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

fn validate_group_segment(seg: &str, full_raw: &str) -> Result<(), CoreError> {
    if seg.is_empty() || seg == "." || seg == ".." || seg.trim() != seg {
        return Err(CoreError::InvalidGroupPath(full_raw.to_string()));
    }
    if seg.chars().any(|c| {
        c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '/')
    }) {
        return Err(CoreError::InvalidGroupPath(full_raw.to_string()));
    }
    Ok(())
}

/// Nano-Unit: Validated canonical relative path identifying a `group-scene` or `child-group`
/// (e.g. `"group-scene"`, `"group-scenes/zona_f_showroom"`, or
/// `"group-scenes/zona_f_showroom/sports_coupe"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct GroupPath(String);

impl GroupPath {
    /// Validates and constructs a canonical POSIX-style relative `GroupPath`.
    pub fn new(raw: impl Into<String>) -> Result<Self, CoreError> {
        let s = raw.into();
        if s.is_empty()
            || s.chars().count() > MAX_GROUP_PATH_LEN
            || s.starts_with('/')
            || s.ends_with('/')
            || s.contains('\\')
        {
            return Err(CoreError::InvalidGroupPath(s));
        }
        let mut depth = 0usize;
        for seg in s.split('/') {
            depth += 1;
            if depth > MAX_GROUP_PATH_DEPTH {
                return Err(CoreError::InvalidGroupPath(s));
            }
            validate_group_segment(seg, &s)?;
        }
        if depth == 0 {
            return Err(CoreError::InvalidGroupPath(s));
        }
        Ok(Self(s))
    }

    /// Returns the canonical `"group-scene"` root path used by standalone `.tessel` assets.
    pub fn single_asset_root() -> Self {
        Self(SINGLE_ASSET_GROUP_PATH.to_string())
    }

    /// Constructs a top-level `.tesselstudio` group path `"group-scenes/<name>"`.
    pub fn studio_group(name: &str) -> Result<Self, CoreError> {
        validate_group_segment(name, name)?;
        Self::new(format!("{STUDIO_GROUPS_PREFIX}/{name}"))
    }

    /// Appends a single validated child-group segment to this path.
    pub fn join(&self, child_segment: &str) -> Result<Self, CoreError> {
        validate_group_segment(child_segment, child_segment)?;
        Self::new(format!("{}/{child_segment}", self.0))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn segments(&self) -> std::str::Split<'_, char> {
        self.0.split('/')
    }

    pub fn depth(&self) -> usize {
        self.0.split('/').count()
    }

    /// Returns the final path segment (group directory name).
    pub fn leaf(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    /// Returns the parent path if this path has at least two segments.
    pub fn parent(&self) -> Option<Self> {
        let idx = self.0.rfind('/')?;
        Some(Self(self.0[..idx].to_string()))
    }

    pub fn is_single_asset_root(&self) -> bool {
        self.0 == SINGLE_ASSET_GROUP_PATH
    }

    /// Returns `true` when this path resides under `group-scenes/<main>...` (depth >= 2).
    pub fn is_studio_group(&self) -> bool {
        self.0.starts_with(STUDIO_GROUPS_PREFIX)
            && self.0.as_bytes().get(STUDIO_GROUPS_PREFIX.len()) == Some(&b'/')
            && self.depth() >= 2
    }

    /// Returns `true` when this path is a top-level studio Main Group (`group-scenes/<main>`).
    pub fn is_studio_main_group(&self) -> bool {
        self.is_studio_group() && self.depth() == 2
    }

    /// Returns `true` when this path is a direct studio Child Group (`group-scenes/<main>/<child>`).
    pub fn is_studio_direct_child_group(&self) -> bool {
        self.is_studio_group() && self.depth() == 3
    }

    /// Returns the enclosing top-level studio Main Group (`group-scenes/<main>`) for any
    /// studio group path (`MainGroup` or nested `ChildGroup`), or `None` for non-studio paths.
    pub fn studio_main_group(&self) -> Option<Self> {
        if !self.is_studio_group() {
            return None;
        }
        let mut parts = self.0.split('/');
        let prefix = parts.next()?;
        let main = parts.next()?;
        Some(Self(format!("{prefix}/{main}")))
    }

    /// Returns `true` when this path represents a nested `child-group` under `group-scenes/<root>/<child>...`.
    pub fn is_child_group(&self) -> bool {
        self.is_studio_group() && self.depth() >= 3
    }
}

impl fmt::Display for GroupPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for GroupPath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for GroupPath {
    type Error = CoreError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<GroupPath> for String {
    fn from(value: GroupPath) -> Self {
        value.0
    }
}

use crate::math::default_true;
fn default_near_max_m() -> f32 {
    15.0
}
fn default_mid_max_m() -> f32 {
    45.0
}
fn default_far_max_m() -> f32 {
    100.0
}
fn default_cull_beyond_m() -> f32 {
    100.0
}
fn default_studio_fog_start_m() -> f32 {
    40.0
}
fn default_studio_fog_density() -> f32 {
    0.015
}
fn default_studio_fog_height_falloff() -> f32 {
    0.12
}
fn default_studio_fog_color() -> [f32; 3] {
    [0.08, 0.10, 0.14]
}
fn default_shadow_cull_distance_m() -> f32 {
    45.0
}

/// Sub-Unit: Studio-wide lightweight render pipeline, 3-ring view-range, and V-Fog settings
/// persisted in `studio/config`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StudioRenderConfig {
    /// Bypass heavy textures, coloring, glass refraction, and bloom (default `true` in `.tesselstudio`).
    #[serde(default)]
    pub structural_clay_only: bool,
    /// Ring 1 upper bound in meters (full detail according to `type_file`, default `15.0`).
    #[serde(default = "default_near_max_m")]
    pub near_max_m: f32,
    /// Ring 2 upper bound in meters (main geometry, detail shadows off, default `45.0`).
    #[serde(default = "default_mid_max_m")]
    pub mid_max_m: f32,
    /// Ring 3 upper bound in meters (macro structures only, small props culled, default `100.0`).
    #[serde(default = "default_far_max_m")]
    pub far_max_m: f32,
    /// Hard cull threshold in meters beyond which non-landmark groups are skipped (default `100.0`).
    #[serde(default = "default_cull_beyond_m")]
    pub cull_beyond_m: f32,
    /// Enables V-Fog synchronized with `PostProcessSettings` distance + height fog.
    #[serde(default)]
    pub fog_enabled: bool,
    /// Distance in meters where V-Fog begins (typically slightly before `mid_max_m`, default `40.0`).
    #[serde(default = "default_studio_fog_start_m")]
    pub fog_start_m: f32,
    /// Distance fog density blending the Mid -> Far cull boundary smoothly (`0.0..=1.0`).
    #[serde(default = "default_studio_fog_density")]
    pub fog_density: f32,
    /// Vertical height-fog falloff across floors/elevations (`0.0..=5.0`).
    #[serde(default = "default_studio_fog_height_falloff")]
    pub fog_height_falloff: f32,
    /// V-Fog sRGB color `[r, g, b]` (`0.0..=1.0`).
    #[serde(default = "default_studio_fog_color")]
    pub fog_color: [f32; 3],
}

impl Default for StudioRenderConfig {
    fn default() -> Self {
        Self {
            structural_clay_only: false,
            near_max_m: default_near_max_m(),
            mid_max_m: default_mid_max_m(),
            far_max_m: default_far_max_m(),
            cull_beyond_m: default_cull_beyond_m(),
            fog_enabled: false,
            fog_start_m: default_studio_fog_start_m(),
            fog_density: default_studio_fog_density(),
            fog_height_falloff: default_studio_fog_height_falloff(),
            fog_color: default_studio_fog_color(),
        }
    }
}

impl StudioRenderConfig {
    /// Preset for `.tesselstudio` assembly workspaces (`structural_clay_only = true`, V-Fog active).
    pub fn studio_default() -> Self {
        Self {
            structural_clay_only: true,
            fog_enabled: true,
            ..Self::default()
        }
    }

    /// Synchronizes `StudioRenderConfig` V-Fog into `PostProcessSettings` for PBR/NPR forward
    /// rendering (`§5.2 A.2`). Preserves explicit user `PostProcessSettings` fog when already
    /// enabled; otherwise overlays `StudioRenderConfig` V-Fog parameters seamlessly.
    pub fn effective_fog_for_post_process(
        &self,
        post_process: &PostProcessSettings,
    ) -> PostProcessSettings {
        if post_process.fog_enabled || !self.fog_enabled {
            return *post_process;
        }
        let mut merged = *post_process;
        merged.fog_enabled = true;
        merged.fog_start = if self.fog_start_m.is_finite() {
            self.fog_start_m.clamp(0.0, 10_000.0)
        } else {
            default_studio_fog_start_m()
        };
        merged.fog_density = if self.fog_density.is_finite() {
            self.fog_density.clamp(0.0, 1.0)
        } else {
            default_studio_fog_density()
        };
        merged.fog_height_falloff = if self.fog_height_falloff.is_finite() {
            self.fog_height_falloff.clamp(0.0, 5.0)
        } else {
            default_studio_fog_height_falloff()
        };
        merged.fog_color = [
            if self.fog_color[0].is_finite() {
                self.fog_color[0].clamp(0.0, 1.0)
            } else {
                0.08
            },
            if self.fog_color[1].is_finite() {
                self.fog_color[1].clamp(0.0, 1.0)
            } else {
                0.10
            },
            if self.fog_color[2].is_finite() {
                self.fog_color[2].clamp(0.0, 1.0)
            } else {
                0.14
            },
        ];
        merged
    }

    /// Validates finiteness and monotonic ring ordering (`0 < near <= mid <= far <= cull_beyond`)
    /// and clamps fog channels to safe rendering bounds.
    pub fn validated(self) -> Result<Self, CoreError> {
        if !self.near_max_m.is_finite()
            || !self.mid_max_m.is_finite()
            || !self.far_max_m.is_finite()
            || !self.cull_beyond_m.is_finite()
            || !self.fog_start_m.is_finite()
            || !self.fog_density.is_finite()
            || !self.fog_height_falloff.is_finite()
            || self.fog_color.iter().any(|c| !c.is_finite())
        {
            return Err(CoreError::OutOfBounds);
        }
        if self.near_max_m <= 0.0
            || self.mid_max_m < self.near_max_m
            || self.far_max_m < self.mid_max_m
            || self.cull_beyond_m < self.far_max_m
            || self.fog_start_m < 0.0
        {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            structural_clay_only: self.structural_clay_only,
            near_max_m: self.near_max_m.min(10_000.0),
            mid_max_m: self.mid_max_m.min(10_000.0),
            far_max_m: self.far_max_m.min(10_000.0),
            cull_beyond_m: self.cull_beyond_m.min(10_000.0),
            fog_enabled: self.fog_enabled,
            fog_start_m: self.fog_start_m.min(10_000.0),
            fog_density: self.fog_density.clamp(0.0, 1.0),
            fog_height_falloff: self.fog_height_falloff.clamp(0.0, 5.0),
            fog_color: [
                self.fog_color[0].clamp(0.0, 1.0),
                self.fog_color[1].clamp(0.0, 1.0),
                self.fog_color[2].clamp(0.0, 1.0),
            ],
        })
    }
}

/// Per-group streaming residency state for large `.tesselstudio` assemblies (`TS6`, Issue #23).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupLoadState {
    /// Full geometry/voxel/pixel payloads resident in memory and uploaded to GPU.
    #[default]
    Loaded,
    /// Heavy geometry payloads skipped/evicted from GPU; lightweight world-AABB proxy wireframe rendered.
    ProxyBbox,
    /// Heavy geometry payloads skipped/evicted from GPU and hidden from viewport; manifest & CausalGraph intact.
    Unloaded,
}

impl GroupLoadState {
    pub const ALL: [Self; 3] = [Self::Loaded, Self::ProxyBbox, Self::Unloaded];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Loaded => "loaded",
            Self::ProxyBbox => "proxy_bbox",
            Self::Unloaded => "unloaded",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "loaded" | "full" => Ok(Self::Loaded),
            "proxy_bbox" | "proxy" | "bbox" => Ok(Self::ProxyBbox),
            "unloaded" | "offload" | "evicted" => Ok(Self::Unloaded),
            other => Err(CoreError::InvalidGroupPath(format!(
                "unknown group load_state '{other}'; expected loaded|proxy_bbox|unloaded"
            ))),
        }
    }

    pub const fn is_loaded(self) -> bool {
        matches!(self, Self::Loaded)
    }

    pub const fn is_proxy(self) -> bool {
        matches!(self, Self::ProxyBbox)
    }

    pub const fn is_unloaded(self) -> bool {
        matches!(self, Self::Unloaded)
    }

    /// Combines a parent `MainGroup` load state with a `ChildGroup`'s own load state:
    /// `Unloaded` dominates `ProxyBbox`, which dominates `Loaded`.
    pub const fn combine_effective(parent: Self, child: Self) -> Self {
        match (parent, child) {
            (Self::Unloaded, _) | (_, Self::Unloaded) => Self::Unloaded,
            (Self::ProxyBbox, _) | (_, Self::ProxyBbox) => Self::ProxyBbox,
            (Self::Loaded, Self::Loaded) => Self::Loaded,
        }
    }
}

/// Role of a group or divider during Wall Occlusion & Transparent Divider culling (`§5.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccluderRole {
    /// Solid wall, slab, or structural core that occludes `Occludee` groups behind it.
    Occluder,
    /// Glass pane, balcony rail, or atrium void: does NOT occlude geometry behind it.
    TransparentDivider,
    /// Room contents, tenants, or props eligible for occlusion culling behind an `Occluder`.
    #[default]
    Occludee,
    /// Exempt from occlusion culling (e.g. sky elements or exterior macro landmarks).
    IgnoreOcclusion,
}

/// Draw-call batching & Godot 4 instancing strategy for a group (`§5.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchingMode {
    #[default]
    None,
    /// Merge compatible static meshes within a zone/block.
    StaticBatch,
    /// Repeating props (chairs, pillars, lamps) -> hardware GPU instancing / `MultiMeshInstance3D`.
    Instanced,
}

/// Physics collider generation profile for `Spawn Character Helper` and Godot 4 export (`§5.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollisionProfile {
    #[default]
    None,
    /// Exact static triangle mesh collider (walls, floors, stairs, ramps).
    StaticTrimesh,
    /// Convex hull or box collider (props, vehicles, obstacles).
    ConvexOrBox,
}

/// Non-destructive per-instance overrides preserved across `reload_linked_modules` (`TS3`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LinkedModuleOverride {
    /// Optional local ChildGroup root transform override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<crate::scene::Transform>,
    /// Optional local visibility override on the ChildGroup root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    /// Optional non-destructive tint/roughness/SSS/dissolve override applied to linked member nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_override: Option<crate::scene::NodeMaterialOverride>,
    /// Optional named variant tag stored on the linked instance (`<= 64` chars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

impl LinkedModuleOverride {
    pub fn validated(&self) -> Result<(), CoreError> {
        if let Some(tr) = &self.transform {
            if !tr.translation.is_finite()
                || !tr.rotation.is_finite()
                || tr.rotation.length_squared() <= 1e-8
                || !tr.scale.is_finite()
            {
                return Err(CoreError::OutOfBounds);
            }
        }
        if let Some(ov) = self.material_override {
            let _ = ov.validated()?;
        }
        if let Some(var) = &self.variant {
            let trimmed = var.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > 64
                || var.chars().any(char::is_control)
            {
                return Err(CoreError::InvalidGroupPath(format!(
                    "invalid linked module variant '{var}'"
                )));
            }
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.transform.is_none()
            && self.visible.is_none()
            && self.material_override.is_none()
            && self.variant.is_none()
    }
}

/// External `.tessel` (v3) module reference metadata stored on a `.tesselstudio` ChildGroup (`TS3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkedModuleRef {
    /// Safe relative POSIX path to the external `.tessel` v3 bundle inside the workspace/export sandbox.
    pub source_path: String,
    /// Deterministic FNV-1a content hash of the external `.tessel` bundle at last link/reload.
    #[serde(default)]
    pub source_hash: u64,
    /// Commit sequence of the external `.tessel` bundle at last link/reload.
    #[serde(default)]
    pub source_commit_seq: u64,
    /// Non-destructive local overrides re-applied on every reload without mutating the source `.tessel`.
    #[serde(default)]
    pub overrides: LinkedModuleOverride,
}

impl LinkedModuleRef {
    pub fn validated(&self) -> Result<(), CoreError> {
        let trimmed = self.source_path.trim();
        if trimmed.is_empty()
            || self.source_path.chars().any(char::is_control)
            || trimmed.starts_with('/')
            || trimmed.starts_with('\\')
            || trimmed.contains('\\')
        {
            return Err(CoreError::InvalidGroupPath(self.source_path.clone()));
        }
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return Err(CoreError::InvalidGroupPath(self.source_path.clone()));
        }
        if trimmed.split('/').any(|seg| seg.is_empty() || seg == "..") {
            return Err(CoreError::InvalidGroupPath(self.source_path.clone()));
        }
        self.overrides.validated()
    }
}

/// Sub-Unit: Unified composable render, occlusion, batching, and collision metadata per
/// `group-scene` / `child-group` persisted in `studio/ref`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderRefEntry {
    pub group_path: GroupPath,
    /// Medium and geometry tier lock for all direct items inside this group.
    pub type_file: GroupTypeFile,
    /// Optional `SceneNode` root anchoring this group in `SceneState::nodes`.
    #[serde(default)]
    pub root_node_id: Option<NodeId>,
    /// Direct scene node IDs owned by this group (deterministic sorted set).
    #[serde(default)]
    pub member_node_ids: BTreeSet<NodeId>,
    /// Block rendering zone/floor identifier (e.g. `"floor_1_atrium"`).
    #[serde(default)]
    pub zone_id: String,
    /// Adjacent zones reachable through open portals from `zone_id`.
    #[serde(default)]
    pub connected_zones: BTreeSet<String>,
    /// Accumulative world-space AABB `[[min_x, min_y, min_z], [max_x, max_y, max_z]]`.
    #[serde(default)]
    pub world_aabb: [[f32; 3]; 2],
    /// Keeps this group visible past small-prop far cull distance.
    #[serde(default)]
    pub macro_landmark: bool,
    /// Wall occlusion vs transparent divider policy.
    #[serde(default)]
    pub occluder_role: OccluderRole,
    /// Optional per-group `[near, mid, far]` view-range override in meters.
    #[serde(default)]
    pub view_range_override: Option<[f32; 3]>,
    /// Enables directional shadow casting for this group.
    #[serde(default = "default_true")]
    pub cast_shadow: bool,
    /// Enables directional shadow receiving for this group.
    #[serde(default = "default_true")]
    pub receive_shadow: bool,
    /// Maximum distance in meters at which this group casts shadows.
    #[serde(default = "default_shadow_cull_distance_m")]
    pub shadow_cull_distance_m: f32,
    /// Static batching or GPU instancing policy.
    #[serde(default)]
    pub batching_mode: BatchingMode,
    /// Physics collider policy for `Spawn Character Helper` and Godot 4 export.
    #[serde(default)]
    pub collision_profile: CollisionProfile,
    /// Marks this group as needing incremental GPU buffer rebuild and disk flush.
    #[serde(default)]
    pub dirty: bool,
    /// Prevents mutating this group or any of its member nodes until unlocked (`TS1`).
    #[serde(default)]
    pub locked: bool,
    /// Streaming & proxy residency state (`loaded`, `proxy_bbox`, `unloaded`, `TS6`).
    #[serde(default)]
    pub load_state: GroupLoadState,
    /// Optional external `.tessel` module link metadata for live-reloaded ChildGroups (`TS3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_module: Option<LinkedModuleRef>,
}

impl RenderRefEntry {
    /// Creates a new `RenderRefEntry` with default composable policies for `group_path` and `type_file`.
    pub fn new(group_path: GroupPath, type_file: GroupTypeFile) -> Self {
        Self {
            group_path,
            type_file,
            root_node_id: None,
            member_node_ids: BTreeSet::new(),
            zone_id: String::new(),
            connected_zones: BTreeSet::new(),
            world_aabb: [[0.0; 3]; 2],
            macro_landmark: false,
            occluder_role: OccluderRole::Occludee,
            view_range_override: None,
            cast_shadow: true,
            receive_shadow: true,
            shadow_cull_distance_m: default_shadow_cull_distance_m(),
            batching_mode: BatchingMode::None,
            collision_profile: CollisionProfile::None,
            dirty: true,
            locked: false,
            load_state: GroupLoadState::Loaded,
            linked_module: None,
        }
    }

    /// Validates numeric finiteness and monotonic distance bounds.
    pub fn validated(&self) -> Result<(), CoreError> {
        let [bmin, bmax] = self.world_aabb;
        for axis in 0..3 {
            if !bmin[axis].is_finite() || !bmax[axis].is_finite() || bmin[axis] > bmax[axis] {
                return Err(CoreError::OutOfBounds);
            }
        }
        if !self.shadow_cull_distance_m.is_finite() || self.shadow_cull_distance_m < 0.0 {
            return Err(CoreError::OutOfBounds);
        }
        if let Some([near, mid, far]) = self.view_range_override {
            if !near.is_finite()
                || !mid.is_finite()
                || !far.is_finite()
                || near <= 0.0
                || mid < near
                || far < mid
            {
                return Err(CoreError::OutOfBounds);
            }
        }
        if let Some(lm) = &self.linked_module {
            lm.validated()?;
        }
        Ok(())
    }

    /// Resolves effective `[near, mid, far]` view-range thresholds combining override and studio config.
    pub fn effective_view_ranges(&self, studio: &StudioRenderConfig) -> [f32; 3] {
        self.view_range_override
            .unwrap_or([studio.near_max_m, studio.mid_max_m, studio.far_max_m])
    }

    pub fn world_aabb_vecs(&self) -> (Vec3, Vec3) {
        (
            Vec3::from_array(self.world_aabb[0]),
            Vec3::from_array(self.world_aabb[1]),
        )
    }

    pub fn set_world_aabb(&mut self, min: Vec3, max: Vec3) {
        if min.is_finite() && max.is_finite() {
            self.world_aabb = [min.to_array(), max.to_array()];
        }
    }

    /// Returns `true` when this group participates in `Spawn Character Helper` physical collision
    /// (`collision_profile != None` or structural barrier `Occluder` / `TransparentDivider`).
    pub const fn is_collidable(&self) -> bool {
        !matches!(self.collision_profile, CollisionProfile::None)
            || matches!(
                self.occluder_role,
                OccluderRole::Occluder | OccluderRole::TransparentDivider
            )
    }
}

/// Active walkthrough helper permitted while `.tesselstudio` is in `View Renderer` (`Rendered`) mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewRendererHelper {
    /// Free-cam walkthrough (`WASD` / `Shift` / `Q`/`E`) with noclip (passes through walls).
    #[default]
    CameraWalkNoclip,
    /// Grounded physics capsule (`1.75 m` height, `0.30 m` radius): wall collision, stair step-up, jump.
    SpawnCharacterHelper,
}

/// Sub-Unit: Strict read-only inspection lock state for `.tesselstudio` `View Renderer` mode (`§5.1`).
///
/// While `active == true`:
/// - All mediums (`Poly` all tiers + `Voxel` + `Pixel`) render together.
/// - Every scene/geometry/transform mutation command and undo/redo operation is blocked with
///   [`CoreError::ViewRendererReadOnly`] until `View Renderer` mode is exited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ViewRendererState {
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub active_helper: ViewRendererHelper,
}

impl ViewRendererState {
    pub const fn is_read_only(&self) -> bool {
        self.active
    }
}

fn default_section_plane_normal() -> [f32; 3] {
    [0.0, -1.0, 0.0]
}

/// Real-time world-space architectural section clipping plane (`TS7`, Issue #23).
///
/// Fragments satisfying `dot(world_pos - origin, normal) >= 0.0` are kept; fragments on the
/// negative half-space are discarded in the GPU shaders without mutating geometry.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SectionPlaneState {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub origin: [f32; 3],
    #[serde(default = "default_section_plane_normal")]
    pub normal: [f32; 3],
}

impl Default for SectionPlaneState {
    fn default() -> Self {
        Self {
            enabled: false,
            origin: [0.0, 0.0, 0.0],
            normal: default_section_plane_normal(),
        }
    }
}

impl SectionPlaneState {
    /// Validates finite coordinates and normalizes `normal` to unit length.
    pub fn validated(self) -> Result<Self, CoreError> {
        let origin = Vec3::from_array(self.origin);
        let normal = Vec3::from_array(self.normal);
        if !origin.is_finite() || !normal.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
        let len_sq = normal.length_squared();
        if len_sq <= 1e-8 {
            return Err(CoreError::OutOfBounds);
        }
        let unit = (normal / len_sq.sqrt()).to_array();
        Ok(Self {
            enabled: self.enabled,
            origin: self.origin,
            normal: unit,
        })
    }

    /// Constructs a section plane perpendicular to a cardinal axis (`"x"`, `"-x"`, `"y"`, `"-y"`,
    /// `"z"`, `"-z"`) positioned at `offset` meters along that axis.
    pub fn from_axis(axis: &str, offset: f32, enabled: bool) -> Result<Self, CoreError> {
        if !offset.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
        let (origin, normal) = match axis.trim().to_ascii_lowercase().as_str() {
            "x" | "+x" => ([offset, 0.0, 0.0], [1.0, 0.0, 0.0]),
            "-x" => ([offset, 0.0, 0.0], [-1.0, 0.0, 0.0]),
            "y" | "+y" => ([0.0, offset, 0.0], [0.0, 1.0, 0.0]),
            "-y" => ([0.0, offset, 0.0], [0.0, -1.0, 0.0]),
            "z" | "+z" => ([0.0, 0.0, offset], [0.0, 0.0, 1.0]),
            "-z" => ([0.0, 0.0, offset], [0.0, 0.0, -1.0]),
            _ => return Err(CoreError::OutOfBounds),
        };
        Self {
            enabled,
            origin,
            normal,
        }
        .validated()
    }

    /// Returns the GPU plane equation `[nx, ny, nz, -dot(origin, normal)]` when enabled, or
    /// `[0.0; 4]` (zero normal disables clipping in WGSL) when disabled.
    pub fn plane_equation(&self) -> [f32; 4] {
        if !self.enabled {
            return [0.0, 0.0, 0.0, 0.0];
        }
        let origin = Vec3::from_array(self.origin);
        let normal = Vec3::from_array(self.normal);
        if !origin.is_finite() || !normal.is_finite() || normal.length_squared() <= 1e-8 {
            return [0.0, 0.0, 0.0, 0.0];
        }
        let n = normal.normalize();
        [n.x, n.y, n.z, -origin.dot(n)]
    }
}

/// Returns the default [`GroupTypeFile`] for a given [`AppMode`] when no explicit tier is chosen.
pub const fn default_type_file_for_mode(mode: AppMode) -> GroupTypeFile {
    match mode {
        AppMode::Pixel => GroupTypeFile::Pixel,
        AppMode::Voxel => GroupTypeFile::Voxel,
        AppMode::Poly | AppMode::Character => GroupTypeFile::LowPoly,
    }
}

/// Validates that `type_file` is compatible with `mode` (`PT1`).
///
/// - `AppMode::Pixel` requires [`GroupTypeFile::Pixel`].
/// - `AppMode::Voxel` requires [`GroupTypeFile::Voxel`].
/// - `AppMode::Poly` and `AppMode::Character` require any polygonal tier (`GroupTypeFile::is_poly`).
pub fn validate_type_file_for_mode(
    mode: AppMode,
    type_file: GroupTypeFile,
) -> Result<(), CoreError> {
    let valid = match mode {
        AppMode::Pixel => type_file == GroupTypeFile::Pixel,
        AppMode::Voxel => type_file == GroupTypeFile::Voxel,
        AppMode::Poly | AppMode::Character => type_file.is_poly(),
    };
    if valid {
        Ok(())
    } else {
        Err(CoreError::InvalidGroupTypeFile(format!(
            "type_file '{}' is incompatible with mode '{}'",
            type_file.as_str(),
            mode.label()
        )))
    }
}

/// Validates `entry`'s member nodes against `target` [`GroupTypeFile`] (`PT-01`).
///
/// Scans all `scene.nodes` when `entry.group_path.is_single_asset_root()`, otherwise checks
/// `entry.root_node_id` and `entry.member_node_ids`. Enforces both `target.allows_node_kind`
/// and `target.max_triangles_per_mesh()` on `PolyMesh` members.
pub(crate) fn validate_render_ref_members_for_type_file(
    scene: &SceneState,
    entry: &RenderRefEntry,
    target: GroupTypeFile,
    operation: &str,
) -> Result<(), CoreError> {
    let mut node_ids: BTreeSet<NodeId> = BTreeSet::new();
    if entry.group_path.is_single_asset_root() {
        node_ids.extend(scene.nodes.keys().copied());
    } else {
        if let Some(root_id) = entry.root_node_id {
            node_ids.insert(root_id);
        }
        node_ids.extend(entry.member_node_ids.iter().copied());
    }

    let max_tris = target.max_triangles_per_mesh();
    for nid in node_ids {
        let Some(node) = scene.nodes.get(&nid) else {
            continue;
        };
        if !target.allows_node_kind(node.kind) {
            return Err(CoreError::GroupTypeMismatch {
                group_path: entry.group_path.to_string(),
                expected: target.to_string(),
                kind: node.kind,
            });
        }
        if node.kind == NodeKind::PolyMesh {
            if let Some(mesh) = scene.lowpoly_meshes.get(&nid) {
                let tri_count = mesh.triangle_count();
                if tri_count > max_tris {
                    return Err(CoreError::PolycountGuardExceeded {
                        operation: operation.to_string(),
                        estimated: tri_count as u64,
                        limit: max_tris as u64,
                        reason: format!(
                            "mesh node {} in group '{}' has {} triangles, exceeding '{}' limit of {} triangles",
                            nid.0,
                            entry.group_path.as_str(),
                            tri_count,
                            target.as_str(),
                            max_tris
                        ),
                    });
                }
            }
        }
    }

    Ok(())
}

/// Validates transitioning `group_path` in `scene` to `target` [`GroupTypeFile`] (`PT1`).
///
/// Ensures:
/// 1. `group_path` exists in `scene.render_refs`.
/// 2. Every member node in the group is permitted by `target.allows_node_kind(node.kind)`.
/// 3. No `PolyMesh` member exceeds `target.max_triangles_per_mesh()`.
pub fn validate_group_type_file_transition(
    scene: &SceneState,
    group_path: &GroupPath,
    target: GroupTypeFile,
) -> Result<(), CoreError> {
    let entry = scene
        .render_refs
        .get(group_path)
        .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
    let operation = format!("set_group_type_file({})", target.as_str());
    validate_render_ref_members_for_type_file(scene, entry, target, &operation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mf1c_group_type_file_contracts_reject_high_poly_and_enforce_mediums() {
        assert_eq!(GroupTypeFile::ALL.len(), 6);
        for tf in GroupTypeFile::ALL {
            assert_eq!(GroupTypeFile::parse(tf.as_str()).unwrap(), tf);
            assert_eq!(tf.to_string(), tf.as_str());
        }
        assert!(GroupTypeFile::parse("high-poly").is_err());
        assert!(GroupTypeFile::parse("high_poly").is_err());
        assert!(GroupTypeFile::parse("sculpt").is_err());

        assert_eq!(
            GroupTypeFile::POLY_ENTRY_TIERS,
            [GroupTypeFile::LowPoly, GroupTypeFile::MidPoly]
        );
        assert_eq!(
            GroupTypeFile::LowPoly.upgrade_target(),
            Some(GroupTypeFile::LowMidPoly)
        );
        assert_eq!(
            GroupTypeFile::LowPoly.upgrade_button_label(),
            Some("Upgrade to Low-Mid-Poly")
        );
        assert_eq!(
            GroupTypeFile::MidPoly.upgrade_target(),
            Some(GroupTypeFile::MidHighPoly)
        );
        assert_eq!(
            GroupTypeFile::MidPoly.upgrade_button_label(),
            Some("Upgrade to Mid-High-Poly")
        );
        assert_eq!(GroupTypeFile::LowMidPoly.upgrade_target(), None);
        assert_eq!(GroupTypeFile::LowMidPoly.upgrade_button_label(), None);
        assert_eq!(GroupTypeFile::MidHighPoly.upgrade_target(), None);
        assert_eq!(GroupTypeFile::MidHighPoly.upgrade_button_label(), None);
        assert_eq!(GroupTypeFile::Pixel.upgrade_target(), None);
        assert_eq!(GroupTypeFile::Voxel.upgrade_target(), None);

        assert!(GroupTypeFile::Pixel.allows_node_kind(NodeKind::PixelCanvas));
        assert!(!GroupTypeFile::Pixel.allows_node_kind(NodeKind::PolyMesh));
        assert!(!GroupTypeFile::Pixel.allows_node_kind(NodeKind::VoxelVolume));

        assert!(GroupTypeFile::Voxel.allows_node_kind(NodeKind::VoxelVolume));
        assert!(GroupTypeFile::Voxel.allows_node_kind(NodeKind::RigRoot));
        assert!(!GroupTypeFile::Voxel.allows_node_kind(NodeKind::PolyMesh));

        assert!(GroupTypeFile::MidPoly.allows_node_kind(NodeKind::PolyMesh));
        assert!(GroupTypeFile::MidPoly.allows_node_kind(NodeKind::Light));
        assert!(!GroupTypeFile::MidPoly.allows_node_kind(NodeKind::PixelCanvas));
        assert!(!GroupTypeFile::MidPoly.allows_node_kind(NodeKind::VoxelVolume));

        assert_eq!(GroupTypeFile::Pixel.max_triangles_per_mesh(), 0);
        assert_eq!(GroupTypeFile::Voxel.max_triangles_per_mesh(), 0);
        assert_eq!(GroupTypeFile::LowPoly.max_triangles_per_mesh(), 10_000);
        assert_eq!(GroupTypeFile::LowMidPoly.max_triangles_per_mesh(), 30_000);
        assert_eq!(GroupTypeFile::MidPoly.max_triangles_per_mesh(), 100_000);
        assert_eq!(GroupTypeFile::MidHighPoly.max_triangles_per_mesh(), 250_000);
        assert!(!GroupTypeFile::LowPoly.allows_dense_sculpt_or_smooth_subdivide());
        assert!(GroupTypeFile::LowMidPoly.allows_dense_sculpt_or_smooth_subdivide());
        assert_eq!(GroupTypeFile::LowPoly.max_smooth_subdivide_levels(), 0);
        assert_eq!(GroupTypeFile::LowMidPoly.max_smooth_subdivide_levels(), 1);
        assert_eq!(GroupTypeFile::MidPoly.max_smooth_subdivide_levels(), 2);
        assert_eq!(GroupTypeFile::MidHighPoly.max_smooth_subdivide_levels(), 2);
    }

    #[test]
    fn mf1c_group_path_validation_and_hierarchy_helpers() {
        let single = GroupPath::single_asset_root();
        assert!(single.is_single_asset_root());
        assert!(!single.is_studio_group());
        assert!(!single.is_studio_main_group());
        assert!(!single.is_studio_direct_child_group());
        assert!(!single.is_child_group());
        assert_eq!(single.studio_main_group(), None);
        assert_eq!(single.depth(), 1);
        assert_eq!(single.leaf(), "group-scene");
        assert_eq!(single.parent(), None);

        let showroom = GroupPath::studio_group("zona_f_showroom").unwrap();
        assert_eq!(showroom.as_str(), "group-scenes/zona_f_showroom");
        assert!(showroom.is_studio_group());
        assert!(showroom.is_studio_main_group());
        assert!(!showroom.is_studio_direct_child_group());
        assert!(!showroom.is_child_group());
        assert_eq!(showroom.studio_main_group(), Some(showroom.clone()));
        assert_eq!(showroom.depth(), 2);

        let car = showroom.join("sports_coupe").unwrap();
        assert_eq!(car.as_str(), "group-scenes/zona_f_showroom/sports_coupe");
        assert!(car.is_studio_group());
        assert!(!car.is_studio_main_group());
        assert!(car.is_studio_direct_child_group());
        assert!(car.is_child_group());
        assert_eq!(car.studio_main_group(), Some(showroom.clone()));
        assert_eq!(car.depth(), 3);
        assert_eq!(car.leaf(), "sports_coupe");
        assert_eq!(car.parent(), Some(showroom.clone()));

        let nested = car.join("wheel").unwrap();
        assert!(nested.is_child_group());
        assert!(!nested.is_studio_direct_child_group());
        assert_eq!(nested.studio_main_group(), Some(showroom));

        for invalid in [
            "",
            "/leading",
            "trailing/",
            "a//b",
            "../escape",
            "group-scenes/../etc",
            "group-scenes/./foo",
            "group-scenes\\win",
            "group-scenes/bad:name",
            "group-scenes/ bad",
            "group-scenes/ctrl\0char",
        ] {
            assert!(
                GroupPath::new(invalid).is_err(),
                "expected invalid GroupPath for {invalid:?}"
            );
        }
        let too_deep = (0..=MAX_GROUP_PATH_DEPTH)
            .map(|i| format!("g{i}"))
            .collect::<Vec<_>>()
            .join("/");
        assert!(GroupPath::new(too_deep).is_err());

        let too_long = "a".repeat(MAX_GROUP_PATH_LEN + 1);
        assert!(GroupPath::new(too_long).is_err());
    }

    #[test]
    fn mf1c_studio_render_config_and_render_ref_entry_validation() {
        let standalone = StudioRenderConfig::default();
        assert!(!standalone.structural_clay_only);
        assert!(standalone.validated().is_ok());

        let studio = StudioRenderConfig::studio_default();
        assert!(studio.structural_clay_only);
        assert!(studio.fog_enabled);
        assert_eq!(studio.near_max_m, 15.0);
        assert_eq!(studio.mid_max_m, 45.0);
        assert_eq!(studio.far_max_m, 100.0);
        assert_eq!(studio.cull_beyond_m, 100.0);
        assert!(studio.validated().is_ok());

        let inverted = StudioRenderConfig {
            near_max_m: 50.0,
            mid_max_m: 45.0,
            ..studio
        };
        assert_eq!(inverted.validated(), Err(CoreError::OutOfBounds));

        let nan_cfg = StudioRenderConfig {
            fog_density: f32::NAN,
            ..studio
        };
        assert_eq!(nan_cfg.validated(), Err(CoreError::OutOfBounds));

        let gp = GroupPath::studio_group("wall_zone").unwrap();
        let mut entry = RenderRefEntry::new(gp, GroupTypeFile::LowPoly);
        assert!(!entry.is_collidable());
        entry.occluder_role = OccluderRole::Occluder;
        assert!(entry.is_collidable());
        entry.occluder_role = OccluderRole::TransparentDivider;
        assert!(entry.is_collidable());
        entry.occluder_role = OccluderRole::Occludee;
        entry.collision_profile = CollisionProfile::StaticTrimesh;
        assert!(entry.is_collidable());
        assert_eq!(entry.effective_view_ranges(&studio), [15.0, 45.0, 100.0]);
        entry.view_range_override = Some([10.0, 30.0, 80.0]);
        assert_eq!(entry.effective_view_ranges(&studio), [10.0, 30.0, 80.0]);
        assert!(entry.validated().is_ok());

        entry.view_range_override = Some([40.0, 30.0, 80.0]);
        assert_eq!(entry.validated(), Err(CoreError::OutOfBounds));
        entry.view_range_override = None;
        entry.world_aabb = [[2.0, 0.0, 0.0], [1.0, 1.0, 1.0]];
        assert_eq!(entry.validated(), Err(CoreError::OutOfBounds));

        // V-Fog synchronization into PostProcessSettings (`MF4c`).
        let base_pp = PostProcessSettings::default();
        assert!(!base_pp.fog_enabled);
        let synced = studio.effective_fog_for_post_process(&base_pp);
        assert!(synced.fog_enabled);
        assert_eq!(synced.fog_start, studio.fog_start_m);
        assert_eq!(synced.fog_density, studio.fog_density);
        assert_eq!(synced.fog_height_falloff, studio.fog_height_falloff);
        assert_eq!(synced.fog_color, studio.fog_color);

        // Explicit user PostProcessSettings fog takes precedence over studio V-Fog defaults.
        let custom_pp = PostProcessSettings {
            fog_enabled: true,
            fog_start: 12.0,
            ..PostProcessSettings::default()
        };
        let preserved = studio.effective_fog_for_post_process(&custom_pp);
        assert_eq!(preserved.fog_start, 12.0);
    }

    #[test]
    fn pt1_validate_type_file_for_mode_enforces_mode_compatibility() {
        assert_eq!(
            default_type_file_for_mode(AppMode::Pixel),
            GroupTypeFile::Pixel
        );
        assert_eq!(
            default_type_file_for_mode(AppMode::Voxel),
            GroupTypeFile::Voxel
        );
        assert_eq!(
            default_type_file_for_mode(AppMode::Poly),
            GroupTypeFile::LowPoly
        );
        assert_eq!(
            default_type_file_for_mode(AppMode::Character),
            GroupTypeFile::LowPoly
        );

        assert!(validate_type_file_for_mode(AppMode::Pixel, GroupTypeFile::Pixel).is_ok());
        assert!(validate_type_file_for_mode(AppMode::Pixel, GroupTypeFile::LowPoly).is_err());
        assert!(validate_type_file_for_mode(AppMode::Voxel, GroupTypeFile::Voxel).is_ok());
        assert!(validate_type_file_for_mode(AppMode::Voxel, GroupTypeFile::Pixel).is_err());

        for tier in [
            GroupTypeFile::LowPoly,
            GroupTypeFile::LowMidPoly,
            GroupTypeFile::MidPoly,
            GroupTypeFile::MidHighPoly,
        ] {
            assert!(validate_type_file_for_mode(AppMode::Poly, tier).is_ok());
            assert!(validate_type_file_for_mode(AppMode::Character, tier).is_ok());
        }
        assert!(validate_type_file_for_mode(AppMode::Poly, GroupTypeFile::Pixel).is_err());
        assert!(validate_type_file_for_mode(AppMode::Character, GroupTypeFile::Voxel).is_err());
    }

    #[test]
    fn pt1_validate_group_type_file_transition_checks_kind_and_polycount() {
        use std::sync::Arc;

        use crate::mesh::{Face, PolyMesh};
        use crate::palette::PaletteIndex;
        use crate::scene::{SceneNode, Transform};

        let mut scene = SceneState::new();
        let child_gp = GroupPath::studio_group("showroom")
            .unwrap()
            .join("hero_car")
            .unwrap();

        // Missing render ref returns RenderRefNotFound.
        assert_eq!(
            validate_group_type_file_transition(&scene, &child_gp, GroupTypeFile::MidPoly),
            Err(CoreError::RenderRefNotFound(child_gp.to_string()))
        );

        // Build a mesh with 10,001 triangles (exceeds LowPoly 10k, fits LowMidPoly 30k).
        let mut mesh = PolyMesh::new();
        mesh.vertices = vec![
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
        ];
        let mat = PaletteIndex::DEFAULT_ACTIVE;
        mesh.faces = (0..10_001).map(|_| Face::new(vec![0, 1, 2], mat)).collect();
        let mesh_id = scene.allocate_node_id();
        scene.nodes.insert(
            mesh_id,
            SceneNode {
                id: mesh_id,
                name: "CarBody".into(),
                kind: NodeKind::PolyMesh,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        scene.lowpoly_meshes.insert(mesh_id, Arc::new(mesh));

        let mut entry = RenderRefEntry::new(child_gp.clone(), GroupTypeFile::MidPoly);
        entry.member_node_ids.insert(mesh_id);
        scene.render_refs.insert(child_gp.clone(), entry);

        // Incompatible NodeKind is rejected.
        assert!(matches!(
            validate_group_type_file_transition(&scene, &child_gp, GroupTypeFile::Pixel),
            Err(CoreError::GroupTypeMismatch {
                kind: NodeKind::PolyMesh,
                ..
            })
        ));

        // Downgrade below existing triangle count (10,001 > 10,000) is rejected.
        assert!(matches!(
            validate_group_type_file_transition(&scene, &child_gp, GroupTypeFile::LowPoly),
            Err(CoreError::PolycountGuardExceeded {
                estimated: 10_001,
                limit: 10_000,
                ..
            })
        ));

        // Downgrade to LowMidPoly (30,000) or upgrade to MidHighPoly (250,000) is allowed.
        assert!(
            validate_group_type_file_transition(&scene, &child_gp, GroupTypeFile::LowMidPoly)
                .is_ok()
        );
        assert!(
            validate_group_type_file_transition(&scene, &child_gp, GroupTypeFile::MidHighPoly)
                .is_ok()
        );

        // Standalone group-scene validates scene.nodes even when member_node_ids is empty.
        let root_gp = GroupPath::single_asset_root();
        scene.render_refs.insert(
            root_gp.clone(),
            RenderRefEntry::new(root_gp.clone(), GroupTypeFile::MidPoly),
        );
        assert!(matches!(
            validate_group_type_file_transition(&scene, &root_gp, GroupTypeFile::LowPoly),
            Err(CoreError::PolycountGuardExceeded {
                estimated: 10_001,
                limit: 10_000,
                ..
            })
        ));
    }

    #[test]
    fn te2_four_poly_tiers_have_distinct_profiles_labels_and_caps() {
        let cases = [
            (
                GroupTypeFile::LowPoly,
                "Low-Poly",
                "LowPolyMesh",
                10_000usize,
                8u32,
                false,
            ),
            (
                GroupTypeFile::LowMidPoly,
                "Low-Mid-Poly",
                "LowMidPolyMesh",
                30_000usize,
                16u32,
                true,
            ),
            (
                GroupTypeFile::MidPoly,
                "Mid-Poly",
                "MidPolyMesh",
                100_000usize,
                24u32,
                true,
            ),
            (
                GroupTypeFile::MidHighPoly,
                "Mid-High-Poly",
                "MidHighPolyMesh",
                250_000usize,
                32u32,
                true,
            ),
        ];
        for (tier, mode_label, entity_kind, cap, radial_segs, smooth) in cases {
            let profile = tier.poly_tier_profile().expect("poly tier profile");
            assert_eq!(profile.type_file, tier);
            assert_eq!(profile.entity_kind, entity_kind);
            assert_eq!(profile.max_triangles_per_mesh, cap);
            assert_eq!(profile.default_radial_segments, radial_segs);
            assert_eq!(profile.default_smooth_shading, smooth);
            assert_eq!(tier.preflight_default_max_triangles(), cap);
            assert_eq!(AppMode::Poly.label_for_tier(Some(tier)), mode_label);
            assert_eq!(
                NodeKind::PolyMesh.entity_label_for_tier(Some(tier)),
                entity_kind
            );
        }
        assert!(GroupTypeFile::Pixel.poly_tier_profile().is_none());
        assert!(GroupTypeFile::Voxel.poly_tier_profile().is_none());
        assert_eq!(
            GroupTypeFile::Voxel.preflight_default_max_triangles(),
            crate::mesh::DEFAULT_POLYGUARD_HARD_MAX_TRIANGLES
        );

        // Studio scene without `group-scene` must NOT downgrade MidHighPoly to LowPoly.
        let mut studio_scene = SceneState::new();
        studio_scene.active_mode = AppMode::Poly;
        let gp = GroupPath::new("group-scenes/hero/body").unwrap();
        studio_scene.render_refs.insert(
            gp.clone(),
            RenderRefEntry::new(gp, GroupTypeFile::MidHighPoly),
        );
        assert_eq!(studio_scene.active_type_file(), GroupTypeFile::MidHighPoly);
        assert_eq!(
            studio_scene.single_asset_type_file(),
            GroupTypeFile::MidHighPoly
        );
        assert_eq!(studio_scene.active_mode_label(), "Mid-High-Poly");
        assert_eq!(studio_scene.active_preflight_max_triangles(), 250_000);
    }

    #[test]
    fn dt1_capability_matrix_covers_all_six_type_files_and_domain_limits() {
        let matrix = GroupTypeFile::capability_matrix();
        assert_eq!(matrix.schema_version, 1);
        assert_eq!(matrix.tiers.len(), 6);
        assert_eq!(
            matrix.poly_entry_tiers,
            vec![GroupTypeFile::LowPoly, GroupTypeFile::MidPoly]
        );
        assert_eq!(matrix.rejected_type_files, vec!["high-poly".to_string()]);

        let pixel = &matrix.tiers[0];
        assert_eq!(pixel.type_file, GroupTypeFile::Pixel);
        assert_eq!(pixel.domain, "pixel");
        assert!(!pixel.is_poly);
        assert_eq!(pixel.max_triangles_per_mesh, 0);
        assert_eq!(
            pixel.max_canvas_dim,
            Some(crate::pixel::MAX_PIXEL_CANVAS_DIM)
        );
        assert!(pixel.max_voxel_coord_abs.is_none());

        let voxel = &matrix.tiers[1];
        assert_eq!(voxel.type_file, GroupTypeFile::Voxel);
        assert_eq!(voxel.domain, "voxel");
        assert!(!voxel.is_poly);
        assert_eq!(voxel.max_skin_influences, 1);
        assert_eq!(
            voxel.max_voxel_coord_abs,
            Some(crate::voxel::MAX_VOXEL_COORD_ABS)
        );
        assert_eq!(voxel.max_vox_export_dim, Some(crate::voxel::VOX_MAX_DIM));
        assert_eq!(
            voxel.max_greedy_mesh_span,
            Some(crate::voxel::GREEDY_MESH_MAX_SPAN)
        );
        assert!(!voxel.allows_sdf_cutout);

        for (idx, expected_tf, expected_cap, expected_subdiv) in [
            (2usize, GroupTypeFile::LowPoly, 10_000usize, 0u32),
            (3, GroupTypeFile::LowMidPoly, 30_000, 1),
            (4, GroupTypeFile::MidPoly, 100_000, 2),
            (5, GroupTypeFile::MidHighPoly, 250_000, 2),
        ] {
            let spec = &matrix.tiers[idx];
            assert_eq!(spec.type_file, expected_tf);
            assert_eq!(spec.domain, "poly");
            assert!(spec.is_poly);
            assert!(spec.allows_sdf_cutout);
            assert_eq!(spec.max_triangles_per_mesh, expected_cap);
            assert_eq!(spec.max_smooth_subdivide_levels, expected_subdiv);
            assert!(spec.default_radial_segments.is_some());
            assert!(spec.max_canvas_dim.is_none());
            assert!(spec.max_voxel_coord_abs.is_none());
        }
    }
}
