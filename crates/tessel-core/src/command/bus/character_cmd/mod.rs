#![allow(unused_imports, unused_variables)]
use std::sync::Arc;

use glam::Quat;
use serde::{Deserialize, Serialize};

use crate::character::{
    AnimationClip, Bone, BoneId, CharacterRig, ClipLayer, Keyframe, SkinBinding,
};
use crate::error::CoreError;
use crate::mesh::{
    ops as mesh_ops, FaceId, MeshMaterial, MeshPaintLayer, MeshTexture, PolyMesh, PrimitiveKind,
    UvProjection, DEFAULT_MESH_TEX_SIZE,
};
use crate::palette::{PaletteEntry, PaletteIndex, Rgba8};
use crate::pixel::{FrameIndex, LayerId, PixelCanvas, PixelEdit, PixelFrame, PixelLayer};
use crate::scene::{AppMode, NodeId, NodeKind, SceneNode, SceneState, Transform};
use crate::voxel::{ops as voxel_ops, VoxelCoord, VoxelEdit, VoxelVolume};

use super::{insert_validated_scene_node, Command, PropertyPatch, UndoDelta};

/// Replaces the scene's character rig with a template while preserving existing scoping/unrigged
/// exclusions (or applying default `.tesselstudio` ChildGroup & `static_trimesh` scoping on fresh rigs)
/// and clearing any stale bone selection (recording it for undo).
pub(super) fn apply_rig_template(scene: &mut SceneState, mut next: CharacterRig) -> UndoDelta {
    if let Some(existing) = scene.character_rig.as_ref() {
        next.unrigged_nodes = existing.unrigged_nodes.clone();
        next.smooth_skinned_voxel_nodes = existing.smooth_skinned_voxel_nodes.clone();
        next.skin_scope = existing.skin_scope.clone();
        // Always ensure any `static_trimesh` meshes remain excluded from auto-skinning.
        for &nid in scene.lowpoly_meshes.keys() {
            if scene.render_ref_for_node(nid).is_some_and(|e| {
                e.collision_profile == crate::scene::CollisionProfile::StaticTrimesh
            }) {
                next.unrigged_nodes.insert(nid);
                if let Some(scope) = next.skin_scope.as_mut() {
                    scope.explicit_skinned_nodes.remove(&nid);
                }
            }
        }
    } else {
        next.configure_scene_auto_skin_scope(scene, None, None, true, false);
    }
    let prev_selected_bone = scene.selected_bone.take();
    let prev = scene.character_rig.replace(next);
    if prev_selected_bone.is_some() {
        UndoDelta::Transaction(vec![
            UndoDelta::RestoreCharacterRig(prev),
            UndoDelta::RestoreSelectedBone(prev_selected_bone),
        ])
    } else {
        UndoDelta::RestoreCharacterRig(prev)
    }
}

pub(super) fn validate_keyframe_fields(keyframe: &Keyframe) -> Result<Keyframe, CoreError> {
    if !keyframe.time_secs.is_finite()
        || keyframe.time_secs < 0.0
        || keyframe.time_secs > 600.0
        || !keyframe.translation.is_finite()
        || !keyframe.rotation.is_finite()
        || keyframe.rotation.length_squared() <= 1e-8
        || !keyframe.scale.is_finite()
        || keyframe.scale.x <= 1e-6
        || keyframe.scale.y <= 1e-6
        || keyframe.scale.z <= 1e-6
    {
        return Err(CoreError::OutOfBounds);
    }
    if let crate::character::KeyframeInterpolation::CubicBezier { p1x, p1y, p2x, p2y } =
        keyframe.interpolation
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
            return Err(CoreError::OutOfBounds);
        }
    }
    let mut normalized = *keyframe;
    normalized.rotation = crate::character::safe_quat_normalize(normalized.rotation);
    Ok(normalized)
}

mod bones_rig;
mod clips_keys;
mod ik_physics;

pub(super) fn finalize(delta: UndoDelta, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
    super::bump_mesh_versions_for_delta(&delta, scene);
    super::bump_generation_counters_for_delta(&delta, scene);
    scene.mark_command_revision();
    Ok(delta)
}

pub(super) fn apply(cmd: &Command, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
    if let Some(delta) = bones_rig::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    if let Some(delta) = ik_physics::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    if let Some(delta) = clips_keys::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    Err(CoreError::OutOfBounds)
}
