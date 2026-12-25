use glam::{Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::{MeshTexture, MAX_MESH_TEX_SIZE};

use super::nano::NodeId;
use super::state::{SceneState, MAX_NODE_HIERARCHY_DEPTH};

/// Maximum number of active projected decals evaluated simultaneously per frame (`C2e`).
pub const MAX_ACTIVE_SCENE_DECALS: usize = 64;

/// Hard upper bound on total decal nodes permitted in a `SceneState` (`C2e`).
pub const MAX_SCENE_DECAL_NODES: usize = 256;

/// Maximum character length allowed for `DecalNode::texture_id`.
pub const MAX_DECAL_TEXTURE_ID_LEN: usize = 256;

/// Built-in procedural weathering preset or custom texture identifier for a projected decal (`C2e`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecalPreset {
    #[default]
    Crack,
    Moss,
    Stain,
    Custom,
}

impl DecalPreset {
    pub const ALL: [Self; 4] = [Self::Crack, Self::Moss, Self::Stain, Self::Custom];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Crack => "crack",
            Self::Moss => "moss",
            Self::Stain => "stain",
            Self::Custom => "custom",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Crack => "Crack",
            Self::Moss => "Moss",
            Self::Stain => "Stain",
            Self::Custom => "Custom",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        if raw.contains(|c: char| {
            (c.is_control() && c != '\t')
                || matches!(
                    c,
                    '\u{00A0}' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'
                )
        }) {
            return Err(CoreError::OutOfBounds);
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "crack" | "cracks" => Ok(Self::Crack),
            "moss" | "lichen" => Ok(Self::Moss),
            "stain" | "water_stain" | "grime" => Ok(Self::Stain),
            "custom" => Ok(Self::Custom),
            _ => Err(CoreError::OutOfBounds),
        }
    }

    /// Numeric identifier packed into GPU decal uniform (`0=Crack, 1=Moss, 2=Stain, 3=Custom`).
    pub const fn gpu_preset_id(self) -> u32 {
        match self {
            Self::Crack => 0,
            Self::Moss => 1,
            Self::Stain => 2,
            Self::Custom => 3,
        }
    }
}

/// Screen-space blending mode used when compositing projected decals onto opaque surfaces (`C2e`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecalBlendMode {
    #[default]
    Alpha,
    Multiply,
    Additive,
}

impl DecalBlendMode {
    pub const ALL: [Self; 3] = [Self::Alpha, Self::Multiply, Self::Additive];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Alpha => "alpha",
            Self::Multiply => "multiply",
            Self::Additive => "additive",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Alpha => "Alpha",
            Self::Multiply => "Multiply",
            Self::Additive => "Additive",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        if raw.contains(|c: char| {
            (c.is_control() && c != '\t')
                || matches!(
                    c,
                    '\u{00A0}' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'
                )
        }) {
            return Err(CoreError::OutOfBounds);
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "alpha" | "normal" | "over" => Ok(Self::Alpha),
            "multiply" | "mul" => Ok(Self::Multiply),
            "additive" | "add" => Ok(Self::Additive),
            _ => Err(CoreError::OutOfBounds),
        }
    }

    /// Numeric identifier packed into GPU decal uniform (`0=Alpha, 1=Multiply, 2=Additive`).
    pub const fn gpu_blend_id(self) -> u32 {
        match self {
            Self::Alpha => 0,
            Self::Multiply => 1,
            Self::Additive => 2,
        }
    }
}

fn default_decal_box_extents() -> [f32; 3] {
    [0.5, 0.5, 0.25]
}

fn default_decal_color() -> [f32; 3] {
    [0.14, 0.13, 0.12]
}

fn default_decal_opacity() -> f32 {
    0.85
}

fn default_decal_normal_fade() -> f32 {
    0.25
}

fn default_decal_enabled() -> bool {
    true
}

