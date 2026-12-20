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

use super::{insert_validated_scene_node, Command, PropertyPatch, UndoDelta};

/// Replaces the scene's character rig with a template while preserving unrigged nodes
/// and clearing any stale bone selection (recording it for undo).
fn apply_rig_template(scene: &mut SceneState, mut next: CharacterRig) -> UndoDelta {
    if let Some(existing) = scene.character_rig.as_ref() {
        next.unrigged_nodes = existing.unrigged_nodes.clone();
        next.smooth_skinned_voxel_nodes = existing.smooth_skinned_voxel_nodes.clone();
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

fn validate_keyframe_fields(keyframe: &Keyframe) -> Result<Keyframe, CoreError> {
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

pub(super) fn apply(cmd: &Command, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
    use crate::character::{
        MAX_BONE_GROUPS, MAX_CLIP_LAYERS, MAX_CONSTRAINTS, MAX_EVENTS_PER_CLIP,
        MAX_EVENT_PAYLOAD_LEN, MAX_KEYFRAMES_PER_CHANNEL, MAX_RIG_BONES, MAX_RIG_CLIPS,
        MAX_SOCKETS, MAX_TRACKS_PER_CLIP,
    };

    let delta = match cmd {
        Command::UpdateAnimationClipMeta {
            clip_index,
            name,
            duration_secs,
        } => {
            if let Some(d) = duration_secs {
                if !d.is_finite() || *d < 0.05 || *d > 600.0 {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let validated_name = match name {
                Some(n) => Some(crate::scene::validate_node_name(n)?),
                None => None,
            };
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            if let Some(n) = validated_name {
                clip.name = n;
            }
            if let Some(d) = duration_secs {
                clip.duration_secs = *d;
                if rig.active_animation == *clip_index && rig.playback_time > *d {
                    rig.playback_time = *d;
                }
            }
            UndoDelta::RestoreCharacterRig(prev)
        }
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
                    let mesh = LowPolyMesh::cow_mut(mesh_arc);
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
        Command::SetBoneRotation { bone_id, rotation } => {
            if !rotation.is_finite() || rotation.length_squared() <= 1e-8 {
                return Err(CoreError::OutOfBounds);
            }
            let normalized = crate::character::safe_quat_normalize(*rotation);
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
            let previous = bone.pose_local.rotation;
            bone.pose_local.rotation = bone.clamp_rotation_quat(normalized);
            UndoDelta::RestoreBoneRotation {
                bone_id: *bone_id,
                previous,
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
            let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
            let previous = bone.pose_local.translation;
            bone.pose_local.translation = *translation;
            UndoDelta::RestoreBoneTranslation {
                bone_id: *bone_id,
                previous,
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
        Command::SolveTwoBoneIk {
            root_bone,
            mid_bone,
            end_bone,
            target,
            pole,
        } => {
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let (root_local, mid_local) = crate::character::ik::solve_for_rig(
                rig,
                *root_bone,
                *mid_bone,
                *end_bone,
                *target,
                Some(*pole),
            )?;
            let mut applied = Vec::with_capacity(2);
            for (id, rot) in [(*root_bone, root_local), (*mid_bone, mid_local)] {
                match (Command::SetBoneRotation {
                    bone_id: id,
                    rotation: rot,
                })
                .apply(scene)
                {
                    Ok(delta) => applied.push(delta),
                    Err(err) => {
                        for prev_delta in applied.into_iter().rev() {
                            let _ = prev_delta.revert(scene);
                        }
                        return Err(err);
                    }
                }
            }
            UndoDelta::Transaction(applied)
        }
        Command::SolveChainIk {
            bone_ids,
            target,
            max_iterations,
            tolerance,
            pole,
        } => {
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let rots = crate::character::ik::solve_chain_ik_with_pole(
                rig,
                bone_ids,
                *target,
                *max_iterations,
                *tolerance,
                *pole,
            )?;
            let mut applied = Vec::with_capacity(rots.len());
            for (id, rot) in rots {
                match (Command::SetBoneRotation {
                    bone_id: id,
                    rotation: rot,
                })
                .apply(scene)
                {
                    Ok(delta) => applied.push(delta),
                    Err(err) => {
                        for prev_delta in applied.into_iter().rev() {
                            let _ = prev_delta.revert(scene);
                        }
                        return Err(err);
                    }
                }
            }
            UndoDelta::Transaction(applied)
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
            if !matches!(node_kind, NodeKind::VoxelVolume | NodeKind::LowPolyMesh) {
                return Err(CoreError::OutOfBounds);
            }
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let previous_unrigged = rig.unrigged_nodes.contains(node_id);
            let previous_voxel_smooth = rig.smooth_skinned_voxel_nodes.contains(node_id);
            if node_kind == NodeKind::VoxelVolume {
                if *skinned {
                    rig.unrigged_nodes.remove(node_id);
                    rig.smooth_skinned_voxel_nodes.insert(*node_id);
                } else {
                    rig.smooth_skinned_voxel_nodes.remove(node_id);
                    if !rig.is_node_rigidly_bound(*node_id) {
                        rig.unrigged_nodes.remove(node_id);
                    }
                }
            } else if *skinned {
                rig.unrigged_nodes.remove(node_id);
            } else {
                rig.unrigged_nodes.insert(*node_id);
            }
            UndoDelta::RestoreNodeRigSkinned {
                node_id: *node_id,
                previous_unrigged,
                previous_voxel_smooth,
            }
        }
        Command::AddAnimationClip {
            name,
            duration_secs,
        } => {
            let validated_name = crate::scene::validate_node_name(name)?;
            if !duration_secs.is_finite() || !(0.05..=600.0).contains(duration_secs) {
                return Err(CoreError::OutOfBounds);
            }
            let prev_rig = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .get_or_insert_with(CharacterRig::default);
            if rig.animations.len() >= MAX_RIG_CLIPS {
                scene.character_rig = prev_rig;
                return Err(CoreError::OutOfBounds);
            }
            rig.animations
                .push(AnimationClip::new_empty(validated_name, *duration_secs));
            rig.active_animation = rig.animations.len().saturating_sub(1);
            rig.playback_time = 0.0;
            rig.playing = false;
            rig.apply_active_animation();
            UndoDelta::RestoreCharacterRig(prev_rig)
        }
        Command::SetAnimationKeyframe {
            clip_index,
            bone_id,
            keyframe,
        } => {
            let normalized = validate_keyframe_fields(keyframe)?;
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if rig.bone(*bone_id).is_none() {
                return Err(CoreError::OutOfBounds);
            }
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            let existing_ch = clip.channels.iter().find(|c| c.bone_id == *bone_id);
            if existing_ch.is_none() && clip.channels.len() >= MAX_TRACKS_PER_CLIP {
                return Err(CoreError::OutOfBounds);
            }
            if let Some(ch) = existing_ch {
                let replaces = ch
                    .keyframes
                    .iter()
                    .any(|k| (k.time_secs - normalized.time_secs).abs() <= 1e-3);
                if !replaces && ch.keyframes.len() >= MAX_KEYFRAMES_PER_CHANNEL {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let previous = clip.clone();
            clip.upsert_keyframe(*bone_id, normalized);
            UndoDelta::RestoreAnimationClip {
                clip_index: *clip_index,
                previous,
            }
        }
        Command::RemoveAnimationKeyframe {
            clip_index,
            bone_id,
            time_secs,
        } => {
            if !time_secs.is_finite() || *time_secs < 0.0 {
                return Err(CoreError::OutOfBounds);
            }
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            let previous = clip.clone();
            clip.remove_keyframe(*bone_id, *time_secs)
                .ok_or(CoreError::OutOfBounds)?;
            UndoDelta::RestoreAnimationClip {
                clip_index: *clip_index,
                previous,
            }
        }
        Command::SetMorphWeightKeyframe {
            clip_index,
            node_id,
            target,
            time_secs,
            weight,
        } => {
            let validated_target = crate::scene::validate_node_name(target)?;
            if !time_secs.is_finite()
                || !(0.0..=600.0).contains(time_secs)
                || !weight.is_finite()
                || !(0.0..=1.0).contains(weight)
            {
                return Err(CoreError::OutOfBounds);
            }
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            let existing = clip
                .morph_tracks
                .iter()
                .find(|t| t.node == *node_id && t.target == validated_target);
            if existing.is_none() && clip.morph_tracks.len() >= MAX_TRACKS_PER_CLIP {
                return Err(CoreError::OutOfBounds);
            }
            if let Some(tr) = existing {
                let replaces = tr
                    .keys
                    .iter()
                    .any(|k| (k.time_secs - *time_secs).abs() <= 1e-3);
                if !replaces && tr.keys.len() >= MAX_KEYFRAMES_PER_CHANNEL {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let previous = clip.clone();
            clip.upsert_morph_weight(*node_id, &validated_target, *time_secs, *weight);
            UndoDelta::RestoreAnimationClip {
                clip_index: *clip_index,
                previous,
            }
        }
        Command::SetVisibilityKeyframe {
            clip_index,
            node_id,
            time_secs,
            visible,
        } => {
            if !time_secs.is_finite() || !(0.0..=600.0).contains(time_secs) {
                return Err(CoreError::OutOfBounds);
            }
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            let existing = clip.visibility_tracks.iter().find(|t| t.node == *node_id);
            if existing.is_none() && clip.visibility_tracks.len() >= MAX_TRACKS_PER_CLIP {
                return Err(CoreError::OutOfBounds);
            }
            if let Some(tr) = existing {
                let replaces = tr
                    .keys
                    .iter()
                    .any(|k| (k.time_secs - *time_secs).abs() <= 1e-3);
                if !replaces && tr.keys.len() >= MAX_KEYFRAMES_PER_CHANNEL {
                    return Err(CoreError::OutOfBounds);
                }
            }
            clip.upsert_visibility_key(*node_id, *time_secs, *visible);
            rig.apply_active_animation();
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::RemoveVisibilityKeyframe {
            clip_index,
            node_id,
            time_secs,
        } => {
            if !time_secs.is_finite() || *time_secs < 0.0 {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.remove_visibility_key(*node_id, *time_secs)
                .ok_or(CoreError::OutOfBounds)?;
            rig.apply_active_animation();
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::SetParentSwitchKeyframe {
            clip_index,
            node_id,
            key,
        } => {
            if !key.time_secs.is_finite()
                || !(0.0..=600.0).contains(&key.time_secs)
                || !key.position.is_finite()
                || !key.rotation.is_finite()
                || key.rotation.length_squared() <= 1e-8
            {
                return Err(CoreError::OutOfBounds);
            }
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if let Some(bid) = key.bone_id {
                if rig.bone(bid).is_none() {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            let existing = clip
                .parent_switch_tracks
                .iter()
                .find(|t| t.node == *node_id);
            if existing.is_none() && clip.parent_switch_tracks.len() >= MAX_TRACKS_PER_CLIP {
                return Err(CoreError::OutOfBounds);
            }
            if let Some(tr) = existing {
                let replaces = tr
                    .keys
                    .iter()
                    .any(|k| (k.time_secs - key.time_secs).abs() <= 1e-3);
                if !replaces && tr.keys.len() >= MAX_KEYFRAMES_PER_CHANNEL {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let mut normalized_key = *key;
            normalized_key.rotation =
                crate::character::safe_quat_normalize(normalized_key.rotation);
            clip.upsert_parent_switch_key(*node_id, normalized_key);
            rig.apply_active_animation();
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::RemoveParentSwitchKeyframe {
            clip_index,
            node_id,
            time_secs,
        } => {
            if !time_secs.is_finite() || *time_secs < 0.0 {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.remove_parent_switch_key(*node_id, *time_secs)
                .ok_or(CoreError::OutOfBounds)?;
            rig.apply_active_animation();
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::SetClipLayers { layers } => {
            if layers.len() > MAX_CLIP_LAYERS {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            for layer in layers {
                if layer.clip_index >= rig.animations.len()
                    || !layer.time_offset.is_finite()
                    || !layer.weight.is_finite()
                    || !(0.0..=1.0).contains(&layer.weight)
                {
                    return Err(CoreError::OutOfBounds);
                }
            }
            rig.clip_layers = layers.clone();
            rig.apply_active_animation();
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::UpsertAnimationClip { clip, activate } => {
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let mut validated = clip.clone();
            rig.validate_animation_clip(&mut validated)?;
            if let Some(idx) = rig.animations.iter().position(|c| c.name == validated.name) {
                rig.animations[idx] = validated;
                if *activate {
                    rig.active_animation = idx;
                }
                rig.apply_active_animation();
                UndoDelta::RestoreCharacterRig(prev)
            } else {
                if rig.animations.len() >= MAX_RIG_CLIPS {
                    return Err(CoreError::OutOfBounds);
                }
                rig.animations.push(validated);
                if *activate {
                    rig.active_animation = rig.animations.len().saturating_sub(1);
                }
                rig.apply_active_animation();
                UndoDelta::RestoreCharacterRig(prev)
            }
        }
        Command::ReplaceAnimationClip {
            clip_index,
            clip,
            activate,
        } => {
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if *clip_index >= rig.animations.len() {
                return Err(CoreError::OutOfBounds);
            }
            let mut validated = clip.clone();
            rig.validate_animation_clip(&mut validated)?;
            rig.animations[*clip_index] = validated;
            if *activate {
                rig.active_animation = *clip_index;
            }
            rig.apply_active_animation();
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::RemoveMorphWeightKeyframe {
            clip_index,
            node_id,
            target,
            time_secs,
        } => {
            if !time_secs.is_finite() || *time_secs < 0.0 {
                return Err(CoreError::OutOfBounds);
            }
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            let previous = clip.clone();
            clip.remove_morph_weight(*node_id, target, *time_secs)
                .ok_or(CoreError::OutOfBounds)?;
            UndoDelta::RestoreAnimationClip {
                clip_index: *clip_index,
                previous,
            }
        }
        Command::SetActiveAnimationClip { clip_index } => {
            let previous = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if *clip_index >= rig.animations.len() {
                return Err(CoreError::OutOfBounds);
            }
            rig.active_animation = *clip_index;
            rig.playback_time = 0.0;
            rig.apply_active_animation();
            UndoDelta::RestoreCharacterRig(previous)
        }
        Command::RemoveAnimationClip { clip_index } => {
            let previous = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if *clip_index >= rig.animations.len() {
                return Err(CoreError::OutOfBounds);
            }
            rig.animations.remove(*clip_index);
            rig.clip_layers.retain_mut(|layer| {
                if layer.clip_index == *clip_index {
                    false
                } else {
                    if layer.clip_index > *clip_index {
                        layer.clip_index -= 1;
                    }
                    true
                }
            });
            if rig.animations.is_empty() {
                rig.active_animation = 0;
                rig.playback_time = 0.0;
                rig.playing = false;
                for b in &mut rig.bones {
                    b.pose_local = b.rest_local;
                }
                rig.morph_weights.clear();
                rig.node_visibility.clear();
                rig.node_parent_overrides.clear();
                rig.node_transform_overrides.clear();
                if !rig.constraints.is_empty() {
                    crate::character::evaluate_rig_constraints(rig);
                }
            } else {
                if *clip_index < rig.active_animation {
                    rig.active_animation -= 1;
                } else if rig.active_animation >= rig.animations.len() {
                    rig.active_animation = rig.animations.len() - 1;
                }
                rig.apply_active_animation();
            }
            UndoDelta::RestoreCharacterRig(previous)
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
                let mesh = LowPolyMesh::cow_mut(mesh_arc);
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
        Command::SetNodeTransformKeyframe {
            clip_index,
            node_id,
            keyframe,
        } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            let normalized = validate_keyframe_fields(keyframe)?;
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .get_or_insert_with(CharacterRig::default);
            if rig.animations.is_empty() && *clip_index == 0 {
                rig.animations.push(AnimationClip::new_empty(
                    "SceneAnim",
                    normalized.time_secs.max(1.0),
                ));
            }
            let Some(clip) = rig.animations.get_mut(*clip_index) else {
                scene.character_rig = prev;
                return Err(CoreError::OutOfBounds);
            };
            let existing = clip
                .node_transform_tracks
                .iter()
                .find(|t| t.node == *node_id);
            if existing.is_none() && clip.node_transform_tracks.len() >= MAX_TRACKS_PER_CLIP {
                scene.character_rig = prev;
                return Err(CoreError::OutOfBounds);
            }
            if let Some(tr) = existing {
                let replaces = tr
                    .keyframes
                    .iter()
                    .any(|k| (k.time_secs - normalized.time_secs).abs() <= 1e-3);
                if !replaces && tr.keyframes.len() >= MAX_KEYFRAMES_PER_CHANNEL {
                    scene.character_rig = prev;
                    return Err(CoreError::OutOfBounds);
                }
            }
            clip.upsert_node_transform_key(*node_id, normalized);
            rig.apply_active_animation();
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::RemoveNodeTransformKeyframe {
            clip_index,
            node_id,
            time_secs,
        } => {
            if !time_secs.is_finite() || *time_secs < 0.0 {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.remove_node_transform_key(*node_id, *time_secs)
                .ok_or(CoreError::OutOfBounds)?;
            rig.apply_active_animation();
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
        Command::SetAnimationPlaybackTime {
            clip_index,
            time_secs,
            playing,
        } => {
            if !time_secs.is_finite() || *time_secs < 0.0 {
                return Err(CoreError::OutOfBounds);
            }
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if let Some(idx) = *clip_index {
                if idx >= rig.animations.len() {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let delta = UndoDelta::RestoreAnimationPlayback {
                previous_active_animation: rig.active_animation,
                previous_playback_time: rig.playback_time,
                previous_playing: rig.playing,
                previous_bone_poses: rig.bones.iter().map(|b| (b.id, b.pose_local)).collect(),
                previous_morph_weights: rig.morph_weights.clone(),
                previous_node_visibility: rig.node_visibility.clone(),
                previous_node_parent_overrides: rig.node_parent_overrides.clone(),
                previous_node_transform_overrides: rig.node_transform_overrides.clone(),
            };
            if let Some(idx) = *clip_index {
                rig.active_animation = idx;
            }
            rig.playback_time = *time_secs;
            rig.playing = if rig.animations.is_empty() {
                false
            } else {
                playing.unwrap_or(false)
            };
            rig.apply_active_animation();
            delta
        }
        Command::CreateBoneGrid { spec, bind_node } => {
            let target_entry = bind_node
                .and_then(|nid| scene.group_path_for_node(nid))
                .and_then(|gp| scene.render_refs.get(gp))
                .or_else(|| {
                    scene
                        .render_refs
                        .get(&crate::scene::GroupPath::single_asset_root())
                });
            if let Some(entry) = target_entry {
                if !entry.type_file.allows_cloth_bone_grid() {
                    return Err(CoreError::GroupTypeMismatch {
                        group_path: entry.group_path.to_string(),
                        expected: entry.type_file.to_string(),
                        kind: NodeKind::LowPolyMesh,
                    });
                }
            }
            let previous = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .get_or_insert_with(CharacterRig::default);
            let result = match crate::character::create_bone_grid(rig, spec) {
                Ok(res) => res,
                Err(err) => {
                    scene.character_rig = previous;
                    return Err(err);
                }
            };
            if let Some(nid) = *bind_node {
                if !scene.nodes.contains_key(&nid) {
                    scene.character_rig = previous;
                    return Err(CoreError::NodeNotFound(nid));
                }
                crate::character::assign_bone_grid_mask(rig, nid, result.all_bone_ids());
            }
            UndoDelta::RestoreCharacterRig(previous)
        }
        Command::BakeClothGridAnimation {
            bone_prefix,
            params,
        } => {
            let previous = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let trimmed_prefix = bone_prefix.trim();
            let eff_prefix = if trimmed_prefix.is_empty() {
                "Cloth"
            } else {
                trimmed_prefix
            };
            let prefix_tag = format!("{eff_prefix}_c");
            let mut col_map: std::collections::BTreeMap<usize, Vec<(usize, BoneId)>> =
                std::collections::BTreeMap::new();
            let parse_canonical_usize = |s: &str| -> Option<usize> {
                if s.is_empty()
                    || !s.bytes().all(|b| b.is_ascii_digit())
                    || (s.len() > 1 && s.starts_with('0'))
                {
                    return None;
                }
                s.parse::<usize>().ok()
            };
            for bone in &rig.bones {
                if let Some(rest) = bone.name.strip_prefix(&prefix_tag) {
                    if let Some((c_str, r_str)) = rest.split_once("_r") {
                        if let (Some(c), Some(r)) =
                            (parse_canonical_usize(c_str), parse_canonical_usize(r_str))
                        {
                            col_map.entry(c).or_default().push((r, bone.id));
                        }
                    }
                }
            }
            if col_map.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            let mut columns = Vec::with_capacity(col_map.len());
            for (_, mut rows) in col_map {
                rows.sort_by_key(|(r, _)| *r);
                columns.push(rows.into_iter().map(|(_, id)| id).collect());
            }
            let clip_idx = match crate::character::bake_cloth_grid_animation(rig, &columns, params)
            {
                Ok(idx) => idx,
                Err(err) => {
                    scene.character_rig = previous;
                    return Err(err);
                }
            };
            rig.active_animation = clip_idx;
            rig.apply_active_animation();
            UndoDelta::RestoreCharacterRig(previous)
        }
        Command::ApplyStickGizmoPose { params } => {
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let previous = crate::character::apply_stick_gizmo_pose(rig, params)?;
            UndoDelta::RestoreBoneRotations(previous)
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
            let bone = rig.bone_mut(*bone_id).ok_or(CoreError::OutOfBounds)?;
            let previous = bone.pose_local.scale;
            bone.pose_local.scale = *scale;
            UndoDelta::RestoreBoneScale {
                bone_id: *bone_id,
                previous,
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
        Command::SetChainPole { end_bone_id, pole } => {
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if rig.bone(*end_bone_id).is_none() {
                return Err(CoreError::OutOfBounds);
            }
            match pole {
                Some(p) if p.is_finite() => {
                    rig.chain_poles.insert(*end_bone_id, *p);
                }
                Some(_) => return Err(CoreError::OutOfBounds),
                None => {
                    rig.chain_poles.remove(end_bone_id);
                }
            }
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::UpsertRigConstraint { constraint } => {
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let mut normalized = constraint.clone();
            let cname = match &mut normalized {
                crate::character::BoneConstraint::IkFkBlend {
                    name,
                    root,
                    mid,
                    end,
                    target,
                    pole,
                    weight,
                } => {
                    *name = crate::scene::validate_node_name(name)?;
                    let mid_parent = rig.bone(*mid).and_then(|b| b.parent);
                    let end_parent = rig.bone(*end).and_then(|b| b.parent);
                    if !target.is_finite()
                        || !weight.is_finite()
                        || !(0.0..=1.0).contains(weight)
                        || pole.is_some_and(|p| !p.is_finite())
                        || rig.bone(*root).is_none()
                        || *root == *mid
                        || *mid == *end
                        || *root == *end
                        || mid_parent != Some(*root)
                        || end_parent != Some(*mid)
                    {
                        return Err(CoreError::OutOfBounds);
                    }
                    name.clone()
                }
                crate::character::BoneConstraint::LookAt {
                    name,
                    bone_id,
                    target,
                    up,
                    influence,
                } => {
                    *name = crate::scene::validate_node_name(name)?;
                    if !target.is_finite()
                        || !up.is_finite()
                        || up.length_squared() <= 1e-8
                        || !influence.is_finite()
                        || !(0.0..=1.0).contains(influence)
                        || rig.bone(*bone_id).is_none()
                    {
                        return Err(CoreError::OutOfBounds);
                    }
                    name.clone()
                }
                crate::character::BoneConstraint::CopyTransform {
                    name,
                    bone_id,
                    source_bone_id,
                    influence,
                } => {
                    *name = crate::scene::validate_node_name(name)?;
                    if !influence.is_finite()
                        || !(0.0..=1.0).contains(influence)
                        || *bone_id == *source_bone_id
                        || rig.bone(*bone_id).is_none()
                        || rig.bone(*source_bone_id).is_none()
                    {
                        return Err(CoreError::OutOfBounds);
                    }
                    name.clone()
                }
            };
            if let Some(existing) = rig.constraints.iter_mut().find(|c| {
                let n = match c {
                    crate::character::BoneConstraint::IkFkBlend { name, .. }
                    | crate::character::BoneConstraint::LookAt { name, .. }
                    | crate::character::BoneConstraint::CopyTransform { name, .. } => name.as_str(),
                };
                n == cname
            }) {
                *existing = normalized;
            } else {
                if rig.constraints.len() >= MAX_CONSTRAINTS {
                    return Err(CoreError::OutOfBounds);
                }
                rig.constraints.push(normalized);
            }
            crate::character::evaluate_rig_constraints(rig);
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::RemoveRigConstraint { name } => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let before = rig.constraints.len();
            rig.constraints.retain(|c| {
                let n = match c {
                    crate::character::BoneConstraint::IkFkBlend { name, .. }
                    | crate::character::BoneConstraint::LookAt { name, .. }
                    | crate::character::BoneConstraint::CopyTransform { name, .. } => name.as_str(),
                };
                n != trimmed
            });
            if rig.constraints.len() == before {
                return Err(CoreError::OutOfBounds);
            }
            if !rig.animations.is_empty() {
                rig.apply_active_animation();
            } else {
                for b in &mut rig.bones {
                    b.pose_local = b.rest_local;
                }
                crate::character::evaluate_rig_constraints(rig);
            }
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
        Command::AddAnimationEvent { clip_index, event } => {
            let validated_name = crate::scene::validate_node_name(&event.name)?;
            if !event.time_secs.is_finite()
                || event.time_secs < 0.0
                || event.time_secs > 600.0
                || event.payload.len() > MAX_EVENT_PAYLOAD_LEN
            {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            if clip.events.len() >= MAX_EVENTS_PER_CLIP {
                return Err(CoreError::OutOfBounds);
            }
            let mut normalized = event.clone();
            normalized.name = validated_name;
            clip.events.push(normalized);
            clip.events
                .sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::RemoveAnimationEvent {
            clip_index,
            event_index,
        } => {
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let clip = rig
                .animations
                .get_mut(*clip_index)
                .ok_or(CoreError::OutOfBounds)?;
            clip.remove_event(*event_index)
                .ok_or(CoreError::OutOfBounds)?;
            UndoDelta::RestoreCharacterRig(prev)
        }
        Command::ApplyFootRoll {
            heel_id,
            ball_id,
            toe_id,
            roll_deg,
        } => {
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            if !crate::character::apply_foot_roll(rig, *heel_id, *ball_id, *toe_id, *roll_deg) {
                return Err(CoreError::OutOfBounds);
            }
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
        Command::RetargetClipFromMixamo {
            tracks,
            clip_name,
            duration_secs,
            height_scale,
            activate,
        } => {
            let validated_name = crate::scene::validate_node_name(clip_name)?;
            if !duration_secs.is_finite()
                || !(0.05..=600.0).contains(duration_secs)
                || !height_scale.is_finite()
                || !(0.01..=100.0).contains(height_scale)
            {
                return Err(CoreError::OutOfBounds);
            }
            let mut validated_tracks = Vec::with_capacity(tracks.len());
            for (src_name, kfs) in tracks {
                let mut clean_kfs = Vec::with_capacity(kfs.len());
                for kf in kfs {
                    clean_kfs.push(validate_keyframe_fields(kf)?);
                }
                clean_kfs.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
                validated_tracks.push((src_name.clone(), clean_kfs));
            }
            let prev = scene.character_rig.clone();
            let rig = scene
                .character_rig
                .as_mut()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let retargeted = crate::character::retarget_clip_from_mixamo(
                rig,
                &validated_tracks,
                validated_name.clone(),
                *duration_secs,
                *height_scale,
            );
            if retargeted.channels.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            let clip_idx =
                if let Some(pos) = rig.animations.iter().position(|c| c.name == validated_name) {
                    rig.animations[pos] = retargeted;
                    pos
                } else {
                    if rig.animations.len() >= MAX_RIG_CLIPS {
                        return Err(CoreError::OutOfBounds);
                    }
                    rig.animations.push(retargeted);
                    rig.animations.len() - 1
                };
            if *activate {
                rig.active_animation = clip_idx;
                rig.playback_time = 0.0;
                rig.apply_active_animation();
            }
            UndoDelta::RestoreCharacterRig(prev)
        }
        _ => return Err(CoreError::OutOfBounds),
    };
    super::bump_mesh_versions_for_delta(&delta, scene);
    super::bump_generation_counters_for_delta(&delta, scene);
    scene.mark_command_revision();
    Ok(delta)
}
