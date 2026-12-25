use std::collections::{BTreeMap, BTreeSet};

use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::scene::{NodeId, NodeKind, SceneState, Transform};

use super::anim::AnimationClip;
use super::bone::Bone;
use super::nano::BoneId;

pub const MAX_RIG_BONES: usize = 1024;
pub const MAX_RIG_CLIPS: usize = 256;
pub const MAX_KEYFRAMES_PER_CHANNEL: usize = 16_384;
pub const MAX_TRACKS_PER_CLIP: usize = 512;
pub const MAX_CLIP_LAYERS: usize = 64;
pub const MAX_CONSTRAINTS: usize = 256;
pub const MAX_SOCKETS: usize = 256;
pub const MAX_BONE_GROUPS: usize = 256;
pub const MAX_EVENTS_PER_CLIP: usize = 1024;
pub const MAX_EVENT_PAYLOAD_LEN: usize = 1024;

/// Rigid binding of a scene part node to a single skeletal bone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinBinding {
    pub node_id: NodeId,
    pub bone_id: BoneId,
}

/// A single bone's sampled pose: world-space joint position plus the
/// local rotation that produces it (matches `SetBoneRotation` space).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampledBonePose {
    pub bone_id: BoneId,
    pub world_position: Vec3,
    pub local_rotation: Quat,
}

/// World-space surface contact hit returned by vertical raycast grounding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceHit {
    pub y: f32,
    pub normal: Vec3,
}

/// 3-bone limb contact chain (`root` -> `mid` -> `end`) for generalized foot/wheel/quadruped grounding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactChain {
    pub root: BoneId,
    pub mid: BoneId,
    pub end: BoneId,
}

/// Configuration options for v4.9 Surface-Raycast Grounding v2.
#[derive(Debug, Clone, PartialEq)]
pub struct GroundingOptions {
    pub solve_foot_ik: bool,
    pub align_foot_normal: bool,
    pub pelvis_tilt: bool,
    /// Height above reference foot/root to start downward rays (prevents snapping to overhead bridges/caves).
    pub step_up_clearance: f32,
    /// Half-length of heel-to-toe multi-ray footprint sweep (`0.0` = single center ray).
    pub footprint_half_length: f32,
    /// Optional explicit 3-bone contact chains; when empty, auto-discovers humanoid Left/Right leg chains.
    pub contact_chains: Vec<ContactChain>,
}

impl Default for GroundingOptions {
    fn default() -> Self {
        Self {
            solve_foot_ik: false,
            align_foot_normal: false,
            pelvis_tilt: false,
            step_up_clearance: 1.0,
            footprint_half_length: 0.08,
            contact_chains: Vec::new(),
        }
    }
}

/// Single surface source (either a `PolyMesh` with a prebuilt `MeshBvh`, or a `VoxelVolume`) in world space.
#[derive(Debug, Clone)]
pub enum SurfaceSource<'a> {
    Mesh {
        mesh: &'a crate::mesh::PolyMesh,
        bvh: crate::mesh::MeshBvh,
        world_mat: Mat4,
        world_inv: Mat4,
        normal_mat: Mat4,
    },
    Voxel {
        volume: &'a crate::voxel::VoxelVolume,
        unit_scale: f32,
        world_mat: Mat4,
        world_inv: Mat4,
        normal_mat: Mat4,
    },
}

/// Parameter bundle for clamping an animation clip onto flat or mesh/voxel surfaces.
#[derive(Debug, Clone, Copy)]
pub struct ClipGroundingRequest<'a> {
    pub clip_index: usize,
    pub bone_prefix: &'a str,
    pub fallback_floor_y: f32,
    pub fps: f32,
    pub bounds: Option<&'a super::skin::SkinnedBoundsCache>,
    pub surface: Option<&'a SurfaceTarget<'a>>,
    pub options: &'a GroundingOptions,
}
#[derive(Debug, Clone)]
pub struct SurfaceTarget<'a> {
    pub sources: Vec<SurfaceSource<'a>>,
}

impl<'a> SurfaceTarget<'a> {
    pub fn from_scene(scene: &'a crate::scene::SceneState, node_id: NodeId) -> Option<Self> {
        Self::from_scene_nodes(scene, &[node_id])
    }

    /// Collects all valid `PolyMesh` and `VoxelVolume` surface sources for `node_ids`.
    pub fn from_scene_nodes(
        scene: &'a crate::scene::SceneState,
        node_ids: &[NodeId],
    ) -> Option<Self> {
        let mut sources = Vec::new();
        for &node_id in node_ids {
            let world_mat = scene.node_world_matrix(node_id);
            if world_mat.determinant().abs() <= 1e-8 {
                continue;
            }
            let world_inv = world_mat.inverse();
            let normal_mat = world_inv.transpose();
            if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
                if !mesh.faces.is_empty() {
                    sources.push(SurfaceSource::Mesh {
                        mesh,
                        bvh: crate::mesh::MeshBvh::from_mesh(mesh),
                        world_mat,
                        world_inv,
                        normal_mat,
                    });
                    continue;
                }
            }
            if let Some(volume) = scene.voxel_volumes.get(&node_id) {
                if !volume.is_empty() {
                    sources.push(SurfaceSource::Voxel {
                        volume,
                        unit_scale: scene.unit_scale.max(1e-4),
                        world_mat,
                        world_inv,
                        normal_mat,
                    });
                }
            }
        }
        (!sources.is_empty()).then_some(Self { sources })
    }

    /// Casts a vertical downward ray (`-Y`) starting at `(world_x, start_y, world_z)` across all
    /// surface sources and returns the highest hit below `start_y` (with fallback from `y = 10_000.0`
    /// if the character starts below all surfaces).
    pub fn sample_surface_hit(
        &self,
        world_x: f32,
        world_z: f32,
        start_y: f32,
    ) -> Option<SurfaceHit> {
        let local_start = if start_y.is_finite() {
            start_y
        } else {
            10_000.0
        };
        self.cast_downward_from(world_x, world_z, local_start)
            .or_else(|| {
                if local_start < 9_999.0 {
                    self.cast_downward_from(world_x, world_z, 10_000.0)
                } else {
                    None
                }
            })
    }

    fn cast_downward_from(&self, world_x: f32, world_z: f32, start_y: f32) -> Option<SurfaceHit> {
        let ray_origin_w = Vec3::new(world_x, start_y, world_z);
        let mut best: Option<SurfaceHit> = None;

        for source in &self.sources {
            let candidate = match source {
                SurfaceSource::Mesh {
                    mesh: _,
                    bvh,
                    world_mat,
                    world_inv,
                    normal_mat,
                } => {
                    let local_orig = world_inv.transform_point3(ray_origin_w);
                    let local_dir = world_inv.transform_vector3(-Vec3::Y).normalize_or_zero();
                    bvh.raycast(local_orig, local_dir).and_then(|hit| {
                        let wp = world_mat.transform_point3(hit.point);
                        if !wp.y.is_finite() || wp.y > start_y + 1e-2 {
                            return None;
                        }
                        let mut wn = normal_mat.transform_vector3(hit.normal).normalize_or_zero();
                        if wn.length_squared() < 1e-6 {
                            wn = Vec3::Y;
                        } else if wn.y < 0.0 {
                            wn = -wn;
                        }
                        Some(SurfaceHit {
                            y: wp.y,
                            normal: wn,
                        })
                    })
                }
                SurfaceSource::Voxel {
                    volume,
                    unit_scale,
                    world_mat,
                    world_inv,
                    normal_mat,
                } => {
                    let volume = *volume;
                    let unit_scale = *unit_scale;
                    let local_orig = world_inv.transform_point3(ray_origin_w);
                    let local_dir = world_inv.transform_vector3(-Vec3::Y).normalize_or_zero();
                    crate::voxel::ops::raycast_voxels(
                        volume, local_orig, local_dir, unit_scale, 512,
                    )
                    .and_then(|hit| {
                        let top_local = Vec3::new(
                            (hit.voxel.x as f32 + 0.5) * unit_scale,
                            (hit.voxel.y as f32 + 1.0) * unit_scale,
                            (hit.voxel.z as f32 + 0.5) * unit_scale,
                        );
                        let wp = world_mat.transform_point3(top_local);
                        if !wp.y.is_finite() || wp.y > start_y + 1e-2 {
                            return None;
                        }
                        let mut wn = normal_mat.transform_vector3(Vec3::Y).normalize_or_zero();
                        if wn.length_squared() < 1e-6 {
                            wn = Vec3::Y;
                        } else if wn.y < 0.0 {
                            wn = -wn;
                        }
                        Some(SurfaceHit {
                            y: wp.y,
                            normal: wn,
                        })
                    })
                }
            };

            if let Some(hit) = candidate {
                if best.is_none_or(|b| hit.y > b.y) {
                    best = Some(hit);
                }
            }
        }
        best
    }

    /// Multi-ray heel+toe footprint sweep returning the highest contact height and averaged normal.
    pub fn sample_surface_footprint(
        &self,
        world_x: f32,
        world_z: f32,
        start_y: f32,
        forward_xz: Vec3,
        half_length: f32,
    ) -> Option<SurfaceHit> {
        let center_hit = self.sample_surface_hit(world_x, world_z, start_y);
        if half_length <= 1e-4 {
            return center_hit;
        }
        let fwd = Vec3::new(forward_xz.x, 0.0, forward_xz.z).normalize_or_zero();
        if fwd.length_squared() < 1e-6 {
            return center_hit;
        }
        let toe_hit = self.sample_surface_hit(
            world_x + fwd.x * half_length,
            world_z + fwd.z * half_length,
            start_y,
        );
        let heel_hit = self.sample_surface_hit(
            world_x - fwd.x * half_length,
            world_z - fwd.z * half_length,
            start_y,
        );

        let mut max_y = f32::NEG_INFINITY;
        let mut normal_sum = Vec3::ZERO;
        let mut count = 0u32;
        for h in [center_hit, toe_hit, heel_hit].into_iter().flatten() {
            max_y = max_y.max(h.y);
            normal_sum += h.normal;
            count += 1;
        }
        if count == 0 || !max_y.is_finite() {
            return None;
        }
        let normal = normal_sum.normalize_or_zero();
        Some(SurfaceHit {
            y: max_y,
            normal: if normal.length_squared() > 1e-6 {
                normal
            } else {
                Vec3::Y
            },
        })
    }

    /// Casts a vertical downward ray (`-Y`) at `(world_x, world_z)` and returns the surface hit Y in world space.
    pub fn sample_surface_y(&self, world_x: f32, world_z: f32) -> Option<f32> {
        self.sample_surface_hit(world_x, world_z, 10_000.0)
            .map(|h| h.y)
    }
}

/// Blend mode for a `ClipLayer` composited over the base animation clip (`S5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipLayerBlendMode {
    /// Replaces (or blends toward) the layer clip's pose on matching bones.
    #[default]
    Override,
    /// Adds weighted delta translation, rotation, and scale on top of the active pose.
    Additive,
}

fn default_clip_layer_weight() -> f32 {
    1.0
}

/// Independent animation clip layer applied to bones matching `bone_prefix`
/// (enables simultaneous per-character playback or additive upper-body/breathing overlays).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipLayer {
    pub clip_index: usize,
    pub bone_prefix: String,
    #[serde(default)]
    pub time_offset: f32,
    #[serde(default)]
    pub blend_mode: ClipLayerBlendMode,
    #[serde(default = "default_clip_layer_weight")]
    pub weight: f32,
}

/// Sub-Unit: Explicit skinning scope policy restricting `CharacterRig` auto-skinning
/// to specific `.tesselstudio` groups or explicit nodes (`#17`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RigSkinScope {
    /// When `true`, disables automatic skinning of unlisted `PolyMesh` nodes.
    #[serde(default)]
    pub auto_skin_disabled: bool,
    /// Optional `.tesselstudio` group-path allowlist (`ChildGroup` or `MainGroup`).
    #[serde(default)]
    pub target_group_paths: BTreeSet<crate::scene::GroupPath>,
    /// Scene nodes explicitly opted into rig skinning (e.g. via `target_node_ids` or
    /// `SetNodeRigSkinned { skinned: true }` when scoped or `auto_skin=false`).
    #[serde(default)]
    pub explicit_skinned_nodes: BTreeSet<NodeId>,
}

