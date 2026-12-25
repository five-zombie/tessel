#![allow(unused_imports)]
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

use super::UndoDelta;

fn remove_node_data(scene: &mut SceneState, id: NodeId) {
    scene.nodes.remove(&id);
    scene.locked_nodes.remove(&id);
    scene.pixel_canvases.remove(&id);
    scene.voxel_volumes.remove(&id);
    scene.voxel_flipbooks.remove(&id);
    scene.lowpoly_meshes.remove(&id);
    scene.node_extras.remove(&id);
    scene.collision_hulls.remove(&id);
    scene.mesh_instances.remove(&id);
    scene.mesh_instance_tints.remove(&id);
    scene.node_material_overrides.remove(&id);
    scene.scene_lights.remove(&id);
    scene.decals.remove(&id);
    for entry in scene.render_refs.values_mut() {
        let mut touched = false;
        if entry.root_node_id == Some(id) {
            entry.root_node_id = None;
            touched = true;
        }
        if entry.member_node_ids.remove(&id) {
            touched = true;
        }
        if touched {
            entry.dirty = true;
        }
    }
    scene.rollback_node_id(id);
}

fn can_revert_under_view_renderer(delta: &UndoDelta, active: &mut bool) -> bool {
    match delta {
        UndoDelta::RestoreViewRenderer(prev) => {
            *active = prev.active;
            true
        }
        UndoDelta::Transaction(deltas) => {
            for d in deltas.iter().rev() {
                if !can_revert_under_view_renderer(d, active) {
                    return false;
                }
            }
            true
        }
        _ => !*active,
    }
}

