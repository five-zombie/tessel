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

use super::{insert_validated_scene_node, Command, UndoDelta};

mod clips;
mod lighting_env;
mod nodes;
mod palette_prefab;
mod studio;

fn finalize(delta: UndoDelta, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
    super::bump_generation_counters_for_delta(&delta, scene);
    scene.mark_command_revision();
    Ok(delta)
}

pub(super) fn apply(cmd: &Command, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
    if let Some(delta) = nodes::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    if let Some(delta) = lighting_env::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    if let Some(delta) = palette_prefab::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    if let Some(delta) = studio::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    if let Some(delta) = clips::try_apply(cmd, scene)? {
        return finalize(delta, scene);
    }
    Err(CoreError::OutOfBounds)
}

pub(super) fn validate_transform_finite(t: &Transform) -> Result<(), CoreError> {
    if !t.translation.is_finite() || !t.rotation.is_finite() || !t.scale.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    Ok(())
}

pub(super) fn validate_parent_depth(
    scene: &SceneState,
    parent_id: NodeId,
    forbidden_ancestor: Option<NodeId>,
) -> Result<usize, CoreError> {
    let mut curr = Some(parent_id);
    let mut hops = 0usize;
    while let Some(anc) = curr {
        if let Some(forbidden) = forbidden_ancestor {
            if forbidden == anc {
                return Err(CoreError::HierarchyCycle {
                    node_id: forbidden,
                    parent_id,
                    reason: format!(
                        "node {:?} is a descendant of node {:?}",
                        parent_id, forbidden
                    ),
                });
            }
        }
        if hops + 1 >= crate::scene::MAX_NODE_HIERARCHY_DEPTH {
            return Err(CoreError::OutOfBounds);
        }
        curr = scene.nodes.get(&anc).and_then(|n| n.parent);
        hops += 1;
    }
    Ok(hops)
}

/// Builds the canonical [`Command::Transaction`] to initialize a standalone `.tessel` project (`PT1`).
///
/// Validates `type_file` (or resolves [`crate::scene::default_type_file_for_mode`]) against `mode`
/// and registers the root `group-scene` [`RenderRefEntry`] so `standalone_asset_type_file_lock` is
/// active immediately.
pub fn build_standalone_project_init_command(
    mode: crate::scene::AppMode,
    type_file: Option<crate::scene::GroupTypeFile>,
) -> Result<Command, CoreError> {
    let resolved = type_file.unwrap_or_else(|| crate::scene::default_type_file_for_mode(mode));
    crate::scene::validate_type_file_for_mode(mode, resolved)?;
    Ok(Command::Transaction(vec![
        Command::SetMode(mode),
        Command::SetStudioWorkspace(false),
        Command::UpsertRenderRef(crate::scene::RenderRefEntry::new(
            crate::scene::GroupPath::single_asset_root(),
            resolved,
        )),
    ]))
}

/// Builds the canonical [`Command::Transaction`] to initialize a modular `.tesselstudio` workspace (`PT1`).
pub fn build_studio_project_init_command(mode: crate::scene::AppMode) -> Command {
    Command::Transaction(vec![
        Command::SetMode(mode),
        Command::SetStudioWorkspace(true),
        Command::SetStudioRenderConfig(crate::scene::StudioRenderConfig::studio_default()),
    ])
}

/// Builds the [`Command`] sequence to create a `MainGroup` (and optional `ChildGroup`) in
/// `.tesselstudio` with an explicit `type_file` (`PT1`).
pub fn build_studio_group_init_commands(
    main_group_name: &str,
    child_group_name: Option<&str>,
    type_file: crate::scene::GroupTypeFile,
) -> Result<Vec<Command>, CoreError> {
    let main_gp = crate::scene::GroupPath::studio_group(main_group_name)?;
    let mut cmds = vec![Command::CreateStudioGroup {
        group_path: main_gp.clone(),
        name: main_group_name.to_string(),
        type_file,
        transform: Transform::default(),
    }];
    if let Some(child_name) = child_group_name {
        let child_gp = main_gp.join(child_name)?;
        cmds.push(Command::CreateStudioGroup {
            group_path: child_gp,
            name: child_name.to_string(),
            type_file,
            transform: Transform::default(),
        });
    }
    Ok(cmds)
}