/// Sub-Unit: Projected Decal volume payload attached to `NodeKind::Decal` nodes (`C2e`).
///
/// The decal projects along local `-Z` onto underlying opaque surfaces intersected by the
/// oriented bounding box `[-hx..+hx, -hy..+hy, -hz..+hz]` using screen-space depth reconstruction
/// (zero geometry offset, zero z-fighting).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecalNode {
    /// Local half-extents `[hx, hy, hz]` in meters (`0.01..=100.0`, default `[0.5, 0.5, 0.25]`).
    #[serde(default = "default_decal_box_extents")]
    pub box_extents: [f32; 3],
    /// Built-in procedural preset (`crack` / `moss` / `stain` / `custom`).
    #[serde(default)]
    pub preset: DecalPreset,
    /// Optional texture identifier / custom asset reference (max 256 chars, no control chars).
    #[serde(default)]
    pub texture_id: Option<String>,
    /// sRGB tint `[r, g, b]` (`0.0..=1.0`).
    #[serde(default = "default_decal_color")]
    pub color: [f32; 3],
    /// Opacity multiplier (`0.0..=1.0`, default `0.85`).
    #[serde(default = "default_decal_opacity")]
    pub opacity: f32,
    /// Compositing blend mode (`alpha` / `multiply` / `additive`).
    #[serde(default)]
    pub blend_mode: DecalBlendMode,
    /// Grazing-angle normal fade cutoff (`0.0..=1.0`, default `0.25`) preventing edge stretching.
    #[serde(default = "default_decal_normal_fade")]
    pub normal_fade: f32,
    /// Deterministic procedural variation seed.
    #[serde(default)]
    pub seed: u32,
    /// Independent decal enable switch (in addition to `SceneNode::visible`, default `true`).
    #[serde(default = "default_decal_enabled")]
    pub enabled: bool,
    /// Optional embedded custom RGBA albedo image texture (`AR3.3`). When `None`, `SceneState::decal_textures`
    /// is checked using `texture_id` before falling back to the procedural preset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_texture: Option<MeshTexture>,
    /// Optional tangent-space normal map blended onto underlying surfaces in `DecalPass` (`AR3.3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_map: Option<MeshTexture>,
    /// Tangent-space normal-map blending strength (`0.0..=2.0`, default `0.0`, `AR3.3`).
    #[serde(default)]
    pub normal_strength: f32,
}