/// Unit Anchor: Hierarchical humanoid/custom character rig with starter animations.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CharacterRig {
    pub bones: Vec<Bone>,
    pub bindings: Vec<SkinBinding>,
    pub animations: Vec<AnimationClip>,
    pub active_animation: usize,
    pub playback_time: f32,
    pub playing: bool,
    /// Live sampled morph weights `(node, target) -> weight`, refreshed by
    /// `apply_active_animation` and applied live in `tessel-render`.
    /// Transient runtime cache — skipped in JSON serialization because tuple keys are not valid JSON object keys.
    #[serde(skip)]
    pub morph_weights: BTreeMap<(NodeId, String), f32>,
    /// Optional per-node bone allowlist restricting `AutoSkinSolver` influences
    /// (e.g. isolate leg/pelvis meshes from hanging arm bones).
    #[serde(default)]
    pub node_bone_masks: BTreeMap<NodeId, Vec<BoneId>>,
    /// Live sampled visibility overrides `node_id -> visible`, refreshed by
    /// `apply_active_animation` from the active clip's `visibility_tracks`.
    #[serde(default)]
    pub node_visibility: BTreeMap<NodeId, bool>,
    /// Live sampled dynamic parent-switch / prop-drop overrides `node_id -> ParentSwitchKey`,
    /// refreshed by `apply_active_animation` from `parent_switch_tracks`.
    #[serde(default)]
    pub node_parent_overrides: BTreeMap<NodeId, super::anim::ParentSwitchKey>,
    /// Live sampled per-node local TRS delta overrides `node_id -> Keyframe`,
    /// refreshed by `apply_active_animation` from `node_transform_tracks`.
    #[serde(default)]
    pub node_transform_overrides: BTreeMap<NodeId, super::nano::Keyframe>,
    /// Optional per-prefix clip layers evaluated on top of `active_animation`.
    #[serde(default)]
    pub clip_layers: Vec<ClipLayer>,
    /// Persistent per-chain IK pole vectors keyed by end-effector `BoneId` (`v5.5`).
    #[serde(default)]
    pub chain_poles: BTreeMap<BoneId, Vec3>,
    /// Deterministic rig constraints evaluated during pose sampling (`v5.6`).
    #[serde(default)]
    pub constraints: Vec<super::constraints::BoneConstraint>,
    /// Named bone groups / visibility & lock layers (`v5.6`).
    #[serde(default)]
    pub bone_groups: BTreeMap<String, super::constraints::BoneGroup>,
    /// Named attachment sockets anchored to bones (`v5.6`).
    #[serde(default)]
    pub sockets: Vec<super::constraints::RigSocket>,
    /// Named saved poses for one-click apply / X-flipped paste (`v5.7`).
    #[serde(default)]
    pub pose_library: BTreeMap<String, BTreeMap<BoneId, Transform>>,
    /// Optional dedicated root-motion bone ID (`v5.6`).
    #[serde(default)]
    pub root_motion_bone: Option<BoneId>,
    /// Scene nodes explicitly excluded from rig skinning deformation (`G1`).
    /// Empty by default so legacy `.tessel` files retain full auto-skinning behavior.
    #[serde(default)]
    pub unrigged_nodes: BTreeSet<NodeId>,
    /// `VoxelVolume` nodes explicitly opted into smooth multi-bone vertex skinning (`RV-01`).
    /// Empty by default so voxel volumes use Rigid Segment Binding (`bindings`) instead of
    /// smooth GPU vertex skinning that distorts blocky cubes.
    #[serde(default)]
    pub smooth_skinned_voxel_nodes: BTreeSet<NodeId>,
    /// Optional skinning scope restricting auto-skinning to specific `.tesselstudio` groups
    /// or explicit nodes (`#17`). Boxed to keep `CharacterRig` compact inside `Command`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_scope: Option<Box<RigSkinScope>>,
}

impl CharacterRig {
    /// Remaps all `NodeId` references stored in bindings, masks, overrides, unrigged sets,
    /// and animation tracks using `id_map` (`old_node_id.0 -> new_node_id`). References whose
    /// source IDs are absent from `id_map` are dropped so imported rigs never dangle (`MF3`).
    pub fn remap_node_ids(&mut self, id_map: &BTreeMap<u64, NodeId>) {
        self.bindings.retain_mut(|b| {
            if let Some(&mapped) = id_map.get(&b.node_id.0) {
                b.node_id = mapped;
                true
            } else {
                false
            }
        });
        self.node_bone_masks = std::mem::take(&mut self.node_bone_masks)
            .into_iter()
            .filter_map(|(id, mask)| id_map.get(&id.0).map(|&m| (m, mask)))
            .collect();
        self.node_visibility = std::mem::take(&mut self.node_visibility)
            .into_iter()
            .filter_map(|(id, vis)| id_map.get(&id.0).map(|&m| (m, vis)))
            .collect();
        self.node_parent_overrides = std::mem::take(&mut self.node_parent_overrides)
            .into_iter()
            .filter_map(|(id, ov)| id_map.get(&id.0).map(|&m| (m, ov)))
            .collect();
        self.node_transform_overrides = std::mem::take(&mut self.node_transform_overrides)
            .into_iter()
            .filter_map(|(id, ov)| id_map.get(&id.0).map(|&m| (m, ov)))
            .collect();
        self.morph_weights = std::mem::take(&mut self.morph_weights)
            .into_iter()
            .filter_map(|((id, name), w)| id_map.get(&id.0).map(|&m| ((m, name), w)))
            .collect();
        self.unrigged_nodes = std::mem::take(&mut self.unrigged_nodes)
            .into_iter()
            .filter_map(|id| id_map.get(&id.0).copied())
            .collect();
        self.smooth_skinned_voxel_nodes = std::mem::take(&mut self.smooth_skinned_voxel_nodes)
            .into_iter()
            .filter_map(|id| id_map.get(&id.0).copied())
            .collect();
        if let Some(scope) = self.skin_scope.as_mut() {
            scope.explicit_skinned_nodes = std::mem::take(&mut scope.explicit_skinned_nodes)
                .into_iter()
                .filter_map(|id| id_map.get(&id.0).copied())
                .collect();
        }
        for clip in &mut self.animations {
            clip.morph_tracks.retain_mut(|t| {
                if let Some(&mapped) = id_map.get(&t.node.0) {
                    t.node = mapped;
                    true
                } else {
                    false
                }
            });
            clip.visibility_tracks.retain_mut(|t| {
                if let Some(&mapped) = id_map.get(&t.node.0) {
                    t.node = mapped;
                    true
                } else {
                    false
                }
            });
            clip.parent_switch_tracks.retain_mut(|t| {
                if let Some(&mapped) = id_map.get(&t.node.0) {
                    t.node = mapped;
                    true
                } else {
                    false
                }
            });
            clip.node_transform_tracks.retain_mut(|t| {
                if let Some(&mapped) = id_map.get(&t.node.0) {
                    t.node = mapped;
                    true
                } else {
                    false
                }
            });
        }
    }

