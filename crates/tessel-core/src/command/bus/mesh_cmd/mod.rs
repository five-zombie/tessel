#![allow(unused_imports, unused_variables)]
use std::sync::Arc;

use glam::Quat;
use serde::{Deserialize, Serialize};

use crate::character::{
    AnimationClip, Bone, BoneId, CharacterRig, ClipLayer, Keyframe, SkinBinding,
};
use crate::error::CoreError;
use crate::mesh::{
    ops as mesh_ops, FaceId, LowPolyMesh, MeshMaterial, MeshPaintLayer, MeshTexture, PrimitiveKind,
    UvProjection, DEFAULT_MESH_TEX_SIZE,
};
use crate::palette::{PaletteEntry, PaletteIndex, Rgba8};
use crate::pixel::{FrameIndex, LayerId, PixelCanvas, PixelEdit, PixelFrame, PixelLayer};
use crate::scene::{AppMode, NodeId, NodeKind, SceneNode, SceneState, Transform};
use crate::voxel::{ops as voxel_ops, VoxelCoord, VoxelEdit, VoxelVolume};

use super::{insert_validated_scene_node, Command, UndoDelta};

pub(super) fn owning_poly_tier(
    scene: &SceneState,
    node_id: NodeId,
) -> Option<(String, crate::scene::GroupTypeFile)> {
    let entry = scene
        .group_path_for_node(node_id)
        .and_then(|gp| scene.render_refs.get(gp))
        .or_else(|| {
            scene
                .render_refs
                .get(&crate::scene::GroupPath::single_asset_root())
        })?;
    if entry.type_file.is_poly() {
        Some((entry.group_path.to_string(), entry.type_file))
    } else {
        None
    }
}

pub(super) fn ensure_node_allows_morph_targets(
    scene: &SceneState,
    node_id: NodeId,
) -> Result<(), CoreError> {
    if let Some((group_path, tier)) = owning_poly_tier(scene, node_id) {
        if !tier.allows_morph_targets() {
            return Err(CoreError::GroupTypeMismatch {
                group_path,
                expected: tier.to_string(),
                kind: NodeKind::LowPolyMesh,
            });
        }
    }
    Ok(())
}

pub(super) fn ensure_mesh_within_poly_tier(
    tier: crate::scene::GroupTypeFile,
    group_path: &str,
    operation: &str,
    mesh: &LowPolyMesh,
) -> Result<(), CoreError> {
    let limit = tier.max_triangles_per_mesh();
    if limit == 0 {
        return Ok(());
    }
    let tri_count = mesh.triangle_count();
    if tri_count > limit {
        return Err(CoreError::PolycountGuardExceeded {
            operation: operation.to_string(),
            estimated: tri_count as u64,
            limit: limit as u64,
            reason: format!(
                "result has {} triangles, exceeding '{}' group '{}' limit of {} triangles",
                tri_count,
                tier.as_str(),
                group_path,
                limit
            ),
        });
    }
    Ok(())
}

pub(super) fn ensure_node_mesh_within_poly_tier(
    scene: &SceneState,
    node_id: NodeId,
    operation: &str,
    mesh: &LowPolyMesh,
) -> Result<(), CoreError> {
    if let Some((group_path, tier)) = owning_poly_tier(scene, node_id) {
        ensure_mesh_within_poly_tier(tier, &group_path, operation, mesh)?;
    }
    Ok(())
}

mod create_io;
mod material_uv_paint;
mod modifiers_csg;
mod topology_edit;
mod weights_morph;

pub(super) fn finalize(delta: UndoDelta, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
    super::bump_mesh_versions_for_delta(&delta, scene);
    super::bump_generation_counters_for_delta(&delta, scene);
    scene.mark_command_revision();
    Ok(delta)
}

pub(super) fn apply(cmd: &Command, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
    if let Some(delta) = create_io::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    if let Some(delta) = topology_edit::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    if let Some(delta) = weights_morph::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    if let Some(delta) = material_uv_paint::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    if let Some(delta) = modifiers_csg::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    Err(CoreError::OutOfBounds)
}
