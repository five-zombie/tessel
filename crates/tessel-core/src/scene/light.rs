use glam::{Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

use super::nano::NodeId;
use super::state::{SceneState, MAX_NODE_HIERARCHY_DEPTH};

/// Maximum number of active scene lights evaluated simultaneously in the 3D PBR/HDR shaders (`C1b`).
pub const MAX_ACTIVE_SCENE_LIGHTS: usize = 16;

/// Hard upper bound on total scene light nodes permitted in a `SceneState` (`C1b`).
pub const MAX_SCENE_LIGHT_NODES: usize = 64;

/// Local / accent light node type (`C1b`).
///
/// - `Point`: Omnidirectional local light at the node's world position with inverse-square windowed
///   falloff over `range`.
/// - `Spot`: Directional cone light at the node's world position aiming along local `-Z`
///   (`KHR_lights_punctual` convention) with smooth `inner_cone_deg`..`outer_cone_deg` angular falloff.
/// - `Rim`: Directional grazing rim/backlight oriented along local `-Z` (accentuates silhouette edges
///   without washing out front faces; range-independent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneLightKind {
    #[default]
    Point,
    Spot,
    Rim,
}

impl SceneLightKind {
    pub const ALL: [Self; 3] = [Self::Point, Self::Spot, Self::Rim];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Point => "point",
            Self::Spot => "spot",
            Self::Rim => "rim",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Point => "Point",
            Self::Spot => "Spot",
            Self::Rim => "Rim",
        }
    }

    /// Numeric identifier packed into `GpuSceneLight::dir_kind.w` (`0=Point, 1=Spot, 2=Rim`).
    pub const fn gpu_kind_id(self) -> f32 {
        match self {
            Self::Point => 0.0,
            Self::Spot => 1.0,
            Self::Rim => 2.0,
        }
    }
}

fn default_scene_light_color() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

fn default_scene_light_intensity() -> f32 {
    2.0
}

fn default_scene_light_range() -> f32 {
    10.0
}

fn default_scene_light_inner_cone_deg() -> f32 {
    20.0
}

fn default_scene_light_outer_cone_deg() -> f32 {
    35.0
}

fn default_scene_light_enabled() -> bool {
    true
}

/// Sub-Unit: Scene light node payload attached to `NodeKind::Light` nodes (`C1b`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SceneLight {
    #[serde(default)]
    pub kind: SceneLightKind,
    /// Light tint in sRGB `[r, g, b]` (`0.0..=1.0`, default `[1.0, 1.0, 1.0]`).
    #[serde(default = "default_scene_light_color")]
    pub color: [f32; 3],
    /// Radiance intensity multiplier (`0.0..=50.0`, default `2.0`).
    #[serde(default = "default_scene_light_intensity")]
    pub intensity: f32,
    /// Attenuation cutoff radius in meters for `Point` and `Spot` lights (`0.05..=500.0`, default `10.0`).
    #[serde(default = "default_scene_light_range")]
    pub range: f32,
    /// Inner full-brightness half-cone angle in degrees for `Spot` lights (`0.0..=89.0`, default `20.0`).
    #[serde(default = "default_scene_light_inner_cone_deg")]
    pub inner_cone_deg: f32,
    /// Outer zero-falloff half-cone angle in degrees for `Spot` lights (`1.0..=89.5`, default `35.0`).
    #[serde(default = "default_scene_light_outer_cone_deg")]
    pub outer_cone_deg: f32,
    /// Independent light enable switch (in addition to `SceneNode::visible`, default `true`).
    #[serde(default = "default_scene_light_enabled")]
    pub enabled: bool,
}

impl Default for SceneLight {
    fn default() -> Self {
        Self {
            kind: SceneLightKind::Point,
            color: default_scene_light_color(),
            intensity: default_scene_light_intensity(),
            range: default_scene_light_range(),
            inner_cone_deg: default_scene_light_inner_cone_deg(),
            outer_cone_deg: default_scene_light_outer_cone_deg(),
            enabled: default_scene_light_enabled(),
        }
    }
}

