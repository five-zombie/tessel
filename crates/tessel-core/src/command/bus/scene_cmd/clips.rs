#![allow(unused_imports, unused_variables)]
use super::{validate_parent_depth, validate_transform_finite};
use crate::character::{
    AnimationClip, Bone, BoneId, CharacterRig, ClipLayer, Keyframe, SkinBinding,
};
use crate::command::bus::insert_validated_scene_node;
use crate::command::bus::{Command, UndoDelta};
use crate::error::CoreError;
use crate::mesh::{
    ops as mesh_ops, FaceId, LowPolyMesh, MeshMaterial, MeshPaintLayer, MeshTexture, PrimitiveKind,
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
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