impl UndoDelta {
    pub fn revert(&self, scene: &mut SceneState) -> Result<(), CoreError> {
        if scene.view_renderer.active {
            let mut active = true;
            if !can_revert_under_view_renderer(self, &mut active) {
                return Err(CoreError::ViewRendererReadOnly);
            }
        }
        match self {
            Self::RestoreMode(mode) => {
                scene.active_mode = *mode;
                if *mode != AppMode::Poly {
                    scene.mesh_edit_mode = crate::mesh::MeshEditMode::Object;
                }
            }
            Self::RemoveNode {
                id,
                previous_selection,
            } => {
                if let Some(rig) = scene.character_rig.as_mut() {
                    rig.bindings.retain(|b| b.node_id != *id);
                    rig.unrigged_nodes.remove(id);
                    rig.smooth_skinned_voxel_nodes.remove(id);
                    if let Some(scope) = rig.skin_scope.as_mut() {
                        scope.explicit_skinned_nodes.remove(id);
                    }
                }
                remove_node_data(scene, *id);
                scene.selected_node = *previous_selection;
                scene.prune_mesh_selection();
            }
            Self::RestoreNode {
                node,
                pixel_canvas,
                voxel_volume,
                voxel_flipbook,
                lowpoly_mesh,
                previous_selection,
                previous_selected_face,
                orphaned_children,
                previous_rig,
                previous_extras,
                previous_collision_hull,
                previous_mesh_instances,
                previous_mesh_instance_tints,
                previous_material_override,
                previous_light,
                previous_decal,
                previous_render_refs,
                removed_render_ref,
                previous_locked,
            } => {
                if let Some(canvas) = pixel_canvas {
                    scene.pixel_canvases.insert(node.id, (**canvas).clone());
                }
                if let Some(volume) = voxel_volume {
                    scene.voxel_volumes.insert(node.id, (**volume).clone());
                }
                if let Some(fb) = voxel_flipbook {
                    scene.voxel_flipbooks.insert(node.id, (**fb).clone());
                }
                if let Some(mesh) = lowpoly_mesh {
                    scene.lowpoly_meshes.insert(node.id, Arc::clone(mesh));
                }
                let restored_id = node.id;
                scene.nodes.insert(restored_id, (**node).clone());
                if *previous_locked {
                    scene.locked_nodes.insert(restored_id);
                } else {
                    scene.locked_nodes.remove(&restored_id);
                }
                if let Some(ext) = previous_extras {
                    scene.node_extras.insert(restored_id, ext.clone());
                }
                if let Some(hull) = previous_collision_hull {
                    scene.collision_hulls.insert(restored_id, hull.clone());
                }
                if let Some(inst) = previous_mesh_instances {
                    scene.mesh_instances.insert(restored_id, inst.clone());
                }
                if let Some(tints) = previous_mesh_instance_tints {
                    scene.mesh_instance_tints.insert(restored_id, tints.clone());
                }
                if let Some(ov) = previous_material_override {
                    scene.node_material_overrides.insert(restored_id, *ov);
                }
                if let Some(light) = previous_light {
                    scene.scene_lights.insert(restored_id, *light);
                }
                if let Some(decal) = previous_decal {
                    scene.decals.insert(restored_id, decal.clone());
                }
                if let Some((gp, prev_entry)) = removed_render_ref {
                    let mut restored_entry = (**prev_entry).clone();
                    restored_entry.dirty = true;
                    scene.render_refs.insert(gp.clone(), restored_entry);
                }
                for (group_path, was_root, was_member) in previous_render_refs {
                    if let Some(entry) = scene.render_refs.get_mut(group_path) {
                        if *was_root {
                            entry.root_node_id = Some(restored_id);
                        }
                        if *was_member {
                            entry.member_node_ids.insert(restored_id);
                        }
                        entry.dirty = true;
                    }
                }
                for child_id in orphaned_children {
                    if let Some(child) = scene.nodes.get_mut(child_id) {
                        child.parent = Some(restored_id);
                    }
                }
                if let Some(rig) = previous_rig {
                    scene.character_rig = Some((**rig).clone());
                }
                scene.selected_node = *previous_selection;
                scene.selected_face = *previous_selected_face;
                scene
                    .mesh_selection
                    .set_single_face(*previous_selected_face);
                scene.prune_mesh_selection();
            }
            Self::RestoreSelection(prev) => {
                let changed = scene.selected_node != *prev;
                scene.selected_node = *prev;
                if changed {
                    scene.selected_face = None;
                    scene.mesh_selection.clear();
                    if prev.is_none_or(|id| !scene.lowpoly_meshes.contains_key(&id)) {
                        scene.mesh_edit_mode = crate::mesh::MeshEditMode::Object;
                    }
                }
            }
            Self::RestoreNodeTransform { node_id, previous } => {
                let node = scene
                    .nodes
                    .get_mut(node_id)
                    .ok_or(CoreError::NodeNotFound(*node_id))?;
                node.transform = *previous;
            }
            Self::RestoreNodeParent {
                node_id,
                previous,
                moved_render_refs,
                previous_name,
            } => {
                let node = scene
                    .nodes
                    .get_mut(node_id)
                    .ok_or(CoreError::NodeNotFound(*node_id))?;
                node.parent = *previous;
                if let Some(old_name) = previous_name {
                    node.name = old_name.clone();
                }
                for (sid, prev_owner, new_owner) in moved_render_refs {
                    if let Some(new_entry) = scene.render_refs.get_mut(new_owner) {
                        new_entry.member_node_ids.remove(sid);
                        new_entry.dirty = true;
                    }
                    if let Some(old_gp) = prev_owner {
                        if let Some(old_entry) = scene.render_refs.get_mut(old_gp) {
                            old_entry.member_node_ids.insert(*sid);
                            old_entry.dirty = true;
                        }
                    }
                }
            }
            Self::RestoreLightDirection { azimuth, elevation } => {
                scene.light_azimuth = *azimuth;
                scene.light_elevation = *elevation;
            }
            Self::RestoreShadingMode(prev) => {
                scene.shading_mode = *prev;
            }
            Self::RestoreDraftMode(prev) => {
                scene.draft_mode = *prev;
            }
            Self::RestorePaletteEntry { index, previous } => match previous {
                Some(entry) => {
                    scene.palette.set(*index, entry.clone());
                }
                None => {
                    scene.palette.remove(*index);
                }
            },
            Self::RestorePixels {
                node_id,
                frame,
                layer_id,
                previous_pixels,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame_mut(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                let layer = frame_ref
                    .layer_mut(*layer_id)
                    .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
                let mut dirty_rect: Option<crate::pixel::PixelRect> = None;
                for prev in previous_pixels.iter().rev() {
                    if layer.set(prev.coord, prev.color).is_some() {
                        let pt = crate::pixel::PixelRect::from_point(prev.coord);
                        dirty_rect = Some(match dirty_rect {
                            Some(acc) => acc.union(pt),
                            None => pt,
                        });
                    }
                }
                if let Some(rect) = dirty_rect {
                    canvas.mark_dirty_rect(rect);
                }
            }
            Self::RemovePixelLayer {
                node_id,
                frame,
                layer_id,
                previous_active,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame_mut(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                frame_ref.layers.retain(|l| l.id != *layer_id);
                frame_ref.active_layer =
                    (*previous_active).min(frame_ref.layers.len().saturating_sub(1));
                canvas.rollback_layer_id(*layer_id);
                canvas.mark_full_dirty();
            }
            Self::RestorePixelLayerVisible {
                node_id,
                frame,
                layer_id,
                previous,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame_mut(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                let layer = frame_ref
                    .layer_mut(*layer_id)
                    .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
                layer.visible = *previous;
                canvas.mark_full_dirty();
            }
            Self::PopPixelFrame {
                node_id,
                previous_active,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                if let Some(popped) = canvas.frames.pop() {
                    if let Some(first) = popped.layers.first() {
                        canvas.rollback_layer_id(first.id);
                    }
                }
                canvas.active_frame = (*previous_active).min(canvas.frames.len().saturating_sub(1));
                canvas.mark_full_dirty();
            }
            Self::RestoreActivePixelFrame {
                node_id,
                previous_active,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                canvas.active_frame = *previous_active;
                canvas.mark_full_dirty();
            }
            Self::RestoreActivePixelLayer {
                node_id,
                frame,
                previous_active,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame_mut(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                frame_ref.active_layer =
                    (*previous_active).min(frame_ref.layers.len().saturating_sub(1));
            }
            Self::RestorePixelFps { node_id, previous } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                canvas.fps = *previous;
            }
            Self::RestoreVoxels {
                node_id,
                previous_voxels,
            } => {
                let volume = scene
                    .voxel_volumes
                    .get_mut(node_id)
                    .ok_or(CoreError::VoxelVolumeNotFound(*node_id))?;
                for prev in previous_voxels.iter().rev() {
                    volume.set(prev.coord, prev.color);
                }
                if let Some(fb) = scene.voxel_flipbooks.get_mut(node_id) {
                    if let Some(active_frame) = fb.frames.get_mut(fb.active_frame) {
                        for prev in previous_voxels.iter().rev() {
                            active_frame.volume.set(prev.coord, prev.color);
                        }
                    }
                }
            }
            Self::RestoreLowPolyMesh {
                node_id,
                previous_mesh,
            } => {
                scene
                    .lowpoly_meshes
                    .insert(*node_id, Arc::clone(previous_mesh));
            }
            Self::RestoreMeshTexturePixels {
                node_id,
                was_none,
                previous_pixels,
            } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                let mesh = PolyMesh::cow_mut(mesh_arc);
                if *was_none {
                    mesh.texture = None;
                } else if let Some(tex) = &mut mesh.texture {
                    tex.restore_pixels(previous_pixels);
                }
            }
            Self::RestoreMeshTextureFull { node_id, previous } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                PolyMesh::cow_mut(mesh_arc).texture = previous.as_deref().cloned();
            }
            Self::RestoreMeshNormalMap { node_id, previous } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                PolyMesh::cow_mut(mesh_arc).normal_map = previous.as_deref().cloned();
            }
            Self::RestoreMeshAoMap { node_id, previous } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                PolyMesh::cow_mut(mesh_arc).ao_map = previous.as_deref().cloned();
            }
            Self::RestoreMeshRoughnessMap { node_id, previous } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                PolyMesh::cow_mut(mesh_arc).roughness_map = previous.as_deref().cloned();
            }
            Self::RestoreMeshLightmap { node_id, previous } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                PolyMesh::cow_mut(mesh_arc).lightmap = previous.as_deref().cloned();
            }
            Self::RestoreMeshNprSlot {
                node_id,
                slot,
                previous,
            } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                let mesh = PolyMesh::cow_mut(mesh_arc);
                match slot {
                    crate::mesh::NprTextureSlot::MatCap => {
                        mesh.matcap_map = previous.as_deref().cloned()
                    }
                    crate::mesh::NprTextureSlot::FaceSdf => {
                        mesh.face_sdf_map = previous.as_deref().cloned()
                    }
                    crate::mesh::NprTextureSlot::HatchingRamp => {
                        mesh.hatching_ramp_map = previous.as_deref().cloned()
                    }
                }
            }
            Self::RestoreMeshVertexPositions { node_id, previous } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                let mesh = PolyMesh::cow_mut(mesh_arc);
                for &(vi, pos) in previous {
                    if let Some(v) = mesh.vertices.get_mut(vi) {
                        *v = pos;
                    }
                }
            }
            Self::RestoreMeshPaintLayers {
                node_id,
                previous_layers,
                previous_active,
                previous_texture,
            } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                let mesh = PolyMesh::cow_mut(mesh_arc);
                mesh.paint_layers = previous_layers.clone();
                mesh.active_paint_layer = *previous_active;
                mesh.texture = previous_texture.as_deref().cloned();
            }
            Self::RestoreMeshPaintLayerPixels {
                node_id,
                layer_id,
                previous_pixels,
            } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                let mesh = PolyMesh::cow_mut(mesh_arc);
                if let Some(layer) = mesh.paint_layers.iter_mut().find(|l| l.id == *layer_id) {
                    layer.texture.restore_pixels(previous_pixels);
                }
                mesh.recomposite_paint_layers();
            }
            Self::RestoreMeshVertexColors { node_id, previous } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                PolyMesh::cow_mut(mesh_arc).vertex_colors = previous.clone();
            }
            Self::RestoreMeshCreaseEdges { node_id, previous } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                PolyMesh::cow_mut(mesh_arc).crease_edges = previous.clone();
            }
            Self::RestoreMeshSmoothShading {
                node_id,
                previous,
                previous_auto_smooth_angle_deg,
            } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                let mesh = PolyMesh::cow_mut(mesh_arc);
                mesh.smooth_shading = *previous;
                mesh.auto_smooth_angle_deg = *previous_auto_smooth_angle_deg;
            }
            Self::RestoreMeshMaterial { node_id, previous } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                PolyMesh::cow_mut(mesh_arc).material = *previous;
            }
            Self::RestoreCharacterRig(prev) => {
                scene.character_rig = prev.clone();
                if let Some(sel_bone) = scene.selected_bone {
                    let still_exists = scene
                        .character_rig
                        .as_ref()
                        .is_some_and(|r| r.bone(sel_bone).is_some());
                    if !still_exists {
                        scene.selected_bone = None;
                    }
                }
            }
            Self::RestoreAnimationPlayback {
                previous_active_animation,
                previous_playback_time,
                previous_playing,
                previous_bone_poses,
                previous_morph_weights,
                previous_node_visibility,
                previous_node_parent_overrides,
                previous_node_transform_overrides,
            } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                rig.active_animation =
                    (*previous_active_animation).min(rig.animations.len().saturating_sub(1));
                rig.playback_time = *previous_playback_time;
                rig.playing = if rig.animations.is_empty() {
                    false
                } else {
                    *previous_playing
                };
                for (bone_id, pose) in previous_bone_poses {
                    if let Some(bone) = rig.bone_mut(*bone_id) {
                        bone.pose_local = *pose;
                    }
                }
                rig.morph_weights = previous_morph_weights.clone();
                rig.node_visibility = previous_node_visibility.clone();
                rig.node_parent_overrides = previous_node_parent_overrides.clone();
                rig.node_transform_overrides = previous_node_transform_overrides.clone();
            }
            Self::RestoreBoneName { bone_id, previous } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
                bone.name = previous.clone();
            }
            Self::RestoreBoneRotation { bone_id, previous } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
                bone.pose_local.rotation = *previous;
            }
            Self::RestoreBoneTranslation { bone_id, previous } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
                bone.pose_local.translation = *previous;
            }
            Self::RestoreBoneScale { bone_id, previous } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
                bone.pose_local.scale = *previous;
            }
            Self::RestoreBone { bone_id, previous } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
                *bone = (**previous).clone();
            }
            Self::RestoreSelectedBone(prev) => {
                scene.selected_bone = *prev;
            }
            Self::RestoreBoneRestPosition {
                bone_id,
                previous_rest,
                previous_pose,
            } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
                bone.rest_local.translation = *previous_rest;
                bone.pose_local.translation = *previous_pose;
            }
            Self::RestoreBoneRestRotation {
                bone_id,
                previous_rest,
                previous_pose,
            } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
                bone.rest_local.rotation = *previous_rest;
                bone.pose_local.rotation = *previous_pose;
            }
            Self::RestoreClipLayers(previous) => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                rig.clip_layers = previous.clone();
                rig.apply_active_animation();
            }
            Self::RestoreNodeBoneBinding { node_id, previous } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                rig.bindings.retain(|b| b.node_id != *node_id);
                if let Some(bid) = previous {
                    rig.bindings.push(SkinBinding {
                        node_id: *node_id,
                        bone_id: *bid,
                    });
                }
            }
            Self::RestoreNodeRigSkinned {
                node_id,
                previous_unrigged,
                previous_voxel_smooth,
            } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                if *previous_unrigged {
                    rig.unrigged_nodes.insert(*node_id);
                } else {
                    rig.unrigged_nodes.remove(node_id);
                }
                if *previous_voxel_smooth {
                    rig.smooth_skinned_voxel_nodes.insert(*node_id);
                } else {
                    rig.smooth_skinned_voxel_nodes.remove(node_id);
                }
            }
            Self::RevertSplitVoxelByRig {
                source_node_id,
                previous_source_visible,
                created_nodes,
                previous_selection,
                previous_bindings,
                previous_render_ref_members,
            } => {
                for &cid in created_nodes.iter().rev() {
                    if let Some(rig) = scene.character_rig.as_mut() {
                        rig.bindings.retain(|b| b.node_id != cid);
                        rig.unrigged_nodes.remove(&cid);
                        rig.smooth_skinned_voxel_nodes.remove(&cid);
                        if let Some(scope) = rig.skin_scope.as_mut() {
                            scope.explicit_skinned_nodes.remove(&cid);
                        }
                    }
                    remove_node_data(scene, cid);
                }
                if let Some(src) = scene.nodes.get_mut(source_node_id) {
                    src.visible = *previous_source_visible;
                }
                if let Some(rig) = scene.character_rig.as_mut() {
                    rig.bindings = previous_bindings.clone();
                }
                if let Some((gp, prev_members)) = previous_render_ref_members {
                    if let Some(entry) = scene.render_refs.get_mut(gp) {
                        entry.member_node_ids = prev_members.clone();
                        entry.dirty = true;
                    }
                    let _ = scene.recompute_render_ref_bounds(gp);
                }
                scene.selected_node = *previous_selection;
            }
            Self::RestoreVoxelFlipbook {
                node_id,
                previous_volume,
                previous_flipbook,
            } => {
                scene
                    .voxel_volumes
                    .insert(*node_id, (**previous_volume).clone());
                match previous_flipbook {
                    Some(fb) => {
                        scene.voxel_flipbooks.insert(*node_id, (**fb).clone());
                    }
                    None => {
                        scene.voxel_flipbooks.remove(node_id);
                    }
                }
            }
            Self::PopAnimationClip {
                previous_active,
                previous_time,
            } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                rig.animations.pop();
                rig.active_animation =
                    (*previous_active).min(rig.animations.len().saturating_sub(1));
                rig.playback_time = *previous_time;
                rig.apply_active_animation();
            }
            Self::RestorePixelLayerOpacity {
                node_id,
                frame,
                layer_id,
                previous,
            } => {
                if let Some(canvas) = scene.pixel_canvases.get_mut(node_id) {
                    if let Some(frame_ref) = canvas.frame_mut(*frame) {
                        if let Some(layer) = frame_ref.layer_mut(*layer_id) {
                            layer.opacity = *previous;
                        }
                    }
                    canvas.mark_full_dirty();
                }
            }
            Self::RestorePixelOnionSkin { node_id, previous } => {
                if let Some(canvas) = scene.pixel_canvases.get_mut(node_id) {
                    canvas.onion_skin = *previous;
                    canvas.mark_full_dirty();
                }
            }
            Self::RestorePixelOnionSkinSettings {
                node_id,
                previous_enabled,
                previous_settings,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                canvas.onion_skin = *previous_enabled;
                canvas.onion_skin_settings = *previous_settings;
                canvas.mark_full_dirty();
            }
            Self::RestoreMeshProxyNormals { node_id, previous } => {
                if let Some(mesh_arc) = scene.lowpoly_meshes.get_mut(node_id) {
                    PolyMesh::cow_mut(mesh_arc).proxy_normals = previous.clone();
                }
            }
            Self::MoveMeshModifier {
                node_id,
                from_index,
                to_index,
            } => {
                let mesh_arc = scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
                let len = mesh_arc.modifiers.len();
                if *from_index >= len || *to_index >= len {
                    return Err(CoreError::OutOfBounds);
                }
                if *from_index != *to_index {
                    let mesh_mut = PolyMesh::cow_mut(mesh_arc);
                    let modifier = mesh_mut.modifiers.remove(*from_index);
                    mesh_mut.modifiers.insert(*to_index, modifier);
                }
            }
            Self::RestoreAnimationClip {
                clip_index,
                previous,
            } => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                let clip = rig
                    .animations
                    .get_mut(*clip_index)
                    .ok_or(CoreError::OutOfBounds)?;
                *clip = previous.clone();
                if rig.active_animation == *clip_index {
                    rig.apply_active_animation();
                }
            }
            Self::RestoreNodeVisibility { node_id, previous } => {
                let node = scene
                    .nodes
                    .get_mut(node_id)
                    .ok_or(CoreError::NodeNotFound(*node_id))?;
                node.visible = *previous;
            }
            Self::RestoreNodeName { node_id, previous } => {
                let node = scene
                    .nodes
                    .get_mut(node_id)
                    .ok_or(CoreError::NodeNotFound(*node_id))?;
                node.name = previous.clone();
            }
            Self::RestoreBoneRotations(entries) => {
                let rig = scene
                    .character_rig
                    .as_mut()
                    .ok_or(CoreError::CharacterRigNotFound)?;
                for &(bone_id, prev_rot) in entries {
                    if let Some(bone) = rig.bone_mut(bone_id) {
                        bone.pose_local.rotation = prev_rot;
                    }
                }
            }
            Self::RestoreMorphDefaultWeight {
                node_id,
                name,
                previous_mesh,
                previous_rig_weight,
            } => {
                scene
                    .lowpoly_meshes
                    .insert(*node_id, Arc::clone(previous_mesh));
                if let (Some(rig), Some(prev_w)) =
                    (scene.character_rig.as_mut(), previous_rig_weight)
                {
                    match prev_w {
                        Some(w) => {
                            rig.morph_weights.insert((*node_id, name.clone()), *w);
                        }
                        None => {
                            rig.morph_weights.remove(&(*node_id, name.clone()));
                        }
                    }
                }
            }
            Self::RestoreNodeExtras { node_id, previous } => match previous {
                Some(m) => {
                    scene.node_extras.insert(*node_id, m.clone());
                }
                None => {
                    scene.node_extras.remove(node_id);
                }
            },
            Self::RestoreCollisionHull { node_id, previous } => match previous {
                Some(h) => {
                    scene.collision_hulls.insert(*node_id, h.clone());
                }
                None => {
                    scene.collision_hulls.remove(node_id);
                }
            },
            Self::RestoreMeshInstances { node_id, previous } => match previous {
                Some(t) => {
                    scene.mesh_instances.insert(*node_id, t.clone());
                }
                None => {
                    scene.mesh_instances.remove(node_id);
                }
            },
            Self::RestoreMeshInstanceTints { node_id, previous } => match previous {
                Some(t) => {
                    scene.mesh_instance_tints.insert(*node_id, t.clone());
                }
                None => {
                    scene.mesh_instance_tints.remove(node_id);
                }
            },
            Self::RestoreLookDevPreset(prev) => {
                scene.lookdev_preset = *prev;
            }
            Self::RestoreCameraBookmarks(prev) => {
                scene.camera_bookmarks = prev.clone();
            }
            Self::RestoreReferencePlanes(prev) => {
                scene.reference_planes = prev.clone();
            }
            Self::RestoreNprLookParams {
                previous,
                previous_post_process,
            } => {
                scene.npr_look = *previous;
                scene.post_process = *previous_post_process;
            }
            Self::RestorePostProcess {
                previous,
                previous_npr_bloom,
            } => {
                scene.post_process = *previous;
                scene.npr_look.bloom_strength = *previous_npr_bloom;
            }
            Self::RestoreSumieSettings(previous) => {
                scene.sumie = *previous;
            }
            Self::RestoreEnvironmentSettings(previous) => {
                scene.environment = *previous;
            }
            Self::RestoreLightingSettings(previous) => {
                scene.lighting = *previous;
            }
            Self::RestoreLightNode { node_id, previous } => {
                if !scene.scene_lights.contains_key(node_id) {
                    return Err(CoreError::LightNotFound(*node_id));
                }
                scene.scene_lights.insert(*node_id, *previous);
            }
            Self::RestoreDecalNode { node_id, previous } => {
                if !scene.decals.contains_key(node_id) {
                    return Err(CoreError::DecalNotFound(*node_id));
                }
                scene.decals.insert(*node_id, previous.clone());
            }
            Self::RestoreDecalTexture {
                texture_id,
                previous_texture,
                previous_normal_map,
            } => {
                match previous_texture {
                    Some(tex) => {
                        scene.decal_textures.insert(texture_id.clone(), tex.clone());
                    }
                    None => {
                        scene.decal_textures.remove(texture_id);
                    }
                }
                match previous_normal_map {
                    Some(nm) => {
                        scene
                            .decal_normal_maps
                            .insert(texture_id.clone(), nm.clone());
                    }
                    None => {
                        scene.decal_normal_maps.remove(texture_id);
                    }
                }
            }
            Self::RestoreNodeMaterialOverride { node_id, previous } => match previous {
                Some(ov) => {
                    scene.node_material_overrides.insert(*node_id, *ov);
                }
                None => {
                    scene.node_material_overrides.remove(node_id);
                }
            },
            Self::RestorePaletteRemap {
                from,
                voxel_coords,
                mesh_faces,
                pixel_cells,
                previous_active_color,
                removed_entry,
            } => {
                if let Some(entry) = removed_entry {
                    scene.palette.set(*from, entry.clone());
                }
                scene.active_color = *previous_active_color;
                for &(nid, coord) in voxel_coords {
                    if let Some(vol) = scene.voxel_volumes.get_mut(&nid) {
                        let _ = vol.set(coord, Some(*from));
                    }
                }
                let mut touched_meshes = std::collections::BTreeSet::new();
                for &(nid, fi) in mesh_faces {
                    if let Some(mesh_arc) = scene.lowpoly_meshes.get_mut(&nid) {
                        let mesh = PolyMesh::cow_mut(mesh_arc);
                        if let Some(face) = mesh.faces.get_mut(fi) {
                            face.material = *from;
                            touched_meshes.insert(nid);
                        }
                    }
                }
                for nid in touched_meshes {
                    if let Some(mesh_arc) = scene.lowpoly_meshes.get_mut(&nid) {
                        PolyMesh::cow_mut(mesh_arc).mark_dirty();
                    }
                }
                let mut touched_canvases = std::collections::BTreeSet::new();
                for &(nid, fi, li, pi) in pixel_cells {
                    if let Some(canvas) = scene.pixel_canvases.get_mut(&nid) {
                        if let Some(cell) = canvas
                            .frames
                            .get_mut(fi)
                            .and_then(|f| f.layers.get_mut(li))
                            .and_then(|l| l.pixels_mut().get_mut(pi))
                        {
                            *cell = Some(*from);
                            touched_canvases.insert(nid);
                        }
                    }
                }
                for nid in touched_canvases {
                    if let Some(canvas) = scene.pixel_canvases.get_mut(&nid) {
                        canvas.mark_full_dirty();
                    }
                }
            }
            Self::RestorePrunedPalette(removed) => {
                for (idx, entry) in removed {
                    scene.palette.set(*idx, entry.clone());
                }
            }
            Self::RemovePrefabSubtree {
                inserted_ids,
                previous_selection,
                previous_palette,
            } => {
                for id in inserted_ids.iter().rev() {
                    remove_node_data(scene, *id);
                }
                for (idx, prev) in previous_palette.iter().rev() {
                    match prev {
                        Some(entry) => {
                            scene.palette.set(*idx, entry.clone());
                        }
                        None => {
                            scene.palette.remove(*idx);
                        }
                    }
                }
                scene.selected_node = *previous_selection;
            }
            Self::RestoreSceneState(previous) => {
                scene.replace_preserving_uid((**previous).clone());
            }
            Self::RestoreViewRenderer(previous) => {
                scene.view_renderer = *previous;
            }
            Self::RestoreStudioRenderConfig(previous) => {
                scene.studio_render_config = *previous;
            }
            Self::RestoreRenderRef {
                group_path,
                previous,
            } => match previous {
                Some(entry) => {
                    scene.render_refs.insert(group_path.clone(), entry.clone());
                }
                None => {
                    scene.render_refs.remove(group_path);
                }
            },
            Self::RestoreGroupTypeFile {
                group_path,
                previous,
            } => {
                let entry = scene
                    .render_refs
                    .get_mut(group_path)
                    .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
                entry.type_file = *previous;
                entry.dirty = true;
            }
            Self::RestoreNodeLocked { node_id, previous } => {
                if !scene.nodes.contains_key(node_id) {
                    return Err(CoreError::NodeNotFound(*node_id));
                }
                if *previous {
                    scene.locked_nodes.insert(*node_id);
                } else {
                    scene.locked_nodes.remove(node_id);
                }
            }
            Self::RestoreGroupLocked {
                group_path,
                previous,
            } => {
                let entry = scene
                    .render_refs
                    .get_mut(group_path)
                    .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
                entry.locked = *previous;
                entry.dirty = true;
            }
            Self::RestoreGroupLoadState {
                group_path,
                previous,
            } => {
                let entry = scene
                    .render_refs
                    .get_mut(group_path)
                    .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
                entry.load_state = *previous;
                entry.dirty = true;
            }
            Self::RestoreSoloGroup(previous) => {
                scene.solo_group = previous.clone();
            }
            Self::RestoreSectionPlane(previous) => {
                scene.section_plane = *previous;
            }
            Self::RemoveImportedModuleGroup {
                inserted_ids,
                group_path,
                previous_render_ref,
                main_group_path,
                previous_main_render_ref,
                previous_selection,
                previous_palette,
                previous_rig,
                rig_was_modified,
                previous_studio_workspace,
            } => {
                for id in inserted_ids.iter().rev() {
                    remove_node_data(scene, *id);
                }
                scene.studio_workspace = *previous_studio_workspace;
                match previous_render_ref {
                    Some(prev_entry) => {
                        scene
                            .render_refs
                            .insert(group_path.clone(), (**prev_entry).clone());
                    }
                    None => {
                        scene.render_refs.remove(group_path);
                    }
                }
                if let Some(mgp) = main_group_path {
                    match previous_main_render_ref {
                        Some(prev_main) => {
                            scene.render_refs.insert(mgp.clone(), (**prev_main).clone());
                        }
                        None => {
                            scene.render_refs.remove(mgp);
                        }
                    }
                }
                for (idx, prev) in previous_palette.iter().rev() {
                    match prev {
                        Some(entry) => {
                            scene.palette.set(*idx, entry.clone());
                        }
                        None => {
                            scene.palette.remove(*idx);
                        }
                    }
                }
                if *rig_was_modified {
                    scene.character_rig = previous_rig.as_deref().cloned();
                }
                scene.selected_node = *previous_selection;
            }
            Self::RestorePixelCanvas { node_id, previous } => {
                if !scene.pixel_canvases.contains_key(node_id) {
                    return Err(CoreError::PixelCanvasNotFound(*node_id));
                }
                scene.pixel_canvases.insert(*node_id, (**previous).clone());
            }
            Self::RestorePixelLayer {
                node_id,
                frame,
                index,
                layer,
                previous_active,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame_mut(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                let insert_at = (*index).min(frame_ref.layers.len());
                frame_ref.layers.insert(insert_at, (**layer).clone());
                frame_ref.active_layer =
                    (*previous_active).min(frame_ref.layers.len().saturating_sub(1));
                canvas.mark_full_dirty();
            }
            Self::RestorePixelLayerName {
                node_id,
                frame,
                layer_id,
                previous,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame_mut(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                let layer = frame_ref
                    .layer_mut(*layer_id)
                    .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
                layer.name = previous.clone();
            }
            Self::RestorePixelLayerOrder {
                node_id,
                frame,
                from_index,
                to_index,
                previous_active,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame_mut(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                if *from_index < frame_ref.layers.len() && *to_index < frame_ref.layers.len() {
                    let moved = frame_ref.layers.remove(*from_index);
                    frame_ref.layers.insert(*to_index, moved);
                }
                frame_ref.active_layer =
                    (*previous_active).min(frame_ref.layers.len().saturating_sub(1));
                canvas.mark_full_dirty();
            }
            Self::RestorePixelFrame {
                node_id,
                frame,
                previous,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame_mut(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                *frame_ref = (**previous).clone();
                canvas.mark_full_dirty();
            }
            Self::RestoreDeletedPixelFrame {
                node_id,
                index,
                frame,
                previous_active,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let insert_at = (*index).min(canvas.frames.len());
                canvas.frames.insert(insert_at, (**frame).clone());
                canvas.active_frame = (*previous_active).min(canvas.frames.len().saturating_sub(1));
                canvas.mark_full_dirty();
            }
            Self::RemoveInsertedPixelFrame {
                node_id,
                index,
                previous_active,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                if *index < canvas.frames.len() && canvas.frames.len() > 1 {
                    let removed = canvas.frames.remove(*index);
                    for layer in removed.layers.iter().rev() {
                        canvas.rollback_layer_id(layer.id);
                    }
                }
                canvas.active_frame = (*previous_active).min(canvas.frames.len().saturating_sub(1));
                canvas.mark_full_dirty();
            }
            Self::RestorePixelFrameOrder {
                node_id,
                from_index,
                to_index,
                previous_active,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                if *from_index < canvas.frames.len() && *to_index < canvas.frames.len() {
                    let moved = canvas.frames.remove(*from_index);
                    canvas.frames.insert(*to_index, moved);
                }
                canvas.active_frame = (*previous_active).min(canvas.frames.len().saturating_sub(1));
                canvas.mark_full_dirty();
            }
            Self::RestorePixelTiles {
                node_id,
                frame,
                layer_id,
                tiles,
            } => {
                let canvas = scene
                    .pixel_canvases
                    .get_mut(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame_mut(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                let layer = frame_ref
                    .layer_mut(*layer_id)
                    .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
                if !tiles.iter().all(|t| layer.validate_tile_rle(t)) {
                    return Err(CoreError::OutOfBounds);
                }
                let mut dirty_rect: Option<crate::pixel::PixelRect> = None;
                for tile in tiles {
                    if !layer.restore_tile_rle(tile) {
                        return Err(CoreError::OutOfBounds);
                    }
                    let b = tile.bounds();
                    dirty_rect = Some(match dirty_rect {
                        Some(acc) => acc.union(b),
                        None => b,
                    });
                }
                if let Some(rect) = dirty_rect {
                    canvas.mark_dirty_rect(rect);
                }
            }
            Self::RestoreStudioWorkspace(previous) => {
                scene.studio_workspace = *previous;
            }
            Self::RemoveStudioGroup {
                id,
                group_path,
                previous_selection,
                previous_studio_workspace,
            } => {
                scene.render_refs.remove(group_path);
                remove_node_data(scene, *id);
                scene.selected_node = *previous_selection;
                scene.studio_workspace = *previous_studio_workspace;
                scene.prune_mesh_selection();
            }
            Self::RestoreSceneAnimation(prev) => {
                scene.scene_animation = (**prev).clone();
            }
            Self::RestoreGroupPalette {
                group_path,
                previous,
            } => {
                match previous {
                    Some(p) => {
                        scene.group_palettes.insert(group_path.clone(), p.clone());
                    }
                    None => {
                        scene.group_palettes.remove(group_path);
                    }
                }
                if let Some(rref) = scene.render_refs.get_mut(group_path) {
                    rref.dirty = true;
                }
            }
            Self::RestoreStudioScenarios(prev) => {
                scene.studio_scenarios = (**prev).clone();
            }
            Self::RestoreScopedRig { rig_id, previous } => {
                if let Some(existing) = scene.scoped_rigs.get(rig_id) {
                    let gp = existing.group_path.clone();
                    if let Some(rref) = scene.render_refs.get_mut(&gp) {
                        rref.dirty = true;
                    }
                }
                match previous {
                    Some(sr) => {
                        let gp = sr.group_path.clone();
                        scene.scoped_rigs.insert(rig_id.clone(), (**sr).clone());
                        if let Some(rref) = scene.render_refs.get_mut(&gp) {
                            rref.dirty = true;
                        }
                    }
                    None => {
                        scene.scoped_rigs.remove(rig_id);
                    }
                }
            }
            Self::RestoreMasterSequencer {
                previous,
                previous_scoped_rigs,
                previous_global_rig,
                previous_scene_anim,
            } => {
                scene.master_sequencer = (**previous).clone();
                if let Some(prev_rigs) = previous_scoped_rigs {
                    scene.scoped_rigs = prev_rigs.clone();
                }
                if let Some(prev_global) = previous_global_rig {
                    scene.character_rig = prev_global.as_deref().cloned();
                }
                if let Some(prev_anim) = previous_scene_anim {
                    scene.scene_animation = (**prev_anim).clone();
                }
            }
            Self::Transaction(deltas) => {
                for delta in deltas.iter().rev() {
                    delta.revert(scene)?;
                }
            }
        }
        super::bump_mesh_versions_for_delta(self, scene);
        super::bump_generation_counters_for_delta(self, scene);
        crate::command::studio_gate::mark_delta_groups_dirty(scene, self);
        scene.mark_command_revision();
        Ok(())
    }
}
