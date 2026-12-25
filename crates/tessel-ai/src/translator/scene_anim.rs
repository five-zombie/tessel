//! Standalone Scene Animation MCP / Direct AI translator handlers (`CH-01`).
//! Operates directly on `SceneState::scene_animation` (`SceneClip`, `NodeTransformTrack`,
//! `VisibilityTrack`, `MorphWeightTrack`, `CameraTrack`, `Events`) without creating or
//! requiring a `CharacterRig`.

use serde_json::{json, Value};
use tessel_core::{
    AnimationEventKey, CameraKeyframe, Command, HistoryStack, Keyframe, NodeId, SceneState,
};

use super::helpers::{
    execute_commands, parse_interpolation_strict, parse_opt_bool_default, parse_opt_bool_opt,
    parse_opt_f32_finite, parse_opt_str, parse_opt_vec3, parse_rotation_deg, quat_to_degrees,
    resolve_single_node_id,
};
use crate::error::AiError;

pub(super) fn is_scene_anim_tool(name: &str) -> bool {
    matches!(
        name,
        "scene_create_clip"
            | "scene_update_clip"
            | "scene_remove_clip"
            | "scene_inspect_clip"
            | "scene_set_active_clip"
            | "scene_set_playback_time"
            | "scene_set_node_keyframe"
            | "scene_remove_node_keyframe"
            | "scene_set_visibility_keyframe"
            | "scene_remove_visibility_keyframe"
            | "scene_set_morph_weight"
            | "scene_remove_morph_weight"
            | "scene_set_camera_keyframe"
            | "scene_remove_camera_keyframe"
            | "scene_add_event"
            | "scene_remove_event"
            | "scene_sequencer"
    )
}

fn resolve_scene_clip_index(args: &Value, scene: &SceneState) -> Result<usize, AiError> {
    if let Some(name) = parse_opt_str(args, "clip_name")? {
        let trimmed = name.trim();
        if let Some(idx) = scene
            .scene_animation
            .clips
            .iter()
            .position(|c| c.name == trimmed)
        {
            return Ok(idx);
        }
        return Err(AiError::InvalidArguments(format!(
            "scene clip '{trimmed}' not found"
        )));
    }
    if let Some(v) = args.get("clip_index").filter(|v| !v.is_null()) {
        let idx = v.as_u64().ok_or_else(|| {
            AiError::InvalidArguments("'clip_index' must be a non-negative integer".into())
        })? as usize;
        if idx >= scene.scene_animation.clips.len() {
            return Err(AiError::InvalidArguments(format!(
                "scene clip_index {idx} out of range (clips: {})",
                scene.scene_animation.clips.len()
            )));
        }
        return Ok(idx);
    }
    if scene.scene_animation.clips.is_empty() {
        return Err(AiError::InvalidArguments(
            "scene has no scene animation clips; call scene_anim(action='create_clip') first"
                .into(),
        ));
    }
    Ok(scene
        .scene_animation
        .active_clip
        .min(scene.scene_animation.clips.len() - 1))
}

fn plan_scene_clip_or_create(
    args: &Value,
    scene: &SceneState,
    default_duration: f32,
) -> Result<(usize, Option<Command>), AiError> {
    let dur = parse_opt_f32_finite(args, "duration_secs", default_duration)?;
    if !(0.05..=600.0).contains(&dur) {
        return Err(AiError::InvalidArguments(
            "'duration_secs' must be finite in 0.05..=600.0".into(),
        ));
    }
    if let Some(name) = parse_opt_str(args, "clip_name")? {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AiError::InvalidArguments(
                "'clip_name' must not be empty".into(),
            ));
        }
        if let Some(idx) = scene
            .scene_animation
            .clips
            .iter()
            .position(|c| c.name == trimmed)
        {
            return Ok((idx, None));
        }
        let next_idx = scene.scene_animation.clips.len();
        return Ok((
            next_idx,
            Some(Command::AddSceneClip {
                name: trimmed.to_string(),
                duration_secs: dur,
                activate: true,
            }),
        ));
    }
    if let Some(v) = args.get("clip_index").filter(|v| !v.is_null()) {
        let idx = v.as_u64().ok_or_else(|| {
            AiError::InvalidArguments("'clip_index' must be a non-negative integer".into())
        })? as usize;
        if idx < scene.scene_animation.clips.len() {
            return Ok((idx, None));
        }
        if idx == 0 && scene.scene_animation.clips.is_empty() {
            return Ok((
                0,
                Some(Command::AddSceneClip {
                    name: "SceneAnim".into(),
                    duration_secs: dur,
                    activate: true,
                }),
            ));
        }
        return Err(AiError::InvalidArguments(format!(
            "scene clip_index {idx} out of range"
        )));
    }
    if scene.scene_animation.clips.is_empty() {
        return Ok((
            0,
            Some(Command::AddSceneClip {
                name: "SceneAnim".into(),
                duration_secs: dur,
                activate: true,
            }),
        ));
    }
    Ok((
        scene
            .scene_animation
            .active_clip
            .min(scene.scene_animation.clips.len() - 1),
        None,
    ))
}

