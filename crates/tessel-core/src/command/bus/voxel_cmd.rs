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

pub(super) fn apply(cmd: &Command, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
    let delta = match cmd {
        Command::CreateVoxelVolume { name } => {
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::VoxelVolume,
                None,
                Transform::default(),
            )?;
            scene.voxel_volumes.insert(id, VoxelVolume::new());
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::ImportVoxelVolume { name, volume } => {
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::VoxelVolume,
                None,
                Transform::default(),
            )?;
            scene.voxel_volumes.insert(id, (**volume).clone());
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::SetVoxels { node_id, edits } => {
            let volume = scene
                .voxel_volumes
                .get_mut(node_id)
                .ok_or(CoreError::VoxelVolumeNotFound(*node_id))?;
            let mut previous_voxels = Vec::with_capacity(edits.len());
            for edit in edits {
                let prev = volume.set(edit.coord, edit.color);
                previous_voxels.push(VoxelEdit {
                    coord: edit.coord,
                    color: prev,
                });
            }
            if let Some(fb) = scene.voxel_flipbooks.get_mut(node_id) {
                if let Some(active_frame) = fb.frames.get_mut(fb.active_frame) {
                    for edit in edits {
                        active_frame.volume.set(edit.coord, edit.color);
                    }
                }
            }
            UndoDelta::RestoreVoxels {
                node_id: *node_id,
                previous_voxels,
            }
        }
        Command::FillVoxelBox {
            node_id,
            min,
            max,
            color,
            hollow,
        } => {
            let edits = voxel_ops::box_fill_edits(*min, *max, *color, *hollow);
            let volume = scene
                .voxel_volumes
                .get_mut(node_id)
                .ok_or(CoreError::VoxelVolumeNotFound(*node_id))?;
            let mut previous_voxels = Vec::with_capacity(edits.len());
            for edit in &edits {
                let prev = volume.set(edit.coord, edit.color);
                previous_voxels.push(VoxelEdit {
                    coord: edit.coord,
                    color: prev,
                });
            }
            if let Some(fb) = scene.voxel_flipbooks.get_mut(node_id) {
                if let Some(active_frame) = fb.frames.get_mut(fb.active_frame) {
                    for edit in &edits {
                        active_frame.volume.set(edit.coord, edit.color);
                    }
                }
            }
            UndoDelta::RestoreVoxels {
                node_id: *node_id,
                previous_voxels,
            }
        }
        Command::ConvertPixelToVoxel {
            pixel_node_id,
            depth,
            name,
        } => {
            let canvas = scene
                .pixel_canvases
                .get(pixel_node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*pixel_node_id))?;
            if canvas.width > voxel_ops::MAX_PIXEL_TO_VOXEL_DIM
                || canvas.height > voxel_ops::MAX_PIXEL_TO_VOXEL_DIM
            {
                return Err(CoreError::OutOfBounds);
            }
            let vol = voxel_ops::pixel_to_voxel_volume(canvas, *depth);
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::VoxelVolume,
                None,
                Transform::default(),
            )?;
            scene.voxel_volumes.insert(id, vol);
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::ConvertVoxelToLowPoly {
            voxel_node_id,
            name,
            remesh,
        } => {
            let vol = scene
                .voxel_volumes
                .get(voxel_node_id)
                .ok_or(CoreError::VoxelVolumeNotFound(*voxel_node_id))?;
            let mesh = mesh_ops::voxel_to_lowpoly_with_params(vol, scene.unit_scale, remesh)?;
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::LowPolyMesh,
                None,
                Transform::default(),
            )?;
            scene.lowpoly_meshes.insert(id, Arc::new(mesh));
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::SplitVoxelVolumeByRig {
            node_id,
            regions,
            hide_source,
        } => {
            let source_node = scene
                .nodes
                .get(node_id)
                .ok_or(CoreError::NodeNotFound(*node_id))?
                .clone();
            let source_vol = scene
                .voxel_volumes
                .get(node_id)
                .ok_or(CoreError::VoxelVolumeNotFound(*node_id))?
                .clone();
            let rig_snapshot = scene
                .character_rig
                .as_ref()
                .ok_or(CoreError::CharacterRigNotFound)?
                .clone();
            let world_mat = scene.node_rest_world_matrix(*node_id);
            let parts = voxel_ops::split_voxel_volume_by_rig(
                &source_vol,
                scene.unit_scale,
                world_mat,
                &rig_snapshot,
                regions,
            )?;
            if parts.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            let previous_selection = scene.selected_node;
            let previous_source_visible = source_node.visible;
            let previous_bindings = rig_snapshot.bindings.clone();
            let previous_render_ref_members =
                scene.group_path_for_node(*node_id).cloned().and_then(|gp| {
                    scene
                        .render_refs
                        .get(&gp)
                        .map(|entry| (gp, entry.member_node_ids.clone()))
                });
            let mut created_nodes = Vec::with_capacity(parts.len());

            for part in parts {
                let raw_name = format!("{}_{}", source_node.name, part.bone_name);
                let part_name: String = raw_name
                    .chars()
                    .take(crate::scene::MAX_NODE_NAME_LEN)
                    .collect();
                let (part_id, _) = insert_validated_scene_node(
                    scene,
                    &part_name,
                    NodeKind::VoxelVolume,
                    source_node.parent,
                    source_node.transform,
                )?;
                scene.voxel_volumes.insert(part_id, part.volume);
                if let Some(rig) = scene.character_rig.as_mut() {
                    rig.bindings.retain(|b| b.node_id != part_id);
                    rig.bindings.push(SkinBinding {
                        node_id: part_id,
                        bone_id: part.bone_id,
                    });
                }
                created_nodes.push(part_id);
            }

            if *hide_source {
                if let Some(src) = scene.nodes.get_mut(node_id) {
                    src.visible = false;
                }
            }
            if let Some((ref gp, _)) = previous_render_ref_members {
                if let Some(entry) = scene.render_refs.get_mut(gp) {
                    for &cid in &created_nodes {
                        entry.member_node_ids.insert(cid);
                    }
                    entry.dirty = true;
                }
                let _ = scene.recompute_render_ref_bounds(gp);
            }
            if let Some(&first_created) = created_nodes.first() {
                scene.selected_node = Some(first_created);
            }
            UndoDelta::RevertSplitVoxelByRig {
                source_node_id: *node_id,
                previous_source_visible,
                created_nodes,
                previous_selection,
                previous_bindings,
                previous_render_ref_members,
            }
        }
        Command::AddVoxelFlipbookFrame {
            node_id,
            name,
            duplicate_current,
        } => {
            let current_vol = scene
                .voxel_volumes
                .get(node_id)
                .ok_or(CoreError::VoxelVolumeNotFound(*node_id))?
                .clone();
            let previous_flipbook = scene.voxel_flipbooks.get(node_id).cloned().map(Box::new);
            let mut fb = scene
                .voxel_flipbooks
                .get(node_id)
                .cloned()
                .unwrap_or_else(|| {
                    crate::voxel::VoxelFlipbook::from_initial_volume("Frame 1", current_vol.clone())
                });
            if fb.frames.len() >= crate::voxel::MAX_VOXEL_FLIPBOOK_FRAMES {
                return Err(CoreError::OutOfBounds);
            }
            if let Some(cur_frame) = fb.frames.get_mut(fb.active_frame) {
                cur_frame.volume = current_vol.clone();
            }
            let frame_label = match name {
                Some(raw) => crate::scene::validate_node_name(raw)?,
                None => format!("Frame {}", fb.frames.len() + 1),
            };
            let next_vol = if *duplicate_current {
                current_vol.clone()
            } else {
                VoxelVolume::new()
            };
            fb.frames.push(crate::voxel::VoxelFlipbookFrame::new(
                frame_label,
                next_vol.clone(),
            ));
            fb.active_frame = fb.frames.len() - 1;
            fb.playing = false;
            fb.playback_accum_secs = 0.0;
            scene.voxel_volumes.insert(*node_id, next_vol);
            scene.voxel_flipbooks.insert(*node_id, fb);
            UndoDelta::RestoreVoxelFlipbook {
                node_id: *node_id,
                previous_volume: Arc::new(current_vol),
                previous_flipbook,
            }
        }
        Command::RemoveVoxelFlipbookFrame {
            node_id,
            frame_index,
        } => {
            let current_vol = scene
                .voxel_volumes
                .get(node_id)
                .ok_or(CoreError::VoxelVolumeNotFound(*node_id))?
                .clone();
            let existing = scene
                .voxel_flipbooks
                .get(node_id)
                .ok_or(CoreError::OutOfBounds)?
                .clone();
            if existing.frames.len() <= 1 || *frame_index >= existing.frames.len() {
                return Err(CoreError::OutOfBounds);
            }
            let previous_flipbook = Some(Box::new(existing.clone()));
            let mut fb = existing;
            if let Some(cur_frame) = fb.frames.get_mut(fb.active_frame) {
                cur_frame.volume = current_vol.clone();
            }
            fb.frames.remove(*frame_index);
            if fb.active_frame >= fb.frames.len() {
                fb.active_frame = fb.frames.len() - 1;
            } else if *frame_index < fb.active_frame {
                fb.active_frame = fb.active_frame.saturating_sub(1);
            }
            fb.playing = false;
            fb.playback_accum_secs = 0.0;
            let active_vol = fb.frames[fb.active_frame].volume.clone();
            scene.voxel_volumes.insert(*node_id, active_vol);
            scene.voxel_flipbooks.insert(*node_id, fb);
            UndoDelta::RestoreVoxelFlipbook {
                node_id: *node_id,
                previous_volume: Arc::new(current_vol),
                previous_flipbook,
            }
        }
        Command::SetVoxelFlipbookFrame {
            node_id,
            frame_index,
        } => {
            let current_vol = scene
                .voxel_volumes
                .get(node_id)
                .ok_or(CoreError::VoxelVolumeNotFound(*node_id))?
                .clone();
            let existing = scene
                .voxel_flipbooks
                .get(node_id)
                .ok_or(CoreError::OutOfBounds)?
                .clone();
            if *frame_index >= existing.frames.len() {
                return Err(CoreError::OutOfBounds);
            }
            let previous_flipbook = Some(Box::new(existing.clone()));
            let mut fb = existing;
            if let Some(cur_frame) = fb.frames.get_mut(fb.active_frame) {
                cur_frame.volume = current_vol.clone();
            }
            fb.active_frame = *frame_index;
            fb.playback_accum_secs = 0.0;
            let next_vol = fb.frames[fb.active_frame].volume.clone();
            scene.voxel_volumes.insert(*node_id, next_vol);
            scene.voxel_flipbooks.insert(*node_id, fb);
            UndoDelta::RestoreVoxelFlipbook {
                node_id: *node_id,
                previous_volume: Arc::new(current_vol),
                previous_flipbook,
            }
        }
        Command::SetVoxelFlipbookFps {
            node_id,
            fps,
            looping,
        } => {
            if !fps.is_finite()
                || !(crate::voxel::MIN_VOXEL_FLIPBOOK_FPS..=crate::voxel::MAX_VOXEL_FLIPBOOK_FPS)
                    .contains(fps)
            {
                return Err(CoreError::OutOfBounds);
            }
            let current_vol = scene
                .voxel_volumes
                .get(node_id)
                .ok_or(CoreError::VoxelVolumeNotFound(*node_id))?
                .clone();
            let previous_flipbook = scene.voxel_flipbooks.get(node_id).cloned().map(Box::new);
            let mut fb = scene
                .voxel_flipbooks
                .get(node_id)
                .cloned()
                .unwrap_or_else(|| {
                    crate::voxel::VoxelFlipbook::from_initial_volume("Frame 1", current_vol.clone())
                });
            fb.fps = *fps;
            fb.looping = *looping;
            scene.voxel_flipbooks.insert(*node_id, fb);
            UndoDelta::RestoreVoxelFlipbook {
                node_id: *node_id,
                previous_volume: Arc::new(current_vol),
                previous_flipbook,
            }
        }
        _ => return Err(CoreError::OutOfBounds),
    };
    super::bump_generation_counters_for_delta(&delta, scene);
    scene.mark_command_revision();
    Ok(delta)
}
