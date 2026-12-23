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
                    ..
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
                        kind: NodeKind::PolyMesh,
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
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
