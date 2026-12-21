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
        Command::SetMode(mode) => {
            let prev = scene.active_mode;
            scene.active_mode = *mode;
            if *mode != AppMode::LowPoly {
                scene.mesh_edit_mode = crate::mesh::MeshEditMode::Object;
            }
            UndoDelta::RestoreMode(prev)
        }
        Command::CreateNode {
            name,
            kind,
            transform,
        } => {
            validate_transform_finite(transform)?;
            if *kind == NodeKind::Light
                && scene.scene_lights.len() >= crate::scene::MAX_SCENE_LIGHT_NODES
            {
                return Err(CoreError::OutOfBounds);
            }
            if *kind == NodeKind::Decal && scene.decals.len() >= crate::scene::MAX_SCENE_DECAL_NODES
            {
                return Err(CoreError::OutOfBounds);
            }
            let maybe_canvas = if *kind == NodeKind::PixelCanvas {
                Some(PixelCanvas::new(32, 32)?)
            } else {
                None
            };
            let mut sanitized_transform = *transform;
            sanitized_transform.rotation =
                crate::character::safe_quat_normalize(sanitized_transform.rotation);
            let (id, previous_selection) =
                insert_validated_scene_node(scene, name, *kind, None, sanitized_transform)?;
            if let Some(canvas) = maybe_canvas {
                scene.pixel_canvases.insert(id, canvas);
            } else if *kind == NodeKind::VoxelVolume {
                scene.voxel_volumes.insert(id, VoxelVolume::new());
            } else if *kind == NodeKind::Light {
                scene
                    .scene_lights
                    .insert(id, crate::scene::SceneLight::default());
            } else if *kind == NodeKind::Decal {
                scene.decals.insert(id, crate::scene::DecalNode::default());
            }
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::DeleteNode(id) => {
            let studio_mode = scene.is_studio_workspace();
            let studio_group_to_remove = if studio_mode {
                if let Some(main_gp) = crate::scene::is_node_studio_main_group_root(scene, *id) {
                    let has_child_groups = scene.render_refs.keys().any(|gp| {
                        gp.is_studio_direct_child_group() && gp.parent().as_ref() == Some(&main_gp)
                    });
                    let has_children = scene.nodes.values().any(|n| n.parent == Some(*id));
                    if has_child_groups || has_children {
                        return Err(CoreError::StudioHierarchyViolation(format!(
                            "cannot delete Main Group '{}' while it still contains Child Groups or objects; delete its children first",
                            main_gp.as_str()
                        )));
                    }
                    Some(main_gp)
                } else if let Some(child_gp) =
                    crate::scene::is_node_studio_child_group_root(scene, *id)
                {
                    let has_children = scene.nodes.values().any(|n| n.parent == Some(*id));
                    let has_other_members = scene.render_refs.get(&child_gp).is_some_and(|e| {
                        e.member_node_ids
                            .iter()
                            .any(|&mid| mid != *id && scene.nodes.contains_key(&mid))
                    });
                    if has_children || has_other_members {
                        return Err(CoreError::StudioHierarchyViolation(format!(
                            "cannot delete Child Group '{}' while it still contains objects; delete its children first",
                            child_gp.as_str()
                        )));
                    }
                    Some(child_gp)
                } else {
                    None
                }
            } else {
                None
            };

            let node = scene.nodes.remove(id).ok_or(CoreError::NodeNotFound(*id))?;
            let removed_render_ref = studio_group_to_remove.and_then(|gp| {
                scene
                    .render_refs
                    .remove(&gp)
                    .map(|entry| (gp, Box::new(entry)))
            });
            let pixel_canvas = scene.pixel_canvases.remove(id);
            let voxel_volume = scene.voxel_volumes.remove(id);
            let voxel_flipbook = scene.voxel_flipbooks.remove(id);
            let lowpoly_mesh = scene.lowpoly_meshes.remove(id);
            let previous_extras = scene.node_extras.remove(id);
            let previous_collision_hull = scene.collision_hulls.remove(id);
            let previous_mesh_instances = scene.mesh_instances.remove(id);
            let previous_mesh_instance_tints = scene.mesh_instance_tints.remove(id);
            let previous_material_override = scene.node_material_overrides.remove(id);
            let previous_light = scene.scene_lights.remove(id);
            let previous_decal = scene.decals.remove(id);
            let mut previous_render_refs = Vec::new();
            for (group_path, entry) in scene.render_refs.iter_mut() {
                let was_root = entry.root_node_id == Some(*id);
                let was_member = entry.member_node_ids.remove(id);
                if was_root {
                    entry.root_node_id = None;
                }
                if was_root || was_member {
                    entry.dirty = true;
                    previous_render_refs.push((group_path.clone(), was_root, was_member));
                }
            }
            let previous_selection = scene.selected_node;
            let previous_selected_face = scene.selected_face;
            if scene.selected_node == Some(*id) {
                scene.selected_node = None;
                scene.selected_face = None;
                scene.mesh_selection.clear();
                scene.mesh_edit_mode = crate::mesh::MeshEditMode::Object;
            }
            let orphan_fallback_parent = if studio_mode { node.parent } else { None };
            let mut orphaned_children = Vec::new();
            for (child_id, child) in scene.nodes.iter_mut() {
                if child.parent == Some(*id) {
                    child.parent = orphan_fallback_parent;
                    orphaned_children.push(*child_id);
                }
            }
            let mut previous_rig = None;
            if let Some(rig) = scene.character_rig.as_mut() {
                let has_refs = rig.bindings.iter().any(|b| b.node_id == *id)
                    || rig.unrigged_nodes.contains(id)
                    || rig.smooth_skinned_voxel_nodes.contains(id)
                    || rig.node_bone_masks.contains_key(id)
                    || rig.node_visibility.contains_key(id)
                    || rig.node_transform_overrides.contains_key(id)
                    || rig.node_parent_overrides.contains_key(id)
                    || rig.morph_weights.keys().any(|(nid, _)| nid == id)
                    || rig.animations.iter().any(|c| {
                        c.visibility_tracks.iter().any(|t| t.node == *id)
                            || c.parent_switch_tracks.iter().any(|t| t.node == *id)
                            || c.node_transform_tracks.iter().any(|t| t.node == *id)
                            || c.morph_tracks.iter().any(|t| t.node == *id)
                    });
                if has_refs {
                    previous_rig = Some(Box::new(rig.clone()));
                    rig.bindings.retain(|b| b.node_id != *id);
                    rig.unrigged_nodes.remove(id);
                    rig.smooth_skinned_voxel_nodes.remove(id);
                    rig.node_bone_masks.remove(id);
                    rig.node_visibility.remove(id);
                    rig.node_transform_overrides.remove(id);
                    rig.node_parent_overrides.remove(id);
                    rig.morph_weights.retain(|(nid, _), _| nid != id);
                    for clip in &mut rig.animations {
                        clip.visibility_tracks.retain(|t| t.node != *id);
                        clip.parent_switch_tracks.retain(|t| t.node != *id);
                        clip.node_transform_tracks.retain(|t| t.node != *id);
                        clip.morph_tracks.retain(|t| t.node != *id);
                    }
                }
            }
            let mut previous_scene_animation = None;
            if scene.scene_animation.references_node(*id) {
                previous_scene_animation = Some(Box::new(scene.scene_animation.clone()));
                scene.scene_animation.purge_node(*id);
                scene.scene_animation.apply_active_clip();
            }
            let restore_node = UndoDelta::RestoreNode {
                node: Box::new(node),
                pixel_canvas: pixel_canvas.map(Box::new),
                voxel_volume: voxel_volume.map(Arc::new),
                voxel_flipbook: voxel_flipbook.map(Box::new),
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
            };
            if let Some(prev_sa) = previous_scene_animation {
                UndoDelta::Transaction(vec![
                    UndoDelta::RestoreSceneAnimation(prev_sa),
                    restore_node,
                ])
            } else {
                restore_node
            }
        }
        Command::SelectNode(target) => {
            if let Some(id) = target {
                if !scene.nodes.contains_key(id) {
                    return Err(CoreError::NodeNotFound(*id));
                }
            }
            let prev = scene.selected_node;
            scene.selected_node = *target;
            if prev != *target {
                scene.selected_face = None;
                scene.mesh_selection.clear();
                if target.is_none_or(|id| !scene.lowpoly_meshes.contains_key(&id)) {
                    scene.mesh_edit_mode = crate::mesh::MeshEditMode::Object;
                }
            }
            UndoDelta::RestoreSelection(prev)
        }
        Command::SetNodeTransform { node_id, transform } => {
            validate_transform_finite(transform)?;
            let node = scene
                .nodes
                .get_mut(node_id)
                .ok_or(CoreError::NodeNotFound(*node_id))?;
            let previous = node.transform;
            node.transform = *transform;
            UndoDelta::RestoreNodeTransform {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetNodeParent { node_id, parent } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            if let Some(pid) = parent {
                if *pid == *node_id || !scene.nodes.contains_key(pid) {
                    return Err(CoreError::OutOfBounds);
                }
                let ancestor_hops = validate_parent_depth(scene, *pid, Some(*node_id))?;
                let mut max_sub_depth = 0usize;
                let mut stack = vec![(*node_id, 0usize)];
                while let Some((cur_id, depth)) = stack.pop() {
                    max_sub_depth = max_sub_depth.max(depth);
                    if ancestor_hops + 1 + max_sub_depth >= crate::scene::MAX_NODE_HIERARCHY_DEPTH {
                        return Err(CoreError::OutOfBounds);
                    }
                    for (&cid, cnode) in &scene.nodes {
                        if cnode.parent == Some(cur_id) {
                            stack.push((cid, depth + 1));
                        }
                    }
                }
            }
            let studio_reparent_move = if scene.is_studio_workspace() {
                crate::scene::validate_studio_reparent(scene, *node_id, *parent)?
            } else {
                None
            };
            let subtree_to_move = if studio_reparent_move.is_some() {
                crate::scene::collect_node_subtree_ids(scene, *node_id)
            } else {
                Vec::new()
            };
            let node = scene
                .nodes
                .get_mut(node_id)
                .ok_or(CoreError::NodeNotFound(*node_id))?;
            let previous = node.parent;
            node.parent = *parent;

            let mut moved_render_refs = Vec::new();
            if let Some((old_gp_opt, target_gp)) = studio_reparent_move {
                for sid in subtree_to_move {
                    let prev_owner = old_gp_opt.clone().or_else(|| {
                        scene.render_refs.iter().find_map(|(gp, e)| {
                            (gp != &target_gp && e.member_node_ids.contains(&sid))
                                .then(|| gp.clone())
                        })
                    });
                    if prev_owner.as_ref() != Some(&target_gp) {
                        if let Some(ref old_gp) = prev_owner {
                            if let Some(old_entry) = scene.render_refs.get_mut(old_gp) {
                                old_entry.member_node_ids.remove(&sid);
                                old_entry.dirty = true;
                            }
                        }
                        if let Some(new_entry) = scene.render_refs.get_mut(&target_gp) {
                            new_entry.member_node_ids.insert(sid);
                            new_entry.dirty = true;
                        }
                        moved_render_refs.push((sid, prev_owner, target_gp.clone()));
                    }
                }
                if let Some(ref old_gp) = old_gp_opt {
                    let _ = scene.recompute_render_ref_bounds(old_gp);
                }
                let _ = scene.recompute_render_ref_bounds(&target_gp);
            }
            UndoDelta::RestoreNodeParent {
                node_id: *node_id,
                previous,
                moved_render_refs,
            }
        }
        Command::SetLightDirection { azimuth, elevation } => {
            if !azimuth.is_finite() || !elevation.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let prev_az = scene.light_azimuth;
            let prev_el = scene.light_elevation;
            scene.light_azimuth = *azimuth;
            scene.light_elevation = elevation.clamp(0.05, 1.52);
            UndoDelta::RestoreLightDirection {
                azimuth: prev_az,
                elevation: prev_el,
            }
        }
        Command::SetShadingMode(mode) => {
            let prev = scene.shading_mode;
            scene.shading_mode = *mode;
            UndoDelta::RestoreShadingMode(prev)
        }
        Command::SetDraftMode(enabled) => {
            let prev = scene.draft_mode;
            scene.draft_mode = *enabled;
            UndoDelta::RestoreDraftMode(prev)
        }
        Command::SetPaletteEntry { index, entry } => {
            if !entry.roughness.is_finite()
                || !entry.metallic.is_finite()
                || !entry.emissive.is_finite()
                || !entry.transmission.is_finite()
                || !entry.ior.is_finite()
                || !entry.wrap_sss_strength.is_finite()
                || entry.sss_tint.iter().any(|c| !c.is_finite())
                || !entry.fresnel_fade_power.is_finite()
                || !entry.dissolve_noise_scale.is_finite()
                || !entry.dissolve_threshold.is_finite()
                || !entry.dissolve_edge_width.is_finite()
                || entry.dissolve_edge_color.iter().any(|c| !c.is_finite())
                || !entry.dissolve_edge_intensity.is_finite()
            {
                return Err(CoreError::OutOfBounds);
            }
            let sanitized = PaletteEntry {
                name: entry.name.clone(),
                color: entry.color,
                roughness: entry.roughness.clamp(0.05, 1.0),
                metallic: entry.metallic.clamp(0.0, 1.0),
                emissive: entry.emissive.clamp(0.0, 20.0),
                transmission: entry.transmission.clamp(0.0, 1.0),
                ior: entry.ior.clamp(1.0, 2.5),
                wrap_sss_strength: entry.wrap_sss_strength.clamp(0.0, 1.0),
                sss_tint: [
                    entry.sss_tint[0].clamp(0.0, 1.0),
                    entry.sss_tint[1].clamp(0.0, 1.0),
                    entry.sss_tint[2].clamp(0.0, 1.0),
                ],
                fresnel_fade_power: entry.fresnel_fade_power.clamp(0.0, 8.0),
                dissolve_noise_scale: entry.dissolve_noise_scale.clamp(0.5, 64.0),
                dissolve_threshold: entry.dissolve_threshold.clamp(0.0, 1.0),
                dissolve_edge_width: entry.dissolve_edge_width.clamp(0.0, 0.5),
                dissolve_edge_color: [
                    entry.dissolve_edge_color[0].clamp(0.0, 1.0),
                    entry.dissolve_edge_color[1].clamp(0.0, 1.0),
                    entry.dissolve_edge_color[2].clamp(0.0, 1.0),
                ],
                dissolve_edge_intensity: entry.dissolve_edge_intensity.clamp(0.0, 20.0),
            };
            let previous = scene.palette.set(*index, sanitized);
            UndoDelta::RestorePaletteEntry {
                index: *index,
                previous,
            }
        }
        Command::CreateGroupNode {
            name,
            transform,
            parent,
        } => {
            if let Some(pid) = *parent {
                if !scene.nodes.contains_key(&pid) {
                    return Err(CoreError::NodeNotFound(pid));
                }
                let _ = validate_parent_depth(scene, pid, None)?;
            }
            let (id, previous_selection) =
                insert_validated_scene_node(scene, name, NodeKind::Group, *parent, *transform)?;
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::DuplicateNode { node_id, name } => {
            let source = scene
                .nodes
                .get(node_id)
                .ok_or(CoreError::NodeNotFound(*node_id))?
                .clone();
            let studio_dup_child_gp = if scene.is_studio_workspace() {
                if let Some(main_gp) = crate::scene::is_node_studio_main_group_root(scene, *node_id)
                {
                    return Err(CoreError::StudioHierarchyViolation(format!(
                        "cannot duplicate Main Group '{}' with DuplicateNode; use CreateStudioGroup or ImportModuleGroup",
                        main_gp.as_str()
                    )));
                }
                if let Some(child_gp) =
                    crate::scene::is_node_studio_child_group_root(scene, *node_id)
                {
                    return Err(CoreError::StudioHierarchyViolation(format!(
                        "cannot duplicate Child Group '{}' with DuplicateNode; use CreateStudioGroup or ImportModuleGroup",
                        child_gp.as_str()
                    )));
                }
                let Some(child_gp) =
                    crate::scene::resolve_studio_child_group_for_node(scene, *node_id)
                else {
                    return Err(CoreError::StudioHierarchyViolation(format!(
                        "cannot duplicate node {} ('{}') outside a registered TesselStudio Child Group",
                        node_id.0, source.name
                    )));
                };
                Some(child_gp)
            } else {
                None
            };
            if source.kind == NodeKind::Light
                && scene.scene_lights.len() >= crate::scene::MAX_SCENE_LIGHT_NODES
            {
                return Err(CoreError::OutOfBounds);
            }
            if source.kind == NodeKind::Decal
                && scene.decals.len() >= crate::scene::MAX_SCENE_DECAL_NODES
            {
                return Err(CoreError::OutOfBounds);
            }
            let next_name = match name {
                Some(custom) => crate::scene::validate_node_name(custom)?,
                None => {
                    let base: String = source
                        .name
                        .chars()
                        .take(crate::scene::MAX_NODE_NAME_LEN.saturating_sub(5))
                        .collect();
                    format!("{base} Copy")
                }
            };
            let id = scene.allocate_node_id();
            let previous_selection = scene.selected_node;
            let mut node = source.clone();
            node.id = id;
            node.name = next_name;
            node.transform.translation += glam::Vec3::new(0.5, 0.0, 0.0);
            scene.nodes.insert(id, node);
            if let Some(child_gp) = studio_dup_child_gp {
                if let Some(entry) = scene.render_refs.get_mut(&child_gp) {
                    entry.member_node_ids.insert(id);
                    entry.dirty = true;
                }
                let _ = scene.recompute_render_ref_bounds(&child_gp);
            }
            if let Some(mesh) = scene.lowpoly_meshes.get(node_id).cloned() {
                scene.lowpoly_meshes.insert(id, mesh);
            }
            if let Some(volume) = scene.voxel_volumes.get(node_id).cloned() {
                scene.voxel_volumes.insert(id, volume);
            }
            if let Some(fb) = scene.voxel_flipbooks.get(node_id).cloned() {
                scene.voxel_flipbooks.insert(id, fb);
            }
            if let Some(mat_ov) = scene.node_material_overrides.get(node_id).copied() {
                scene.node_material_overrides.insert(id, mat_ov);
            }
            if let Some(canvas) = scene.pixel_canvases.get(node_id).cloned() {
                scene.pixel_canvases.insert(id, canvas);
            }
            if let Some(light) = scene.scene_lights.get(node_id).copied() {
                scene.scene_lights.insert(id, light);
            }
            if let Some(decal) = scene.decals.get(node_id).cloned() {
                scene.decals.insert(id, decal);
            }
            if let Some(rig) = scene.character_rig.as_mut() {
                let inherited: Vec<BoneId> = rig
                    .bindings
                    .iter()
                    .filter(|b| b.node_id == *node_id)
                    .map(|b| b.bone_id)
                    .collect();
                for bone_id in inherited {
                    rig.bindings.push(SkinBinding {
                        node_id: id,
                        bone_id,
                    });
                }
                if rig.unrigged_nodes.contains(node_id) {
                    rig.unrigged_nodes.insert(id);
                }
                if rig.smooth_skinned_voxel_nodes.contains(node_id) {
                    rig.smooth_skinned_voxel_nodes.insert(id);
                }
            }
            scene.selected_node = Some(id);
            scene.selected_face = None;
            scene.mesh_selection.clear();
            if source.kind != NodeKind::LowPolyMesh {
                scene.mesh_edit_mode = crate::mesh::MeshEditMode::Object;
            }
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::RenameNode { node_id, name } => {
            let validated = crate::scene::validate_node_name(name)?;
            let node = scene
                .nodes
                .get_mut(node_id)
                .ok_or(CoreError::NodeNotFound(*node_id))?;
            let previous = std::mem::replace(&mut node.name, validated);
            UndoDelta::RestoreNodeName {
                node_id: *node_id,
                previous,
            }
        }
        Command::ClearScene => {
            let node_ids: Vec<NodeId> = scene.nodes.keys().copied().collect();
            let mut deltas = Vec::with_capacity(node_ids.len() + 2);
            for id in node_ids {
                deltas.push(Command::DeleteNode(id).apply(scene)?);
            }
            let prev_rig = scene.character_rig.take();
            if prev_rig.is_some() {
                deltas.push(UndoDelta::RestoreCharacterRig(prev_rig));
            }
            if !scene.scene_animation.is_empty() {
                let prev_sa = std::mem::take(&mut scene.scene_animation);
                deltas.push(UndoDelta::RestoreSceneAnimation(Box::new(prev_sa)));
            }
            let prev_selected_bone = scene.selected_bone.take();
            if prev_selected_bone.is_some() {
                deltas.push(UndoDelta::RestoreSelectedBone(prev_selected_bone));
            }
            if !scene.reference_planes.is_empty() {
                let prev_planes = std::mem::take(&mut scene.reference_planes);
                deltas.push(UndoDelta::RestoreReferencePlanes(prev_planes));
            }
            scene.selected_node = None;
            scene.selected_face = None;
            scene.mesh_selection.clear();
            scene.mesh_edit_mode = crate::mesh::MeshEditMode::Object;
            UndoDelta::Transaction(deltas)
        }
        Command::ResetCharacterPose => {
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            for bone in &mut rig.bones {
                bone.pose_local = bone.rest_local;
            }
            rig.morph_weights.clear();
            rig.node_transform_overrides.clear();
            rig.playback_time = 0.0;
            rig.playing = false;
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::SetNodeExtras { node_id, extras } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            let previous = if extras.is_empty() {
                scene.node_extras.remove(node_id)
            } else {
                scene.node_extras.insert(*node_id, extras.clone())
            };
            UndoDelta::RestoreNodeExtras {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetCollisionHull { node_id, hull } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            if let Some(h) = hull {
                let valid = match h {
                    crate::mesh::CollisionHull::Box {
                        half_extents,
                        offset,
                    } => {
                        half_extents.iter().all(|v| v.is_finite() && *v > 0.0)
                            && offset.iter().all(|v| v.is_finite())
                    }
                    crate::mesh::CollisionHull::Capsule {
                        radius,
                        height,
                        offset,
                    } => {
                        radius.is_finite()
                            && *radius > 0.0
                            && height.is_finite()
                            && *height > 0.0
                            && offset.iter().all(|v| v.is_finite())
                    }
                    crate::mesh::CollisionHull::ConvexHull { points } => {
                        !points.is_empty()
                            && points.len() <= 4096
                            && points.iter().all(|p| p.iter().all(|v| v.is_finite()))
                    }
                };
                if !valid {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let previous = match hull {
                Some(h) => scene.collision_hulls.insert(*node_id, h.clone()),
                None => scene.collision_hulls.remove(node_id),
            };
            UndoDelta::RestoreCollisionHull {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetMeshInstances {
            node_id,
            transforms,
        } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            if transforms.len() > 4096
                || transforms.iter().any(|t| {
                    !t.translation.is_finite() || !t.rotation.is_finite() || !t.scale.is_finite()
                })
            {
                return Err(CoreError::OutOfBounds);
            }
            let previous = if transforms.is_empty() {
                scene.mesh_instances.remove(node_id)
            } else {
                scene.mesh_instances.insert(*node_id, transforms.clone())
            };
            UndoDelta::RestoreMeshInstances {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetMeshInstanceTints { node_id, tints } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            if tints.len() > 4096
                || tints
                    .iter()
                    .any(|c| c.iter().any(|v| !v.is_finite() || *v < 0.0 || *v > 4.0))
            {
                return Err(CoreError::OutOfBounds);
            }
            let sanitized: Vec<[f32; 4]> = tints
                .iter()
                .map(|c| {
                    [
                        c[0].clamp(0.0, 2.0),
                        c[1].clamp(0.0, 2.0),
                        c[2].clamp(0.0, 2.0),
                        c[3].clamp(0.0, 1.0),
                    ]
                })
                .collect();
            let previous = if sanitized.is_empty() {
                scene.mesh_instance_tints.remove(node_id)
            } else {
                scene.mesh_instance_tints.insert(*node_id, sanitized)
            };
            UndoDelta::RestoreMeshInstanceTints {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetLookDevPreset { preset } => {
            let prev = scene.lookdev_preset;
            scene.lookdev_preset = *preset;
            UndoDelta::RestoreLookDevPreset(prev)
        }
        Command::SaveCameraBookmark { bookmark } => {
            if bookmark.name.trim().is_empty()
                || !bookmark.target.iter().all(|v| v.is_finite())
                || !bookmark.yaw.is_finite()
                || !bookmark.pitch.is_finite()
                || !bookmark.distance.is_finite()
                || bookmark.distance <= 0.0
            {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.camera_bookmarks.clone();
            if let Some(existing) = scene
                .camera_bookmarks
                .iter_mut()
                .find(|b| b.name == bookmark.name)
            {
                *existing = bookmark.clone();
            } else {
                scene.camera_bookmarks.push(bookmark.clone());
            }
            UndoDelta::RestoreCameraBookmarks(prev)
        }
        Command::DeleteCameraBookmark { index } => {
            if *index >= scene.camera_bookmarks.len() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.camera_bookmarks.clone();
            scene.camera_bookmarks.remove(*index);
            UndoDelta::RestoreCameraBookmarks(prev)
        }
        Command::AddReferenceImagePlane { plane } => {
            if plane.name.trim().is_empty()
                || plane.path.trim().is_empty()
                || plane.path.contains('\0')
                || plane.path.split(['/', '\\']).any(|seg| seg == "..")
                || scene.reference_planes.len() >= crate::scene::MAX_REFERENCE_IMAGE_PLANES
                || !plane.position.iter().all(|v| v.is_finite())
                || !plane.size.iter().all(|v| v.is_finite() && *v > 0.0)
                || !plane.opacity.is_finite()
                || !(0.0..=1.0).contains(&plane.opacity)
            {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.reference_planes.clone();
            scene.reference_planes.push(plane.clone());
            UndoDelta::RestoreReferencePlanes(prev)
        }
        Command::RemoveReferenceImagePlane { index } => {
            if *index >= scene.reference_planes.len() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.reference_planes.clone();
            scene.reference_planes.remove(*index);
            UndoDelta::RestoreReferencePlanes(prev)
        }
        Command::SetNprLookParams { params } => {
            if !params.hatching_strength.is_finite()
                || !(0.0..=1.0).contains(&params.hatching_strength)
                || !params.bloom_strength.is_finite()
                || !(0.0..=2.0).contains(&params.bloom_strength)
                || (params.msaa_samples != 1 && params.msaa_samples != 4)
            {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.npr_look;
            let prev_pp = scene.post_process;
            scene.npr_look = *params;
            if params.bloom_strength > 0.0 {
                scene.post_process.bloom_enabled = true;
                scene.post_process.bloom_intensity = params.bloom_strength;
            } else if prev.bloom_strength > 0.0 {
                scene.post_process.bloom_enabled = false;
            }
            UndoDelta::RestoreNprLookParams {
                previous: prev,
                previous_post_process: prev_pp,
            }
        }
        Command::SetPostProcess(settings) => {
            let validated = settings.validated()?;
            let previous = scene.post_process;
            let previous_npr_bloom = scene.npr_look.bloom_strength;
            scene.post_process = validated;
            scene.npr_look.bloom_strength = if validated.bloom_enabled {
                validated.bloom_intensity.clamp(0.0, 2.0)
            } else {
                0.0
            };
            UndoDelta::RestorePostProcess {
                previous,
                previous_npr_bloom,
            }
        }
        Command::SetSumieSettings(settings) => {
            let validated = settings.validated()?;
            let previous = scene.sumie;
            scene.sumie = validated;
            UndoDelta::RestoreSumieSettings(previous)
        }
        Command::SetEnvironmentSettings(settings) => {
            let validated = settings.validated()?;
            let previous = scene.environment;
            scene.environment = validated;
            UndoDelta::RestoreEnvironmentSettings(previous)
        }
        Command::SetLightingSettings(settings) => {
            let validated = settings.validated()?;
            let previous = scene.lighting;
            scene.lighting = validated;
            UndoDelta::RestoreLightingSettings(previous)
        }
        Command::AddLightNode {
            name,
            light,
            transform,
            parent,
        } => {
            if scene.scene_lights.len() >= crate::scene::MAX_SCENE_LIGHT_NODES {
                return Err(CoreError::OutOfBounds);
            }
            validate_transform_finite(transform)?;
            let validated_light = light.validated()?;
            if let Some(pid) = *parent {
                if !scene.nodes.contains_key(&pid) {
                    return Err(CoreError::NodeNotFound(pid));
                }
                let _ = validate_parent_depth(scene, pid, None)?;
            }
            let mut sanitized_transform = *transform;
            sanitized_transform.rotation =
                crate::character::safe_quat_normalize(sanitized_transform.rotation);
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::Light,
                *parent,
                sanitized_transform,
            )?;
            scene.scene_lights.insert(id, validated_light);
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::UpdateLightNode { node_id, light } => {
            let validated_light = light.validated()?;
            let Some(existing) = scene.scene_lights.get_mut(node_id) else {
                if scene.nodes.contains_key(node_id) {
                    return Err(CoreError::LightNotFound(*node_id));
                }
                return Err(CoreError::NodeNotFound(*node_id));
            };
            let previous = *existing;
            *existing = validated_light;
            UndoDelta::RestoreLightNode {
                node_id: *node_id,
                previous,
            }
        }
        Command::AddDecalNode {
            name,
            decal,
            transform,
            parent,
        } => {
            if scene.decals.len() >= crate::scene::MAX_SCENE_DECAL_NODES {
                return Err(CoreError::OutOfBounds);
            }
            validate_transform_finite(transform)?;
            let validated_decal = decal.clone().validated()?;
            if let Some(pid) = *parent {
                if !scene.nodes.contains_key(&pid) {
                    return Err(CoreError::NodeNotFound(pid));
                }
                let _ = validate_parent_depth(scene, pid, None)?;
            }
            let mut sanitized_transform = *transform;
            sanitized_transform.rotation =
                crate::character::safe_quat_normalize(sanitized_transform.rotation);
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::Decal,
                *parent,
                sanitized_transform,
            )?;
            scene.decals.insert(id, validated_decal);
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::UpdateDecalNode { node_id, decal } => {
            let validated_decal = decal.clone().validated()?;
            let Some(existing) = scene.decals.get_mut(node_id) else {
                if scene.nodes.contains_key(node_id) {
                    return Err(CoreError::DecalNotFound(*node_id));
                }
                return Err(CoreError::NodeNotFound(*node_id));
            };
            let previous = std::mem::replace(existing, validated_decal);
            UndoDelta::RestoreDecalNode {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetDecalTexture {
            texture_id,
            texture,
            normal_map,
        } => {
            let trimmed = texture_id.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > crate::scene::MAX_DECAL_TEXTURE_ID_LEN
                || trimmed.chars().any(char::is_control)
            {
                return Err(CoreError::OutOfBounds);
            }
            for opt_tex in [texture.as_ref(), normal_map.as_ref()]
                .into_iter()
                .flatten()
            {
                if opt_tex.width == 0
                    || opt_tex.height == 0
                    || opt_tex.width > crate::mesh::MAX_MESH_TEX_SIZE
                    || opt_tex.height > crate::mesh::MAX_MESH_TEX_SIZE
                {
                    return Err(CoreError::OutOfBounds);
                }
                let expected = (opt_tex.width as usize)
                    .checked_mul(opt_tex.height as usize)
                    .and_then(|n| n.checked_mul(4))
                    .ok_or(CoreError::OutOfBounds)?;
                if opt_tex.rgba.len() != expected {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let key = trimmed.to_string();
            let previous_texture = match texture {
                Some(tex) => scene.decal_textures.insert(key.clone(), tex.clone()),
                None => scene.decal_textures.remove(&key),
            };
            let previous_normal_map = match normal_map {
                Some(nm) => scene.decal_normal_maps.insert(key.clone(), nm.clone()),
                None => scene.decal_normal_maps.remove(&key),
            };
            UndoDelta::RestoreDecalTexture {
                texture_id: key,
                previous_texture,
                previous_normal_map,
            }
        }
        Command::SetNodeMaterialOverride {
            node_id,
            override_data,
        } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            let validated = match override_data {
                Some(ov) => {
                    let v = ov.validated()?;
                    if v.is_identity() {
                        None
                    } else {
                        Some(v)
                    }
                }
                None => None,
            };
            let previous = match validated {
                Some(v) => scene.node_material_overrides.insert(*node_id, v),
                None => scene.node_material_overrides.remove(node_id),
            };
            UndoDelta::RestoreNodeMaterialOverride {
                node_id: *node_id,
                previous,
            }
        }
        Command::RemapPaletteIndex {
            from,
            to,
            remove_source,
        } => {
            if scene.palette.get(*to).is_none() {
                return Err(CoreError::OutOfBounds);
            }
            let mut voxel_coords = Vec::new();
            let mut mesh_faces = Vec::new();
            let mut pixel_cells = Vec::new();
            if *from != *to {
                for (&nid, vol) in scene.voxel_volumes.iter_mut() {
                    let matching: Vec<VoxelCoord> = vol
                        .iter_voxels()
                        .into_iter()
                        .filter_map(|(coord, idx)| (idx == *from).then_some(coord))
                        .collect();
                    for coord in matching {
                        let _ = vol.set(coord, Some(*to));
                        voxel_coords.push((nid, coord));
                    }
                }
                for (&nid, mesh_arc) in scene.lowpoly_meshes.iter_mut() {
                    if !mesh_arc.faces.iter().any(|f| f.material == *from) {
                        continue;
                    }
                    let mesh = LowPolyMesh::cow_mut(mesh_arc);
                    let mut touched = false;
                    for (fi, face) in mesh.faces.iter_mut().enumerate() {
                        if face.material == *from {
                            face.material = *to;
                            mesh_faces.push((nid, fi));
                            touched = true;
                        }
                    }
                    if touched {
                        mesh.mark_dirty();
                    }
                }
                for (&nid, canvas) in scene.pixel_canvases.iter_mut() {
                    let mut touched = false;
                    for (fi, frame) in canvas.frames.iter_mut().enumerate() {
                        for (li, layer) in frame.layers.iter_mut().enumerate() {
                            for (pi, cell) in layer.pixels_mut().iter_mut().enumerate() {
                                if *cell == Some(*from) {
                                    *cell = Some(*to);
                                    pixel_cells.push((nid, fi, li, pi));
                                    touched = true;
                                }
                            }
                        }
                    }
                    if touched {
                        canvas.mark_full_dirty();
                    }
                }
            }
            let previous_active_color = scene.active_color;
            if scene.active_color == *from {
                scene.active_color = *to;
            }
            let removed_entry = if *remove_source && *from != *to {
                scene.palette.remove(*from)
            } else {
                None
            };
            UndoDelta::RestorePaletteRemap {
                from: *from,
                voxel_coords,
                mesh_faces,
                pixel_cells,
                previous_active_color,
                removed_entry,
            }
        }
        Command::PruneUnusedPalette => {
            let used = scene.collect_used_palette_indices();
            let to_remove: Vec<PaletteIndex> = scene
                .palette
                .iter()
                .map(|(&idx, _)| idx)
                .filter(|idx| !used.contains(idx))
                .collect();
            let mut removed = Vec::with_capacity(to_remove.len());
            for idx in to_remove {
                if let Some(entry) = scene.palette.remove(idx) {
                    removed.push((idx, entry));
                }
            }
            UndoDelta::RestorePrunedPalette(removed)
        }
        Command::InsertPrefabSubtree {
            nodes,
            palette_entries,
            root_transform,
            overwrite_palette,
        } => {
            if nodes.is_empty() || nodes.len() > 2048 {
                return Err(CoreError::OutOfBounds);
            }
            if let Some(rt) = root_transform {
                validate_transform_finite(rt)?;
            }
            // Pre-validate all node names, local IDs, parent references, and transforms before mutating.
            let mut local_ids = std::collections::BTreeSet::new();
            let mut parent_map = std::collections::BTreeMap::new();
            let mut incoming_lights = 0usize;
            for entry in nodes {
                let _ = crate::scene::validate_node_name(&entry.name)?;
                if !local_ids.insert(entry.local_id) {
                    return Err(CoreError::OutOfBounds);
                }
                validate_transform_finite(&entry.transform)?;
                if let Some(ov) = entry.material_override {
                    let _ = ov.validated()?;
                }
                if let Some(light) = entry.scene_light {
                    if entry.kind != NodeKind::Light {
                        return Err(CoreError::OutOfBounds);
                    }
                    let _ = light.validated()?;
                }
                if let Some(decal) = &entry.decal {
                    if entry.kind != NodeKind::Decal {
                        return Err(CoreError::OutOfBounds);
                    }
                    let _ = decal.clone().validated()?;
                }
                if entry.kind == NodeKind::Light {
                    incoming_lights = incoming_lights.saturating_add(1);
                }
                parent_map.insert(entry.local_id, entry.parent_local_id);
            }
            if scene.scene_lights.len().saturating_add(incoming_lights)
                > crate::scene::MAX_SCENE_LIGHT_NODES
            {
                return Err(CoreError::OutOfBounds);
            }
            // Verify every parent exists and hierarchy is acyclic & within MAX_NODE_HIERARCHY_DEPTH.
            for &lid in &local_ids {
                let mut curr = parent_map.get(&lid).copied().flatten();
                let mut hops = 0usize;
                while let Some(pid) = curr {
                    if !local_ids.contains(&pid)
                        || pid == lid
                        || hops + 1 >= crate::scene::MAX_NODE_HIERARCHY_DEPTH
                    {
                        return Err(CoreError::OutOfBounds);
                    }
                    curr = parent_map.get(&pid).copied().flatten();
                    hops += 1;
                }
            }

            let mut previous_palette = Vec::new();
            for (idx, entry) in palette_entries {
                if *overwrite_palette || scene.palette.get(*idx).is_none() {
                    let prev = scene.palette.set(*idx, entry.clone());
                    previous_palette.push((*idx, prev));
                }
            }

            let previous_selection = scene.selected_node;
            let mut id_map = std::collections::BTreeMap::new();
            let mut inserted_ids = Vec::with_capacity(nodes.len());
            for entry in nodes {
                let new_id = scene.allocate_node_id();
                id_map.insert(entry.local_id, new_id);
                inserted_ids.push(new_id);
            }

            let mut root_id = None;
            for entry in nodes {
                let Some(&new_id) = id_map.get(&entry.local_id) else {
                    return Err(CoreError::OutOfBounds);
                };
                let mapped_parent = match entry.parent_local_id {
                    Some(pid) => Some(*id_map.get(&pid).ok_or(CoreError::OutOfBounds)?),
                    None => {
                        if root_id.is_none() {
                            root_id = Some(new_id);
                        }
                        None
                    }
                };
                let transform = if mapped_parent.is_none() {
                    root_transform.unwrap_or(entry.transform)
                } else {
                    entry.transform
                };
                let valid_name = crate::scene::validate_node_name(&entry.name)?;
                scene.nodes.insert(
                    new_id,
                    SceneNode {
                        id: new_id,
                        name: valid_name,
                        kind: entry.kind,
                        visible: entry.visible,
                        parent: mapped_parent,
                        transform,
                    },
                );
                if let Some(mesh) = &entry.lowpoly_mesh {
                    scene.lowpoly_meshes.insert(new_id, Arc::new(mesh.clone()));
                }
                if let Some(vol) = &entry.voxel_volume {
                    scene.voxel_volumes.insert(new_id, vol.clone());
                }
                if let Some(canvas) = &entry.pixel_canvas {
                    scene.pixel_canvases.insert(new_id, canvas.clone());
                }
                if let Some(ov) = entry.material_override {
                    let v = ov.validated()?;
                    if !v.is_identity() {
                        scene.node_material_overrides.insert(new_id, v);
                    }
                }
                if let Some(ext) = &entry.extras {
                    scene.node_extras.insert(new_id, ext.clone());
                }
                if let Some(hull) = &entry.collision_hull {
                    scene.collision_hulls.insert(new_id, hull.clone());
                }
                if let Some(inst) = &entry.mesh_instances {
                    scene.mesh_instances.insert(new_id, inst.clone());
                }
                if entry.kind == NodeKind::Light {
                    let light = entry.scene_light.unwrap_or_default().validated()?;
                    scene.scene_lights.insert(new_id, light);
                }
                if entry.kind == NodeKind::Decal {
                    let decal = entry.decal.clone().unwrap_or_default().validated()?;
                    scene.decals.insert(new_id, decal);
                }
            }
            scene.selected_node = root_id.or_else(|| inserted_ids.first().copied());
            UndoDelta::RemovePrefabSubtree {
                inserted_ids,
                previous_selection,
                previous_palette,
            }
        }
        Command::ReplaceSceneState(next_scene) => {
            let previous = std::sync::Arc::new(scene.clone());
            scene.replace_preserving_uid((**next_scene).clone());
            UndoDelta::RestoreSceneState(previous)
        }
        Command::SetViewRenderer { active, helper } => {
            let previous = scene.view_renderer;
            scene.view_renderer.active = *active;
            if let Some(h) = helper {
                scene.view_renderer.active_helper = *h;
            }
            UndoDelta::RestoreViewRenderer(previous)
        }
        Command::SetStudioRenderConfig(config) => {
            let validated = config.validated()?;
            let previous = scene.studio_render_config;
            scene.studio_render_config = validated;
            UndoDelta::RestoreStudioRenderConfig(previous)
        }
        Command::UpsertRenderRef(entry) => {
            entry.validated()?;
            if entry.group_path.is_studio_group() {
                if !entry.group_path.is_studio_main_group()
                    && !entry.group_path.is_studio_direct_child_group()
                {
                    return Err(CoreError::StudioHierarchyViolation(format!(
                        "studio group path '{}' must be a Main Group ('group-scenes/<main>') or Child Group ('group-scenes/<main>/<child>')",
                        entry.group_path.as_str()
                    )));
                }
                if entry.group_path.is_studio_main_group() {
                    for &nid in &entry.member_node_ids {
                        let non_self = Some(nid) != entry.root_node_id;
                        let non_group = scene
                            .nodes
                            .get(&nid)
                            .is_some_and(|n| n.kind != NodeKind::Group);
                        if non_self || non_group {
                            return Err(CoreError::StudioHierarchyViolation(format!(
                                "Main Group '{}' cannot directly own object node {}; place objects inside a Child Group ('group-scenes/<main>/<child>')",
                                entry.group_path.as_str(),
                                nid.0
                            )));
                        }
                    }
                }
            }
            let op = format!("upsert_render_ref({})", entry.type_file.as_str());
            crate::scene::studio::validate_render_ref_members_for_type_file(
                scene,
                entry,
                entry.type_file,
                &op,
            )?;
            let group_path = entry.group_path.clone();
            let previous = scene.render_refs.insert(group_path.clone(), entry.clone());
            UndoDelta::RestoreRenderRef {
                group_path,
                previous,
            }
        }
        Command::RemoveRenderRef(group_path) => {
            let previous = scene
                .render_refs
                .remove(group_path)
                .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
            UndoDelta::RestoreRenderRef {
                group_path: group_path.clone(),
                previous: Some(previous),
            }
        }
        Command::SetGroupTypeFile {
            group_path,
            type_file,
        } => {
            crate::scene::validate_group_type_file_transition(scene, group_path, *type_file)?;
            let entry_mut = scene
                .render_refs
                .get_mut(group_path)
                .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
            let previous = entry_mut.type_file;
            entry_mut.type_file = *type_file;
            entry_mut.dirty = true;
            UndoDelta::RestoreGroupTypeFile {
                group_path: group_path.clone(),
                previous,
            }
        }
        Command::ImportModuleGroup {
            group_path,
            type_file,
            nodes,
            palette_entries,
            root_parent,
            root_transform,
            rig,
            replace_existing_rig,
            render_ref_template,
            create_main_group,
        } => {
            if nodes.is_empty() || nodes.len() > 2048 {
                return Err(CoreError::OutOfBounds);
            }
            let main_group_plan: Option<(crate::scene::GroupPath, Option<String>)> = if group_path
                .is_single_asset_root()
            {
                if create_main_group.is_some() {
                    return Err(CoreError::InvalidGroupPath(
                        "standalone group-scene import cannot create a studio Main Group".into(),
                    ));
                }
                None
            } else if group_path.is_studio_group() {
                if !group_path.is_studio_direct_child_group() {
                    return Err(CoreError::InvalidGroupPath(format!(
                            "studio module import must target a Child Group 'group-scenes/<main>/<child>', got '{}'",
                            group_path.as_str()
                        )));
                }
                let main_gp = group_path
                    .parent()
                    .filter(|p| p.is_studio_main_group())
                    .ok_or_else(|| CoreError::InvalidGroupPath(group_path.to_string()))?;

                // Studio imports must wrap all imported objects under a single Child Group anchor.
                let mut root_iter = nodes.iter().filter(|n| n.parent_local_id.is_none());
                let single_group_root = matches!(
                    (root_iter.next(), root_iter.next()),
                    (Some(first), None) if first.kind == NodeKind::Group
                );
                if !single_group_root {
                    return Err(CoreError::InvalidGroupPath(
                            "studio module import must wrap all imported objects under a single Child Group anchor node"
                                .into(),
                        ));
                }

                if let Some(raw_main_name) = create_main_group {
                    let validated_main_name = crate::scene::validate_node_name(raw_main_name)?;
                    if root_parent.is_some() {
                        return Err(CoreError::InvalidGroupPath(
                            "studio import creating a Main Group cannot specify root_parent".into(),
                        ));
                    }
                    if scene
                        .render_refs
                        .get(&main_gp)
                        .is_some_and(|e| e.root_node_id.is_some())
                    {
                        return Err(CoreError::InvalidGroupPath(format!(
                            "studio Main Group '{}' already exists",
                            main_gp.as_str()
                        )));
                    }
                    Some((main_gp, Some(validated_main_name)))
                } else {
                    let existing_main = scene
                        .render_refs
                        .get(&main_gp)
                        .ok_or_else(|| CoreError::RenderRefNotFound(main_gp.to_string()))?;
                    if let Some(existing_rid) = existing_main.root_node_id {
                        if *root_parent != Some(existing_rid) {
                            return Err(CoreError::InvalidGroupPath(format!(
                                "studio Child Group '{}' must attach to Main Group '{}' root node",
                                group_path.as_str(),
                                main_gp.as_str()
                            )));
                        }
                        let valid_anchor = scene
                            .nodes
                            .get(&existing_rid)
                            .is_some_and(|n| n.kind == NodeKind::Group && n.parent.is_none());
                        if !valid_anchor {
                            return Err(CoreError::InvalidGroupPath(format!(
                                "studio Main Group '{}' root node must be a top-level Group node",
                                main_gp.as_str()
                            )));
                        }
                    } else if root_parent.is_some() {
                        return Err(CoreError::InvalidGroupPath(format!(
                            "studio Main Group '{}' has no root node to attach to",
                            main_gp.as_str()
                        )));
                    }
                    Some((main_gp, None))
                }
            } else {
                return Err(CoreError::InvalidGroupPath(group_path.to_string()));
            };
            if let Some(existing) = scene.render_refs.get(group_path) {
                if existing.type_file != *type_file {
                    return Err(CoreError::GroupTypeMismatch {
                        group_path: group_path.to_string(),
                        expected: existing.type_file.to_string(),
                        kind: nodes[0].kind,
                    });
                }
            }
            if let Some(rt) = root_transform {
                validate_transform_finite(rt)?;
            }
            let parent_depth = if create_main_group.is_some() {
                1
            } else if let Some(rp) = *root_parent {
                if !scene.nodes.contains_key(&rp) {
                    return Err(CoreError::NodeNotFound(rp));
                }
                validate_parent_depth(scene, rp, None)? + 1
            } else {
                0
            };
            if let Some(incoming_rig) = rig {
                if !type_file.allows_node_kind(NodeKind::RigRoot) {
                    return Err(CoreError::GroupTypeMismatch {
                        group_path: group_path.to_string(),
                        expected: type_file.to_string(),
                        kind: NodeKind::RigRoot,
                    });
                }
                let mut probe_rig = (**incoming_rig).clone();
                probe_rig.validate_and_sanitize()?;
            }
            if let Some(tpl) = render_ref_template {
                tpl.validated()?;
            }

            // Pre-validate every incoming node before mutating SceneState.
            let mut local_ids = std::collections::BTreeSet::new();
            let mut parent_map = std::collections::BTreeMap::new();
            let mut incoming_lights = 0usize;
            for entry in nodes {
                let _ = crate::scene::validate_node_name(&entry.name)?;
                if !local_ids.insert(entry.local_id) {
                    return Err(CoreError::OutOfBounds);
                }
                if !type_file.allows_node_kind(entry.kind) {
                    return Err(CoreError::GroupTypeMismatch {
                        group_path: group_path.to_string(),
                        expected: type_file.to_string(),
                        kind: entry.kind,
                    });
                }
                validate_transform_finite(&entry.transform)?;
                if let Some(ov) = entry.material_override {
                    let _ = ov.validated()?;
                }
                if let Some(light) = entry.scene_light {
                    if entry.kind != NodeKind::Light {
                        return Err(CoreError::OutOfBounds);
                    }
                    let _ = light.validated()?;
                }
                if let Some(decal) = &entry.decal {
                    if entry.kind != NodeKind::Decal {
                        return Err(CoreError::OutOfBounds);
                    }
                    let _ = decal.clone().validated()?;
                }
                if entry.kind == NodeKind::Light {
                    incoming_lights = incoming_lights.saturating_add(1);
                }
                parent_map.insert(entry.local_id, entry.parent_local_id);
            }
            if scene.scene_lights.len().saturating_add(incoming_lights)
                > crate::scene::MAX_SCENE_LIGHT_NODES
            {
                return Err(CoreError::OutOfBounds);
            }
            for &lid in &local_ids {
                let mut curr = parent_map.get(&lid).copied().flatten();
                let mut hops = 0usize;
                while let Some(pid) = curr {
                    if !local_ids.contains(&pid)
                        || pid == lid
                        || parent_depth + hops + 1 >= crate::scene::MAX_NODE_HIERARCHY_DEPTH
                    {
                        return Err(CoreError::OutOfBounds);
                    }
                    curr = parent_map.get(&pid).copied().flatten();
                    hops += 1;
                }
            }

            let mut previous_palette = Vec::new();
            for (idx, entry) in palette_entries {
                if scene.palette.get(*idx).is_none() {
                    let prev = scene.palette.set(*idx, entry.clone());
                    previous_palette.push((*idx, prev));
                }
            }

            let previous_selection = scene.selected_node;
            let previous_render_ref = scene.render_refs.get(group_path).cloned().map(Box::new);
            let main_group_path = main_group_plan.as_ref().map(|(mgp, _)| mgp.clone());
            let previous_main_render_ref = main_group_path
                .as_ref()
                .and_then(|mgp| scene.render_refs.get(mgp).cloned())
                .map(Box::new);

            let mut inserted_ids =
                Vec::with_capacity(nodes.len() + usize::from(create_main_group.is_some()));
            let (effective_root_parent, effective_child_root_transform) =
                if let Some((ref main_gp, Some(ref main_name))) = main_group_plan {
                    let main_id = scene.allocate_node_id();
                    inserted_ids.push(main_id);
                    let mut main_transform = root_transform.unwrap_or_default();
                    main_transform.rotation =
                        crate::character::safe_quat_normalize(main_transform.rotation);
                    scene.nodes.insert(
                        main_id,
                        SceneNode {
                            id: main_id,
                            name: main_name.clone(),
                            kind: NodeKind::Group,
                            visible: true,
                            parent: None,
                            transform: main_transform,
                        },
                    );
                    if let Some(existing_main) = scene.render_refs.get_mut(main_gp) {
                        existing_main.root_node_id = Some(main_id);
                        existing_main.member_node_ids.insert(main_id);
                        existing_main.dirty = true;
                    } else {
                        let mut main_ref =
                            crate::scene::RenderRefEntry::new(main_gp.clone(), *type_file);
                        main_ref.root_node_id = Some(main_id);
                        main_ref.member_node_ids.insert(main_id);
                        main_ref.dirty = true;
                        scene.render_refs.insert(main_gp.clone(), main_ref);
                    }
                    (Some(main_id), None)
                } else {
                    (*root_parent, *root_transform)
                };

            let mut id_map = std::collections::BTreeMap::new();
            let mut child_inserted_ids = Vec::with_capacity(nodes.len());
            for entry in nodes {
                let new_id = scene.allocate_node_id();
                id_map.insert(entry.local_id, new_id);
                inserted_ids.push(new_id);
                child_inserted_ids.push(new_id);
            }

            let mut root_id = None;
            for entry in nodes {
                let Some(&new_id) = id_map.get(&entry.local_id) else {
                    return Err(CoreError::OutOfBounds);
                };
                let (mapped_parent, is_module_root) = match entry.parent_local_id {
                    Some(pid) => (
                        Some(*id_map.get(&pid).ok_or(CoreError::OutOfBounds)?),
                        false,
                    ),
                    None => {
                        if root_id.is_none() {
                            root_id = Some(new_id);
                        }
                        (effective_root_parent, true)
                    }
                };
                let mut transform = if is_module_root {
                    effective_child_root_transform.unwrap_or(entry.transform)
                } else {
                    entry.transform
                };
                transform.rotation = crate::character::safe_quat_normalize(transform.rotation);
                let valid_name = crate::scene::validate_node_name(&entry.name)?;
                scene.nodes.insert(
                    new_id,
                    SceneNode {
                        id: new_id,
                        name: valid_name,
                        kind: entry.kind,
                        visible: entry.visible,
                        parent: mapped_parent,
                        transform,
                    },
                );
                if let Some(mesh) = &entry.lowpoly_mesh {
                    scene.lowpoly_meshes.insert(new_id, Arc::new(mesh.clone()));
                }
                if let Some(vol) = &entry.voxel_volume {
                    scene.voxel_volumes.insert(new_id, vol.clone());
                }
                if let Some(canvas) = &entry.pixel_canvas {
                    scene.pixel_canvases.insert(new_id, canvas.clone());
                }
                if let Some(ov) = entry.material_override {
                    let v = ov.validated()?;
                    if !v.is_identity() {
                        scene.node_material_overrides.insert(new_id, v);
                    }
                }
                if let Some(ext) = &entry.extras {
                    scene.node_extras.insert(new_id, ext.clone());
                }
                if let Some(hull) = &entry.collision_hull {
                    scene.collision_hulls.insert(new_id, hull.clone());
                }
                if let Some(inst) = &entry.mesh_instances {
                    scene.mesh_instances.insert(new_id, inst.clone());
                }
                if entry.kind == NodeKind::Light {
                    let light = entry.scene_light.unwrap_or_default().validated()?;
                    scene.scene_lights.insert(new_id, light);
                }
                if entry.kind == NodeKind::Decal {
                    let decal = entry.decal.clone().unwrap_or_default().validated()?;
                    scene.decals.insert(new_id, decal);
                }
            }

            let mut rig_was_modified = false;
            let mut previous_rig = None;
            if let Some(incoming_rig) = rig {
                if scene.character_rig.is_none() || *replace_existing_rig {
                    let mut remapped_rig = (**incoming_rig).clone();
                    remapped_rig.remap_node_ids(&id_map);
                    remapped_rig.validate_and_sanitize()?;
                    previous_rig = scene.character_rig.take().map(Box::new);
                    scene.character_rig = Some(remapped_rig);
                    rig_was_modified = true;
                }
            }

            if let Some(existing) = scene.render_refs.get_mut(group_path) {
                if existing.root_node_id.is_none() {
                    existing.root_node_id = root_id;
                }
                for &nid in &child_inserted_ids {
                    existing.member_node_ids.insert(nid);
                }
                existing.dirty = true;
            } else {
                let mut ref_entry = render_ref_template.as_deref().cloned().unwrap_or_else(|| {
                    crate::scene::RenderRefEntry::new(group_path.clone(), *type_file)
                });
                ref_entry.group_path = group_path.clone();
                ref_entry.type_file = *type_file;
                ref_entry.root_node_id = root_id;
                ref_entry.member_node_ids = child_inserted_ids.iter().copied().collect();
                ref_entry.dirty = true;
                scene.render_refs.insert(group_path.clone(), ref_entry);
            }
            let _ = scene.recompute_render_ref_bounds(group_path);
            if let Some(ref mgp) = main_group_path {
                let _ = scene.recompute_render_ref_bounds(mgp);
            }
            scene.selected_node = root_id.or_else(|| inserted_ids.first().copied());

            UndoDelta::RemoveImportedModuleGroup {
                inserted_ids,
                group_path: group_path.clone(),
                previous_render_ref,
                main_group_path,
                previous_main_render_ref,
                previous_selection,
                previous_palette,
                previous_rig,
                rig_was_modified,
            }
        }
        Command::SetStudioWorkspace(enabled) => {
            let previous = scene.studio_workspace;
            scene.studio_workspace = *enabled;
            UndoDelta::RestoreStudioWorkspace(previous)
        }
        Command::CreateStudioGroup {
            group_path,
            name,
            type_file,
            transform,
        } => {
            validate_transform_finite(transform)?;
            let valid_name = crate::scene::validate_node_name(name)?;
            if !group_path.is_studio_main_group() && !group_path.is_studio_direct_child_group() {
                return Err(CoreError::StudioHierarchyViolation(format!(
                    "CreateStudioGroup requires 'group-scenes/<main>' or 'group-scenes/<main>/<child>', got '{}'",
                    group_path.as_str()
                )));
            }
            if scene.render_refs.contains_key(group_path) {
                return Err(CoreError::StudioHierarchyViolation(format!(
                    "studio group '{}' already exists",
                    group_path.as_str()
                )));
            }
            let parent_node = if group_path.is_studio_direct_child_group() {
                let main_gp = group_path
                    .parent()
                    .filter(|p| p.is_studio_main_group())
                    .ok_or_else(|| CoreError::InvalidGroupPath(group_path.to_string()))?;
                let main_entry = scene
                    .render_refs
                    .get(&main_gp)
                    .ok_or_else(|| CoreError::RenderRefNotFound(main_gp.to_string()))?;
                let main_root_id = main_entry.root_node_id.ok_or_else(|| {
                    CoreError::StudioHierarchyViolation(format!(
                        "parent Main Group '{}' has no anchor Group node",
                        main_gp.as_str()
                    ))
                })?;
                let valid_anchor = scene
                    .nodes
                    .get(&main_root_id)
                    .is_some_and(|n| n.kind == NodeKind::Group && n.parent.is_none());
                if !valid_anchor {
                    return Err(CoreError::StudioHierarchyViolation(format!(
                        "parent Main Group '{}' anchor node {} must be a root Group node",
                        main_gp.as_str(),
                        main_root_id.0
                    )));
                }
                Some(main_root_id)
            } else {
                None
            };

            let mut sanitized_transform = *transform;
            sanitized_transform.rotation =
                crate::character::safe_quat_normalize(sanitized_transform.rotation);
            let id = scene.allocate_node_id();
            let previous_selection = scene.selected_node;
            let previous_studio_workspace = scene.studio_workspace;
            scene.nodes.insert(
                id,
                SceneNode {
                    id,
                    name: valid_name,
                    kind: NodeKind::Group,
                    visible: true,
                    parent: parent_node,
                    transform: sanitized_transform,
                },
            );
            let mut ref_entry = crate::scene::RenderRefEntry::new(group_path.clone(), *type_file);
            ref_entry.root_node_id = Some(id);
            ref_entry.member_node_ids.insert(id);
            ref_entry.dirty = true;
            scene.render_refs.insert(group_path.clone(), ref_entry);
            scene.studio_workspace = true;
            scene.selected_node = Some(id);
            scene.selected_face = None;
            scene.mesh_selection.clear();
            scene.mesh_edit_mode = crate::mesh::MeshEditMode::Object;

            UndoDelta::RemoveStudioGroup {
                id,
                group_path: group_path.clone(),
                previous_selection,
                previous_studio_workspace,
            }
        }
        Command::CreateInStudioChildGroup {
            child_group_path,
            parent_node,
            command,
        } => {
            if !child_group_path.is_studio_direct_child_group() {
                return Err(CoreError::StudioHierarchyViolation(format!(
                    "CreateInStudioChildGroup requires a Child Group 'group-scenes/<main>/<child>', got '{}'",
                    child_group_path.as_str()
                )));
            }
            let (child_root_id, child_type_file) = {
                let entry = scene
                    .render_refs
                    .get(child_group_path)
                    .ok_or_else(|| CoreError::RenderRefNotFound(child_group_path.to_string()))?;
                let rid = entry.root_node_id.ok_or_else(|| {
                    CoreError::StudioHierarchyViolation(format!(
                        "Child Group '{}' has no anchor Group node",
                        child_group_path.as_str()
                    ))
                })?;
                let valid_anchor = scene
                    .nodes
                    .get(&rid)
                    .is_some_and(|n| n.kind == NodeKind::Group && n.parent.is_some());
                if !valid_anchor {
                    return Err(CoreError::StudioHierarchyViolation(format!(
                        "Child Group '{}' anchor node {} must be a Group node parented under its Main Group",
                        child_group_path.as_str(),
                        rid.0
                    )));
                }
                (rid, entry.type_file)
            };

            let attach_parent = match *parent_node {
                Some(pid) => {
                    if crate::scene::resolve_studio_child_group_for_node(scene, pid).as_ref()
                        != Some(child_group_path)
                    {
                        return Err(CoreError::StudioHierarchyViolation(format!(
                            "parent_node {} does not belong to Child Group '{}'",
                            pid.0,
                            child_group_path.as_str()
                        )));
                    }
                    pid
                }
                None => child_root_id,
            };

            let expected_kind = match command.as_ref() {
                Command::CreatePrimitiveMesh { .. }
                | Command::CreateTerrainMesh { .. }
                | Command::CreateCurveTubeMesh { .. }
                | Command::CreateSweepMesh { .. }
                | Command::CreateBillboardMesh { .. }
                | Command::ImportLowPolyMesh { .. }
                | Command::ConvertVoxelToLowPoly { .. }
                | Command::BakeProceduralRibbon { .. } => NodeKind::LowPolyMesh,
                Command::CreatePixelCanvas { .. } => NodeKind::PixelCanvas,
                Command::CreateVoxelVolume { .. }
                | Command::ImportVoxelVolume { .. }
                | Command::ConvertPixelToVoxel { .. } => NodeKind::VoxelVolume,
                Command::AddLightNode { .. } => NodeKind::Light,
                Command::AddDecalNode { .. } => NodeKind::Decal,
                Command::CreateGroupNode { .. } => NodeKind::Group,
                Command::CreateNode { kind, .. } => *kind,
                _ => {
                    return Err(CoreError::StudioHierarchyViolation(
                        "CreateInStudioChildGroup only wraps single-node creation commands".into(),
                    ));
                }
            };
            if !child_type_file.allows_node_kind(expected_kind) {
                return Err(CoreError::GroupTypeMismatch {
                    group_path: child_group_path.to_string(),
                    expected: child_type_file.to_string(),
                    kind: expected_kind,
                });
            }
            if child_type_file.is_poly() {
                if let Command::ImportLowPolyMesh { mesh, .. } = command.as_ref() {
                    let limit = child_type_file.max_triangles_per_mesh();
                    let tri_count = mesh.triangle_count();
                    if limit > 0 && tri_count > limit {
                        return Err(CoreError::PolycountGuardExceeded {
                            operation: "import_lowpoly_mesh".to_string(),
                            estimated: tri_count as u64,
                            limit: limit as u64,
                            reason: format!(
                                "imported mesh has {} triangles, exceeding '{}' child group '{}' limit of {} triangles",
                                tri_count,
                                child_type_file.as_str(),
                                child_group_path.as_str(),
                                limit
                            ),
                        });
                    }
                }
            }

            let prev_bypass = scene.bypass_studio_create_guard;
            scene.bypass_studio_create_guard = true;
            let apply_res = command.apply(scene);
            scene.bypass_studio_create_guard = prev_bypass;
            let inner_delta = apply_res?;

            if let UndoDelta::RemoveNode { id, .. } = inner_delta {
                if let Some(created) = scene.nodes.get_mut(&id) {
                    created.parent = Some(attach_parent);
                }
                if let Some(entry) = scene.render_refs.get_mut(child_group_path) {
                    entry.member_node_ids.insert(id);
                    entry.dirty = true;
                }
                let _ = scene.recompute_render_ref_bounds(child_group_path);
            }
            inner_delta
        }
        Command::AddSceneClip {
            name,
            duration_secs,
            activate,
        } => {
            const MAX_SCENE_CLIPS: usize = 256;
            let validated_name = crate::scene::validate_node_name(name)?;
            if !duration_secs.is_finite() || !(0.05..=600.0).contains(duration_secs) {
                return Err(CoreError::OutOfBounds);
            }
            if scene.scene_animation.clips.len() >= MAX_SCENE_CLIPS {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            let idx = scene.scene_animation.clips.len();
            scene
                .scene_animation
                .clips
                .push(crate::scene::SceneClip::new_empty(
                    validated_name,
                    *duration_secs,
                ));
            if *activate || scene.scene_animation.clips.len() == 1 {
                scene.scene_animation.active_clip = idx;
                scene.scene_animation.playback_time = 0.0;
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::UpdateSceneClipMeta {
            clip_index,
            name,
            duration_secs,
            looping,
            stepped_fps,
        } => {
            if let Some(d) = duration_secs {
                if !d.is_finite() || !(0.05..=600.0).contains(d) {
                    return Err(CoreError::OutOfBounds);
                }
            }
            if let Some(Some(fps)) = stepped_fps {
                if !fps.is_finite() || !(1.0..=60.0).contains(fps) {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let validated_name = match name {
                Some(n) => Some(crate::scene::validate_node_name(n)?),
                None => None,
            };
            let prev = Box::new(scene.scene_animation.clone());
            let clip = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            if let Some(n) = validated_name {
                clip.name = n;
            }
            if let Some(d) = duration_secs {
                clip.duration_secs = *d;
                if scene.scene_animation.active_clip == *clip_index
                    && scene.scene_animation.playback_time > *d
                {
                    scene.scene_animation.playback_time = *d;
                }
            }
            if let Some(lp) = looping {
                clip.looping = *lp;
            }
            if let Some(sfps) = stepped_fps {
                clip.stepped_fps = *sfps;
            }
            if scene.scene_animation.active_clip == *clip_index {
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::ReplaceSceneClip {
            clip_index,
            clip,
            activate,
        } => {
            let validated_name = crate::scene::validate_node_name(&clip.name)?;
            if !clip.duration_secs.is_finite() || !(0.05..=600.0).contains(&clip.duration_secs) {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            let slot = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            let mut next = clip.clone();
            next.name = validated_name;
            *slot = next;
            if *activate {
                scene.scene_animation.active_clip = *clip_index;
            }
            if scene.scene_animation.active_clip == *clip_index {
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::RemoveSceneClip { clip_index } => {
            if *clip_index >= scene.scene_animation.clips.len() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            scene.scene_animation.clips.remove(*clip_index);
            if scene.scene_animation.clips.is_empty() {
                scene.scene_animation.active_clip = 0;
                scene.scene_animation.playback_time = 0.0;
                scene.scene_animation.playing = false;
                scene.scene_animation.reset_overrides();
            } else {
                if scene.scene_animation.active_clip >= scene.scene_animation.clips.len() {
                    scene.scene_animation.active_clip = scene.scene_animation.clips.len() - 1;
                }
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::SetActiveSceneClip { clip_index } => {
            if *clip_index >= scene.scene_animation.clips.len() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            scene.scene_animation.active_clip = *clip_index;
            let dur = scene.scene_animation.clips[*clip_index]
                .duration_secs
                .max(0.05);
            if scene.scene_animation.playback_time > dur {
                scene.scene_animation.playback_time = 0.0;
            }
            scene.scene_animation.apply_active_clip();
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::SetScenePlayback { time_secs, playing } => {
            if !time_secs.is_finite() || *time_secs < 0.0 || *time_secs > 600.0 {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            scene.scene_animation.playback_time = *time_secs;
            if let Some(p) = playing {
                scene.scene_animation.playing = *p;
            }
            scene.scene_animation.apply_active_clip();
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::SetSceneNodeTransformKeyframe {
            clip_index,
            node_id,
            keyframe,
        } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            if !keyframe.time_secs.is_finite()
                || !(0.0..=600.0).contains(&keyframe.time_secs)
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
            let prev = Box::new(scene.scene_animation.clone());
            if *clip_index == 0 && scene.scene_animation.clips.is_empty() {
                scene
                    .scene_animation
                    .clips
                    .push(crate::scene::SceneClip::new_empty(
                        "SceneAnim",
                        keyframe.time_secs.max(2.0),
                    ));
                scene.scene_animation.active_clip = 0;
            }
            let clip = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            let mut normalized = *keyframe;
            normalized.rotation = crate::character::safe_quat_normalize(normalized.rotation);
            clip.upsert_node_transform_key(*node_id, normalized);
            if scene.scene_animation.active_clip == *clip_index {
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::RemoveSceneNodeTransformKeyframe {
            clip_index,
            node_id,
            time_secs,
        } => {
            if !time_secs.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            let clip = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.remove_node_transform_key(*node_id, *time_secs)
                .ok_or(CoreError::OutOfBounds)?;
            if scene.scene_animation.active_clip == *clip_index {
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::SetSceneVisibilityKeyframe {
            clip_index,
            node_id,
            time_secs,
            visible,
        } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            if !time_secs.is_finite() || !(0.0..=600.0).contains(time_secs) {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            let clip = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.upsert_visibility_key(*node_id, *time_secs, *visible);
            if scene.scene_animation.active_clip == *clip_index {
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::RemoveSceneVisibilityKeyframe {
            clip_index,
            node_id,
            time_secs,
        } => {
            if !time_secs.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            let clip = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.remove_visibility_key(*node_id, *time_secs)
                .ok_or(CoreError::OutOfBounds)?;
            if scene.scene_animation.active_clip == *clip_index {
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::SetSceneMorphWeightKeyframe {
            clip_index,
            node_id,
            target,
            time_secs,
            weight,
        } => {
            let mesh = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
            if !mesh.morphs.iter().any(|m| m.name == *target) {
                return Err(CoreError::OutOfBounds);
            }
            if !time_secs.is_finite()
                || !(0.0..=600.0).contains(time_secs)
                || !weight.is_finite()
                || !(0.0..=1.0).contains(weight)
            {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            let clip = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.upsert_morph_weight(*node_id, target, *time_secs, *weight);
            if scene.scene_animation.active_clip == *clip_index {
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::RemoveSceneMorphWeightKeyframe {
            clip_index,
            node_id,
            target,
            time_secs,
        } => {
            if !time_secs.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            let clip = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.remove_morph_weight(*node_id, target, *time_secs)
                .ok_or(CoreError::OutOfBounds)?;
            if scene.scene_animation.active_clip == *clip_index {
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::SetSceneCameraKeyframe {
            clip_index,
            keyframe,
        } => {
            let validated = keyframe.validated()?;
            let prev = Box::new(scene.scene_animation.clone());
            let clip = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.upsert_camera_key(validated);
            if scene.scene_animation.active_clip == *clip_index {
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::RemoveSceneCameraKeyframe {
            clip_index,
            time_secs,
        } => {
            if !time_secs.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            let clip = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.remove_camera_key(*time_secs)
                .ok_or(CoreError::OutOfBounds)?;
            if scene.scene_animation.active_clip == *clip_index {
                scene.scene_animation.apply_active_clip();
            }
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::AddSceneClipEvent { clip_index, event } => {
            use crate::character::{MAX_EVENTS_PER_CLIP, MAX_EVENT_PAYLOAD_LEN};
            let validated_name = crate::scene::validate_node_name(&event.name)?;
            if !event.time_secs.is_finite()
                || !(0.0..=600.0).contains(&event.time_secs)
                || event.payload.len() > MAX_EVENT_PAYLOAD_LEN
            {
                return Err(CoreError::OutOfBounds);
            }
            let prev = Box::new(scene.scene_animation.clone());
            let clip = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            if clip.events.len() >= MAX_EVENTS_PER_CLIP {
                return Err(CoreError::OutOfBounds);
            }
            let mut normalized = event.clone();
            normalized.name = validated_name;
            clip.add_event(normalized);
            UndoDelta::RestoreSceneAnimation(prev)
        }
        Command::RemoveSceneClipEvent {
            clip_index,
            event_index,
        } => {
            let prev = Box::new(scene.scene_animation.clone());
            let clip = scene
                .scene_animation
                .clips
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.remove_event(*event_index)
                .ok_or(CoreError::OutOfBounds)?;
            UndoDelta::RestoreSceneAnimation(prev)
        }
        _ => return Err(CoreError::OutOfBounds),
    };
    super::bump_generation_counters_for_delta(&delta, scene);
    scene.mark_command_revision();
    Ok(delta)
}

fn validate_transform_finite(t: &Transform) -> Result<(), CoreError> {
    if !t.translation.is_finite() || !t.rotation.is_finite() || !t.scale.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    Ok(())
}

fn validate_parent_depth(
    scene: &SceneState,
    parent_id: NodeId,
    forbidden_ancestor: Option<NodeId>,
) -> Result<usize, CoreError> {
    let mut curr = Some(parent_id);
    let mut hops = 0usize;
    while let Some(anc) = curr {
        if forbidden_ancestor == Some(anc) || hops + 1 >= crate::scene::MAX_NODE_HIERARCHY_DEPTH {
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