impl SceneLight {
    /// Returns a sensible studio default light configuration for `kind`.
    pub fn default_for_kind(kind: SceneLightKind) -> Self {
        match kind {
            SceneLightKind::Point => Self::default(),
            SceneLightKind::Spot => Self {
                kind: SceneLightKind::Spot,
                intensity: 3.0,
                range: 14.0,
                inner_cone_deg: 20.0,
                outer_cone_deg: 35.0,
                ..Self::default()
            },
            SceneLightKind::Rim => Self {
                kind: SceneLightKind::Rim,
                intensity: 1.5,
                range: 10.0,
                inner_cone_deg: 20.0,
                outer_cone_deg: 35.0,
                ..Self::default()
            },
        }
    }

    /// Validates finite values and clamps all fields to safe rendering bounds.
    /// Guarantees `0.0 <= inner_cone_deg <= outer_cone_deg <= 89.5`.
    pub fn validated(self) -> Result<Self, CoreError> {
        if self.color.iter().any(|c| !c.is_finite())
            || !self.intensity.is_finite()
            || !self.range.is_finite()
            || !self.inner_cone_deg.is_finite()
            || !self.outer_cone_deg.is_finite()
        {
            return Err(CoreError::OutOfBounds);
        }
        let outer = self.outer_cone_deg.clamp(1.0, 89.5);
        let inner = self.inner_cone_deg.clamp(0.0, outer.min(89.0));
        Ok(Self {
            kind: self.kind,
            color: [
                self.color[0].clamp(0.0, 1.0),
                self.color[1].clamp(0.0, 1.0),
                self.color[2].clamp(0.0, 1.0),
            ],
            intensity: self.intensity.clamp(0.0, 50.0),
            range: self.range.clamp(0.05, 500.0),
            inner_cone_deg: inner,
            outer_cone_deg: outer,
            enabled: self.enabled,
        })
    }
}

/// Evaluates the normalized world-space emission direction of a light node from its world matrix
/// using the glTF 2.0 `KHR_lights_punctual` local `-Z` forward convention.
pub fn light_direction_from_world_matrix(world_mat: Mat4) -> Vec3 {
    let dir = world_mat.transform_vector3(Vec3::NEG_Z);
    if dir.is_finite() && dir.length_squared() > 1e-8 {
        dir.normalize()
    } else {
        Vec3::NEG_Z
    }
}

/// Builds a roll-free right-handed rotation quaternion whose local `-Z` emission axis points along `direction`.
pub fn quat_from_light_direction(direction: Vec3) -> Result<Quat, CoreError> {
    if !direction.is_finite() || direction.length_squared() <= 1e-8 {
        return Err(CoreError::OutOfBounds);
    }
    let emit_dir = direction.normalize();
    let z_axis = -emit_dir;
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

/// Resolved world-space active scene light selected for shader evaluation (`C1b`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveSceneLight {
    pub node_id: NodeId,
    pub light: SceneLight,
    pub world_position: Vec3,
    pub world_direction: Vec3,
}

fn light_outranks(candidate: &ActiveSceneLight, existing: &ActiveSceneLight) -> bool {
    match candidate
        .light
        .intensity
        .total_cmp(&existing.light.intensity)
    {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => candidate.node_id < existing.node_id,
    }
}