fn parse_required_time_secs(args: &Value) -> Result<f32, AiError> {
    let t = args
        .get("time_secs")
        .and_then(Value::as_f64)
        .ok_or_else(|| AiError::InvalidArguments("missing 'time_secs'".into()))? as f32;
    if !t.is_finite() || !(0.0..=600.0).contains(&t) {
        return Err(AiError::InvalidArguments(
            "'time_secs' must be finite in 0.0..=600.0".into(),
        ));
    }
    Ok(t)
}

pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    match name {
        "scene_create_clip" => {
            let clip_name = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'name'".into()))?
                .to_string();
            let duration_secs = parse_opt_f32_finite(args, "duration_secs", 2.0)?;
            if !(0.05..=600.0).contains(&duration_secs) {
                return Err(AiError::InvalidArguments(
                    "'duration_secs' must be finite in 0.05..=600.0".into(),
                ));
            }
            let activate = parse_opt_bool_default(args, "activate", true)?;
            let overwrite = parse_opt_bool_default(args, "overwrite", false)?;
            if let Some(existing_idx) = scene
                .scene_animation
                .clips
                .iter()
                .position(|c| c.name == clip_name)
            {
                if !overwrite {
                    return Err(AiError::InvalidArguments(format!(
                        "scene animation clip '{clip_name}' already exists; pass overwrite=true to replace it"
                    )));
                }
                history.execute(
                    scene,
                    Command::ReplaceSceneClip {
                        clip_index: existing_idx,
                        clip: tessel_core::SceneClip::new_empty(clip_name.clone(), duration_secs),
                        activate,
                    },
                )?;
                return Ok(json!({
                    "ok": true,
                    "scope": "scene",
                    "clip_index": existing_idx,
                    "name": clip_name,
                    "duration_secs": duration_secs
                }));
            }
            history.execute(
                scene,
                Command::AddSceneClip {
                    name: clip_name.clone(),
                    duration_secs,
                    activate,
                },
            )?;
            let clip_index = scene
                .scene_animation
                .clips
                .iter()
                .position(|c| c.name == clip_name)
                .unwrap_or(0);
            Ok(json!({
                "ok": true,
                "scope": "scene",
                "clip_index": clip_index,
                "name": clip_name,
                "duration_secs": duration_secs
            }))
        }
        "scene_update_clip" => {
            let clip_index = resolve_scene_clip_index(args, scene)?;
            let new_name = match parse_opt_str(args, "name")? {
                None => None,
                Some(s) => {
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        return Err(AiError::InvalidArguments("'name' must not be empty".into()));
                    }
                    Some(trimmed.to_string())
                }
            };
            let duration_secs = match args.get("duration_secs") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let d = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'duration_secs' must be a number".into())
                    })? as f32;
                    if !d.is_finite() || !(0.05..=600.0).contains(&d) {
                        return Err(AiError::InvalidArguments(
                            "'duration_secs' must be finite in 0.05..=600.0".into(),
                        ));
                    }
                    Some(d)
                }
            };
            let looping = parse_opt_bool_opt(args, "looping")?;
            let stepped_fps = match args.get("stepped_fps") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(v) => {
                    let fps = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'stepped_fps' must be a number or null".into())
                    })? as f32;
                    if !fps.is_finite() || !(1.0..=60.0).contains(&fps) {
                        return Err(AiError::InvalidArguments(
                            "'stepped_fps' must be finite in 1.0..=60.0".into(),
                        ));
                    }
                    Some(Some(fps))
                }
            };
            if new_name.is_none()
                && duration_secs.is_none()
                && looping.is_none()
                && stepped_fps.is_none()
            {
                return Err(AiError::InvalidArguments(
                    "scene_update_clip requires 'name', 'duration_secs', 'looping', and/or 'stepped_fps'"
                        .into(),
                ));
            }
            history.execute(
                scene,
                Command::UpdateSceneClipMeta {
                    clip_index,
                    name: new_name,
                    duration_secs,
                    looping,
                    stepped_fps,
                },
            )?;
            let clip = &scene.scene_animation.clips[clip_index];
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "name": clip.name,
                "duration_secs": clip.duration_secs,
                "looping": clip.looping,
                "stepped_fps": clip.stepped_fps
            }))
        }
        "scene_remove_clip" => {
            let clip_index = resolve_scene_clip_index(args, scene)?;
            let removed_name = scene.scene_animation.clips[clip_index].name.clone();
            history.execute(scene, Command::RemoveSceneClip { clip_index })?;
            Ok(json!({
                "ok": true,
                "removed_clip": removed_name,
                "remaining_clips": scene.scene_animation.clips.len()
            }))
        }
        "scene_inspect_clip" => {
            let clip_index = resolve_scene_clip_index(args, scene)?;
            let clip = &scene.scene_animation.clips[clip_index];
            let node_tracks: Vec<Value> = clip
                .node_transform_tracks
                .iter()
                .map(|tr| {
                    json!({
                        "node_id": tr.node.0,
                        "keyframe_count": tr.keyframes.len(),
                        "times": tr.keyframes.iter().map(|k| k.time_secs).collect::<Vec<_>>(),
                        "keyframes": tr.keyframes.iter().map(|k| json!({
                            "time_secs": k.time_secs,
                            "translation": k.translation.to_array(),
                            "rotation_deg": quat_to_degrees(k.rotation),
                            "rotation_quat": k.rotation.to_array(),
                            "scale": k.scale.to_array(),
                            "interpolation": k.interpolation
                        })).collect::<Vec<_>>()
                    })
                })
                .collect();
            let vis_tracks: Vec<Value> = clip
                .visibility_tracks
                .iter()
                .map(|tr| {
                    json!({
                        "node_id": tr.node.0,
                        "keys": tr.keys.iter().map(|k| json!({ "time_secs": k.time_secs, "visible": k.visible })).collect::<Vec<_>>()
                    })
                })
                .collect();
            let morph_tracks: Vec<Value> = clip
                .morph_tracks
                .iter()
                .map(|tr| {
                    json!({
                        "node_id": tr.node.0,
                        "target": tr.target,
                        "key_count": tr.keys.len()
                    })
                })
                .collect();
            let camera_keys: Vec<Value> = clip
                .camera_track
                .as_ref()
                .map(|ct| {
                    ct.keys
                        .iter()
                        .map(|k| {
                            json!({
                                "time_secs": k.time_secs,
                                "target": k.target,
                                "yaw": k.yaw,
                                "pitch": k.pitch,
                                "distance": k.distance
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let events: Vec<Value> = clip
                .events
                .iter()
                .map(|e| json!({ "time_secs": e.time_secs, "name": e.name, "payload": e.payload }))
                .collect();
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "name": clip.name,
                "duration_secs": clip.duration_secs,
                "looping": clip.looping,
                "stepped_fps": clip.stepped_fps,
                "active_clip": scene.scene_animation.active_clip,
                "playback_time": scene.scene_animation.playback_time,
                "playing": scene.scene_animation.playing,
                "node_transform_tracks": node_tracks,
                "visibility_tracks": vis_tracks,
                "morph_tracks": morph_tracks,
                "camera_keys": camera_keys,
                "events": events
            }))
        }
        "scene_set_active_clip" => {
            let clip_index = resolve_scene_clip_index(args, scene)?;
            history.execute(scene, Command::SetActiveSceneClip { clip_index })?;
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "name": scene.scene_animation.clips[clip_index].name
            }))
        }
        "scene_set_playback_time" => {
            let mut cmds = Vec::new();
            if args.get("clip_index").is_some_and(|v| !v.is_null())
                || args.get("clip_name").is_some_and(|v| !v.is_null())
            {
                let clip_index = resolve_scene_clip_index(args, scene)?;
                cmds.push(Command::SetActiveSceneClip { clip_index });
            }
            let playing = parse_opt_bool_opt(args, "playing")?;
            let time_secs = match args.get("time_secs") {
                None | Some(Value::Null) => {
                    if playing.is_some() {
                        scene.scene_animation.playback_time
                    } else {
                        return Err(AiError::InvalidArguments(
                            "missing 'time_secs' or 'playing'".into(),
                        ));
                    }
                }
                Some(v) => {
                    let t = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'time_secs' must be a finite number".into())
                    })? as f32;
                    if !t.is_finite() || !(0.0..=600.0).contains(&t) {
                        return Err(AiError::InvalidArguments(
                            "'time_secs' must be finite in 0.0..=600.0".into(),
                        ));
                    }
                    t
                }
            };
            cmds.push(Command::SetScenePlayback { time_secs, playing });
            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "scope": "scene",
                "clip_index": scene.scene_animation.active_clip,
                "time_secs": scene.scene_animation.playback_time,
                "playing": scene.scene_animation.playing,
                "camera_pose": scene.scene_animation.active_camera_pose
            }))
        }
        "scene_set_node_keyframe" => {
            let parse_entry = |obj: &Value| -> Result<(NodeId, Keyframe), AiError> {
                let node_id = resolve_single_node_id(obj, "node_id", "node_name", scene, false)?;
                let time_secs = parse_required_time_secs(obj)?;
                let rotation = if obj.get("rotation_deg").is_some_and(|v| !v.is_null()) {
                    parse_rotation_deg(obj)?
                } else {
                    glam::Quat::IDENTITY
                };
                let translation = parse_opt_vec3(obj, "translation")?.unwrap_or(glam::Vec3::ZERO);
                let scale = parse_opt_vec3(obj, "scale")?.unwrap_or(glam::Vec3::ONE);
                let interpolation = parse_interpolation_strict(obj)?;
                Ok((
                    node_id,
                    Keyframe {
                        time_secs,
                        translation,
                        rotation,
                        scale,
                        interpolation,
                    },
                ))
            };

            let bulk_entries: Option<Vec<(NodeId, Keyframe)>> =
                if let Some(arr) = args.get("keyframes") {
                    let list = arr.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'keyframes' must be an array".into())
                    })?;
                    if list.is_empty() || list.len() > 2048 {
                        return Err(AiError::InvalidArguments(
                            "'keyframes' must contain between 1 and 2048 entries".into(),
                        ));
                    }
                    let mut parsed = Vec::with_capacity(list.len());
                    for item in list {
                        parsed.push(parse_entry(item)?);
                    }
                    Some(parsed)
                } else {
                    None
                };

            let single_entry = if bulk_entries.is_none() {
                Some(parse_entry(args)?)
            } else {
                None
            };

            let max_time = bulk_entries
                .as_ref()
                .map(|list| list.iter().map(|(_, k)| k.time_secs).fold(2.0f32, f32::max))
                .or_else(|| single_entry.as_ref().map(|(_, k)| k.time_secs.max(2.0)))
                .unwrap_or(2.0);
            let (clip_index, create_cmd) = plan_scene_clip_or_create(args, scene, max_time)?;

            if let Some(entries) = bulk_entries {
                let count = entries.len();
                let mut cmds =
                    Vec::with_capacity(entries.len() + usize::from(create_cmd.is_some()));
                if let Some(cmd) = create_cmd {
                    cmds.push(cmd);
                }
                cmds.extend(entries.into_iter().map(|(node_id, keyframe)| {
                    Command::SetSceneNodeTransformKeyframe {
                        clip_index,
                        node_id,
                        keyframe,
                    }
                }));
                execute_commands(history, scene, cmds)?;
                return Ok(json!({
                    "ok": true,
                    "scope": "scene",
                    "clip_index": clip_index,
                    "count": count
                }));
            }

            let Some((node_id, keyframe)) = single_entry else {
                return Err(AiError::InvalidArguments("missing keyframe payload".into()));
            };
            let time_secs = keyframe.time_secs;
            let translation = keyframe.translation;
            let rotation = keyframe.rotation;
            let scale = keyframe.scale;
            let mut cmds = Vec::with_capacity(2);
            if let Some(cmd) = create_cmd {
                cmds.push(cmd);
            }
            cmds.push(Command::SetSceneNodeTransformKeyframe {
                clip_index,
                node_id,
                keyframe,
            });
            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "scope": "scene",
                "clip_index": clip_index,
                "node_id": node_id.0,
                "time_secs": time_secs,
                "translation": translation.to_array(),
                "rotation_deg": quat_to_degrees(rotation),
                "scale": scale.to_array()
            }))
        }
        "scene_remove_node_keyframe" => {
            let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, false)?;
            let time_secs = parse_required_time_secs(args)?;
            if let Ok(clip_index) = resolve_scene_clip_index(args, scene) {
                history.execute(
                    scene,
                    Command::RemoveSceneNodeTransformKeyframe {
                        clip_index,
                        node_id,
                        time_secs,
                    },
                )?;
                return Ok(json!({
                    "ok": true,
                    "scope": "scene",
                    "clip_index": clip_index,
                    "node_id": node_id.0,
                    "time_secs": time_secs
                }));
            }
            // Fallback to legacy character_rig clip if present there.
            let rig_clip_idx = super::helpers::resolve_clip_index_readonly(args, scene)?;
            history.execute(
                scene,
                Command::RemoveNodeTransformKeyframe {
                    clip_index: rig_clip_idx,
                    node_id,
                    time_secs,
                },
            )?;
            Ok(json!({
                "ok": true,
                "scope": "character",
                "clip_index": rig_clip_idx,
                "node_id": node_id.0,
                "time_secs": time_secs
            }))
        }
        "scene_set_visibility_keyframe" => {
            let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, false)?;
            let time_secs = parse_required_time_secs(args)?;
            let visible = args
                .get("visible")
                .and_then(Value::as_bool)
                .ok_or_else(|| AiError::InvalidArguments("missing boolean 'visible'".into()))?;
            let (clip_index, create_cmd) =
                plan_scene_clip_or_create(args, scene, time_secs.max(2.0))?;
            let mut cmds = Vec::with_capacity(2);
            if let Some(cmd) = create_cmd {
                cmds.push(cmd);
            }
            cmds.push(Command::SetSceneVisibilityKeyframe {
                clip_index,
                node_id,
                time_secs,
                visible,
            });
            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "scope": "scene",
                "clip_index": clip_index,
                "node_id": node_id.0,
                "time_secs": time_secs,
                "visible": visible
            }))
        }
        "scene_remove_visibility_keyframe" => {
            let clip_index = resolve_scene_clip_index(args, scene)?;
            let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, false)?;
            let time_secs = parse_required_time_secs(args)?;
            history.execute(
                scene,
                Command::RemoveSceneVisibilityKeyframe {
                    clip_index,
                    node_id,
                    time_secs,
                },
            )?;
            Ok(json!({
                "ok": true,
                "scope": "scene",
                "clip_index": clip_index,
                "node_id": node_id.0,
                "time_secs": time_secs
            }))
        }
        "scene_set_morph_weight" => {
            let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, false)?;
            let target = args
                .get("target")
                .or_else(|| args.get("morph_name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'target'".into()))?
                .to_string();
            let time_secs = parse_required_time_secs(args)?;
            let weight = args
                .get("weight")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'weight'".into()))?
                as f32;
            if !weight.is_finite() || !(0.0..=1.0).contains(&weight) {
                return Err(AiError::InvalidArguments(
                    "'weight' must be finite in 0.0..=1.0".into(),
                ));
            }
            let (clip_index, create_cmd) =
                plan_scene_clip_or_create(args, scene, time_secs.max(2.0))?;
            let mut cmds = Vec::with_capacity(2);
            if let Some(cmd) = create_cmd {
                cmds.push(cmd);
            }
            cmds.push(Command::SetSceneMorphWeightKeyframe {
                clip_index,
                node_id,
                target: target.clone(),
                time_secs,
                weight,
            });
            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "scope": "scene",
                "clip_index": clip_index,
                "node_id": node_id.0,
                "target": target,
                "time_secs": time_secs,
                "weight": weight
            }))
        }
        "scene_remove_morph_weight" => {
            let clip_index = resolve_scene_clip_index(args, scene)?;
            let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, false)?;
            let target = args
                .get("target")
                .or_else(|| args.get("morph_name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'target'".into()))?
                .to_string();
            let time_secs = parse_required_time_secs(args)?;
            history.execute(
                scene,
                Command::RemoveSceneMorphWeightKeyframe {
                    clip_index,
                    node_id,
                    target: target.clone(),
                    time_secs,
                },
            )?;
            Ok(json!({
                "ok": true,
                "scope": "scene",
                "clip_index": clip_index,
                "node_id": node_id.0,
                "target": target,
                "time_secs": time_secs
            }))
        }
        "scene_set_camera_keyframe" => {
            let time_secs = parse_required_time_secs(args)?;
            let target = parse_opt_vec3(args, "target")?.unwrap_or(glam::Vec3::ZERO);
            let yaw = if args.get("yaw_deg").is_some_and(|v| !v.is_null()) {
                parse_opt_f32_finite(args, "yaw_deg", 0.0)?.to_radians()
            } else {
                parse_opt_f32_finite(args, "yaw", 0.0)?
            };
            let pitch = if args.get("pitch_deg").is_some_and(|v| !v.is_null()) {
                parse_opt_f32_finite(args, "pitch_deg", 15.0)?.to_radians()
            } else {
                parse_opt_f32_finite(args, "pitch", 0.26)?
            };
            let distance = parse_opt_f32_finite(args, "distance", 4.5)?;
            let interpolation = parse_interpolation_strict(args)?;
            let keyframe = CameraKeyframe {
                time_secs,
                target: target.to_array(),
                yaw,
                pitch,
                distance,
                interpolation,
            }
            .validated()?;
            let (clip_index, create_cmd) =
                plan_scene_clip_or_create(args, scene, time_secs.max(2.0))?;
            let mut cmds = Vec::with_capacity(2);
            if let Some(cmd) = create_cmd {
                cmds.push(cmd);
            }
            cmds.push(Command::SetSceneCameraKeyframe {
                clip_index,
                keyframe,
            });
            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "scope": "scene",
                "clip_index": clip_index,
                "time_secs": keyframe.time_secs,
                "target": keyframe.target,
                "yaw": keyframe.yaw,
                "pitch": keyframe.pitch,
                "distance": keyframe.distance
            }))
        }
        "scene_remove_camera_keyframe" => {
            let clip_index = resolve_scene_clip_index(args, scene)?;
            let time_secs = parse_required_time_secs(args)?;
            history.execute(
                scene,
                Command::RemoveSceneCameraKeyframe {
                    clip_index,
                    time_secs,
                },
            )?;
            Ok(json!({
                "ok": true,
                "scope": "scene",
                "clip_index": clip_index,
                "time_secs": time_secs
            }))
        }
        "scene_add_event" => {
            let time_secs = parse_required_time_secs(args)?;
            let ev_name = args
                .get("name")
                .or_else(|| args.get("event_name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'name'".into()))?
                .to_string();
            let payload = parse_opt_str(args, "payload")?.unwrap_or("").to_string();
            let (clip_index, create_cmd) =
                plan_scene_clip_or_create(args, scene, time_secs.max(2.0))?;
            let mut cmds = Vec::with_capacity(2);
            if let Some(cmd) = create_cmd {
                cmds.push(cmd);
            }
            cmds.push(Command::AddSceneClipEvent {
                clip_index,
                event: AnimationEventKey {
                    time_secs,
                    name: ev_name.clone(),
                    payload: payload.clone(),
                },
            });
            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "scope": "scene",
                "clip_index": clip_index,
                "time_secs": time_secs,
                "name": ev_name,
                "payload": payload
            }))
        }
        "scene_remove_event" => {
            let clip_index = resolve_scene_clip_index(args, scene)?;
            let event_index = args
                .get("event_index")
                .and_then(Value::as_u64)
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing non-negative integer 'event_index'".into())
                })? as usize;
            history.execute(
                scene,
                Command::RemoveSceneClipEvent {
                    clip_index,
                    event_index,
                },
            )?;
            Ok(json!({
                "ok": true,
                "scope": "scene",
                "clip_index": clip_index,
                "event_index": event_index
            }))
        }
        "scene_sequencer" => {
            let sub_action = args
                .get("action")
                .or_else(|| args.get("sequencer_action"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing 'action' (or 'sequencer_action')".into())
                })?;
            let inspect_payload = |scene: &SceneState| -> Value {
                let tracks: Vec<Value> = scene
                    .master_sequencer
                    .tracks
                    .iter()
                    .map(|t| {
                        let target = match &t.target {
                            tessel_core::MasterSequencerTarget::ScopedRig {
                                rig_id,
                                clip_index,
                            } => {
                                json!({
                                    "kind": "scoped_rig",
                                    "rig_id": rig_id,
                                    "clip_index": clip_index
                                })
                            }
                            tessel_core::MasterSequencerTarget::GlobalRig { clip_index } => {
                                json!({ "kind": "global_rig", "clip_index": clip_index })
                            }
                            tessel_core::MasterSequencerTarget::SceneClip { clip_index } => {
                                json!({ "kind": "scene_clip", "clip_index": clip_index })
                            }
                        };
                        json!({
                            "id": t.id,
                            "target": target,
                            "start_offset_secs": t.start_offset_secs,
                            "time_scale": t.time_scale,
                            "looping": t.looping,
                            "muted": t.muted
                        })
                    })
                    .collect();
                json!({
                    "ok": true,
                    "playback_time": scene.master_sequencer.playback_time,
                    "playing": scene.master_sequencer.playing,
                    "duration_secs": scene.master_sequencer.duration_secs,
                    "looping": scene.master_sequencer.looping,
                    "track_count": tracks.len(),
                    "tracks": tracks
                })
            };
            match sub_action {
                "inspect" => Ok(inspect_payload(scene)),
                "set_track" => {
                    let id = args
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| AiError::InvalidArguments("missing track 'id'".into()))?
                        .to_string();
                    let target_kind = args
                        .get("target_kind")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .ok_or_else(|| {
                            AiError::InvalidArguments(
                                "missing 'target_kind' ('scoped_rig'|'global_rig'|'scene_clip')"
                                    .into(),
                            )
                        })?;
                    let clip_index =
                        args.get("clip_index").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let target = match target_kind {
                        "scoped_rig" => {
                            let rig_id = args
                                .get("rig_id")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .ok_or_else(|| {
                                    AiError::InvalidArguments(
                                        "target_kind='scoped_rig' requires 'rig_id'".into(),
                                    )
                                })?
                                .to_string();
                            tessel_core::MasterSequencerTarget::ScopedRig { rig_id, clip_index }
                        }
                        "global_rig" => {
                            tessel_core::MasterSequencerTarget::GlobalRig { clip_index }
                        }
                        "scene_clip" => {
                            tessel_core::MasterSequencerTarget::SceneClip { clip_index }
                        }
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unknown target_kind '{other}'; expected 'scoped_rig', 'global_rig', or 'scene_clip'"
                            )));
                        }
                    };
                    let track = tessel_core::MasterSequencerTrack {
                        id,
                        target,
                        start_offset_secs: parse_opt_f32_finite(args, "start_offset_secs", 0.0)?,
                        time_scale: parse_opt_f32_finite(args, "time_scale", 1.0)?,
                        looping: parse_opt_bool_default(args, "looping", true)?,
                        muted: parse_opt_bool_default(args, "muted", false)?,
                    };
                    history.execute(scene, Command::UpsertMasterSequencerTrack(track))?;
                    Ok(inspect_payload(scene))
                }
                "remove_track" => {
                    let id = args
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| AiError::InvalidArguments("missing track 'id'".into()))?
                        .to_string();
                    history.execute(scene, Command::RemoveMasterSequencerTrack { track_id: id })?;
                    Ok(inspect_payload(scene))
                }
                "evaluate" | "set_playback" => {
                    let time_secs = args
                        .get("time_secs")
                        .and_then(Value::as_f64)
                        .map(|t| t as f32);
                    let playing = parse_opt_bool_opt(args, "playing")?;
                    let duration_secs = args
                        .get("duration_secs")
                        .and_then(Value::as_f64)
                        .map(|d| d as f32);
                    let looping = parse_opt_bool_opt(args, "looping")?;
                    history.execute(
                        scene,
                        Command::SetMasterSequencerPlayback {
                            time_secs,
                            playing,
                            duration_secs,
                            looping,
                        },
                    )?;
                    Ok(inspect_payload(scene))
                }
                other => Err(AiError::InvalidArguments(format!(
                    "unknown scene_sequencer action '{other}'"
                ))),
            }
        }
        _ => Err(AiError::UnknownTool(name.to_string())),
    }
}