    /// Creates a standard 7-bone biped humanoid skeleton with starter Idle & Walk animations.
    pub fn biped_template() -> Self {
        let bone = |id: u32, name: &str, parent: Option<u32>, pos: Vec3| {
            Bone::new(
                BoneId(id),
                name,
                parent.map(BoneId),
                Transform {
                    translation: pos,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            )
        };

        let bones = vec![
            bone(0, "Root", None, Vec3::new(0.0, 0.8, 0.0)),
            bone(1, "Torso", Some(0), Vec3::new(0.0, 0.3, 0.0)),
            bone(2, "Head", Some(1), Vec3::new(0.0, 0.45, 0.0)),
            // Right-Handed +Y Up, +Z Front: character's Left is +X, Right is -X.
            bone(3, "LeftArm", Some(1), Vec3::new(0.22, 0.35, 0.0)),
            bone(4, "RightArm", Some(1), Vec3::new(-0.22, 0.35, 0.0)),
            bone(5, "LeftLeg", Some(0), Vec3::new(0.11, -0.05, 0.0)),
            bone(6, "RightLeg", Some(0), Vec3::new(-0.11, -0.05, 0.0)),
        ];

        Self {
            bones,
            bindings: Vec::new(),
            animations: vec![AnimationClip::starter_idle(), AnimationClip::starter_walk()],
            active_animation: 0,
            playback_time: 0.0,
            playing: false,
            morph_weights: BTreeMap::new(),
            node_bone_masks: BTreeMap::new(),
            node_visibility: BTreeMap::new(),
            node_parent_overrides: BTreeMap::new(),
            node_transform_overrides: BTreeMap::new(),
            clip_layers: Vec::new(),
            ..Self::default()
        }
    }

    /// Creates a 19-bone 1:1 humanoid skeleton (~1.82m tall, Right-Handed +Y Up, +Z Front: Left=+X, Right=-X).
    pub fn humanoid_template() -> Self {
        let bone = |id: u32, name: &str, parent: Option<u32>, pos: Vec3| {
            Bone::new(
                BoneId(id),
                name,
                parent.map(BoneId),
                Transform {
                    translation: pos,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            )
        };

        let bones = vec![
            bone(0, "Root", None, Vec3::new(0.0, 0.92, 0.0)),
            bone(1, "Spine", Some(0), Vec3::new(0.0, 0.16, 0.0)),
            bone(2, "Chest", Some(1), Vec3::new(0.0, 0.24, 0.0)),
            bone(3, "Neck", Some(2), Vec3::new(0.0, 0.16, 0.0)),
            bone(4, "Head", Some(3), Vec3::new(0.0, 0.12, 0.0)),
            // Left arm (+X)
            bone(5, "LeftShoulder", Some(2), Vec3::new(0.10, 0.10, 0.0)),
            bone(6, "LeftUpperArm", Some(5), Vec3::new(0.12, -0.02, 0.0)),
            bone(7, "LeftForearm", Some(6), Vec3::new(0.04, -0.28, 0.0)),
            bone(8, "LeftHand", Some(7), Vec3::new(0.03, -0.24, 0.02)),
            // Right arm (-X)
            bone(9, "RightShoulder", Some(2), Vec3::new(-0.10, 0.10, 0.0)),
            bone(10, "RightUpperArm", Some(9), Vec3::new(-0.12, -0.02, 0.0)),
            bone(11, "RightForearm", Some(10), Vec3::new(-0.04, -0.28, 0.0)),
            bone(12, "RightHand", Some(11), Vec3::new(-0.03, -0.24, 0.02)),
            // Left leg (+X)
            bone(13, "LeftThigh", Some(0), Vec3::new(0.11, -0.04, 0.0)),
            bone(14, "LeftCalf", Some(13), Vec3::new(0.0, -0.38, 0.0)),
            bone(15, "LeftFoot", Some(14), Vec3::new(0.0, -0.40, 0.04)),
            // Right leg (-X)
            bone(16, "RightThigh", Some(0), Vec3::new(-0.11, -0.04, 0.0)),
            bone(17, "RightCalf", Some(16), Vec3::new(0.0, -0.38, 0.0)),
            bone(18, "RightFoot", Some(17), Vec3::new(0.0, -0.40, 0.04)),
        ];

        Self {
            bones,
            bindings: Vec::new(),
            animations: vec![
                AnimationClip::humanoid_idle(),
                AnimationClip::humanoid_walk(),
            ],
            active_animation: 0,
            playback_time: 0.0,
            playing: false,
            morph_weights: BTreeMap::new(),
            node_bone_masks: BTreeMap::new(),
            node_visibility: BTreeMap::new(),
            node_parent_overrides: BTreeMap::new(),
            node_transform_overrides: BTreeMap::new(),
            clip_layers: Vec::new(),
            ..Self::default()
        }
    }

    pub fn bone(&self, id: BoneId) -> Option<&Bone> {
        self.bones.iter().find(|b| b.id == id)
    }

    pub fn bone_mut(&mut self, id: BoneId) -> Option<&mut Bone> {
        self.bones.iter_mut().find(|b| b.id == id)
    }

    /// Returns `true` when `node_id` has an explicit rigid single-bone `SkinBinding`.
    pub fn is_node_rigidly_bound(&self, node_id: NodeId) -> bool {
        self.bindings.iter().any(|b| b.node_id == node_id)
    }

    /// Returns `true` when a `VoxelVolume` node has explicitly opted into smooth multi-bone
    /// vertex skinning (`RV-01`).
    pub fn is_voxel_smooth_skinned(&self, node_id: NodeId) -> bool {
        self.smooth_skinned_voxel_nodes.contains(&node_id)
    }

    /// Legacy single-arg skinning check for callers that only know `NodeId`.
    /// Prefer [`Self::should_skin_node_with_kind`] or [`Self::should_skin_node_in_scene`]
    /// so `VoxelVolume` defaults to Rigid Segment Binding (`RV-01`).
    pub fn should_skin_node(&self, node_id: NodeId) -> bool {
        !self.unrigged_nodes.contains(&node_id)
    }

    /// Domain-aware single source of truth for whether `node_id` participates in rig deformation (`RV-01`).
    /// - `PolyMesh`: skinned by default unless listed in `unrigged_nodes` or excluded by `skin_scope`.
    /// - `VoxelVolume`: defaults to Rigid Segment Binding (`bindings`) so blocky cubes are not
    ///   distorted by smooth auto-skinning; participates only when rigidly bound to a bone OR
    ///   explicitly opted in via `smooth_skinned_voxel_nodes` (and not in `unrigged_nodes`).
    pub fn should_skin_node_with_kind(&self, node_id: NodeId, kind: NodeKind) -> bool {
        if self.unrigged_nodes.contains(&node_id) {
            return false;
        }
        if self.is_node_rigidly_bound(node_id) {
            return matches!(kind, NodeKind::PolyMesh | NodeKind::VoxelVolume);
        }
        if let Some(scope) = self.skin_scope.as_deref() {
            if scope.explicit_skinned_nodes.contains(&node_id) {
                return matches!(kind, NodeKind::PolyMesh | NodeKind::VoxelVolume);
            }
            if kind == NodeKind::PolyMesh && scope.auto_skin_disabled {
                return false;
            }
        }
        match kind {
            NodeKind::PolyMesh => true,
            NodeKind::VoxelVolume => self.smooth_skinned_voxel_nodes.contains(&node_id),
            _ => false,
        }
    }

    /// Scene-aware single source of truth for whether `node_id` participates in rig deformation (`RV-01`, `#17`).
    /// Automatically excludes `CollisionProfile::StaticTrimesh` environment geometry and enforces
    /// `.tesselstudio` `skin_scope` group and node scoping rules.
    pub fn should_skin_node_in_scene(&self, scene: &SceneState, node_id: NodeId) -> bool {
        let Some(node) = scene.nodes.get(&node_id) else {
            return false;
        };
        if self.unrigged_nodes.contains(&node_id) {
            return false;
        }
        if self.is_node_rigidly_bound(node_id) {
            return matches!(node.kind, NodeKind::PolyMesh | NodeKind::VoxelVolume);
        }
        if scene.render_ref_for_node(node_id).is_some_and(|entry| {
            entry.collision_profile == crate::scene::CollisionProfile::StaticTrimesh
        }) {
            return false;
        }
        if let Some(scope) = self.skin_scope.as_deref() {
            if scope.explicit_skinned_nodes.contains(&node_id) {
                return matches!(node.kind, NodeKind::PolyMesh | NodeKind::VoxelVolume);
            }
            if node.kind == NodeKind::PolyMesh {
                if !scope.target_group_paths.is_empty() {
                    let Some(node_gp) = scene.group_path_for_node(node_id) else {
                        return false;
                    };
                    return scope.target_group_paths.iter().any(|allowed| {
                        allowed == node_gp
                            || (allowed.is_studio_main_group()
                                && node_gp.studio_main_group().as_ref() == Some(allowed))
                    });
                }
                if scope.auto_skin_disabled {
                    return false;
                }
            }
        }
        match node.kind {
            NodeKind::PolyMesh => true,
            NodeKind::VoxelVolume => self.smooth_skinned_voxel_nodes.contains(&node_id),
            _ => false,
        }
    }

    /// Configures rig auto-skinning scope for `scene` (`#17`):
    /// - Never auto-skins `CollisionProfile::StaticTrimesh` meshes.
    /// - Honors explicit `auto_skin = false`, `target_node_ids`, or `explicit_group`.
    /// - In `.tesselstudio` scenes without explicit overrides, defaults to scoping auto-skinning
    ///   to the active character's non-static `ChildGroup` and marks unrelated `MainGroup` / static
    ///   environment meshes unrigged.
    pub fn configure_scene_auto_skin_scope(
        &mut self,
        scene: &SceneState,
        explicit_group: Option<&crate::scene::GroupPath>,
        target_node_ids: Option<&[NodeId]>,
        auto_skin: bool,
        append: bool,
    ) {
        let is_static_trimesh = |nid: NodeId| -> bool {
            scene.render_ref_for_node(nid).is_some_and(|e| {
                e.collision_profile == crate::scene::CollisionProfile::StaticTrimesh
            })
        };
        let node_matches_group = |nid: NodeId, gp: &crate::scene::GroupPath| -> bool {
            scene.group_path_for_node(nid).is_some_and(|ngp| {
                ngp == gp
                    || (gp.is_studio_main_group() && ngp.studio_main_group().as_ref() == Some(gp))
            })
        };

        if !auto_skin {
            if !append {
                self.skin_scope = Some(Box::new(RigSkinScope {
                    auto_skin_disabled: true,
                    target_group_paths: BTreeSet::new(),
                    explicit_skinned_nodes: BTreeSet::new(),
                }));
                for &nid in scene.lowpoly_meshes.keys() {
                    self.unrigged_nodes.insert(nid);
                }
            } else {
                for &nid in scene.lowpoly_meshes.keys() {
                    if is_static_trimesh(nid) {
                        self.unrigged_nodes.insert(nid);
                        if let Some(scope) = self.skin_scope.as_mut() {
                            scope.explicit_skinned_nodes.remove(&nid);
                        }
                    }
                }
            }
            return;
        }

        if let Some(targets) = target_node_ids {
            if !append {
                let mut explicit_skinned_nodes = BTreeSet::new();
                self.unrigged_nodes.clear();
                for &nid in scene.lowpoly_meshes.keys() {
                    if targets.contains(&nid) && !is_static_trimesh(nid) {
                        explicit_skinned_nodes.insert(nid);
                    } else {
                        self.unrigged_nodes.insert(nid);
                    }
                }
                for &nid in targets {
                    if scene.voxel_volumes.contains_key(&nid) && !is_static_trimesh(nid) {
                        self.unrigged_nodes.remove(&nid);
                        explicit_skinned_nodes.insert(nid);
                    }
                }
                self.skin_scope = Some(Box::new(RigSkinScope {
                    auto_skin_disabled: true,
                    target_group_paths: BTreeSet::new(),
                    explicit_skinned_nodes,
                }));
            } else {
                let scope = self
                    .skin_scope
                    .get_or_insert_with(|| Box::new(RigSkinScope::default()));
                for &nid in targets {
                    if !is_static_trimesh(nid)
                        && (scene.lowpoly_meshes.contains_key(&nid)
                            || scene.voxel_volumes.contains_key(&nid))
                    {
                        self.unrigged_nodes.remove(&nid);
                        scope.explicit_skinned_nodes.insert(nid);
                    }
                }
                for &nid in scene.lowpoly_meshes.keys() {
                    if is_static_trimesh(nid) {
                        self.unrigged_nodes.insert(nid);
                        scope.explicit_skinned_nodes.remove(&nid);
                    }
                }
            }
            return;
        }

        let resolved_group = explicit_group.cloned().or_else(|| {
            if !scene.is_studio_workspace() {
                return None;
            }
            scene
                .selected_node
                .and_then(|nid| crate::scene::resolve_studio_child_group_for_node(scene, nid))
                .filter(|gp| {
                    scene.render_refs.get(gp).is_none_or(|e| {
                        e.collision_profile != crate::scene::CollisionProfile::StaticTrimesh
                    })
                })
        });

        if let Some(gp) = resolved_group {
            if !append {
                let mut target_group_paths = BTreeSet::new();
                target_group_paths.insert(gp.clone());
                self.skin_scope = Some(Box::new(RigSkinScope {
                    auto_skin_disabled: false,
                    target_group_paths,
                    explicit_skinned_nodes: BTreeSet::new(),
                }));
                self.unrigged_nodes.clear();
                for &nid in scene.lowpoly_meshes.keys() {
                    if !node_matches_group(nid, &gp) || is_static_trimesh(nid) {
                        self.unrigged_nodes.insert(nid);
                    }
                }
            } else {
                let had_scope = self.skin_scope.is_some();
                let scope = self
                    .skin_scope
                    .get_or_insert_with(|| Box::new(RigSkinScope::default()));
                if !had_scope {
                    for &nid in scene.lowpoly_meshes.keys() {
                        if !self.unrigged_nodes.contains(&nid) && !is_static_trimesh(nid) {
                            scope.explicit_skinned_nodes.insert(nid);
                        }
                    }
                    scope.auto_skin_disabled = true;
                }
                scope.target_group_paths.insert(gp.clone());
                for &nid in scene.lowpoly_meshes.keys() {
                    if node_matches_group(nid, &gp) && !is_static_trimesh(nid) {
                        self.unrigged_nodes.remove(&nid);
                    } else if is_static_trimesh(nid) {
                        self.unrigged_nodes.insert(nid);
                        scope.explicit_skinned_nodes.remove(&nid);
                    }
                }
            }
            return;
        }

        if scene.is_studio_workspace() {
            // In `.tesselstudio` without an active non-static ChildGroup or explicit scope,
            // refuse to blindly auto-skin static environment / unrelated MainGroups.
            if !append {
                self.skin_scope = Some(Box::new(RigSkinScope {
                    auto_skin_disabled: true,
                    target_group_paths: BTreeSet::new(),
                    explicit_skinned_nodes: BTreeSet::new(),
                }));
                for &nid in scene.lowpoly_meshes.keys() {
                    self.unrigged_nodes.insert(nid);
                }
            } else {
                for &nid in scene.lowpoly_meshes.keys() {
                    if is_static_trimesh(nid) {
                        self.unrigged_nodes.insert(nid);
                        if let Some(scope) = self.skin_scope.as_mut() {
                            scope.explicit_skinned_nodes.remove(&nid);
                        }
                    }
                }
            }
            return;
        }

        // Standalone `.tessel` asset: preserve existing exclusions while always excluding `StaticTrimesh`.
        for &nid in scene.lowpoly_meshes.keys() {
            if is_static_trimesh(nid) {
                self.unrigged_nodes.insert(nid);
                if let Some(scope) = self.skin_scope.as_mut() {
                    scope.explicit_skinned_nodes.remove(&nid);
                }
            }
        }
    }

    /// Validates bone ID uniqueness, valid names, finite strictly-positive transforms, valid parent
    /// references, and acyclicity, then stably reorders `self.bones` in topological
    /// parent-before-child order so single-pass forward kinematics always resolve parents first.
    pub fn validate_and_sort_bones(&mut self) -> Result<(), crate::CoreError> {
        if self.bones.len() > MAX_RIG_BONES {
            return Err(crate::CoreError::OutOfBounds);
        }
        let mut id_to_idx: BTreeMap<BoneId, usize> = BTreeMap::new();
        for (idx, b) in self.bones.iter_mut().enumerate() {
            b.name = crate::scene::validate_node_name(&b.name)?;
            if id_to_idx.insert(b.id, idx).is_some() {
                return Err(crate::CoreError::OutOfBounds);
            }
            let valid_tr = |t: &Transform| {
                t.translation.is_finite()
                    && t.rotation.is_finite()
                    && t.rotation.length_squared() > 1e-8
                    && t.scale.is_finite()
                    && t.scale.x > 1e-6
                    && t.scale.y > 1e-6
                    && t.scale.z > 1e-6
            };
            if !valid_tr(&b.rest_local) || !valid_tr(&b.pose_local) {
                return Err(crate::CoreError::OutOfBounds);
            }
            b.rest_local.rotation = b.rest_local.rotation.normalize();
            b.pose_local.rotation = b.pose_local.rotation.normalize();
        }
        for b in &self.bones {
            let mut curr = b.parent;
            let mut hops = 0usize;
            while let Some(pid) = curr {
                if pid == b.id || hops >= self.bones.len() {
                    return Err(crate::CoreError::OutOfBounds);
                }
                let Some(&p_idx) = id_to_idx.get(&pid) else {
                    return Err(crate::CoreError::OutOfBounds);
                };
                curr = self.bones[p_idx].parent;
                hops += 1;
            }
        }
        let n = self.bones.len();
        let mut placed = vec![false; n];
        let mut order = Vec::with_capacity(n);
        while order.len() < n {
            let mut progressed = false;
            for idx in 0..n {
                if placed[idx] {
                    continue;
                }
                let parent_ready = match self.bones[idx].parent {
                    None => true,
                    Some(pid) => id_to_idx.get(&pid).is_some_and(|&p_idx| placed[p_idx]),
                };
                if parent_ready {
                    placed[idx] = true;
                    order.push(idx);
                    progressed = true;
                }
            }
            if !progressed {
                return Err(crate::CoreError::OutOfBounds);
            }
        }
        let old = std::mem::take(&mut self.bones);
        let mut slots: Vec<Option<Bone>> = old.into_iter().map(Some).collect();
        self.bones = order
            .into_iter()
            .filter_map(|idx| slots[idx].take())
            .collect();
        if self.animations.is_empty() {
            self.active_animation = 0;
        } else {
            self.active_animation = self.active_animation.min(self.animations.len() - 1);
        }
        if !self.playback_time.is_finite() || self.playback_time < 0.0 {
            self.playback_time = 0.0;
        }
        Ok(())
    }

    /// Normalized playback time in `[0.0, duration_secs]`, preserving the exact end-of-clip
    /// boundary `duration_secs` within `1e-4` instead of wrapping it back to `0.0`.
    pub fn normalized_playback_time(time_secs: f32, duration_secs: f32) -> f32 {
        if !time_secs.is_finite() || !duration_secs.is_finite() || duration_secs <= 0.0 {
            return 0.0;
        }
        if time_secs >= 0.0 && (time_secs - duration_secs).abs() <= 1e-4 {
            duration_secs
        } else {
            time_secs.rem_euclid(duration_secs)
        }
    }

    /// Returns the normalized playback timestamp of the active animation clip (or `0.0` when empty).
    pub fn active_clip_time(&self) -> f32 {
        let Some(clip) = self.animations.get(self.active_animation) else {
            return 0.0;
        };
        Self::normalized_playback_time(self.playback_time, clip.duration_secs)
    }

    /// Validates and sanitizes a single `AnimationClip` against this rig's bones.
    pub fn validate_animation_clip(
        &self,
        clip: &mut AnimationClip,
    ) -> Result<(), crate::CoreError> {
        let valid_bones: BTreeSet<BoneId> = self.bones.iter().map(|b| b.id).collect();
        clip.name = crate::scene::validate_node_name(&clip.name)?;
        if !clip.duration_secs.is_finite() || !(0.05..=600.0).contains(&clip.duration_secs) {
            return Err(crate::CoreError::OutOfBounds);
        }
        if let Some(fps) = clip.stepped_fps {
            if !fps.is_finite() || !(1.0..=60.0).contains(&fps) {
                return Err(crate::CoreError::OutOfBounds);
            }
        }
        if clip.channels.len() > MAX_TRACKS_PER_CLIP
            || clip.morph_tracks.len() > MAX_TRACKS_PER_CLIP
            || clip.visibility_tracks.len() > MAX_TRACKS_PER_CLIP
            || clip.parent_switch_tracks.len() > MAX_TRACKS_PER_CLIP
            || clip.node_transform_tracks.len() > MAX_TRACKS_PER_CLIP
            || clip.events.len() > MAX_EVENTS_PER_CLIP
        {
            return Err(crate::CoreError::OutOfBounds);
        }

        let validate_kf = |kf: &mut super::nano::Keyframe| -> Result<(), crate::CoreError> {
            if !kf.time_secs.is_finite()
                || kf.time_secs < 0.0
                || kf.time_secs > 600.0
                || !kf.translation.is_finite()
                || !kf.rotation.is_finite()
                || kf.rotation.length_squared() <= 1e-8
                || !kf.scale.is_finite()
                || kf.scale.x <= 1e-6
                || kf.scale.y <= 1e-6
                || kf.scale.z <= 1e-6
            {
                return Err(crate::CoreError::OutOfBounds);
            }
            if let super::nano::KeyframeInterpolation::CubicBezier { p1x, p1y, p2x, p2y } =
                kf.interpolation
            {
                if !p1x.is_finite()
                    || !p1y.is_finite()
                    || !p2x.is_finite()
                    || !p2y.is_finite()
                    || !(0.0..=1.0).contains(&p1x)
                    || !(0.0..=1.0).contains(&p2x)
                    || !(-1.0..=2.0).contains(&p1y)
                    || !(-1.0..=2.0).contains(&p2y)
                {
                    return Err(crate::CoreError::OutOfBounds);
                }
            }
            kf.rotation = super::constraints::safe_quat_normalize(kf.rotation);
            Ok(())
        };

        let mut seen_channels = BTreeSet::new();
        for ch in &mut clip.channels {
            if !valid_bones.contains(&ch.bone_id) || !seen_channels.insert(ch.bone_id) {
                return Err(crate::CoreError::OutOfBounds);
            }
            if ch.keyframes.len() > MAX_KEYFRAMES_PER_CHANNEL {
                return Err(crate::CoreError::OutOfBounds);
            }
            for kf in &mut ch.keyframes {
                validate_kf(kf)?;
            }
            ch.keyframes
                .sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
        }

        let mut seen_morph = BTreeSet::new();
        for mt in &mut clip.morph_tracks {
            mt.target = crate::scene::validate_node_name(&mt.target)?;
            if !seen_morph.insert((mt.node, mt.target.clone()))
                || mt.keys.len() > MAX_KEYFRAMES_PER_CHANNEL
            {
                return Err(crate::CoreError::OutOfBounds);
            }
            for k in &mut mt.keys {
                if !k.time_secs.is_finite()
                    || k.time_secs < 0.0
                    || k.time_secs > 600.0
                    || !k.weight.is_finite()
                    || !(0.0..=1.0).contains(&k.weight)
                {
                    return Err(crate::CoreError::OutOfBounds);
                }
            }
            mt.keys.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
        }

        let mut seen_vis = BTreeSet::new();
        for vt in &mut clip.visibility_tracks {
            if !seen_vis.insert(vt.node) || vt.keys.len() > MAX_KEYFRAMES_PER_CHANNEL {
                return Err(crate::CoreError::OutOfBounds);
            }
            for k in &vt.keys {
                if !k.time_secs.is_finite() || k.time_secs < 0.0 || k.time_secs > 600.0 {
                    return Err(crate::CoreError::OutOfBounds);
                }
            }
            vt.keys.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
        }

        let mut seen_ps = BTreeSet::new();
        for pst in &mut clip.parent_switch_tracks {
            if !seen_ps.insert(pst.node) || pst.keys.len() > MAX_KEYFRAMES_PER_CHANNEL {
                return Err(crate::CoreError::OutOfBounds);
            }
            for k in &mut pst.keys {
                if !k.time_secs.is_finite()
                    || k.time_secs < 0.0
                    || k.time_secs > 600.0
                    || !k.position.is_finite()
                    || !k.rotation.is_finite()
                    || k.rotation.length_squared() <= 1e-8
                    || k.bone_id.is_some_and(|bid| !valid_bones.contains(&bid))
                {
                    return Err(crate::CoreError::OutOfBounds);
                }
                k.rotation = super::constraints::safe_quat_normalize(k.rotation);
            }
            pst.keys.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
        }

        let mut seen_nt = BTreeSet::new();
        for nt in &mut clip.node_transform_tracks {
            if !seen_nt.insert(nt.node) || nt.keyframes.len() > MAX_KEYFRAMES_PER_CHANNEL {
                return Err(crate::CoreError::OutOfBounds);
            }
            for kf in &mut nt.keyframes {
                validate_kf(kf)?;
            }
            nt.keyframes
                .sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
        }

        for ev in &mut clip.events {
            ev.name = crate::scene::validate_node_name(&ev.name)?;
            if !ev.time_secs.is_finite()
                || ev.time_secs < 0.0
                || ev.time_secs > 600.0
                || ev.payload.len() > MAX_EVENT_PAYLOAD_LEN
            {
                return Err(crate::CoreError::OutOfBounds);
            }
        }
        clip.events
            .sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
        Ok(())
    }

    /// Full rig-wide invariant validation and sanitization (bones, metadata, constraints,
    /// sockets, bone groups, pose library, animations, keyframes, and clip layers).
    /// Shared single source of truth for `Command::SetCharacterRig`, `.tessel` load, and `tessel-io::rig_io`.
    pub fn validate_and_sanitize(&mut self) -> Result<(), crate::CoreError> {
        const MAX_POSE_LIBRARY: usize = 256;

        self.validate_and_sort_bones()?;
        if self.animations.len() > MAX_RIG_CLIPS
            || self.constraints.len() > MAX_CONSTRAINTS
            || self.sockets.len() > MAX_SOCKETS
            || self.bone_groups.len() > MAX_BONE_GROUPS
            || self.pose_library.len() > MAX_POSE_LIBRARY
            || self.clip_layers.len() > MAX_CLIP_LAYERS
        {
            return Err(crate::CoreError::OutOfBounds);
        }

        let valid_tr = |t: &mut Transform| -> Result<(), crate::CoreError> {
            if !t.translation.is_finite()
                || !t.rotation.is_finite()
                || t.rotation.length_squared() <= 1e-8
                || !t.scale.is_finite()
                || t.scale.x <= 1e-6
                || t.scale.y <= 1e-6
                || t.scale.z <= 1e-6
            {
                return Err(crate::CoreError::OutOfBounds);
            }
            t.rotation = super::constraints::safe_quat_normalize(t.rotation);
            Ok(())
        };

        for bone in &self.bones {
            if let Some((min_d, max_d)) = bone.rotation_limits_deg {
                for axis in 0..3 {
                    if !min_d[axis].is_finite()
                        || !max_d[axis].is_finite()
                        || min_d[axis] > max_d[axis]
                    {
                        return Err(crate::CoreError::OutOfBounds);
                    }
                }
            }
            if !bone.spring_stiffness.is_finite() || !(0.0..=200.0).contains(&bone.spring_stiffness)
            {
                return Err(crate::CoreError::OutOfBounds);
            }
            if !bone.spring_damping.is_finite() || !(0.01..=50.0).contains(&bone.spring_damping) {
                return Err(crate::CoreError::OutOfBounds);
            }
            if bone.lod_level > 8 {
                return Err(crate::CoreError::OutOfBounds);
            }
            if let Some(col) = &bone.physics_collider {
                let valid = match col {
                    super::constraints::BoneColliderMeta::Capsule { radius, height } => {
                        radius.is_finite() && *radius > 0.0 && height.is_finite() && *height > 0.0
                    }
                    super::constraints::BoneColliderMeta::Box { half_extents } => {
                        half_extents.iter().all(|v| v.is_finite() && *v > 0.0)
                    }
                };
                if !valid {
                    return Err(crate::CoreError::OutOfBounds);
                }
            }
        }

        let valid_bones: BTreeSet<BoneId> = self.bones.iter().map(|b| b.id).collect();
        let parent_of: BTreeMap<BoneId, Option<BoneId>> =
            self.bones.iter().map(|b| (b.id, b.parent)).collect();

        if let Some(root_motion) = self.root_motion_bone {
            if !valid_bones.contains(&root_motion) {
                return Err(crate::CoreError::OutOfBounds);
            }
        }
        for b in &self.bindings {
            if !valid_bones.contains(&b.bone_id) {
                return Err(crate::CoreError::OutOfBounds);
            }
        }
        for mask in self.node_bone_masks.values() {
            if !mask.iter().all(|bid| valid_bones.contains(bid)) {
                return Err(crate::CoreError::OutOfBounds);
            }
        }
        for (&bid, pole) in &self.chain_poles {
            if !valid_bones.contains(&bid) || !pole.is_finite() {
                return Err(crate::CoreError::OutOfBounds);
            }
        }
        for constraint in &mut self.constraints {
            let valid = match constraint {
                super::constraints::BoneConstraint::IkFkBlend {
                    name,
                    root,
                    mid,
                    end,
                    target,
                    pole,
                    weight,
                } => {
                    *name = crate::scene::validate_node_name(name)?;
                    valid_bones.contains(root)
                        && valid_bones.contains(mid)
                        && valid_bones.contains(end)
                        && root != mid
                        && mid != end
                        && root != end
                        && parent_of.get(mid).copied().flatten() == Some(*root)
                        && parent_of.get(end).copied().flatten() == Some(*mid)
                        && target.is_finite()
                        && pole.is_none_or(|p| p.is_finite())
                        && weight.is_finite()
                        && (0.0..=1.0).contains(weight)
                }
                super::constraints::BoneConstraint::LookAt {
                    name,
                    bone_id,
                    target,
                    up,
                    influence,
                } => {
                    *name = crate::scene::validate_node_name(name)?;
                    valid_bones.contains(bone_id)
                        && target.is_finite()
                        && up.is_finite()
                        && up.length_squared() > 1e-8
                        && influence.is_finite()
                        && (0.0..=1.0).contains(influence)
                }
                super::constraints::BoneConstraint::CopyTransform {
                    name,
                    bone_id,
                    source_bone_id,
                    influence,
                    ..
                } => {
                    *name = crate::scene::validate_node_name(name)?;
                    valid_bones.contains(bone_id)
                        && valid_bones.contains(source_bone_id)
                        && bone_id != source_bone_id
                        && influence.is_finite()
                        && (0.0..=1.0).contains(influence)
                }
            };
            if !valid {
                return Err(crate::CoreError::OutOfBounds);
            }
        }
        for socket in &mut self.sockets {
            socket.name = crate::scene::validate_node_name(&socket.name)?;
            if !valid_bones.contains(&socket.bone_id) {
                return Err(crate::CoreError::OutOfBounds);
            }
            valid_tr(&mut socket.local_offset)?;
        }
        for (key, group) in &mut self.bone_groups {
            let _ = crate::scene::validate_node_name(key)?;
            group.name = crate::scene::validate_node_name(&group.name)?;
            if !group.bone_ids.iter().all(|bid| valid_bones.contains(bid)) {
                return Err(crate::CoreError::OutOfBounds);
            }
        }
        for (pose_name, entries) in &mut self.pose_library {
            let _ = crate::scene::validate_node_name(pose_name)?;
            for (&bid, tr) in entries.iter_mut() {
                if !valid_bones.contains(&bid) {
                    return Err(crate::CoreError::OutOfBounds);
                }
                valid_tr(tr)?;
            }
        }
        let mut validated_clips = std::mem::take(&mut self.animations);
        for clip in &mut validated_clips {
            if let Err(err) = self.validate_animation_clip(clip) {
                self.animations = validated_clips;
                return Err(err);
            }
        }
        self.animations = validated_clips;

        for layer in &self.clip_layers {
            if layer.clip_index >= self.animations.len()
                || !layer.time_offset.is_finite()
                || !layer.weight.is_finite()
                || !(0.0..=1.0).contains(&layer.weight)
            {
                return Err(crate::CoreError::OutOfBounds);
            }
        }

        // Sanitize runtime override caches so crafted files cannot inject invalid quaternions,
        // zero scales, or dangling bone references.
        for key in self.node_parent_overrides.values_mut() {
            if !key.time_secs.is_finite()
                || key.time_secs < 0.0
                || !key.position.is_finite()
                || !key.rotation.is_finite()
                || key.rotation.length_squared() <= 1e-8
                || key.bone_id.is_some_and(|bid| !valid_bones.contains(&bid))
            {
                return Err(crate::CoreError::OutOfBounds);
            }
            key.rotation = super::constraints::safe_quat_normalize(key.rotation);
        }
        for kf in self.node_transform_overrides.values_mut() {
            if !kf.time_secs.is_finite()
                || kf.time_secs < 0.0
                || !kf.translation.is_finite()
                || !kf.rotation.is_finite()
                || kf.rotation.length_squared() <= 1e-8
                || !kf.scale.is_finite()
                || kf.scale.x <= 1e-6
                || kf.scale.y <= 1e-6
                || kf.scale.z <= 1e-6
            {
                return Err(crate::CoreError::OutOfBounds);
            }
            kf.rotation = super::constraints::safe_quat_normalize(kf.rotation);
        }
        if self.animations.is_empty() {
            self.active_animation = 0;
            self.playing = false;
        }
        Ok(())
    }

    /// Computes world-space rest transform matrices for every bone in hierarchy order.
    pub fn world_rest_matrices(&self) -> BTreeMap<BoneId, Mat4> {
        let mut world = BTreeMap::new();
        for bone in &self.bones {
            let local = Mat4::from_scale_rotation_translation(
                bone.rest_local.scale,
                bone.rest_local.rotation,
                bone.rest_local.translation,
            );
            let mat = match bone.parent.and_then(|pid| world.get(&pid)) {
                Some(&parent_mat) => parent_mat * local,
                None => local,
            };
            world.insert(bone.id, mat);
        }
        world
    }

    /// Computes world-space transform matrices for every bone in hierarchy order.
    pub fn world_pose_matrices(&self) -> BTreeMap<BoneId, Mat4> {
        let mut world: BTreeMap<BoneId, Mat4> = BTreeMap::new();
        for bone in &self.bones {
            let local = Mat4::from_scale_rotation_translation(
                bone.pose_local.scale,
                super::constraints::safe_quat_normalize(bone.pose_local.rotation),
                bone.pose_local.translation,
            );
            let mat = match bone.parent.and_then(|pid| world.get(&pid)) {
                Some(&parent_mat) => {
                    if bone.inherit_rotation && bone.inherit_scale {
                        parent_mat * local
                    } else {
                        let (ps, pr, pt) = super::constraints::safe_decompose_trs(parent_mat);
                        let eff_s = if bone.inherit_scale { ps } else { Vec3::ONE };
                        let eff_r = if bone.inherit_rotation {
                            pr
                        } else {
                            Quat::IDENTITY
                        };
                        let world_pos = pt + pr * (ps * bone.pose_local.translation);
                        Mat4::from_scale_rotation_translation(
                            eff_s * bone.pose_local.scale,
                            super::constraints::safe_quat_normalize(
                                eff_r * bone.pose_local.rotation,
                            ),
                            world_pos,
                        )
                    }
                }
                None => local,
            };
            world.insert(bone.id, mat);
        }
        world
    }

    /// Samples `clip_index` at `time_secs` (using the same end-of-clip boundary, `inherit_*`,
    /// and constraint semantics as `apply_active_animation`) without mutating live poses.
    /// Returns `None` for a missing clip or non-finite `time_secs`.
    pub fn sample_clip_pose(
        &self,
        clip_index: usize,
        time_secs: f32,
    ) -> Option<Vec<SampledBonePose>> {
        if !time_secs.is_finite() || clip_index >= self.animations.len() {
            return None;
        }
        let mut sim = self.clone();
        sim.active_animation = clip_index;
        sim.playback_time = time_secs;
        sim.clip_layers.clear();
        sim.apply_active_animation();
        let world_mats = sim.world_pose_matrices();
        let mut out = Vec::with_capacity(sim.bones.len());
        for bone in &sim.bones {
            let world_pos = world_mats
                .get(&bone.id)
                .map(|m| m.w_axis.truncate())
                .unwrap_or(Vec3::ZERO);
            out.push(SampledBonePose {
                bone_id: bone.id,
                world_position: world_pos,
                local_rotation: super::constraints::safe_quat_normalize(bone.pose_local.rotation),
            });
        }
        Some(out)
    }

    pub fn apply_active_animation(&mut self) {
        let Some(clip) = self.animations.get(self.active_animation).cloned() else {
            return;
        };
        let t = Self::normalized_playback_time(self.playback_time, clip.duration_secs);
        for bone in &mut self.bones {
            bone.pose_local = bone.rest_local;
            if let Some(sampled) = clip.sample_bone(bone.id, t) {
                bone.pose_local.translation = bone.rest_local.translation + sampled.translation;
                bone.pose_local.rotation = super::constraints::safe_quat_normalize(
                    bone.rest_local.rotation * sampled.rotation,
                );
                bone.pose_local.scale =
                    (bone.rest_local.scale * sampled.scale).max(Vec3::splat(1e-6));
            }
        }
        self.morph_weights.clear();
        for (node, target, weight) in clip.sample_morph_weights(t) {
            if weight.is_finite() {
                self.morph_weights
                    .insert((node, target), weight.clamp(0.0, 1.0));
            }
        }
        self.node_visibility.clear();
        for (node, visible) in clip.sample_node_visibility(t) {
            self.node_visibility.insert(node, visible);
        }
        self.node_parent_overrides.clear();
        for (node, key) in clip.sample_parent_switches(t) {
            self.node_parent_overrides.insert(node, key);
        }
        self.node_transform_overrides.clear();
        for (node, kf) in clip.sample_node_transforms(t) {
            self.node_transform_overrides.insert(node, kf);
        }

        // Apply optional per-prefix clip layers on top of the active clip.
        let layers = self.clip_layers.clone();
        let base_play_t = if self.playback_time.is_finite() {
            self.playback_time
        } else {
            0.0
        };
        for layer in layers {
            let Some(layer_clip) = self.animations.get(layer.clip_index).cloned() else {
                continue;
            };
            let w = if layer.weight.is_finite() {
                layer.weight.clamp(0.0, 1.0)
            } else {
                1.0
            };
            if w <= 1e-5 {
                continue;
            }
            let offset = if layer.time_offset.is_finite() {
                layer.time_offset
            } else {
                0.0
            };
            let lt = Self::normalized_playback_time(base_play_t + offset, layer_clip.duration_secs);
            for bone in &mut self.bones {
                let matches = if layer.bone_prefix.is_empty() {
                    !bone.name.contains('_')
                } else {
                    bone.name.starts_with(&layer.bone_prefix)
                };
                if !matches {
                    continue;
                }
                let Some(sampled) = layer_clip.sample_bone(bone.id, lt) else {
                    continue;
                };
                match layer.blend_mode {
                    ClipLayerBlendMode::Override => {
                        let ov = Transform {
                            translation: bone.rest_local.translation + sampled.translation,
                            rotation: super::constraints::safe_quat_normalize(
                                bone.rest_local.rotation * sampled.rotation,
                            ),
                            scale: (bone.rest_local.scale * sampled.scale).max(Vec3::splat(1e-6)),
                        };
                        if w >= 1.0 - 1e-5 {
                            bone.pose_local = ov;
                        } else {
                            bone.pose_local.translation =
                                bone.pose_local.translation.lerp(ov.translation, w);
                            bone.pose_local.rotation = super::constraints::safe_quat_normalize(
                                bone.pose_local.rotation.slerp(ov.rotation, w),
                            );
                            bone.pose_local.scale = bone
                                .pose_local
                                .scale
                                .lerp(ov.scale, w)
                                .max(Vec3::splat(1e-6));
                        }
                    }
                    ClipLayerBlendMode::Additive => {
                        bone.pose_local.translation += sampled.translation * w;
                        let add_rot = Quat::IDENTITY
                            .slerp(super::constraints::safe_quat_normalize(sampled.rotation), w);
                        bone.pose_local.rotation = super::constraints::safe_quat_normalize(
                            bone.pose_local.rotation * add_rot,
                        );
                        let add_scale = Vec3::ONE.lerp(sampled.scale, w).max(Vec3::splat(1e-6));
                        bone.pose_local.scale =
                            (bone.pose_local.scale * add_scale).max(Vec3::splat(1e-6));
                    }
                }
            }
            for (node, target, weight) in layer_clip.sample_morph_weights(lt) {
                if weight.is_finite() {
                    let key = (node, target);
                    match layer.blend_mode {
                        ClipLayerBlendMode::Override => {
                            let prev = self.morph_weights.get(&key).copied().unwrap_or(0.0);
                            self.morph_weights
                                .insert(key, (prev + (weight - prev) * w).clamp(0.0, 1.0));
                        }
                        ClipLayerBlendMode::Additive => {
                            let entry = self.morph_weights.entry(key).or_insert(0.0);
                            *entry = (*entry + weight * w).clamp(0.0, 1.0);
                        }
                    }
                }
            }
            // Discrete overrides (visibility & parent switches) apply only for Override layers
            // with effective weight >= 0.5 so muted or Additive layers do not clobber base tracks.
            if layer.blend_mode == ClipLayerBlendMode::Override && w >= 0.5 {
                for (node, visible) in layer_clip.sample_node_visibility(lt) {
                    self.node_visibility.insert(node, visible);
                }
                for (node, key) in layer_clip.sample_parent_switches(lt) {
                    self.node_parent_overrides.insert(node, key);
                }
            }
            for (node, kf) in layer_clip.sample_node_transforms(lt) {
                match layer.blend_mode {
                    ClipLayerBlendMode::Override => {
                        if w >= 1.0 - 1e-5 {
                            self.node_transform_overrides.insert(node, kf);
                        } else {
                            let prev = self
                                .node_transform_overrides
                                .get(&node)
                                .copied()
                                .unwrap_or_else(|| {
                                    super::nano::Keyframe::rotation_only(lt, Quat::IDENTITY)
                                });
                            self.node_transform_overrides.insert(
                                node,
                                super::nano::Keyframe {
                                    time_secs: lt,
                                    translation: prev.translation.lerp(kf.translation, w),
                                    rotation: super::constraints::safe_quat_normalize(
                                        prev.rotation.slerp(kf.rotation, w),
                                    ),
                                    scale: prev.scale.lerp(kf.scale, w).max(Vec3::splat(1e-5)),
                                    interpolation: kf.interpolation,
                                },
                            );
                        }
                    }
                    ClipLayerBlendMode::Additive => {
                        let prev = self
                            .node_transform_overrides
                            .get(&node)
                            .copied()
                            .unwrap_or_else(|| {
                                super::nano::Keyframe::rotation_only(lt, Quat::IDENTITY)
                            });
                        let add_rot = Quat::IDENTITY
                            .slerp(super::constraints::safe_quat_normalize(kf.rotation), w);
                        let add_scale = Vec3::ONE.lerp(kf.scale, w).max(Vec3::splat(1e-5));
                        self.node_transform_overrides.insert(
                            node,
                            super::nano::Keyframe {
                                time_secs: lt,
                                translation: prev.translation + kf.translation * w,
                                rotation: super::constraints::safe_quat_normalize(
                                    prev.rotation * add_rot,
                                ),
                                scale: (prev.scale * add_scale).max(Vec3::splat(1e-5)),
                                interpolation: kf.interpolation,
                            },
                        );
                    }
                }
            }
        }
        if !self.constraints.is_empty() {
            super::constraints::evaluate_rig_constraints(self);
        }
    }

    /// Computes the live world transform matrix of a node driven by a dynamic `ParentSwitchKey`.
    pub fn compute_node_override_matrix(
        key: super::anim::ParentSwitchKey,
        base_node_mat: Mat4,
        world_mats: &BTreeMap<BoneId, Mat4>,
        rest_mats: &BTreeMap<BoneId, Mat4>,
    ) -> Mat4 {
        if let Some(bid) = key.bone_id {
            let bone_world = world_mats.get(&bid).copied().unwrap_or(Mat4::IDENTITY);
            let bone_rest = rest_mats.get(&bid).copied().unwrap_or(Mat4::IDENTITY);
            let offset = Mat4::from_rotation_translation(
                super::constraints::safe_quat_normalize(key.rotation),
                key.position,
            );
            let bone_rest_inv = if bone_rest.determinant().abs() > 1e-8 {
                bone_rest.inverse()
            } else {
                Mat4::IDENTITY
            };
            bone_world * offset * bone_rest_inv * base_node_mat
        } else {
            let (base_scale, _, _) = super::constraints::safe_decompose_trs(base_node_mat);
            Mat4::from_scale_rotation_translation(
                base_scale,
                super::constraints::safe_quat_normalize(key.rotation),
                key.position,
            )
        }
    }

    /// Finds the root bone and all bone IDs belonging to `bone_prefix`
    /// (`""` matches primary bones without `'_'`; otherwise matches `name.starts_with(bone_prefix)`).
    pub fn sub_skeleton_root_and_bones(&self, bone_prefix: &str) -> Option<(BoneId, Vec<BoneId>)> {
        let mut root_id = None;
        let mut ids = Vec::new();
        for b in &self.bones {
            let matches = if bone_prefix.is_empty() {
                !b.name.contains('_')
            } else {
                b.name.starts_with(bone_prefix)
            };
            if matches {
                if b.parent.is_none() && root_id.is_none() {
                    root_id = Some(b.id);
                }
                ids.push(b.id);
            }
        }
        root_id.map(|r| (r, ids))
    }

    /// Shifts the sub-skeleton's root bone Y translation so its lowest joint sits at `floor_y`.
    /// Returns `(root_id, min_y_before, delta_y)`.
    pub fn clamp_sub_skeleton_to_floor(
        &mut self,
        bone_prefix: &str,
        floor_y: f32,
    ) -> Option<(BoneId, f32, f32)> {
        self.clamp_sub_skeleton_to_floor_with_bounds(bone_prefix, floor_y, None)
    }

    /// Shifts the sub-skeleton's root bone Y translation so its lowest skinned mesh vertex
    /// (when `bounds` has vertices for this sub-skeleton) or lowest joint sits at `floor_y`.
    /// Returns `(root_id, min_y_before, delta_y)`.
    pub fn clamp_sub_skeleton_to_floor_with_bounds(
        &mut self,
        bone_prefix: &str,
        floor_y: f32,
        bounds: Option<&super::skin::SkinnedBoundsCache>,
    ) -> Option<(BoneId, f32, f32)> {
        self.clamp_sub_skeleton_to_surface(bone_prefix, floor_y, bounds, None, false)
            .map(|(root_id, min_y, delta_y, _)| (root_id, min_y, delta_y))
    }

    /// Grounds a sub-skeleton onto either a flat `fallback_floor_y` or an uneven target mesh
    /// `surface` via vertical `-Y` raycast. When `solve_foot_ik` is true and humanoid leg chains
    /// exist, solves two-bone leg IK for `LeftFoot` and `RightFoot` to plant both feet on slopes.
    /// Returns `(root_id, min_y_before, delta_y, target_surface_y)`.
    pub fn clamp_sub_skeleton_to_surface(
        &mut self,
        bone_prefix: &str,
        fallback_floor_y: f32,
        bounds: Option<&super::skin::SkinnedBoundsCache>,
        surface: Option<&SurfaceTarget<'_>>,
        solve_foot_ik: bool,
    ) -> Option<(BoneId, f32, f32, f32)> {
        self.clamp_sub_skeleton_to_surface_v2(
            bone_prefix,
            fallback_floor_y,
            bounds,
            surface,
            &GroundingOptions {
                solve_foot_ik,
                ..GroundingOptions::default()
            },
        )
    }

    /// Grounding v2: local-start overhang-safe raycast, multi-surface (mesh + voxel),
    /// heel+toe footprint sweep, optional foot normal alignment, pelvis tilt, and custom contact chains.
    pub fn clamp_sub_skeleton_to_surface_v2(
        &mut self,
        bone_prefix: &str,
        fallback_floor_y: f32,
        bounds: Option<&super::skin::SkinnedBoundsCache>,
        surface: Option<&SurfaceTarget<'_>>,
        options: &GroundingOptions,
    ) -> Option<(BoneId, f32, f32, f32)> {
        if !fallback_floor_y.is_finite() {
            return None;
        }
        let (root_id, bone_ids) = self.sub_skeleton_root_and_bones(bone_prefix)?;
        let world_mats = self.world_pose_matrices();
        let min_pt = if let Some(pt) =
            bounds.and_then(|cache| cache.sub_skeleton_min_point(self, bone_prefix))
        {
            pt
        } else {
            let mut best: Option<Vec3> = None;
            for id in &bone_ids {
                if let Some(mat) = world_mats.get(id) {
                    let p = mat.transform_point3(Vec3::ZERO);
                    if p.is_finite() && best.is_none_or(|b| p.y < b.y) {
                        best = Some(p);
                    }
                }
            }
            best?
        };

        let root_world = world_mats
            .get(&root_id)
            .map(|m| m.transform_point3(Vec3::ZERO))
            .unwrap_or(min_pt);
        let root_rot_before = self
            .bones
            .iter()
            .find(|b| b.id == root_id)
            .map(|b| b.pose_local.rotation)
            .unwrap_or(Quat::IDENTITY);
        let forward_xz = (root_rot_before * Vec3::Z).normalize_or_zero();
        let clearance = if options.step_up_clearance.is_finite() {
            options.step_up_clearance.clamp(0.05, 20.0)
        } else {
            1.0
        };
        let half_len = if options.footprint_half_length.is_finite() {
            options.footprint_half_length.clamp(0.0, 1.0)
        } else {
            0.08
        };

        let find_bone_by_suffix = |suffix: &str| -> Option<BoneId> {
            let target_name = format!("{bone_prefix}{suffix}");
            self.bones
                .iter()
                .find(|b| b.name == target_name)
                .map(|b| b.id)
        };
        let chains: Vec<ContactChain> = if !options.contact_chains.is_empty() {
            options.contact_chains.clone()
        } else {
            let mut auto = Vec::new();
            for (r, m, e) in [
                ("LeftThigh", "LeftCalf", "LeftFoot"),
                ("RightThigh", "RightCalf", "RightFoot"),
            ] {
                if let (Some(root), Some(mid), Some(end)) = (
                    find_bone_by_suffix(r),
                    find_bone_by_suffix(m),
                    find_bone_by_suffix(e),
                ) {
                    auto.push(ContactChain { root, mid, end });
                }
            }
            auto
        };

        let mut target_y = fallback_floor_y;
        let mut chain_hits: Vec<Option<SurfaceHit>> = vec![None; chains.len()];

        if let Some(surf) = surface {
            let ref_start_y = min_pt.y.max(root_world.y) + clearance;
            for (i, ch) in chains.iter().enumerate() {
                if let Some(fm) = world_mats.get(&ch.end) {
                    let fp = fm.transform_point3(Vec3::ZERO);
                    let ray_start = fp.y + clearance;
                    chain_hits[i] =
                        surf.sample_surface_footprint(fp.x, fp.z, ray_start, forward_xz, half_len);
                }
            }
            let valid_ys: Vec<f32> = chain_hits.iter().flatten().map(|h| h.y).collect();
            if options.solve_foot_ik && !valid_ys.is_empty() {
                target_y = valid_ys.iter().copied().fold(f32::INFINITY, f32::min);
            } else if let Some(hit) = surf
                .sample_surface_footprint(min_pt.x, min_pt.z, ref_start_y, forward_xz, half_len)
                .or_else(|| {
                    surf.sample_surface_footprint(
                        root_world.x,
                        root_world.z,
                        ref_start_y,
                        forward_xz,
                        half_len,
                    )
                })
            {
                target_y = hit.y;
            }
        }

        let delta_y = target_y - min_pt.y;
        let root = self.bones.iter_mut().find(|b| b.id == root_id)?;
        root.pose_local.translation.y += delta_y;

        if options.pelvis_tilt && chains.len() >= 2 {
            if let (Some(h0), Some(h1)) = (chain_hits[0], chain_hits[1]) {
                if let (Some(m0), Some(m1)) = (
                    world_mats.get(&chains[0].end),
                    world_mats.get(&chains[1].end),
                ) {
                    let p0 = m0.transform_point3(Vec3::ZERO);
                    let p1 = m1.transform_point3(Vec3::ZERO);
                    let horiz_span = Vec3::new(p0.x - p1.x, 0.0, p0.z - p1.z).length();
                    if horiz_span > 0.05 {
                        let fwd_axis = if forward_xz.length_squared() > 1e-6 {
                            forward_xz
                        } else {
                            Vec3::Z
                        };
                        let left_axis = Vec3::Y.cross(fwd_axis).normalize_or_zero();
                        let sign = if (p0 - p1).dot(left_axis) < 0.0 {
                            -1.0
                        } else {
                            1.0
                        };
                        let tilt_rad = (sign * (h0.y - h1.y) / horiz_span)
                            .atan()
                            .clamp(-0.35, 0.35);
                        let tilt_q = Quat::from_axis_angle(fwd_axis, tilt_rad * 0.5);
                        root.pose_local.rotation = (tilt_q * root.pose_local.rotation).normalize();
                    }
                }
            }
        }
        let root_rot = root.pose_local.rotation;

        if (options.solve_foot_ik || options.align_foot_normal) && surface.is_some() {
            if let Some(surf) = surface {
                let updated_mats = self.world_pose_matrices();
                let sole_offset = chains
                    .iter()
                    .filter_map(|c| updated_mats.get(&c.end))
                    .map(|m| m.transform_point3(Vec3::ZERO).y)
                    .fold(f32::INFINITY, f32::min);
                let foot_clearance = if sole_offset.is_finite() {
                    (sole_offset - target_y).max(0.0)
                } else {
                    0.0
                };
                let knee_pole = (root_rot * Vec3::Z).normalize_or_zero();

                for (i, ch) in chains.iter().enumerate() {
                    let Some(foot_mat) = updated_mats.get(&ch.end) else {
                        continue;
                    };
                    let fp = foot_mat.transform_point3(Vec3::ZERO);
                    let Some(hit) = chain_hits[i].or_else(|| {
                        surf.sample_surface_footprint(
                            fp.x,
                            fp.z,
                            fp.y + clearance,
                            forward_xz,
                            half_len,
                        )
                    }) else {
                        continue;
                    };

                    if options.solve_foot_ik {
                        let goal = Vec3::new(fp.x, hit.y + foot_clearance, fp.z);
                        if (goal.y - fp.y).abs() > 1e-3 {
                            if let Ok((r_rot, m_rot)) = super::ik::solve_for_rig(
                                self,
                                ch.root,
                                ch.mid,
                                ch.end,
                                goal,
                                Some(knee_pole),
                            ) {
                                if let Some(tb) = self.bone_mut(ch.root) {
                                    tb.pose_local.rotation = r_rot;
                                }
                                if let Some(cb) = self.bone_mut(ch.mid) {
                                    cb.pose_local.rotation = m_rot;
                                }
                            }
                        }
                    }

                    if options.align_foot_normal {
                        let n = hit.normal.normalize_or_zero();
                        if n.length_squared() > 1e-6 && n.y > 0.1 {
                            let raw_angle = Vec3::Y.dot(n).clamp(-1.0, 1.0).acos();
                            let max_angle = 45.0_f32.to_radians();
                            let tilt_world = if raw_angle > 1e-4 {
                                let axis = Vec3::Y.cross(n).normalize_or_zero();
                                if axis.length_squared() > 1e-6 {
                                    Quat::from_axis_angle(axis, raw_angle.min(max_angle))
                                } else {
                                    Quat::IDENTITY
                                }
                            } else {
                                Quat::IDENTITY
                            };
                            let post_ik_mats = self.world_pose_matrices();
                            let parent_world_rot = self
                                .bones
                                .iter()
                                .find(|b| b.id == ch.end)
                                .filter(|b| b.inherit_rotation)
                                .and_then(|b| b.parent)
                                .and_then(|pid| post_ik_mats.get(&pid))
                                .map(|&m| super::constraints::safe_matrix_rotation(m))
                                .unwrap_or(Quat::IDENTITY);
                            let foot_world_rot = post_ik_mats
                                .get(&ch.end)
                                .map(|&m| super::constraints::safe_matrix_rotation(m))
                                .unwrap_or(parent_world_rot);
                            let desired_world = super::constraints::safe_quat_normalize(
                                tilt_world * foot_world_rot,
                            );
                            let desired_local = super::constraints::safe_quat_normalize(
                                parent_world_rot.inverse() * desired_world,
                            );
                            if let Some(fb) = self.bone_mut(ch.end) {
                                fb.pose_local.rotation = fb.clamp_rotation_quat(desired_local);
                            }
                        }
                    }
                }
            }
        }

        Some((root_id, min_pt.y, delta_y, target_y))
    }

    /// Bakes the current `clip_layers` composition (or active clip if `clip_layers` is empty)
    /// into a standalone `AnimationClip` ready for `.glb` / `.gif` export.
    pub fn bake_clip_layers(
        &self,
        name: String,
        fps: f32,
        duration_override: Option<f32>,
        clamp_floor_y: Option<f32>,
    ) -> Option<AnimationClip> {
        self.bake_clip_layers_with_bounds(name, fps, duration_override, clamp_floor_y, None)
    }

    /// Clamps a specific root bone's connected subtree (identified by `root_id`) so its lowest
    /// joint sits at `floor_y` (used when multiple unparented roots share a prefix, e.g. cloth grids).
    fn clamp_root_subtree_joints_to_floor(&mut self, root_id: BoneId, floor_y: f32) {
        if !floor_y.is_finite() {
            return;
        }
        let mut subtree = BTreeSet::new();
        subtree.insert(root_id);
        loop {
            let mut added = false;
            for b in &self.bones {
                if !subtree.contains(&b.id) && b.parent.is_some_and(|p| subtree.contains(&p)) {
                    subtree.insert(b.id);
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
        let world_mats = self.world_pose_matrices();
        let mut min_y: Option<f32> = None;
        for id in &subtree {
            if let Some(mat) = world_mats.get(id) {
                let y = mat.w_axis.y;
                if y.is_finite() && min_y.is_none_or(|m| y < m) {
                    min_y = Some(y);
                }
            }
        }
        if let Some(y) = min_y {
            if let Some(root) = self.bone_mut(root_id) {
                root.pose_local.translation.y += floor_y - y;
            }
        }
    }

    /// Bakes the current `clip_layers` composition into a standalone `AnimationClip`,
    /// optionally clamping each sub-skeleton to `clamp_floor_y` using skinned mesh vertices
    /// when `bounds` is provided.
    pub fn bake_clip_layers_with_bounds(
        &self,
        name: String,
        fps: f32,
        duration_override: Option<f32>,
        clamp_floor_y: Option<f32>,
        bounds: Option<&super::skin::SkinnedBoundsCache>,
    ) -> Option<AnimationClip> {
        if self.animations.is_empty() || !fps.is_finite() || fps <= 0.0 {
            return None;
        }
        if let Some(d) = duration_override {
            if !d.is_finite() || d <= 0.0 {
                return None;
            }
        }
        if let Some(fy) = clamp_floor_y {
            if !fy.is_finite() {
                return None;
            }
        }
        let duration_secs = if let Some(d) = duration_override {
            d.clamp(0.05, 600.0)
        } else {
            let base_dur = self
                .animations
                .get(self.active_animation)
                .map(|c| c.duration_secs)
                .filter(|d| d.is_finite() && *d > 0.0)
                .unwrap_or(0.0);
            let max_dur = self
                .clip_layers
                .iter()
                .filter(|l| l.weight.is_finite() && l.weight > 1e-5)
                .filter_map(|l| self.animations.get(l.clip_index).map(|c| c.duration_secs))
                .filter(|d| d.is_finite() && *d > 0.0)
                .fold(base_dur, f32::max);
            if max_dur > 0.0 {
                max_dur.clamp(0.05, 600.0)
            } else {
                1.0
            }
        };
        let steps = ((duration_secs * fps.clamp(1.0, 120.0)).round() as usize).clamp(1, 2048);

        // Collect all root bones grouped by prefix so single-root sub-skeletons use skinned bounds
        // and multi-root unparented grids (e.g. Cloth_c0_r0, Cloth_c1_r0) clamp every column root.
        let mut prefix_roots: BTreeMap<String, Vec<BoneId>> = BTreeMap::new();
        for b in &self.bones {
            if b.parent.is_none() {
                let pfx = match b.name.find('_') {
                    Some(pos) => b.name[..=pos].to_string(),
                    None => String::new(),
                };
                prefix_roots.entry(pfx).or_default().push(b.id);
            }
        }

        let mut baked = AnimationClip::new_empty(name, duration_secs);
        // Preserve base clip events and active layer events within [0, duration_secs].
        if let Some(base_clip) = self.animations.get(self.active_animation) {
            for ev in &base_clip.events {
                if ev.time_secs.is_finite() && ev.time_secs >= 0.0 && ev.time_secs <= duration_secs
                {
                    baked.events.push(ev.clone());
                }
            }
        }
        for layer in &self.clip_layers {
            if !layer.weight.is_finite() || layer.weight <= 1e-5 {
                continue;
            }
            if let Some(layer_clip) = self.animations.get(layer.clip_index) {
                let offset = if layer.time_offset.is_finite() {
                    layer.time_offset
                } else {
                    0.0
                };
                for ev in &layer_clip.events {
                    if !ev.time_secs.is_finite() {
                        continue;
                    }
                    let shifted = ev.time_secs - offset;
                    if (0.0..=duration_secs).contains(&shifted) {
                        let duplicate = baked.events.iter().any(|existing| {
                            existing.name == ev.name
                                && existing.payload == ev.payload
                                && (existing.time_secs - shifted).abs() <= 1e-3
                        });
                        if !duplicate {
                            let mut cloned = ev.clone();
                            cloned.time_secs = shifted;
                            baked.events.push(cloned);
                        }
                    }
                }
            }
        }
        baked
            .events
            .sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));

        let mut sim = self.clone();
        let mut last_vis: std::collections::BTreeMap<NodeId, bool> =
            std::collections::BTreeMap::new();

        for step in 0..=steps {
            let t = if step == steps {
                duration_secs
            } else {
                (step as f32 / steps as f32) * duration_secs
            };
            sim.playback_time = t;
            sim.apply_active_animation();
            if let Some(fy) = clamp_floor_y {
                for (pfx, roots) in &prefix_roots {
                    if roots.len() == 1 {
                        let _ = sim.clamp_sub_skeleton_to_floor_with_bounds(pfx, fy, bounds);
                    } else {
                        for &rid in roots {
                            sim.clamp_root_subtree_joints_to_floor(rid, fy);
                        }
                    }
                }
            }
            for b in &sim.bones {
                let rot_delta = super::constraints::safe_quat_normalize(
                    b.rest_local.rotation.inverse() * b.pose_local.rotation,
                );
                let trans_delta = b.pose_local.translation - b.rest_local.translation;
                let scale_delta = Vec3::new(
                    if b.rest_local.scale.x.abs() > 1e-6 {
                        (b.pose_local.scale.x / b.rest_local.scale.x).max(1e-6)
                    } else {
                        1.0
                    },
                    if b.rest_local.scale.y.abs() > 1e-6 {
                        (b.pose_local.scale.y / b.rest_local.scale.y).max(1e-6)
                    } else {
                        1.0
                    },
                    if b.rest_local.scale.z.abs() > 1e-6 {
                        (b.pose_local.scale.z / b.rest_local.scale.z).max(1e-6)
                    } else {
                        1.0
                    },
                );
                baked.upsert_keyframe(
                    b.id,
                    crate::character::Keyframe {
                        time_secs: t,
                        translation: trans_delta,
                        rotation: rot_delta,
                        scale: scale_delta,
                        interpolation: crate::character::KeyframeInterpolation::Linear,
                    },
                );
            }
            for ((node_id, target), &weight) in &sim.morph_weights {
                baked.upsert_morph_weight(*node_id, target, t, weight);
            }
            for (&node_id, &visible) in &sim.node_visibility {
                if step == 0 || last_vis.get(&node_id).copied() != Some(visible) {
                    baked.upsert_visibility_key(node_id, t, visible);
                    last_vis.insert(node_id, visible);
                }
            }
            for (&node_id, &ps_key) in &sim.node_parent_overrides {
                baked.upsert_parent_switch_key(
                    node_id,
                    super::anim::ParentSwitchKey {
                        time_secs: t,
                        ..ps_key
                    },
                );
            }
            for (&node_id, &nt_kf) in &sim.node_transform_overrides {
                baked.upsert_node_transform_key(
                    node_id,
                    super::nano::Keyframe {
                        time_secs: t,
                        ..nt_kf
                    },
                );
            }
        }
        Some(baked)
    }

    /// Samples in-between frames of `clip_index` at `fps` and adjusts the sub-skeleton's
    /// root bone Y translation keyframes so the character never penetrates or floats above `floor_y`.
    pub fn clamp_clip_to_floor(
        &self,
        clip_index: usize,
        bone_prefix: &str,
        floor_y: f32,
        fps: f32,
    ) -> Option<AnimationClip> {
        self.clamp_clip_to_floor_with_bounds(clip_index, bone_prefix, floor_y, fps, None)
    }

    /// Samples in-between frames of `clip_index` at `fps` and adjusts the sub-skeleton's
    /// root bone Y translation keyframes so the lowest skinned mesh vertex (or joint fallback)
    /// sits flush on `floor_y`.
    pub fn clamp_clip_to_floor_with_bounds(
        &self,
        clip_index: usize,
        bone_prefix: &str,
        floor_y: f32,
        fps: f32,
        bounds: Option<&super::skin::SkinnedBoundsCache>,
    ) -> Option<AnimationClip> {
        let opts = GroundingOptions::default();
        self.clamp_clip_to_surface_with(ClipGroundingRequest {
            clip_index,
            bone_prefix,
            fallback_floor_y: floor_y,
            fps,
            bounds,
            surface: None,
            options: &opts,
        })
    }

    /// Grounding v2 clip baker: samples in-between frames at `fps` and grounds onto multi-surface
    /// targets with overhang clearance, footprint sweep, optional foot IK, normal alignment, and pelvis tilt.
    pub fn clamp_clip_to_surface_with(
        &self,
        req: ClipGroundingRequest<'_>,
    ) -> Option<AnimationClip> {
        let ClipGroundingRequest {
            clip_index,
            bone_prefix,
            fallback_floor_y,
            fps,
            bounds,
            surface,
            options,
        } = req;
        if !fps.is_finite() || fps <= 0.0 || !fallback_floor_y.is_finite() {
            return None;
        }
        let mut clip = self.animations.get(clip_index)?.clone();
        let (root_id, _) = self.sub_skeleton_root_and_bones(bone_prefix)?;
        let duration = if clip.duration_secs.is_finite() {
            clip.duration_secs.clamp(0.05, 600.0)
        } else {
            1.0
        };
        let steps = ((duration * fps.clamp(1.0, 120.0)).round() as usize).clamp(1, 2048);

        let mut leg_ids: Vec<BoneId> = Vec::new();
        if (options.solve_foot_ik || options.align_foot_normal) && surface.is_some() {
            if !options.contact_chains.is_empty() {
                for ch in &options.contact_chains {
                    if options.solve_foot_ik {
                        leg_ids.push(ch.root);
                        leg_ids.push(ch.mid);
                    }
                    if options.align_foot_normal {
                        leg_ids.push(ch.end);
                    }
                }
            } else {
                let suffixes: &[&str] = match (options.solve_foot_ik, options.align_foot_normal) {
                    (true, true) => &[
                        "LeftThigh",
                        "LeftCalf",
                        "LeftFoot",
                        "RightThigh",
                        "RightCalf",
                        "RightFoot",
                    ],
                    (true, false) => &["LeftThigh", "LeftCalf", "RightThigh", "RightCalf"],
                    (false, true) => &["LeftFoot", "RightFoot"],
                    (false, false) => &[],
                };
                for suffix in suffixes {
                    let target_name = format!("{bone_prefix}{suffix}");
                    if let Some(b) = self.bones.iter().find(|b| b.name == target_name) {
                        leg_ids.push(b.id);
                    }
                }
            }
        }

        let mut record_ids = vec![root_id];
        for &bid in &leg_ids {
            if !record_ids.contains(&bid) {
                record_ids.push(bid);
            }
        }

        // Collect sorted deduplicated union of the uniform `fps` grid timestamps AND all
        // existing keyframe timestamps on `record_ids` channels so clamping never leaves stale
        // unclamped intermediate keys behind (e.g. clamping a 24fps clip at 12fps).
        let mut sample_times: Vec<f32> = Vec::with_capacity(steps + 1);
        for step in 0..=steps {
            let t = if step == steps {
                duration
            } else {
                (step as f32 / steps as f32) * duration
            };
            sample_times.push(t);
        }
        for &bid in &record_ids {
            if let Some(ch) = clip.channels.iter().find(|c| c.bone_id == bid) {
                for kf in &ch.keyframes {
                    if kf.time_secs.is_finite() {
                        sample_times.push(kf.time_secs.clamp(0.0, duration));
                    }
                }
            }
        }
        sample_times.sort_by(f32::total_cmp);
        let mut unique_times: Vec<f32> = Vec::with_capacity(sample_times.len());
        for t in sample_times {
            if unique_times
                .last()
                .is_none_or(|&prev| (t - prev).abs() > 1e-4)
            {
                unique_times.push(t);
            }
        }

        let mut sim = self.clone();
        sim.clip_layers.clear();
        sim.active_animation = clip_index;
        // Sample continuous poses while clamping so stepped quantization does not smear
        // contact offsets across frames; `clip.stepped_fps` is preserved on the output clip.
        if let Some(sim_clip) = sim.animations.get_mut(clip_index) {
            sim_clip.stepped_fps = None;
        }

        let mut rebuilt: std::collections::BTreeMap<BoneId, Vec<crate::character::Keyframe>> =
            std::collections::BTreeMap::new();
        for &bid in &record_ids {
            rebuilt.insert(bid, Vec::with_capacity(unique_times.len()));
        }

        for &t in &unique_times {
            sim.playback_time = t;
            sim.apply_active_animation();
            let _ = sim.clamp_sub_skeleton_to_surface_v2(
                bone_prefix,
                fallback_floor_y,
                bounds,
                surface,
                options,
            );
            for &bid in &record_ids {
                if let Some(bone) = sim.bones.iter().find(|b| b.id == bid) {
                    let rot_delta = bone.rest_local.rotation.inverse() * bone.pose_local.rotation;
                    let trans_delta = bone.pose_local.translation - bone.rest_local.translation;
                    let existing_interp = clip
                        .channels
                        .iter()
                        .find(|c| c.bone_id == bid)
                        .and_then(|c| c.keyframes.iter().find(|k| (k.time_secs - t).abs() <= 1e-3))
                        .map(|k| k.interpolation)
                        .unwrap_or(crate::character::KeyframeInterpolation::Linear);
                    let scale_delta = Vec3::new(
                        if bone.rest_local.scale.x.abs() > 1e-6 {
                            bone.pose_local.scale.x / bone.rest_local.scale.x
                        } else {
                            1.0
                        },
                        if bone.rest_local.scale.y.abs() > 1e-6 {
                            bone.pose_local.scale.y / bone.rest_local.scale.y
                        } else {
                            1.0
                        },
                        if bone.rest_local.scale.z.abs() > 1e-6 {
                            bone.pose_local.scale.z / bone.rest_local.scale.z
                        } else {
                            1.0
                        },
                    );
                    if let Some(list) = rebuilt.get_mut(&bid) {
                        list.push(crate::character::Keyframe {
                            time_secs: t,
                            translation: trans_delta,
                            rotation: rot_delta,
                            scale: scale_delta,
                            interpolation: existing_interp,
                        });
                    }
                }
            }
        }

        for (bid, keyframes) in rebuilt {
            if keyframes.is_empty() {
                continue;
            }
            if let Some(ch) = clip.channels.iter_mut().find(|c| c.bone_id == bid) {
                ch.keyframes = keyframes;
            } else {
                clip.channels.push(crate::character::BoneChannel {
                    bone_id: bid,
                    keyframes,
                });
            }
        }
        Some(clip)
    }

    /// Picks the closest bone joint within `pick_radius` of a world-space ray.
    pub fn pick_bone(&self, ray_origin: Vec3, ray_dir: Vec3, pick_radius: f32) -> Option<BoneId> {
        let dir = ray_dir.normalize_or_zero();
        if dir.length_squared() < 1e-6 {
            return None;
        }
        let mats = self.world_pose_matrices();
        let mut best: Option<(BoneId, f32)> = None;
        for (id, mat) in mats {
            let joint = mat.transform_point3(Vec3::ZERO);
            let to_joint = joint - ray_origin;
            let proj = to_joint.dot(dir);
            if proj <= 0.0 {
                continue;
            }
            let closest_pt = ray_origin + dir * proj;
            let dist = (joint - closest_pt).length();
            if dist <= pick_radius && best.is_none_or(|(_, best_d)| dist < best_d) {
                best = Some((id, dist));
            }
        }
        best.map(|(id, _)| id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_bone_selects_head_joint_along_ray() {
        let rig = CharacterRig::biped_template();
        // Head is at y = 0.8 + 0.3 + 0.45 = 1.55
        let hit = rig.pick_bone(Vec3::new(0.0, 1.55, 3.0), Vec3::new(0.0, 0.0, -1.0), 0.15);
        assert_eq!(hit, Some(BoneId(2)));
    }

    #[test]
    fn apply_active_animation_samples_morph_weights() {
        let mut rig = CharacterRig::biped_template();
        let node = NodeId(3);
        rig.animations[0].upsert_morph_weight(node, "Smile", 0.0, 0.0);
        rig.animations[0].upsert_morph_weight(node, "Smile", 2.0, 1.0);
        rig.playback_time = 0.5;
        rig.apply_active_animation();
        let w = rig.morph_weights.get(&(node, "Smile".to_string())).copied();
        assert!((w.unwrap_or(-1.0) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn sample_clip_pose_matches_rest_and_keyframes() {
        let rig = CharacterRig::biped_template();
        // Idle (clip 0) has Torso translation keys [0, .03, 0]; LeftArm is static.
        let at_half = rig.sample_clip_pose(0, 0.5).unwrap();
        assert_eq!(at_half.len(), rig.bones.len());
        let torso = at_half.iter().find(|s| s.bone_id == BoneId(1)).unwrap();
        // Rest torso world pos is (0, 1.1, 0); +0.015 breathing offset at t=0.5.
        assert!((torso.world_position.y - 1.115).abs() < 1e-4);
        assert!(torso.local_rotation.angle_between(Quat::IDENTITY) < 1e-6);
        // Unknown clip returns None.
        assert!(rig.sample_clip_pose(99, 0.0).is_none());
        // Empty rig samples fine (zero bones).
        let empty = CharacterRig::default();
        assert_eq!(empty.sample_clip_pose(0, 0.0), None);
    }

    #[test]
    fn grounding_v2_under_bridge_overhang_hits_lower_floor_not_bridge() {
        let mut scene = crate::scene::SceneState::new();
        let mat = crate::palette::PaletteIndex::new(3).unwrap();
        // Lower floor at y = 0.0
        let floor_id = scene.allocate_node_id();
        scene.nodes.insert(
            floor_id,
            crate::scene::SceneNode {
                id: floor_id,
                name: "Floor".into(),
                kind: crate::scene::NodeKind::PolyMesh,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        scene.lowpoly_meshes.insert(
            floor_id,
            std::sync::Arc::new(crate::mesh::ops::create_primitive(
                crate::mesh::PrimitiveKind::Plane,
                6.0,
                mat,
            )),
        );
        // Overhead bridge deck at y = 3.0
        let bridge_id = scene.allocate_node_id();
        scene.nodes.insert(
            bridge_id,
            crate::scene::SceneNode {
                id: bridge_id,
                name: "Bridge".into(),
                kind: crate::scene::NodeKind::PolyMesh,
                visible: true,
                parent: None,
                transform: Transform {
                    translation: Vec3::new(0.0, 3.0, 0.0),
                    ..Transform::default()
                },
            },
        );
        scene.lowpoly_meshes.insert(
            bridge_id,
            std::sync::Arc::new(crate::mesh::ops::create_primitive(
                crate::mesh::PrimitiveKind::Plane,
                6.0,
                mat,
            )),
        );

        let surf = SurfaceTarget::from_scene_nodes(&scene, &[floor_id, bridge_id]).unwrap();
        // Character stands at y = 0.2 under the y = 3.0 bridge: local ray starts at 0.2 + 1.0 = 1.2 -> hits y = 0.0!
        let hit = surf.sample_surface_hit(0.0, 0.0, 1.2).unwrap();
        assert!(
            hit.y.abs() < 1e-3,
            "expected lower floor at y=0.0 under overhang, got {}",
            hit.y
        );
        // Character standing ON the bridge at y = 3.2: local ray starts at 4.2 -> hits y = 3.0!
        let top_hit = surf.sample_surface_hit(0.0, 0.0, 4.2).unwrap();
        assert!(
            (top_hit.y - 3.0).abs() < 1e-3,
            "expected bridge deck at y=3.0, got {}",
            top_hit.y
        );
    }

    #[test]
    fn grounding_v2_supports_voxel_surface_and_foot_normal_alignment() {
        let mut scene = crate::scene::SceneState::new();
        let mat = crate::palette::PaletteIndex::new(4).unwrap();
        // Voxel platform with voxels at y = 0..=4 (top at y = 0.5m at unit_scale 0.1).
        let vox_id = scene.allocate_node_id();
        scene.nodes.insert(
            vox_id,
            crate::scene::SceneNode {
                id: vox_id,
                name: "VoxelBlock".into(),
                kind: crate::scene::NodeKind::VoxelVolume,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        let mut vol = crate::voxel::VoxelVolume::new();
        for x in -4..=4 {
            for z in -4..=4 {
                vol.set(crate::voxel::VoxelCoord::new(x, 4, z), Some(mat));
            }
        }
        scene.voxel_volumes.insert(vox_id, vol);

        let surf = SurfaceTarget::from_scene_nodes(&scene, &[vox_id]).unwrap();
        let hit = surf.sample_surface_hit(0.0, 0.0, 1.5).unwrap();
        assert!(
            (hit.y - 0.5).abs() < 1e-3,
            "expected voxel top at y=0.5m, got {}",
            hit.y
        );
        assert!(hit.normal.y > 0.99);
    }

    #[test]
    fn clip_layer_additive_vs_override_and_weight_blending() {
        let mut rig = CharacterRig::biped_template();
        let mut base = AnimationClip::new_empty("Base", 1.0);
        base.upsert_keyframe(
            BoneId(1),
            super::super::nano::Keyframe::rotation_only(0.0, Quat::from_rotation_x(0.4)),
        );
        let mut overlay = AnimationClip::new_empty("Overlay", 1.0);
        overlay.upsert_keyframe(
            BoneId(1),
            super::super::nano::Keyframe::rotation_only(0.0, Quat::from_rotation_y(0.6)),
        );
        rig.animations = vec![base, overlay];
        rig.active_animation = 0;
        rig.playback_time = 0.0;

        // Additive layer at weight 0.5 composes +0.3 rad Y rotation onto base +0.4 rad X rotation.
        rig.clip_layers = vec![ClipLayer {
            clip_index: 1,
            bone_prefix: String::new(),
            time_offset: 0.0,
            blend_mode: ClipLayerBlendMode::Additive,
            weight: 0.5,
        }];
        rig.apply_active_animation();
        let got_add = rig.bone(BoneId(1)).unwrap().pose_local.rotation;
        let want_add = (Quat::from_rotation_x(0.4) * Quat::from_rotation_y(0.3)).normalize();
        assert!(
            got_add.angle_between(want_add) < 1e-4,
            "additive layer mismatch: got={got_add:?}, want={want_add:?}"
        );

        // Override layer at weight 1.0 replaces base pose with overlay pose.
        rig.clip_layers[0].blend_mode = ClipLayerBlendMode::Override;
        rig.clip_layers[0].weight = 1.0;
        rig.apply_active_animation();
        let got_ov = rig.bone(BoneId(1)).unwrap().pose_local.rotation;
        let want_ov = Quat::from_rotation_y(0.6);
        assert!(
            got_ov.angle_between(want_ov) < 1e-4,
            "override layer mismatch: got={got_ov:?}, want={want_ov:?}"
        );
    }

    #[test]
    fn rig_audit_regressions_playback_time_layers_bake_and_sanitize() {
        // normalized_playback_time preserves exact duration, wraps > duration, guards NaN
        assert!((CharacterRig::normalized_playback_time(2.0, 2.0) - 2.0).abs() < 1e-5);
        assert!((CharacterRig::normalized_playback_time(2.5, 2.0) - 0.5).abs() < 1e-5);
        assert_eq!(CharacterRig::normalized_playback_time(f32::NAN, 2.0), 0.0);

        // Override layer preserves unkeyed bones from active base clip; bake honors active duration + preserves events
        let mut rig = CharacterRig::biped_template();
        let mut base = AnimationClip::new_empty("BaseLong", 3.0);
        base.upsert_keyframe(
            BoneId(1),
            super::super::nano::Keyframe::rotation_only(0.0, Quat::from_rotation_x(0.5)),
        );
        base.upsert_keyframe(
            BoneId(2),
            super::super::nano::Keyframe::rotation_only(0.0, Quat::from_rotation_z(0.7)),
        );
        base.events
            .push(super::super::constraints::AnimationEventKey {
                time_secs: 1.5,
                name: "Beat".into(),
                payload: String::new(),
            });
        let mut overlay = AnimationClip::new_empty("ShortOverlay", 1.0);
        overlay.upsert_keyframe(
            BoneId(1),
            super::super::nano::Keyframe::rotation_only(0.0, Quat::from_rotation_y(0.4)),
        );
        rig.animations = vec![base, overlay];
        rig.active_animation = 0;
        rig.clip_layers = vec![ClipLayer {
            clip_index: 1,
            bone_prefix: String::new(),
            time_offset: 0.0,
            blend_mode: ClipLayerBlendMode::Override,
            weight: 1.0,
        }];
        rig.playback_time = 0.0;
        rig.apply_active_animation();
        // BoneId(2) has no channel in ShortOverlay -> keeps base 0.7 rad Z rotation!
        assert!(
            rig.bone(BoneId(2))
                .unwrap()
                .pose_local
                .rotation
                .angle_between(Quat::from_rotation_z(0.7))
                < 1e-4
        );
        let baked = rig
            .bake_clip_layers_with_bounds("Combined".into(), 10.0, None, None, None)
            .unwrap();
        assert!((baked.duration_secs - 3.0).abs() < 1e-5);
        assert_eq!(baked.events.len(), 1);
        assert!(rig
            .bake_clip_layers_with_bounds("BadFps".into(), f32::NAN, None, None, None)
            .is_none());

        // validate_and_sanitize rejects self-referencing CopyTransform & resets playing when 0 clips
        let mut bad_rig = CharacterRig::biped_template();
        bad_rig.animations.clear();
        bad_rig.playing = true;
        bad_rig.validate_and_sanitize().unwrap();
        assert!(!bad_rig.playing);
        bad_rig
            .constraints
            .push(super::super::constraints::BoneConstraint::CopyTransform {
                name: "SelfCopy".into(),
                bone_id: BoneId(0),
                source_bone_id: BoneId(0),
                influence: 1.0,
                copy_rotation: true,
                copy_position: true,
                copy_scale: true,
                world_space: false,
            });
        assert!(bad_rig.validate_and_sanitize().is_err());
    }
}