/// Evaluates whether a scene light node (and every ancestor up to root) is visible,
/// honoring animated `character_rig.node_visibility` overrides (`C1b` / F-02).
pub fn is_light_node_effectively_visible(scene: &SceneState, id: NodeId) -> bool {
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

/// Evaluates the live world matrix for a light node, applying animated `node_transform_overrides`
/// and `node_parent_overrides` (e.g. a light parent-switched to an animated bone) (`C1b` / F-02).
pub fn light_node_world_matrix(scene: &SceneState, id: NodeId) -> Mat4 {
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

/// Deterministically selects up to [`MAX_ACTIVE_SCENE_LIGHTS`] enabled, effectively visible scene
/// lights without heap allocation in the common non-parent-switched case, prioritized by highest
/// intensity descending then lowest `NodeId` ascending. Shared single source of truth between
/// `tessel-render` and `tessel-ai`.
pub fn select_active_scene_lights(
    scene: &SceneState,
) -> ([Option<ActiveSceneLight>; MAX_ACTIVE_SCENE_LIGHTS], usize) {
    let mut selected: [Option<ActiveSceneLight>; MAX_ACTIVE_SCENE_LIGHTS] =
        [None; MAX_ACTIVE_SCENE_LIGHTS];
    let mut count = 0usize;

    // Lazily compute rig bone matrices only if at least one light has an active parent-switch override.
    let mut rig_mats_cache: Option<(
        std::collections::BTreeMap<crate::character::BoneId, Mat4>,
        std::collections::BTreeMap<crate::character::BoneId, Mat4>,
    )> = None;

    for (&node_id, &raw_light) in &scene.scene_lights {
        if !raw_light.enabled || !raw_light.intensity.is_finite() || raw_light.intensity <= 1e-5 {
            continue;
        }
        if !is_light_node_effectively_visible(scene, node_id)
            || !scene.is_node_payload_loaded(node_id)
        {
            continue;
        }
        let Ok(light) = raw_light.validated() else {
            continue;
        };
        if light.intensity <= 1e-5 {
            continue;
        }
        let base_mat = scene.node_world_matrix(node_id);
        let world_mat = match scene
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
        let world_position = world_mat.transform_point3(Vec3::ZERO);
        if !world_position.is_finite() {
            continue;
        }
        let world_direction = light_direction_from_world_matrix(world_mat);
        let entry = ActiveSceneLight {
            node_id,
            light,
            world_position,
            world_direction,
        };

        // Maintain sorted descending-priority fixed array without heap allocations.
        let mut insert_at = count;
        while insert_at > 0 {
            if let Some(prev) = selected[insert_at - 1] {
                if light_outranks(&entry, &prev) {
                    insert_at -= 1;
                    continue;
                }
            }
            break;
        }
        if insert_at >= MAX_ACTIVE_SCENE_LIGHTS {
            continue;
        }
        let limit = count.min(MAX_ACTIVE_SCENE_LIGHTS - 1);
        for idx in (insert_at..limit).rev() {
            selected[idx + 1] = selected[idx];
        }
        selected[insert_at] = Some(entry);
        if count < MAX_ACTIVE_SCENE_LIGHTS {
            count += 1;
        }
    }

    (selected, count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{NodeKind, SceneNode, Transform};

    #[test]
    fn scene_light_serde_defaults_and_validation() {
        use serde::de::value::{Error as ValueError, MapDeserializer};

        let empty_de = MapDeserializer::<_, ValueError>::new(std::iter::empty::<(&str, u8)>());
        let legacy = SceneLight::deserialize(empty_de).expect("empty object defaults");
        assert_eq!(legacy, SceneLight::default());

        let clamped = SceneLight {
            kind: SceneLightKind::Spot,
            color: [-0.5, 2.0, 0.5],
            intensity: 999.0,
            range: 0.001,
            inner_cone_deg: 60.0,
            outer_cone_deg: 30.0,
            enabled: true,
        }
        .validated()
        .expect("finite values clamp cleanly");
        assert_eq!(clamped.color, [0.0, 1.0, 0.5]);
        assert_eq!(clamped.intensity, 50.0);
        assert_eq!(clamped.range, 0.05);
        assert_eq!(clamped.outer_cone_deg, 30.0);
        assert_eq!(clamped.inner_cone_deg, 30.0);

        assert!(SceneLight {
            intensity: f32::NAN,
            ..SceneLight::default()
        }
        .validated()
        .is_err());
        assert!(SceneLight {
            color: [1.0, f32::INFINITY, 0.0],
            ..SceneLight::default()
        }
        .validated()
        .is_err());
    }

    #[test]
    fn quat_from_light_direction_roundtrips_all_axes() {
        for target_dir in [
            Vec3::NEG_Z,
            Vec3::Z,
            Vec3::NEG_Y,
            Vec3::Y,
            Vec3::X,
            Vec3::NEG_X,
            Vec3::new(0.4, -0.7, -0.5).normalize(),
        ] {
            let q = quat_from_light_direction(target_dir).expect("valid dir");
            let mat = Mat4::from_quat(q);
            let actual = light_direction_from_world_matrix(mat);
            assert!(
                actual.distance(target_dir) < 1e-4,
                "expected {target_dir:?}, got {actual:?}"
            );
        }
        assert!(quat_from_light_direction(Vec3::ZERO).is_err());
        assert!(quat_from_light_direction(Vec3::new(f32::NAN, 0.0, 0.0)).is_err());
    }

    #[test]
    fn select_active_scene_lights_respects_visibility_priority_and_cap() {
        let mut scene = SceneState::new();
        for i in 1..=20u64 {
            let id = NodeId(i);
            scene.nodes.insert(
                id,
                SceneNode {
                    id,
                    name: format!("Light {i}"),
                    kind: NodeKind::Light,
                    visible: i != 19,
                    parent: None,
                    transform: Transform {
                        translation: Vec3::new(i as f32, 2.0, 0.0),
                        ..Transform::default()
                    },
                },
            );
            scene.scene_lights.insert(
                id,
                SceneLight {
                    kind: SceneLightKind::Point,
                    intensity: i as f32,
                    enabled: i != 20,
                    ..SceneLight::default()
                },
            );
        }
        let (active, count) = select_active_scene_lights(&scene);
        assert_eq!(count, MAX_ACTIVE_SCENE_LIGHTS);
        // Node 20 disabled, Node 19 hidden -> highest active must be Node 18 down to Node 3.
        assert_eq!(active[0].expect("first").node_id, NodeId(18));
        assert_eq!(active[15].expect("last").node_id, NodeId(3));
    }

    #[test]
    fn select_active_scene_lights_respects_animated_visibility_and_parent_switch() {
        let mut scene = SceneState::new();
        let mut history = crate::HistoryStack::new();
        history
            .execute(&mut scene, crate::Command::ApplyBipedRig)
            .unwrap();
        let bone_id = scene.character_rig.as_ref().unwrap().bones[0].id;
        history
            .execute(
                &mut scene,
                crate::Command::AddLightNode {
                    name: "Torch".into(),
                    light: SceneLight::default(),
                    transform: Transform {
                        translation: Vec3::new(0.0, 1.0, 0.0),
                        ..Transform::default()
                    },
                    parent: None,
                },
            )
            .unwrap();
        let lid = scene.selected_node.unwrap();

        // Animated visibility override hides the light even though SceneNode::visible is true.
        scene
            .character_rig
            .as_mut()
            .unwrap()
            .node_visibility
            .insert(lid, false);
        assert!(!is_light_node_effectively_visible(&scene, lid));
        assert_eq!(select_active_scene_lights(&scene).1, 0);

        // Restoring visibility and applying a bone parent-switch moves the light with the posed bone.
        scene
            .character_rig
            .as_mut()
            .unwrap()
            .node_visibility
            .insert(lid, true);
        history
            .execute(
                &mut scene,
                crate::Command::SetBoneTranslation {
                    bone_id,
                    translation: Vec3::new(3.0, 0.0, 0.0),
                },
            )
            .unwrap();
        scene
            .character_rig
            .as_mut()
            .unwrap()
            .node_parent_overrides
            .insert(
                lid,
                crate::character::ParentSwitchKey {
                    time_secs: 0.0,
                    bone_id: Some(bone_id),
                    position: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                },
            );
        let (active, count) = select_active_scene_lights(&scene);
        assert_eq!(count, 1);
        let wp = active[0].expect("active torch").world_position;
        assert!(
            (wp.x - 3.0).abs() < 1e-4,
            "parent-switched light must follow bone translation (got {wp:?})"
        );
    }
}