fn validate_optional_decal_texture(
    tex: Option<MeshTexture>,
) -> Result<Option<MeshTexture>, CoreError> {
    let Some(t) = tex else {
        return Ok(None);
    };
    if t.width == 0 || t.height == 0 || t.width > MAX_MESH_TEX_SIZE || t.height > MAX_MESH_TEX_SIZE
    {
        return Err(CoreError::OutOfBounds);
    }
    let expected = (t.width as usize)
        .checked_mul(t.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(CoreError::OutOfBounds)?;
    if t.rgba.len() != expected {
        return Err(CoreError::OutOfBounds);
    }
    Ok(Some(t))
}

impl Default for DecalNode {
    fn default() -> Self {
        Self::default_for_preset(DecalPreset::Crack)
    }
}

impl DecalNode {
    /// Returns studio-tuned weathering defaults for `preset`.
    pub fn default_for_preset(preset: DecalPreset) -> Self {
        match preset {
            DecalPreset::Crack => Self {
                box_extents: default_decal_box_extents(),
                preset,
                texture_id: None,
                color: [0.12, 0.11, 0.10],
                opacity: 0.88,
                blend_mode: DecalBlendMode::Alpha,
                normal_fade: default_decal_normal_fade(),
                seed: 0,
                enabled: true,
                custom_texture: None,
                normal_map: None,
                normal_strength: 0.0,
            },
            DecalPreset::Moss => Self {
                box_extents: [0.65, 0.65, 0.3],
                preset,
                texture_id: None,
                color: [0.24, 0.38, 0.16],
                opacity: 0.85,
                blend_mode: DecalBlendMode::Alpha,
                normal_fade: default_decal_normal_fade(),
                seed: 0,
                enabled: true,
                custom_texture: None,
                normal_map: None,
                normal_strength: 0.0,
            },
            DecalPreset::Stain => Self {
                box_extents: [0.55, 0.8, 0.28],
                preset,
                texture_id: None,
                color: [0.34, 0.30, 0.25],
                opacity: 0.78,
                blend_mode: DecalBlendMode::Multiply,
                normal_fade: default_decal_normal_fade(),
                seed: 0,
                enabled: true,
                custom_texture: None,
                normal_map: None,
                normal_strength: 0.0,
            },
            DecalPreset::Custom => Self {
                box_extents: default_decal_box_extents(),
                preset,
                texture_id: None,
                color: [0.85, 0.85, 0.85],
                opacity: 0.85,
                blend_mode: DecalBlendMode::Alpha,
                normal_fade: default_decal_normal_fade(),
                seed: 0,
                enabled: true,
                custom_texture: None,
                normal_map: None,
                normal_strength: 0.0,
            },
        }
    }

    /// Validates finite numeric values, sanitizes `texture_id`, and clamps fields to safe bounds.
    pub fn validated(self) -> Result<Self, CoreError> {
        if self.box_extents.iter().any(|v| !v.is_finite() || *v <= 0.0)
            || self.color.iter().any(|c| !c.is_finite())
            || !self.opacity.is_finite()
            || !self.normal_fade.is_finite()
            || !self.normal_strength.is_finite()
        {
            return Err(CoreError::OutOfBounds);
        }
        let custom_texture = validate_optional_decal_texture(self.custom_texture)?;
        let normal_map = validate_optional_decal_texture(self.normal_map)?;
        let texture_id = match self.texture_id {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else if trimmed.chars().count() > MAX_DECAL_TEXTURE_ID_LEN
                    || trimmed.chars().any(char::is_control)
                {
                    return Err(CoreError::OutOfBounds);
                } else {
                    Some(trimmed.to_string())
                }
            }
            None => None,
        };
        Ok(Self {
            box_extents: [
                self.box_extents[0].clamp(0.01, 100.0),
                self.box_extents[1].clamp(0.01, 100.0),
                self.box_extents[2].clamp(0.01, 100.0),
            ],
            preset: self.preset,
            texture_id,
            color: [
                self.color[0].clamp(0.0, 1.0),
                self.color[1].clamp(0.0, 1.0),
                self.color[2].clamp(0.0, 1.0),
            ],
            opacity: self.opacity.clamp(0.0, 1.0),
            blend_mode: self.blend_mode,
            normal_fade: self.normal_fade.clamp(0.0, 0.99),
            seed: self.seed,
            enabled: self.enabled,
            custom_texture,
            normal_map,
            normal_strength: self.normal_strength.clamp(0.0, 2.0),
        })
    }

    /// Returns the local-space AABB `(-box_extents, +box_extents)` of the projection volume.
    pub fn local_aabb(&self) -> (Vec3, Vec3) {
        let e = Vec3::new(
            self.box_extents[0].clamp(0.01, 100.0),
            self.box_extents[1].clamp(0.01, 100.0),
            self.box_extents[2].clamp(0.01, 100.0),
        );
        (-e, e)
    }
}

/// Builds a roll-free right-handed rotation quaternion whose local `+Z` outward axis points along
/// `surface_normal` (so the decal projects along local `-Z` directly into the surface).
pub fn quat_from_decal_normal(surface_normal: Vec3) -> Result<Quat, CoreError> {
    if !surface_normal.is_finite() || surface_normal.length_squared() <= 1e-8 {
        return Err(CoreError::OutOfBounds);
    }
    let z_axis = surface_normal.normalize();
    let ref_up = if z_axis.y.abs() > 0.98 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let x_axis = ref_up.cross(z_axis).normalize();
    let y_axis = z_axis.cross(x_axis).normalize();
    let rot = Quat::from_mat3(&Mat3::from_cols(x_axis, y_axis, z_axis));
    if !rot.is_finite() || rot.length_squared() <= 1e-8 {
        return Err(CoreError::OutOfBounds);
    }
    Ok(rot.normalize())
}

