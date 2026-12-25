#![allow(unused_imports, unused_variables)]
use super::{apply_rig_template, validate_keyframe_fields};
use crate::character::{
    AnimationClip, Bone, BoneId, CharacterRig, ClipLayer, Keyframe, SkinBinding,
};
use crate::command::bus::PropertyPatch;
use crate::command::bus::{Command, UndoDelta};
use crate::error::CoreError;
use crate::mesh::PolyMesh;
use crate::scene::NodeKind;
use crate::scene::SceneState;
use crate::scene::{NodeId, Transform};
use glam::Quat;
use std::sync::Arc;
pub(super) fn try_apply(
    cmd: &Command,
    scene: &mut SceneState,
) -> Result<Option<UndoDelta>, CoreError> {
    use crate::character::{
        MAX_BONE_GROUPS, MAX_CLIP_LAYERS, MAX_CONSTRAINTS, MAX_EVENTS_PER_CLIP,
        MAX_EVENT_PAYLOAD_LEN, MAX_KEYFRAMES_PER_CHANNEL, MAX_RIG_BONES, MAX_RIG_CLIPS,
        MAX_SOCKETS, MAX_TRACKS_PER_CLIP,
    };

    let delta = match cmd {
        Command::ApplyBipedRig => apply_rig_template(scene, CharacterRig::biped_template()),
        Command::ApplyHumanoidRig => apply_rig_template(scene, CharacterRig::humanoid_template()),
        Command::SetCharacterRig { rig } => {
            let next = match rig {
                Some(r) => {
                    let mut validated = r.clone();
                    validated.validate_and_sanitize()?;
                    for b in &validated.bindings {
                        if !scene.nodes.contains_key(&b.node_id) {
                            return Err(CoreError::NodeNotFound(b.node_id));
                        }
                    }
                    for &nid in validated.node_bone_masks.keys() {
                        if !scene.nodes.contains_key(&nid) {
                            return Err(CoreError::NodeNotFound(nid));
                        }
                    }
                    for &nid in &validated.unrigged_nodes {
                        if !scene.nodes.contains_key(&nid) {
                            return Err(CoreError::NodeNotFound(nid));
                        }
                    }
                    for &nid in &validated.smooth_skinned_voxel_nodes {
                        if !scene.nodes.contains_key(&nid) {
                            return Err(CoreError::NodeNotFound(nid));
                        }
                    }
                    if let Some(scope) = validated.skin_scope.as_deref() {
                        for &nid in &scope.explicit_skinned_nodes {
                            if !scene.nodes.contains_key(&nid) {
                                return Err(CoreError::NodeNotFound(nid));
                            }
                        }
                    }
                    Some(validated)
                }
                None => None,
            };
            let prev = std::mem::replace(&mut scene.character_rig, next);
            if let Some(sel_bone) = scene.selected_bone {
                let still_exists = scene
                    .character_rig
                    .as_ref()
                    .is_some_and(|r| r.bone(sel_bone).is_some());
                if !still_exists {
                    scene.selected_bone = None;
                }
            }
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::RenameBone { bone_id, name } => {
            let validated = crate::scene::validate_node_name(name)?;
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
            let previous = std::mem::replace(&mut bone.name, validated);
            UndoDelta::RestoreBoneName {
                bone_id: *bone_id,
                previous,
            }
        }
        Command::ReparentBone { bone_id, parent } => {
            let previous = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if rig.bone(*bone_id).is_none() {
                return Err(CoreError::OutOfBounds);
            }
            if let Some(pid) = *parent {
                if pid == *bone_id || rig.bone(pid).is_none() {
                    return Err(CoreError::OutOfBounds);
                }
                // Anti-cycle check: walk ancestors of `pid` and reject if `bone_id` is reached.
                let mut curr = Some(pid);
                let mut hops = 0usize;
                let max_hops = rig.bones.len();
                while let Some(anc) = curr {
                    if anc == *bone_id || hops >= max_hops {
                        return Err(CoreError::OutOfBounds);
                    }
                    curr = rig.bone(anc).and_then(|b| b.parent);
                    hops += 1;
                }
            }
            let old_order: Vec<BoneId> = rig.bones.iter().map(|b| b.id).collect();
            if let Some(bone) = rig.bone_mut(*bone_id) {
                bone.parent = *parent;
            }
            if let Err(err) = rig.validate_and_sort_bones() {
                scene.character_rig = previous;
                return Err(err);
            }
            let new_order: Vec<BoneId> = rig.bones.iter().map(|b| b.id).collect();
            if new_order != old_order {
                let mut new_idx_by_bone: std::collections::BTreeMap<BoneId, u16> =
                    std::collections::BTreeMap::new();
                for (idx, &bid) in new_order.iter().enumerate() {
                    if let Ok(j) = u16::try_from(idx) {
                        new_idx_by_bone.insert(bid, j);
                    }
                }
                let mut old_to_new: std::collections::BTreeMap<u16, u16> =
                    std::collections::BTreeMap::new();
                for (old_idx, &bid) in old_order.iter().enumerate() {
                    if let (Ok(oj), Some(&nj)) = (u16::try_from(old_idx), new_idx_by_bone.get(&bid))
                    {
                        old_to_new.insert(oj, nj);
                    }
                }
                let mut deltas = vec![UndoDelta::RestoreCharacterRig(previous)];
                for (&nid, mesh_arc) in &mut scene.lowpoly_meshes {
                    if mesh_arc.skin_weights.is_empty() {
                        continue;
                    }
                    deltas.push(UndoDelta::RestoreLowPolyMesh {
                        node_id: nid,
                        previous_mesh: Arc::clone(mesh_arc),
                    });
                    let mesh = PolyMesh::cow_mut(mesh_arc);
                    for sw in mesh.skin_weights.values_mut() {
                        for k in 0..4 {
                            if sw.weights[k] > 0.0 {
                                if let Some(&mapped) = old_to_new.get(&sw.joints[k]) {
                                    sw.joints[k] = mapped;
                                }
                            }
                        }
                    }
                }
                if deltas.len() > 1 {
                    UndoDelta::Transaction(deltas)
                } else {
                    deltas
                        .into_iter()
                        .next()
                        .unwrap_or(UndoDelta::RestoreCharacterRig(None))
                }
            } else {
                UndoDelta::RestoreCharacterRig(previous)
            }
        }
        Command::AddBone {
            name,
            parent,
            position,
        } => {
            let validated_name = crate::scene::validate_node_name(name)?;
            if !position.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .get_or_insert_with(CharacterRig::default);
            if rig.bones.len() >= MAX_RIG_BONES {
                scene.character_rig = prev;
                return Err(CoreError::OutOfBounds);
            }
            if let Some(pid) = parent {
                if rig.bone(*pid).is_none() {
                    scene.character_rig = prev;
                    return Err(CoreError::OutOfBounds);
                }
            }
            let next_id = match rig.bones.iter().map(|b| b.id.0).max() {
                Some(m) => match m.checked_add(1) {
                    Some(v) => v,
                    None => {
                        scene.character_rig = prev;
                        return Err(CoreError::OutOfBounds);
                    }
                },
                None => 0,
            };
            rig.bones.push(Bone::new(
                BoneId(next_id),
                validated_name,
                *parent,
                Transform {
                    translation: *position,
                    rotation: Quat::IDENTITY,
                    scale: glam::Vec3::ONE,
                },
            ));
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::RemoveBone { bone_id } => {
            let previous = scene.character_rig.clone();
            let previous_selected_bone = scene.selected_bone;
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if rig.bone(*bone_id).is_none() {
                return Err(CoreError::OutOfBounds);
            }
            let old_order: Vec<BoneId> = rig.bones.iter().map(|b| b.id).collect();
            // Collect the whole subtree: any bone whose parent chain
            // reaches `bone_id` goes too.
            let mut removed = vec![*bone_id];
            loop {
                let mut added = false;
                for bone in rig.bones.iter() {
                    if !removed.contains(&bone.id)
                        && bone.parent.is_some_and(|p| removed.contains(&p))
                    {
                        removed.push(bone.id);
                        added = true;
                    }
                }
                if !added {
                    break;
                }
            }
            rig.bones.retain(|b| !removed.contains(&b.id));
            rig.bindings.retain(|b| !removed.contains(&b.bone_id));
            rig.chain_poles.retain(|bid, _| !removed.contains(bid));
            rig.sockets.retain(|s| !removed.contains(&s.bone_id));
            if rig
                .root_motion_bone
                .is_some_and(|bid| removed.contains(&bid))
            {
                rig.root_motion_bone = None;
            }
            for group in rig.bone_groups.values_mut() {
                group.bone_ids.retain(|bid| !removed.contains(bid));
            }
            rig.bone_groups.retain(|_, g| !g.bone_ids.is_empty());
            for pose in rig.pose_library.values_mut() {
                pose.retain(|bid, _| !removed.contains(bid));
            }
            rig.constraints.retain(|c| match c {
                crate::character::BoneConstraint::IkFkBlend { root, mid, end, .. } => {
                    !removed.contains(root) && !removed.contains(mid) && !removed.contains(end)
                }
                crate::character::BoneConstraint::LookAt { bone_id, .. } => {
                    !removed.contains(bone_id)
                }
                crate::character::BoneConstraint::CopyTransform {
                    bone_id,
                    source_bone_id,
                    ..
                } => !removed.contains(bone_id) && !removed.contains(source_bone_id),
            });
            for mask in rig.node_bone_masks.values_mut() {
                mask.retain(|bid| !removed.contains(bid));
            }
            rig.node_bone_masks.retain(|_, mask| !mask.is_empty());
            for ov in rig.node_parent_overrides.values_mut() {
                if ov.bone_id.is_some_and(|bid| removed.contains(&bid)) {
                    ov.bone_id = None;
                }
            }
            for clip in rig.animations.iter_mut() {
                clip.channels.retain(|c| !removed.contains(&c.bone_id));
                for track in clip.parent_switch_tracks.iter_mut() {
                    for k in track.keys.iter_mut() {
                        if k.bone_id.is_some_and(|bid| removed.contains(&bid)) {
                            k.bone_id = None;
                        }
                    }
                }
            }
            let new_order: Vec<BoneId> = rig.bones.iter().map(|b| b.id).collect();
            let has_remaining_bones = !new_order.is_empty();
            if scene
                .selected_bone
                .is_some_and(|sel| removed.contains(&sel))
            {
                scene.selected_bone = None;
            }

            let mut new_idx_by_bone: std::collections::BTreeMap<BoneId, u16> =
                std::collections::BTreeMap::new();
            for (idx, &bid) in new_order.iter().enumerate() {
                if let Ok(j) = u16::try_from(idx) {
                    new_idx_by_bone.insert(bid, j);
                }
            }
            let mut old_to_new: std::collections::BTreeMap<u16, Option<u16>> =
                std::collections::BTreeMap::new();
            for (old_idx, &bid) in old_order.iter().enumerate() {
                if let Ok(oj) = u16::try_from(old_idx) {
                    old_to_new.insert(oj, new_idx_by_bone.get(&bid).copied());
                }
            }

            let mut deltas = vec![UndoDelta::RestoreCharacterRig(previous)];
            if scene.selected_bone != previous_selected_bone {
                deltas.push(UndoDelta::RestoreSelectedBone(previous_selected_bone));
            }
            for (&nid, mesh_arc) in &mut scene.lowpoly_meshes {
                if mesh_arc.skin_weights.is_empty() {
                    continue;
                }
                deltas.push(UndoDelta::RestoreLowPolyMesh {
                    node_id: nid,
                    previous_mesh: Arc::clone(mesh_arc),
                });
                let mesh = PolyMesh::cow_mut(mesh_arc);
                if !has_remaining_bones {
                    mesh.skin_weights.clear();
                } else {
                    for sw in mesh.skin_weights.values_mut() {
                        for k in 0..4 {
                            if sw.weights[k] > 0.0 {
                                match old_to_new.get(&sw.joints[k]).copied().flatten() {
                                    Some(mapped) => sw.joints[k] = mapped,
                                    None => {
                                        sw.joints[k] = 0;
                                        sw.weights[k] = 0.0;
                                    }
                                }
                            } else {
                                sw.joints[k] = 0;
                            }
                        }
                        crate::character::prune_and_normalize_weights(sw);
                    }
                }
            }
            if deltas.len() > 1 {
                UndoDelta::Transaction(deltas)
            } else {
                deltas
                    .into_iter()
                    .next()
                    .unwrap_or(UndoDelta::RestoreCharacterRig(None))
            }
        }
        Command::SetBoneRotation { bone_id, rotation } => {
            if !rotation.is_finite() || rotation.length_squared() <= 1e-8 {
                return Err(CoreError::OutOfBounds);
            }
            let normalized = crate::character::safe_quat_normalize(*rotation);
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let has_constraints = !rig.constraints.is_empty();
            let prev_rig = if has_constraints {
                Some(rig.clone())
            } else {
                None
            };
            let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
            let previous = bone.pose_local.rotation;
            bone.pose_local.rotation = bone.clamp_rotation_quat(normalized);
            if has_constraints {
                crate::character::evaluate_rig_constraints(rig);
                UndoDelta::RestoreCharacterRig(prev_rig)
            } else {
                UndoDelta::RestoreBoneRotation {
                    bone_id: *bone_id,
                    previous,
                }
            }
        }
        Command::SetBoneTranslation {
            bone_id,
            translation,
        } => {
            if !translation.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let has_constraints = !rig.constraints.is_empty();
            let prev_rig = if has_constraints {
                Some(rig.clone())
            } else {
                None
            };
            let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
            let previous = bone.pose_local.translation;
            bone.pose_local.translation = *translation;
            if has_constraints {
                crate::character::evaluate_rig_constraints(rig);
                UndoDelta::RestoreCharacterRig(prev_rig)
            } else {
                UndoDelta::RestoreBoneTranslation {
                    bone_id: *bone_id,
                    previous,
                }
            }
        }
        Command::SetBoneRestPosition { bone_id, position } => {
            if !position.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
            let previous_rest = bone.rest_local.translation;
            let previous_pose = bone.pose_local.translation;
            bone.rest_local.translation = *position;
            bone.pose_local.translation = *position;
            UndoDelta::RestoreBoneRestPosition {
                bone_id: *bone_id,
                previous_rest,
                previous_pose,
            }
        }
        Command::SetBoneRestRotation { bone_id, rotation } => {
            if !rotation.is_finite() || rotation.length_squared() <= 1e-8 {
                return Err(CoreError::OutOfBounds);
            }
            let normalized = crate::character::safe_quat_normalize(*rotation);
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
            let previous_rest = bone.rest_local.rotation;
            let previous_pose = bone.pose_local.rotation;
            bone.rest_local.rotation = normalized;
            bone.pose_local.rotation = normalized;
            UndoDelta::RestoreBoneRestRotation {
                bone_id: *bone_id,
                previous_rest,
                previous_pose,
            }
        }
        Command::SetBoneScale { bone_id, scale } => {
            if !scale.is_finite()
                || scale.x <= 1e-6
                || scale.y <= 1e-6
                || scale.z <= 1e-6
                || scale.x > 1000.0
                || scale.y > 1000.0
                || scale.z > 1000.0
            {
                return Err(CoreError::OutOfBounds);
            }
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let has_constraints = !rig.constraints.is_empty();
            let prev_rig = if has_constraints {
                Some(rig.clone())
            } else {
                None
            };
            let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
            let previous = bone.pose_local.scale;
            bone.pose_local.scale = *scale;
            if has_constraints {
                crate::character::evaluate_rig_constraints(rig);
                UndoDelta::RestoreCharacterRig(prev_rig)
            } else {
                UndoDelta::RestoreBoneScale {
                    bone_id: *bone_id,
                    previous,
                }
            }
        }
        Command::SetBoneProperties {
            bone_id,
            rotation_limits_deg,
            inherit_rotation,
            inherit_scale,
            connected,
            deform,
            spring_stiffness,
            spring_damping,
            lod_level,
            physics_collider,
        } => {
            if let PropertyPatch::Set((min_d, max_d)) = rotation_limits_deg {
                for axis in 0..3 {
                    if !min_d[axis].is_finite()
                        || !max_d[axis].is_finite()
                        || min_d[axis] > max_d[axis]
                    {
                        return Err(CoreError::OutOfBounds);
                    }
                }
            }
            if let Some(v) = spring_stiffness {
                if !v.is_finite() || !(0.0..=200.0).contains(v) {
                    return Err(CoreError::OutOfBounds);
                }
            }
            if let Some(v) = spring_damping {
                if !v.is_finite() || !(0.01..=50.0).contains(v) {
                    return Err(CoreError::OutOfBounds);
                }
            }
            if let Some(lod) = lod_level {
                if *lod > 8 {
                    return Err(CoreError::OutOfBounds);
                }
            }
            if let PropertyPatch::Set(col) = physics_collider {
                let valid = match col {
                    crate::character::BoneColliderMeta::Capsule { radius, height } => {
                        radius.is_finite() && *radius > 0.0 && height.is_finite() && *height > 0.0
                    }
                    crate::character::BoneColliderMeta::Box { half_extents } => {
                        half_extents.iter().all(|v| v.is_finite() && *v > 0.0)
                    }
                };
                if !valid {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
            let previous = Box::new(bone.clone());
            match rotation_limits_deg {
                PropertyPatch::Unchanged => {}
                PropertyPatch::Clear => bone.rotation_limits_deg = None,
                PropertyPatch::Set(lim) => bone.rotation_limits_deg = Some(*lim),
            }
            if let Some(v) = inherit_rotation {
                bone.inherit_rotation = *v;
            }
            if let Some(v) = inherit_scale {
                bone.inherit_scale = *v;
            }
            if let Some(v) = connected {
                bone.connected = *v;
            }
            if let Some(v) = deform {
                bone.deform = *v;
            }
            if let Some(v) = spring_stiffness {
                bone.spring_stiffness = *v;
            }
            if let Some(v) = spring_damping {
                bone.spring_damping = *v;
            }
            if let Some(v) = lod_level {
                bone.lod_level = *v;
            }
            match physics_collider {
                PropertyPatch::Unchanged => {}
                PropertyPatch::Clear => bone.physics_collider = None,
                PropertyPatch::Set(c) => bone.physics_collider = Some(c.clone()),
            }
            UndoDelta::RestoreBone {
                bone_id: *bone_id,
                previous,
            }
        }
        Command::BindNodeToBone { node_id, bone_id } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if let Some(bid) = bone_id {
                if rig.bone(*bid).is_none() {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let previous = rig
                .bindings
                .iter()
                .find(|b| b.node_id == *node_id)
                .map(|b| b.bone_id);
            rig.bindings.retain(|b| b.node_id != *node_id);
            if let Some(bid) = bone_id {
                rig.bindings.push(SkinBinding {
                    node_id: *node_id,
                    bone_id: *bid,
                });
            }
            UndoDelta::RestoreNodeBoneBinding {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetNodeBoneMask { node_id, bone_ids } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            match bone_ids {
                Some(ids) if !ids.is_empty() => {
                    for bid in ids {
                        if rig.bone(*bid).is_none() {
                            scene.character_rig = prev;
                            return Err(CoreError::OutOfBounds);
                        }
                    }
                    rig.node_bone_masks.insert(*node_id, ids.clone());
                }
                _ => {
                    rig.node_bone_masks.remove(node_id);
                }
            }
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::SetNodeRigSkinned { node_id, skinned } => {
            let node = scene
                .nodes
                .get(node_id)
                .ok_or(CoreError::NodeNotFound(*node_id))?;
            let node_kind = node.kind;
            if !matches!(node_kind, NodeKind::VoxelVolume | NodeKind::PolyMesh) {
                return Err(CoreError::OutOfBounds);
            }
            let prev_rig_for_explicit = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let previous_unrigged = rig.unrigged_nodes.contains(node_id);
            let previous_voxel_smooth = rig.smooth_skinned_voxel_nodes.contains(node_id);
            let previous_explicit = rig
                .skin_scope
                .as_deref()
                .is_some_and(|s| s.explicit_skinned_nodes.contains(node_id));
            if node_kind == NodeKind::VoxelVolume {
                if *skinned {
                    rig.unrigged_nodes.remove(node_id);
                    rig.smooth_skinned_voxel_nodes.insert(*node_id);
                } else {
                    rig.smooth_skinned_voxel_nodes.remove(node_id);
                    if let Some(scope) = rig.skin_scope.as_mut() {
                        scope.explicit_skinned_nodes.remove(node_id);
                    }
                    if !rig.is_node_rigidly_bound(*node_id) {
                        rig.unrigged_nodes.remove(node_id);
                    }
                }
            } else if *skinned {
                rig.unrigged_nodes.remove(node_id);
                if let Some(scope) = rig.skin_scope.as_mut() {
                    if scope.auto_skin_disabled || !scope.target_group_paths.is_empty() {
                        scope.explicit_skinned_nodes.insert(*node_id);
                    }
                }
            } else {
                rig.unrigged_nodes.insert(*node_id);
                if let Some(scope) = rig.skin_scope.as_mut() {
                    scope.explicit_skinned_nodes.remove(node_id);
                }
            }
            let now_explicit = rig
                .skin_scope
                .as_deref()
                .is_some_and(|s| s.explicit_skinned_nodes.contains(node_id));
            if now_explicit != previous_explicit {
                UndoDelta::RestoreCharacterRig(prev_rig_for_explicit)
            } else {
                UndoDelta::RestoreNodeRigSkinned {
                    node_id: *node_id,
                    previous_unrigged,
                    previous_voxel_smooth,
                }
            }
        }
        Command::UpsertBoneGroup { group } => {
            let validated_name = crate::scene::validate_node_name(&group.name)?;
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if !group.bone_ids.iter().all(|bid| rig.bone(*bid).is_some()) {
                return Err(CoreError::OutOfBounds);
            }
            if !rig.bone_groups.contains_key(&validated_name)
                && rig.bone_groups.len() >= MAX_BONE_GROUPS
            {
                return Err(CoreError::OutOfBounds);
            }
            let mut normalized = group.clone();
            normalized.name = validated_name.clone();
            rig.bone_groups.insert(validated_name, normalized);
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::UpsertRigSocket { socket } => {
            let trimmed = crate::scene::validate_node_name(&socket.name)?;
            if !socket.local_offset.translation.is_finite()
                || !socket.local_offset.rotation.is_finite()
                || socket.local_offset.rotation.length_squared() <= 1e-8
                || !socket.local_offset.scale.is_finite()
                || socket.local_offset.scale.x <= 1e-6
                || socket.local_offset.scale.y <= 1e-6
                || socket.local_offset.scale.z <= 1e-6
            {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if rig.bone(socket.bone_id).is_none() {
                return Err(CoreError::OutOfBounds);
            }
            let mut normalized = socket.clone();
            normalized.name = trimmed;
            normalized.local_offset.rotation =
                crate::character::safe_quat_normalize(normalized.local_offset.rotation);
            if let Some(existing) = rig.sockets.iter_mut().find(|s| s.name == normalized.name) {
                *existing = normalized;
            } else {
                if rig.sockets.len() >= MAX_SOCKETS {
                    return Err(CoreError::OutOfBounds);
                }
                rig.sockets.push(normalized);
            }
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::RemoveRigSocket { name } => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let before = rig.sockets.len();
            rig.sockets.retain(|s| s.name != trimmed);
            if rig.sockets.len() == before {
                return Err(CoreError::OutOfBounds);
            }
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::SavePosePreset { name } => {
            let trimmed = crate::scene::validate_node_name(name)?;
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if !rig.pose_library.contains_key(&trimmed) && rig.pose_library.len() >= 256 {
                return Err(CoreError::OutOfBounds);
            }
            let snapshot = rig.bones.iter().map(|b| (b.id, b.pose_local)).collect();
            rig.pose_library.insert(trimmed, snapshot);
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::ApplyPosePreset { name, flipped } => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let pose = rig
                .pose_library
                .get(trimmed)
                .cloned()
                .ok_or(CoreError::OutOfBounds)?;
            for (bid, tr) in pose {
                if let Some(b) = rig.bone_mut(bid) {
                    b.pose_local = tr;
                    b.pose_local.rotation =
                        b.clamp_rotation_quat(crate::character::safe_quat_normalize(tr.rotation));
                }
            }
            if *flipped {
                crate::character::swap_rig_pose_lr(rig);
            }
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::DeletePosePreset { name } => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if rig.pose_library.remove(trimmed).is_none() {
                return Err(CoreError::OutOfBounds);
            }
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::MirrorRigPose { left_to_right } => {
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            crate::character::mirror_rig_pose(rig, *left_to_right);
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::SwapRigPoseLR => {
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let _ = crate::character::swap_rig_pose_lr(rig);
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::SetNodeVisibility { node_id, visible } => {
            let node = scene
                .nodes
                .get_mut(node_id)
                .ok_or(CoreError::NodeNotFound(*node_id))?;
            let previous = node.visible;
            node.visible = *visible;
            UndoDelta::RestoreNodeVisibility {
                node_id: *node_id,
                previous,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
