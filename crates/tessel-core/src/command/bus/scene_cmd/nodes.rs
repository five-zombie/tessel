#![allow(unused_imports, unused_variables)]
use super::{validate_parent_depth, validate_transform_finite};
use crate::character::{
    AnimationClip, Bone, BoneId, CharacterRig, ClipLayer, Keyframe, SkinBinding,
};
use crate::command::bus::insert_validated_scene_node;
use crate::command::bus::{Command, UndoDelta};
use crate::error::CoreError;
use crate::mesh::{
    ops as mesh_ops, FaceId, MeshMaterial, MeshPaintLayer, MeshTexture, PolyMesh, PrimitiveKind,
    UvProjection, DEFAULT_MESH_TEX_SIZE,
};
use crate::palette::{PaletteEntry, PaletteIndex, Rgba8};
use crate::pixel::{FrameIndex, LayerId, PixelCanvas, PixelEdit, PixelFrame, PixelLayer};
use crate::scene::SceneState;
use crate::scene::{AppMode, NodeId, NodeKind, SceneNode, Transform};
use crate::voxel::{ops as voxel_ops, VoxelCoord, VoxelEdit, VoxelVolume};
use glam::Quat;
use std::sync::Arc;
pub(super) fn try_apply(
    cmd: &Command,
    scene: &mut SceneState,
) -> Result<Option<UndoDelta>, CoreError> {
    let delta = match cmd {
        Command::SetMode(mode) => {
            let prev = scene.active_mode;
            scene.active_mode = *mode;
            if *mode != AppMode::Poly {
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
            let previous_locked = scene.locked_nodes.remove(id);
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
                    || rig
                        .skin_scope
                        .as_deref()
                        .is_some_and(|s| s.explicit_skinned_nodes.contains(id))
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
                    if let Some(scope) = rig.skin_scope.as_mut() {
                        scope.explicit_skinned_nodes.remove(id);
                    }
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
                previous_locked,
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
                if *pid == *node_id {
                    return Err(CoreError::HierarchyCycle {
                        node_id: *node_id,
                        parent_id: *pid,
                        reason: "a node cannot be its own parent".into(),
                    });
                }
                if !scene.nodes.contains_key(pid) {
                    return Err(CoreError::NodeNotFound(*pid));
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
            let deduped_name = if scene.is_studio_workspace() {
                let current_name = scene
                    .nodes
                    .get(node_id)
                    .ok_or(CoreError::NodeNotFound(*node_id))?
                    .name
                    .clone();
                let next = crate::scene::allocate_unique_sibling_name(
                    scene,
                    *parent,
                    &current_name,
                    Some(*node_id),
                )?;
                (next != current_name).then_some(next)
            } else {
                None
            };
            let node = scene
                .nodes
                .get_mut(node_id)
                .ok_or(CoreError::NodeNotFound(*node_id))?;
            let previous = node.parent;
            node.parent = *parent;
            let previous_name = deduped_name.map(|next| std::mem::replace(&mut node.name, next));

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
                previous_name,
            }
        }
        Command::SetNodeLocked { node_id, locked } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            let previous = if *locked {
                !scene.locked_nodes.insert(*node_id)
            } else {
                scene.locked_nodes.remove(node_id)
            };
            UndoDelta::RestoreNodeLocked {
                node_id: *node_id,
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
            let raw_next_name = match name {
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
            let next_name = if scene.is_studio_workspace() {
                crate::scene::allocate_unique_sibling_name(
                    scene,
                    source.parent,
                    &raw_next_name,
                    None,
                )?
            } else {
                raw_next_name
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
                if let Some(scope) = rig.skin_scope.as_mut() {
                    if scope.explicit_skinned_nodes.contains(node_id) {
                        scope.explicit_skinned_nodes.insert(id);
                    }
                }
            }
            scene.selected_node = Some(id);
            scene.selected_face = None;
            scene.mesh_selection.clear();
            if source.kind != NodeKind::PolyMesh {
                scene.mesh_edit_mode = crate::mesh::MeshEditMode::Object;
            }
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::RenameNode { node_id, name } => {
            let validated = crate::scene::validate_node_name(name)?;
            let parent = scene
                .nodes
                .get(node_id)
                .ok_or(CoreError::NodeNotFound(*node_id))?
                .parent;
            if scene.is_studio_workspace() {
                let collides = scene
                    .nodes
                    .iter()
                    .any(|(&nid, n)| nid != *node_id && n.parent == parent && n.name == validated);
                if collides {
                    return Err(CoreError::StudioHierarchyViolation(format!(
                        "cannot rename node {} to '{}': sibling node with that name already exists under parent {:?}",
                        node_id.0, validated, parent
                    )));
                }
            }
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
            // Delete deepest descendants first so .tesselstudio MainGroup -> ChildGroup -> Leaf
            // deletion invariants succeed atomically without failing mid-way (`TS1`).
            let mut node_depths: Vec<(usize, NodeId)> = scene
                .nodes
                .keys()
                .copied()
                .map(|nid| {
                    let mut depth = 0usize;
                    let mut curr = scene.nodes.get(&nid).and_then(|n| n.parent);
                    while let Some(pid) = curr {
                        if depth >= crate::scene::MAX_NODE_HIERARCHY_DEPTH {
                            break;
                        }
                        depth += 1;
                        curr = scene.nodes.get(&pid).and_then(|n| n.parent);
                    }
                    (depth, nid)
                })
                .collect();
            node_depths.sort_by(|(da, ida), (db, idb)| db.cmp(da).then_with(|| idb.cmp(ida)));

            let mut deltas = Vec::with_capacity(node_depths.len() + scene.render_refs.len() + 4);
            for (_, id) in node_depths {
                match Command::DeleteNode(id).apply(scene) {
                    Ok(d) => deltas.push(d),
                    Err(err) => {
                        for prev in deltas.into_iter().rev() {
                            let _ = prev.revert(scene);
                        }
                        return Err(err);
                    }
                }
            }
            // Clear any remaining studio render_refs (e.g. empty dangling refs) cleanly so studio
            // hierarchy remains valid post-clear and restores losslessly on Undo.
            if scene.is_studio_workspace() && !scene.render_refs.is_empty() {
                let remaining_paths: Vec<crate::scene::GroupPath> =
                    scene.render_refs.keys().cloned().collect();
                for gp in remaining_paths {
                    if let Some(prev) = scene.render_refs.remove(&gp) {
                        deltas.push(UndoDelta::RestoreRenderRef {
                            group_path: gp,
                            previous: Some(prev),
                        });
                    }
                }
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
        Command::ReplaceSceneState(next_scene) => {
            let previous = std::sync::Arc::new(scene.clone());
            scene.replace_preserving_uid((**next_scene).clone());
            UndoDelta::RestoreSceneState(previous)
        }
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