/// Evaluates whether a scene decal node (and every ancestor up to root) is visible,
/// honoring animated `character_rig.node_visibility` overrides (`C2e`).
pub fn is_decal_node_effectively_visible(scene: &SceneState, id: NodeId) -> bool {
    let mut curr = Some(id);
    let mut hops = 0usize;
    while let Some(nid) = curr {
        if hops >= MAX_NODE_HIERARCHY_DEPTH {
            break;
        }
        let Some(node) = scene.nodes.get(&nid) else {
            return false;
        };
        let eff_vis = scene
            .effective_node_visibility_override(nid)
            .unwrap_or(node.visible);
        if !eff_vis {
            return false;
        }
        curr = node.parent;
        hops += 1;
    }
    true
}

/// Evaluates the live world matrix for a decal node, applying animated `node_parent_overrides`
/// when present (`C2e`).
pub fn decal_node_world_matrix(scene: &SceneState, id: NodeId) -> Mat4 {
    let base_mat = scene.node_world_matrix(id);
    if let Some(rig) = scene.character_rig.as_ref() {
        if let Some(ps_key) = rig.node_parent_overrides.get(&id).copied() {
            return crate::character::CharacterRig::compute_node_override_matrix(
                ps_key,
                base_mat,
                &rig.world_pose_matrices(),
                &rig.world_rest_matrices(),
            );
        }
    }
    base_mat
}

/// Resolved active projected decal selected for screen-space depth rendering (`C2e`).
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveSceneDecal {
    pub node_id: NodeId,
    pub decal: DecalNode,
    /// Box-to-world transform (unit cube `[-1, 1]^3` scaled by `box_extents`, then `node_world`).
    pub box_world_matrix: Mat4,
    /// World-to-unit-box transform (`box_world_matrix.inverse()`) mapping world surface points
    /// into `[-1, 1]^3` decal projection space.
    pub inv_box_world_matrix: Mat4,
    /// Unit world-space outward projection axis (`+Z` of the decal node).
    pub world_projection_axis: Vec3,
}

