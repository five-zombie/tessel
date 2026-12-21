#![allow(unused_imports, unused_variables)]
use super::{apply_rig_template, validate_keyframe_fields};
use crate::character::{
    AnimationClip, Bone, BoneId, CharacterRig, ClipLayer, Keyframe, SkinBinding,
};
use crate::command::bus::PropertyPatch;
use crate::command::bus::{Command, UndoDelta};
use crate::error::CoreError;
use crate::mesh::LowPolyMesh;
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
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