/// Deterministically selects up to [`MAX_ACTIVE_SCENE_DECALS`] enabled, effectively visible decals
/// in ascending `NodeId` order so layering is stable across frames and platforms (`C2e`).
pub fn select_active_scene_decals(scene: &SceneState) -> Vec<ActiveSceneDecal> {
    if scene.decals.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(scene.decals.len().min(MAX_ACTIVE_SCENE_DECALS));
    let mut rig_mats_cache: Option<(
        std::collections::BTreeMap<crate::character::BoneId, Mat4>,
        std::collections::BTreeMap<crate::character::BoneId, Mat4>,
    )> = None;

    for (&node_id, raw_decal) in &scene.decals {
        if out.len() >= MAX_ACTIVE_SCENE_DECALS {
            break;
        }
        if !raw_decal.enabled || !raw_decal.opacity.is_finite() || raw_decal.opacity <= 1e-4 {
            continue;
        }
        if !is_decal_node_effectively_visible(scene, node_id)
            || !scene.is_node_payload_loaded(node_id)
            || !scene.is_node_visible_under_solo(node_id)
        {
            continue;
        }
        let Ok(decal) = raw_decal.clone().validated() else {
            continue;
        };
        if decal.opacity <= 1e-4 {
            continue;
        }
        let base_mat = scene.node_world_matrix(node_id);
        let node_world = match scene
            .character_rig
            .as_ref()
            .and_then(|r| r.node_parent_overrides.get(&node_id).copied())
        {
            Some(ps_key) => {
                if let Some(rig) = scene.character_rig.as_ref() {
                    let (world_mats, rest_mats) = rig_mats_cache.get_or_insert_with(|| {
                        (rig.world_pose_matrices(), rig.world_rest_matrices())
                    });
                    crate::character::CharacterRig::compute_node_override_matrix(
                        ps_key, base_mat, world_mats, rest_mats,
                    )
                } else {
                    base_mat
                }
            }
            None => base_mat,
        };
        let box_world_matrix = node_world * Mat4::from_scale(Vec3::from_array(decal.box_extents));
        if !box_world_matrix.is_finite() || box_world_matrix.determinant().abs() <= 1e-8 {
            continue;
        }
        let inv_box_world_matrix = box_world_matrix.inverse();
        if !inv_box_world_matrix.is_finite() {
            continue;
        }
        let axis_raw = node_world.transform_vector3(Vec3::Z);
        let world_projection_axis = if axis_raw.is_finite() && axis_raw.length_squared() > 1e-8 {
            axis_raw.normalize()
        } else {
            Vec3::Z
        };
        out.push(ActiveSceneDecal {
            node_id,
            decal,
            box_world_matrix,
            inv_box_world_matrix,
            world_projection_axis,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{NodeKind, SceneNode, Transform};

    #[test]
    fn decal_node_serde_defaults_and_validation() {
        use serde::de::value::{Error as ValueError, MapDeserializer};

        let empty_de = MapDeserializer::<_, ValueError>::new(std::iter::empty::<(&str, u8)>());
        let legacy = DecalNode::deserialize(empty_de).expect("empty object defaults");
        assert_eq!(legacy.preset, DecalPreset::Crack);
        assert_eq!(legacy.blend_mode, DecalBlendMode::Alpha);
        assert!(legacy.enabled);

        let clamped = DecalNode {
            box_extents: [0.001, 500.0, 0.25],
            preset: DecalPreset::Moss,
            texture_id: Some("  moss_wall_01  ".into()),
            color: [-0.2, 1.8, 0.4],
            opacity: 2.5,
            blend_mode: DecalBlendMode::Multiply,
            normal_fade: 1.5,
            seed: 42,
            enabled: true,
            custom_texture: None,
            normal_map: None,
            normal_strength: 1.25,
        }
        .validated()
        .expect("finite values clamp cleanly");
        assert_eq!(clamped.box_extents, [0.01, 100.0, 0.25]);
        assert_eq!(clamped.texture_id.as_deref(), Some("moss_wall_01"));
        assert_eq!(clamped.color, [0.0, 1.0, 0.4]);
        assert_eq!(clamped.opacity, 1.0);
        assert_eq!(clamped.normal_fade, 0.99);

        assert!(DecalNode {
            box_extents: [0.0, 1.0, 1.0],
            ..DecalNode::default()
        }
        .validated()
        .is_err());
        assert!(DecalNode {
            opacity: f32::NAN,
            ..DecalNode::default()
        }
        .validated()
        .is_err());
        assert!(DecalNode {
            texture_id: Some("bad\0id".into()),
            ..DecalNode::default()
        }
        .validated()
        .is_err());
    }

    #[test]
    fn quat_from_decal_normal_aligns_local_plus_z() {
        for normal in [
            Vec3::Z,
            Vec3::NEG_Z,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::X,
            Vec3::NEG_X,
            Vec3::new(0.4, 0.7, -0.5).normalize(),
        ] {
            let q = quat_from_decal_normal(normal).expect("valid normal");
            let actual = (Mat4::from_quat(q).transform_vector3(Vec3::Z)).normalize();
            assert!(
                actual.distance(normal) < 1e-4,
                "expected {normal:?}, got {actual:?}"
            );
        }
        assert!(quat_from_decal_normal(Vec3::ZERO).is_err());
    }

    #[test]
    fn select_active_scene_decals_filters_visibility_opacity_and_cap() {
        let mut scene = SceneState::new();
        for i in 1..=(MAX_ACTIVE_SCENE_DECALS as u64 + 4) {
            let id = NodeId(i);
            scene.nodes.insert(
                id,
                SceneNode {
                    id,
                    name: format!("Decal_{i}"),
                    kind: NodeKind::Decal,
                    visible: i != 2,
                    parent: None,
                    transform: Transform {
                        translation: Vec3::new(i as f32, 0.0, 0.0),
                        ..Transform::default()
                    },
                },
            );
            scene.decals.insert(
                id,
                DecalNode {
                    opacity: if i == 3 { 0.0 } else { 0.8 },
                    enabled: i != 1,
                    ..DecalNode::default()
                },
            );
        }
        let active = select_active_scene_decals(&scene);
        assert_eq!(active.len(), MAX_ACTIVE_SCENE_DECALS);
        // Node 1 disabled, Node 2 hidden, Node 3 zero opacity -> first active is Node 4.
        assert_eq!(active[0].node_id, NodeId(4));
    }
}
