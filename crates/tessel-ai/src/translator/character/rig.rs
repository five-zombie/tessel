#![allow(unused_imports, unused_variables)]

use std::path::Path;

use serde_json::{json, Value};
use tessel_core::voxel::ops as voxel_ops;
use tessel_core::{
    apply_primitive_anchor, bake_mesh_maps, generate_smart_material_texture, AppMode, BakeMapKind,
    BakeParams, BoneId, Command, FrameIndex, HistoryStack, Keyframe, LayerId, NodeId, PaletteEntry,
    PaletteIndex, PixelCoord, PixelEdit, PrimitiveAnchor, PrimitiveKind, Rgba8, SceneState,
    SmartMaterialParams, VoxelCoord,
};
use tessel_io::{
    export_mesh_texture_png_bytes, export_scene_to_dir, export_sprite_sheet_bytes,
    import_mesh_from_path, import_mesh_texture_from_path, load_tessel_project,
    resolve_safe_export_path, save_tessel_project_atomic, ExportFormat, ExportPreset,
};

use super::CharacterTranslateCtx;
use crate::error::AiError;
use crate::translator::helpers::*;
use crate::translator::{execute_tool_call, palette_summary_json, scene_summary_json};

pub(super) fn execute(
    name: &str,
    args: &Value,
    ctx: &mut CharacterTranslateCtx<'_>,
) -> Result<Value, AiError> {
    let CharacterTranslateCtx {
        scene,
        history,
        allowed_export_dir,
        active_workspace,
        target_group,
    } = ctx;
    let scene = &mut **scene;
    let history = &mut **history;
    let allowed_export_dir: &Path = allowed_export_dir;
    let active_workspace = *active_workspace;
    let target_group = *target_group;
    let is_ws = active_workspace.is_some();
    match name {
        "character_create_bone_grid" => {
            let mut spec = tessel_core::BoneGridSpec::default();
            if let Some(p) = parse_opt_str(args, "prefix")? {
                let trimmed = p.trim();
                spec.prefix = if trimmed.is_empty() {
                    "Cloth".to_string()
                } else {
                    trimmed.to_string()
                };
            }
            spec.cols = parse_opt_usize(args, "cols", spec.cols)?;
            spec.rows = parse_opt_usize(args, "rows", spec.rows)?;
            if !(2..=16).contains(&spec.cols) || !(2..=16).contains(&spec.rows) {
                return Err(AiError::InvalidArguments(
                    "'cols' and 'rows' must be in 2..=16".into(),
                ));
            }
            if let Some(v) = parse_opt_vec3(args, "origin")? {
                spec.origin = v;
            }
            spec.width = parse_opt_f32_finite(args, "width", spec.width)?;
            spec.height = parse_opt_f32_finite(args, "height", spec.height)?;
            if spec.width < 0.01 || spec.height < 0.01 {
                return Err(AiError::InvalidArguments(
                    "'width' and 'height' must be >= 0.01".into(),
                ));
            }
            if let Some(v) = parse_opt_vec3(args, "axis_u")? {
                spec.axis_u = v;
            }
            if let Some(v) = parse_opt_vec3(args, "axis_v")? {
                spec.axis_v = v;
            }
            spec.pin_top_row = parse_opt_bool_default(args, "pin_top_row", spec.pin_top_row)?;
            if let Some(raw_pb) = args.get("parent_bone").filter(|v| !v.is_null()) {
                let pb = raw_pb
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'parent_bone' must be a valid u32 bone id".into(),
                        )
                    })?;
                spec.parent_bone = Some(BoneId(pb));
            }
            let bind_node = match (
                args.get("bind_node").filter(|v| !v.is_null()),
                args.get("bind_node_name").filter(|v| !v.is_null()),
            ) {
                (Some(Value::String(name_pat)), _) => {
                    let fake_args = json!({ "bind_node_name": name_pat });
                    resolve_optional_single_node_id(
                        &fake_args,
                        "bind_node",
                        "bind_node_name",
                        scene,
                    )?
                }
                (Some(v), _) => Some(NodeId(v.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                    AiError::InvalidArguments(
                        "'bind_node' must be a positive node id or node name string".into(),
                    )
                })?)),
                (None, Some(_)) => {
                    resolve_optional_single_node_id(args, "bind_node", "bind_node_name", scene)?
                }
                (None, None) => None,
            };
            let cols = spec.cols;
            let rows = spec.rows;
            let prefix = spec.prefix.clone();
            let pin_top_row = spec.pin_top_row;
            history.execute(scene, Command::CreateBoneGrid { spec, bind_node })?;
            Ok(json!({
                "ok": true,
                "prefix": prefix,
                "cols": cols,
                "rows": rows,
                "pin_top_row": pin_top_row,
                "bone_count": cols * rows
            }))
        }
        "character_apply_biped_rig" => {
            let preset = parse_opt_str(args, "preset")?.unwrap_or("starter");
            let append = parse_opt_bool_default(args, "append", false)?;
            let include_default_clips =
                parse_opt_bool_default(args, "include_default_clips", true)?;
            let auto_skin_explicit = args.get("auto_skin").is_some_and(|v| !v.is_null());
            let auto_skin = parse_opt_bool_default(args, "auto_skin", true)?;
            let explicit_group_path = match parse_opt_str(args, "group_path")? {
                None => None,
                Some(raw) => {
                    let gp = tessel_core::GroupPath::new(raw.trim())?;
                    let exists = scene.render_refs.contains_key(&gp)
                        || (gp.is_studio_main_group()
                            && scene
                                .render_refs
                                .keys()
                                .any(|k| k.studio_main_group().as_ref() == Some(&gp)));
                    if !exists {
                        return Err(AiError::InvalidArguments(format!(
                            "group_path '{}' not found in scene render_refs",
                            gp.as_str()
                        )));
                    }
                    Some(gp)
                }
            };
            let target_node_ids: Option<Vec<NodeId>> = match args.get("target_node_ids") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let arr = v.as_array().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'target_node_ids' must be an array of positive integers".into(),
                        )
                    })?;
                    if arr.is_empty() {
                        return Err(AiError::InvalidArguments(
                            "'target_node_ids' must not be empty (pass auto_skin=false for zero skinned nodes)"
                                .into(),
                        ));
                    }
                    let mut out = Vec::with_capacity(arr.len());
                    for item in arr {
                        let raw = item.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'target_node_ids' entries must be integers >= 1".into(),
                            )
                        })?;
                        let nid = NodeId(raw);
                        if !scene.nodes.contains_key(&nid) {
                            return Err(AiError::InvalidArguments(format!(
                                "target_node_ids entry {} not found in scene",
                                nid.0
                            )));
                        }
                        if !out.contains(&nid) {
                            out.push(nid);
                        }
                    }
                    Some(out)
                }
            };
            if !auto_skin && (target_node_ids.is_some() || explicit_group_path.is_some()) {
                return Err(AiError::InvalidArguments(
                    "cannot combine auto_skin=false with 'target_node_ids' or 'group_path'".into(),
                ));
            }
            let effective_group = explicit_group_path.as_ref().or(target_group);
            let has_explicit_scope =
                explicit_group_path.is_some() || target_node_ids.is_some() || auto_skin_explicit;

            let collect_scope_telemetry = |scene: &SceneState| -> (Vec<String>, Vec<u64>, usize) {
                let Some(rig) = scene.character_rig.as_ref() else {
                    return (Vec::new(), Vec::new(), scene.lowpoly_meshes.len());
                };
                let scoped_groups: Vec<String> = rig
                    .skin_scope
                    .as_deref()
                    .map(|s| {
                        s.target_group_paths
                            .iter()
                            .map(|g| g.as_str().to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                let mut skinned_ids = Vec::new();
                let mut excluded_meshes = 0usize;
                for &nid in scene.lowpoly_meshes.keys() {
                    if rig.should_skin_node_in_scene(scene, nid) {
                        skinned_ids.push(nid.0);
                    } else {
                        excluded_meshes += 1;
                    }
                }
                for &nid in scene.voxel_volumes.keys() {
                    if rig.should_skin_node_in_scene(scene, nid) {
                        skinned_ids.push(nid.0);
                    }
                }
                (scoped_groups, skinned_ids, excluded_meshes)
            };

            if append {
                let template = match preset {
                    "starter" => tessel_core::CharacterRig::biped_template(),
                    "humanoid" => tessel_core::CharacterRig::humanoid_template(),
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown rig preset '{other}'; use 'starter' or 'humanoid'"
                        )));
                    }
                };
                let prefix = parse_opt_str(args, "prefix")?.unwrap_or("P2_");
                let offset = parse_opt_vec3(args, "offset")?.unwrap_or(glam::Vec3::ZERO);
                let yaw_deg = parse_opt_f32_finite(args, "yaw_deg", 0.0)?;
                let yaw_q = glam::Quat::from_rotation_y(yaw_deg.to_radians());

                let mut cmds = Vec::with_capacity(template.bones.len() + 4);
                let base_rig_clips: Vec<String>;
                let base_id = if let Some(rig) = scene.character_rig.as_ref() {
                    base_rig_clips = rig.animations.iter().map(|c| c.name.clone()).collect();
                    if has_explicit_scope || scene.is_studio_workspace() {
                        let mut scoped = rig.clone();
                        scoped.configure_scene_auto_skin_scope(
                            scene,
                            effective_group,
                            target_node_ids.as_deref(),
                            auto_skin,
                            true,
                        );
                        cmds.push(Command::SetCharacterRig { rig: Some(scoped) });
                    }
                    match rig.bones.iter().map(|b| b.id.0).max() {
                        Some(m) => m.checked_add(1).ok_or_else(|| {
                            AiError::InvalidArguments("bone id space exhausted".into())
                        })?,
                        None => 0,
                    }
                } else {
                    let mut base_tmpl = match preset {
                        "starter" => tessel_core::CharacterRig::biped_template(),
                        _ => tessel_core::CharacterRig::humanoid_template(),
                    };
                    if !include_default_clips {
                        base_tmpl.animations.clear();
                        base_rig_clips = Vec::new();
                    } else {
                        base_rig_clips = base_tmpl
                            .animations
                            .iter()
                            .map(|c| c.name.clone())
                            .collect();
                    }
                    base_tmpl.configure_scene_auto_skin_scope(
                        scene,
                        effective_group,
                        target_node_ids.as_deref(),
                        auto_skin,
                        false,
                    );
                    let next_base_id = match base_tmpl.bones.iter().map(|b| b.id.0).max() {
                        Some(m) => m.checked_add(1).ok_or_else(|| {
                            AiError::InvalidArguments("bone id space exhausted".into())
                        })?,
                        None => 0,
                    };
                    cmds.push(Command::SetCharacterRig {
                        rig: Some(base_tmpl),
                    });
                    next_base_id
                };
                let mut id_map = std::collections::BTreeMap::new();
                let mut bone_ids_json = serde_json::Map::new();
                let mut appended_root: Option<BoneId> = None;
                for (i, b) in template.bones.iter().enumerate() {
                    let offset_u32 = u32::try_from(i)
                        .map_err(|_| AiError::InvalidArguments("bone id space exhausted".into()))?;
                    let new_id = BoneId(base_id.checked_add(offset_u32).ok_or_else(|| {
                        AiError::InvalidArguments("bone id space exhausted".into())
                    })?);
                    id_map.insert(b.id, new_id);
                    let new_parent = b.parent.and_then(|p| id_map.get(&p).copied());
                    let pos = if new_parent.is_none() {
                        appended_root = Some(new_id);
                        offset + b.rest_local.translation
                    } else {
                        // Keep child translations in character-local space; Root rest_local.rotation
                        // carries yaw_deg so all child pose/keyframe rotations stay character-local.
                        b.rest_local.translation
                    };
                    let name = format!("{prefix}{}", b.name);
                    bone_ids_json.insert(name.clone(), json!(new_id.0));
                    cmds.push(Command::AddBone {
                        name,
                        parent: new_parent,
                        position: pos,
                    });
                }
                if let Some(root_id) = appended_root {
                    if yaw_deg.abs() > 1e-4 {
                        cmds.push(Command::SetBoneRestRotation {
                            bone_id: root_id,
                            rotation: yaw_q,
                        });
                    }
                }
                let count = template.bones.len();
                if include_default_clips {
                    for tmpl_clip in &template.animations {
                        if let Some(clip_idx) =
                            base_rig_clips.iter().position(|n| n == &tmpl_clip.name)
                        {
                            for ch in &tmpl_clip.channels {
                                if let Some(&mapped_bone) = id_map.get(&ch.bone_id) {
                                    for kf in &ch.keyframes {
                                        cmds.push(Command::SetAnimationKeyframe {
                                            clip_index: clip_idx,
                                            bone_id: mapped_bone,
                                            keyframe: *kf,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                history.execute(scene, Command::Transaction(cmds))?;
                let (scoped_groups, skinned_node_ids, excluded_node_count) =
                    collect_scope_telemetry(scene);
                return Ok(json!({
                    "ok": true,
                    "preset": preset,
                    "appended": true,
                    "bones_added": count,
                    "bone_ids": bone_ids_json,
                    "auto_skin": auto_skin,
                    "scoped_groups": scoped_groups,
                    "skinned_node_ids": skinned_node_ids,
                    "excluded_node_count": excluded_node_count
                }));
            }
            let mut next_rig = match preset {
                "starter" => tessel_core::CharacterRig::biped_template(),
                "humanoid" => tessel_core::CharacterRig::humanoid_template(),
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unknown rig preset '{other}'; use 'starter' or 'humanoid'"
                    )));
                }
            };
            let bones = next_rig.bones.len();
            if !include_default_clips {
                next_rig.animations.clear();
            }
            if !has_explicit_scope && !scene.is_studio_workspace() {
                if let Some(existing) = scene.character_rig.as_ref() {
                    next_rig.unrigged_nodes = existing.unrigged_nodes.clone();
                    next_rig.smooth_skinned_voxel_nodes =
                        existing.smooth_skinned_voxel_nodes.clone();
                    next_rig.skin_scope = existing.skin_scope.clone();
                }
                next_rig.configure_scene_auto_skin_scope(scene, None, None, true, false);
            } else {
                next_rig.configure_scene_auto_skin_scope(
                    scene,
                    effective_group,
                    target_node_ids.as_deref(),
                    auto_skin,
                    false,
                );
            }
            history.execute(
                scene,
                Command::SetCharacterRig {
                    rig: Some(next_rig),
                },
            )?;
            let clips = scene
                .character_rig
                .as_ref()
                .map(|r| r.animations.len())
                .unwrap_or(0);
            let (scoped_groups, skinned_node_ids, excluded_node_count) =
                collect_scope_telemetry(scene);
            Ok(json!({
                "ok": true,
                "preset": preset,
                "bones": bones,
                "clips": clips,
                "auto_skin": auto_skin,
                "scoped_groups": scoped_groups,
                "skinned_node_ids": skinned_node_ids,
                "excluded_node_count": excluded_node_count
            }))
        }
        "character_set_bone_rest_position" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let position = parse_opt_vec3(args, "position")?;
            let has_rot = args.get("rotation_deg").is_some();
            if position.is_none() && !has_rot {
                return Err(AiError::InvalidArguments(
                    "provide 'position' and/or 'rotation_deg'".into(),
                ));
            }
            let mut cmds = Vec::new();
            if let Some(pos) = position {
                cmds.push(Command::SetBoneRestPosition {
                    bone_id,
                    position: pos,
                });
            }
            if has_rot {
                let rotation = parse_rotation_deg(args)?;
                cmds.push(Command::SetBoneRestRotation { bone_id, rotation });
            }
            if cmds.len() == 1 {
                if let Some(c) = cmds.into_iter().next() {
                    history.execute(scene, c)?;
                }
            } else {
                history.execute(scene, Command::Transaction(cmds))?;
            }
            Ok(json!({
                "ok": true,
                "bone_id": bone_id.0,
                "rest_position": position.map(|p| p.to_array()),
                "rotation_updated": has_rot
            }))
        }
        "character_add_bone" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                .to_string();
            let parent = match args.get("parent_bone_id") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'parent_bone_id' must be a non-negative integer".into(),
                        )
                    })?;
                    Some(BoneId(u32::try_from(raw).map_err(|_| {
                        AiError::InvalidArguments("parent_bone_id overflow".into())
                    })?))
                }
            };
            let input_pos = parse_opt_vec3(args, "position")?
                .ok_or_else(|| AiError::InvalidArguments("missing 'position'".into()))?;
            let space = match args.get("space") {
                None | Some(Value::Null) => "local",
                Some(Value::String(s)) => s.as_str(),
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'space' must be 'local' or 'world'".into(),
                    ))
                }
            };
            let position = match (space, parent) {
                ("local", _) => input_pos,
                ("world", None) => input_pos,
                ("world", Some(pid)) => {
                    let rig = scene.character_rig.as_ref().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "cannot use space='world' with parent_bone_id before a rig exists"
                                .into(),
                        )
                    })?;
                    let (parent_world, parent_rot) = bone_world_rest_transform(rig, pid)
                        .ok_or_else(|| {
                            AiError::InvalidArguments(format!("parent bone {} not found", pid.0))
                        })?;
                    parent_rot.inverse() * (input_pos - parent_world)
                }
                (other, _) => {
                    return Err(AiError::InvalidArguments(format!(
                        "invalid 'space' '{other}'; expected 'local' or 'world'"
                    )))
                }
            };
            history.execute(
                scene,
                Command::AddBone {
                    name: name.clone(),
                    parent,
                    position,
                },
            )?;
            let bone_id = scene
                .character_rig
                .as_ref()
                .and_then(|r| r.bones.last())
                .map_or(0, |b| b.id.0);
            let world_rest = scene
                .character_rig
                .as_ref()
                .and_then(|r| bone_world_rest_transform(r, BoneId(bone_id)).map(|(p, _)| p))
                .unwrap_or(position);
            Ok(json!({
                "ok": true,
                "bone_id": bone_id,
                "name": name,
                "local_rest_position": position.to_array(),
                "world_rest_position": world_rest.to_array()
            }))
        }
        "character_bind_node" => {
            let raw_node = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            let node_id = NodeId(raw_node);
            let bone_id = match args.get("bone_id") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'bone_id' must be a non-negative integer or null".into(),
                        )
                    })?;
                    Some(BoneId(u32::try_from(raw).map_err(|_| {
                        AiError::InvalidArguments("bone_id overflow".into())
                    })?))
                }
            };
            history.execute(scene, Command::BindNodeToBone { node_id, bone_id })?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "bone_id": bone_id.map(|b| b.0)
            }))
        }
        "character_set_node_bone_mask" => {
            let node_id = NodeId(
                args.get("node_id")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?,
            );
            let bone_ids = match args.get("bone_ids") {
                None | Some(Value::Null) => None,
                Some(Value::Array(arr)) => {
                    let mut out = Vec::with_capacity(arr.len());
                    for v in arr {
                        let raw = v.as_u64().ok_or_else(|| {
                            AiError::InvalidArguments("'bone_ids' must be integers".into())
                        })?;
                        let id = u32::try_from(raw).map_err(|_| {
                            AiError::InvalidArguments("'bone_ids' entry overflows u32".into())
                        })?;
                        out.push(BoneId(id));
                    }
                    Some(out)
                }
                _ => {
                    return Err(AiError::InvalidArguments(
                        "'bone_ids' must be an array of integers or null".into(),
                    ));
                }
            };
            let count = bone_ids.as_ref().map_or(0, Vec::len);
            history.execute(scene, Command::SetNodeBoneMask { node_id, bone_ids })?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "masked_bones": count
            }))
        }
        "character_set_node_skinned" => {
            let raw_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            if raw_id == 0 {
                return Err(AiError::InvalidArguments("'node_id' must be >= 1".into()));
            }
            let node_id = NodeId(raw_id);
            let skinned = args
                .get("skinned")
                .and_then(Value::as_bool)
                .ok_or_else(|| AiError::InvalidArguments("missing boolean 'skinned'".into()))?;
            history.execute(scene, Command::SetNodeRigSkinned { node_id, skinned })?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "skinned": skinned
            }))
        }
        "character_set_bone_pose" => {
            let raw_id = args
                .get("bone_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'bone_id'".into()))?;
            let bone_id = BoneId(
                u32::try_from(raw_id)
                    .map_err(|_| AiError::InvalidArguments("bone_id overflow".into()))?,
            );
            let has_rot = args.get("rotation_deg").is_some_and(|v| !v.is_null());
            let trans_delta = parse_opt_vec3(args, "translation")?;
            if !has_rot && trans_delta.is_none() {
                return Err(AiError::InvalidArguments(
                    "provide 'rotation_deg' and/or 'translation'".into(),
                ));
            }
            let dry_run = parse_opt_bool(args, "dry_run")?;
            let rot_delta = if has_rot {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            if dry_run {
                let rig = scene
                    .character_rig
                    .as_ref()
                    .ok_or_else(|| AiError::InvalidArguments("no character rig applied".into()))?;
                let existing = rig.bone(bone_id).ok_or_else(|| {
                    AiError::InvalidArguments(format!("bone {} not found", bone_id.0))
                })?;
                let before_mats = rig.world_pose_matrices();
                let world_pos_before = before_mats
                    .get(&bone_id)
                    .map(|m| m.transform_point3(glam::Vec3::ZERO))
                    .unwrap_or(glam::Vec3::ZERO);
                let mut preview_rig = rig.clone();
                if let Some(b) = preview_rig.bones.iter_mut().find(|b| b.id == bone_id) {
                    if let Some(delta) = rot_delta {
                        b.pose_local.rotation = b.clamp_rotation_quat(
                            tessel_core::safe_quat_normalize(b.rest_local.rotation * delta),
                        );
                    }
                    if let Some(td) = trans_delta {
                        b.pose_local.translation = b.rest_local.translation + td;
                    }
                }
                let after_mats = preview_rig.world_pose_matrices();
                let after_mat = after_mats
                    .get(&bone_id)
                    .copied()
                    .unwrap_or(glam::Mat4::IDENTITY);
                let world_pos_after = after_mat.transform_point3(glam::Vec3::ZERO);
                let local_rot = preview_rig
                    .bone(bone_id)
                    .map(|b| b.pose_local.rotation)
                    .unwrap_or(glam::Quat::IDENTITY);
                let local_up = (local_rot * glam::Vec3::Y).normalize_or_zero();
                let local_fwd = (local_rot * glam::Vec3::Z).normalize_or_zero();
                let world_up = after_mat
                    .transform_vector3(glam::Vec3::Y)
                    .normalize_or_zero();
                let world_fwd = after_mat
                    .transform_vector3(glam::Vec3::Z)
                    .normalize_or_zero();
                return Ok(json!({
                    "ok": true,
                    "dry_run": true,
                    "bone_id": bone_id.0,
                    "bone_name": existing.name,
                    "world_pos_before": world_pos_before.to_array(),
                    "world_pos_after": world_pos_after.to_array(),
                    "local_up_dir": local_up.to_array(),
                    "local_forward_dir": local_fwd.to_array(),
                    "world_up_dir": world_up.to_array(),
                    "world_forward_dir": world_fwd.to_array(),
                }));
            }
            let (rest_rot, rest_trans) = scene
                .character_rig
                .as_ref()
                .and_then(|r| r.bone(bone_id))
                .map(|b| (b.rest_local.rotation, b.rest_local.translation))
                .unwrap_or((glam::Quat::IDENTITY, glam::Vec3::ZERO));
            let mut cmds = Vec::new();
            if let Some(delta) = rot_delta {
                cmds.push(Command::SetBoneRotation {
                    bone_id,
                    rotation: rest_rot * delta,
                });
            }
            if let Some(td) = trans_delta {
                cmds.push(Command::SetBoneTranslation {
                    bone_id,
                    translation: rest_trans + td,
                });
            }
            if cmds.len() == 1 {
                history.execute(scene, cmds.remove(0))?;
            } else {
                history.execute(scene, Command::Transaction(cmds))?;
            }
            Ok(json!({ "ok": true, "bone_id": bone_id.0 }))
        }
        "character_list_bones" => {
            let Some(rig) = scene.character_rig.as_ref() else {
                return Ok(json!({
                    "ok": true,
                    "has_rig": false,
                    "coordinate_space": "local_rest_position is parent-relative; world_rest_position is rig world space",
                    "bone_count": 0,
                    "count": 0,
                    "bones": []
                }));
            };
            let world_rest = rig.world_rest_matrices();
            let bones: Vec<Value> = rig
                .bones
                .iter()
                .map(|b| {
                    let local_pos = b.rest_local.translation.to_array();
                    let world_pos = world_rest
                        .get(&b.id)
                        .map(|m| m.w_axis.truncate().to_array())
                        .unwrap_or(local_pos);
                    json!({
                        "bone_id": b.id.0,
                        "name": b.name,
                        "parent_bone_id": b.parent.map(|p| p.0),
                        "deform": b.deform,
                        "rest_position": local_pos,
                        "local_rest_position": local_pos,
                        "world_rest_position": world_pos,
                    })
                })
                .collect();
            let count = bones.len();
            Ok(json!({
                "ok": true,
                "has_rig": true,
                "coordinate_space": "local_rest_position is parent-relative; world_rest_position is rig world space",
                "bone_count": count,
                "count": count,
                "bones": bones
            }))
        }
        "character_inspect_weights" => {
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig in scene".into()))?;
            if rig.bones.is_empty() {
                return Err(AiError::InvalidArguments(
                    "character rig has no bones".into(),
                ));
            }
            let solver = tessel_core::AutoSkinSolver::from_rig(rig, 1.0);
            let node_id = match args.get("node_id") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'node_id' must be a positive integer >= 1".into(),
                        )
                    })?;
                    let nid = NodeId(raw);
                    if !scene.nodes.contains_key(&nid) {
                        return Err(AiError::InvalidArguments(format!(
                            "node {} not found",
                            nid.0
                        )));
                    }
                    Some(nid)
                }
            };
            let sample_point = if let Some(pt) = parse_opt_vec3(args, "point")? {
                pt
            } else if let Some(nid) = node_id {
                let mat = scene.node_world_matrix(nid);
                if let Some(m) = scene.lowpoly_meshes.get(&nid) {
                    let (lo, hi) = m.bounds();
                    mat.transform_point3((lo + hi) * 0.5)
                } else if let Some(vol) = scene.voxel_volumes.get(&nid).filter(|v| !v.is_empty()) {
                    let mut lo = glam::IVec3::splat(i32::MAX);
                    let mut hi = glam::IVec3::splat(i32::MIN);
                    for (c, _) in vol.iter_voxels() {
                        lo = lo.min(glam::IVec3::new(c.x, c.y, c.z));
                        hi = hi.max(glam::IVec3::new(c.x, c.y, c.z));
                    }
                    let center =
                        (lo.as_vec3() + (hi + glam::IVec3::ONE).as_vec3()) * 0.5 * scene.unit_scale;
                    mat.transform_point3(center)
                } else {
                    mat.transform_point3(glam::Vec3::ZERO)
                }
            } else {
                return Err(AiError::InvalidArguments(
                    "provide 'point' [x,y,z] and/or 'node_id'".into(),
                ));
            };
            let skinned = node_id.is_none_or(|nid| rig.should_skin_node_in_scene(scene, nid))
                && solver
                    .as_ref()
                    .is_some_and(|s| node_id.is_none_or(|nid| s.node_has_skin_influence(nid)));
            let rigid_bone = if skinned {
                node_id.and_then(|nid| {
                    rig.bindings
                        .iter()
                        .find(|b| b.node_id == nid)
                        .map(|b| b.bone_id.0)
                })
            } else {
                None
            };
            let manual_weight_vertices = node_id
                .and_then(|nid| scene.lowpoly_meshes.get(&nid))
                .map_or(0, |m| m.skin_weights.len());
            let mut influences = Vec::new();
            if skinned {
                if let Some(solver) = solver.as_ref() {
                    let w = solver.weights_for_vertex(node_id, sample_point);
                    for k in 0..4 {
                        if w.weights[k] > 0.0 {
                            let bone_name = rig
                                .bones
                                .get(usize::from(w.joints[k]))
                                .map(|b| b.name.as_str())
                                .unwrap_or("unknown");
                            influences.push(json!({
                                "joint_index": w.joints[k],
                                "bone_name": bone_name,
                                "weight": w.weights[k]
                            }));
                        }
                    }
                }
            }
            Ok(json!({
                "ok": true,
                "node_id": node_id.map(|n| n.0),
                "skinned": skinned,
                "sample_point": sample_point.to_array(),
                "rigid_bone_id": rigid_bone,
                "manual_weight_vertices": manual_weight_vertices,
                "influences": influences
            }))
        }
        "character_reset_pose" => {
            history.execute(scene, Command::ResetCharacterPose)?;
            Ok(json!({ "ok": true }))
        }
        "character_remove_bone" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let before = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig in scene".into()))?;
            let before_bones = before.bones.len();
            let before_bindings = before.bindings.len();
            let before_channels: usize = before.animations.iter().map(|c| c.channels.len()).sum();
            history.execute(scene, Command::RemoveBone { bone_id })?;
            let rig = scene.character_rig.as_ref();
            let after_bones = rig.map(|r| r.bones.len()).unwrap_or(0);
            let after_bindings = rig.map(|r| r.bindings.len()).unwrap_or(0);
            let after_channels: usize = rig
                .map(|r| r.animations.iter().map(|c| c.channels.len()).sum())
                .unwrap_or(0);
            Ok(json!({
                "ok": true,
                "removed_bones": before_bones - after_bones,
                "cleared_bindings": before_bindings - after_bindings,
                "dropped_channels": before_channels - after_channels,
            }))
        }
        "character_rename_bone" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                .trim()
                .to_string();
            if name.is_empty() {
                return Err(AiError::InvalidArguments("'name' cannot be empty".into()));
            }
            history.execute(
                scene,
                Command::RenameBone {
                    bone_id,
                    name: name.clone(),
                },
            )?;
            Ok(json!({
                "ok": true,
                "bone_id": bone_id.0,
                "name": name,
            }))
        }
        "character_reparent_bone" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let parent = match args.get("parent_bone_id") {
                None | Some(Value::Null) => None,
                Some(_) => Some(parse_bone_id(args, "parent_bone_id")?),
            };
            history.execute(scene, Command::ReparentBone { bone_id, parent })?;
            Ok(json!({
                "ok": true,
                "bone_id": bone_id.0,
                "parent_bone_id": parent.map(|b| b.0),
            }))
        }
        "character_set_bone_scale" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let scale = parse_opt_vec3(args, "scale")?
                .ok_or_else(|| AiError::InvalidArguments("missing 'scale'".into()))?;
            if scale.x <= 1e-6
                || scale.y <= 1e-6
                || scale.z <= 1e-6
                || scale.x > 1000.0
                || scale.y > 1000.0
                || scale.z > 1000.0
            {
                return Err(AiError::InvalidArguments(
                    "'scale' axes must be > 1e-6 and <= 1000.0".into(),
                ));
            }
            history.execute(scene, Command::SetBoneScale { bone_id, scale })?;
            let persisted = scene
                .character_rig
                .as_ref()
                .and_then(|r| r.bone(bone_id))
                .map(|b| b.pose_local.scale)
                .unwrap_or(scale);
            Ok(json!({ "ok": true, "bone_id": bone_id.0, "scale": persisted.to_array() }))
        }
        "character_set_bone_properties" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let clear_limits = parse_opt_bool_default(args, "clear_rotation_limits", false)?;
            let parsed_min = parse_opt_vec3(args, "min_deg")?;
            let parsed_max = parse_opt_vec3(args, "max_deg")?;
            if clear_limits && (parsed_min.is_some() || parsed_max.is_some()) {
                return Err(AiError::InvalidArguments(
                    "cannot pass 'clear_rotation_limits: true' together with 'min_deg' or 'max_deg'"
                        .into(),
                ));
            }
            let rotation_limits_deg = if clear_limits {
                tessel_core::PropertyPatch::Clear
            } else {
                match (parsed_min, parsed_max) {
                    (Some(mn), Some(mx)) => {
                        if mn.x > mx.x || mn.y > mx.y || mn.z > mx.z {
                            return Err(AiError::InvalidArguments(
                                "'min_deg' must be <= 'max_deg' on all axes".into(),
                            ));
                        }
                        tessel_core::PropertyPatch::Set((mn.to_array(), mx.to_array()))
                    }
                    (None, None) => tessel_core::PropertyPatch::Unchanged,
                    _ => {
                        return Err(AiError::InvalidArguments(
                            "both 'min_deg' and 'max_deg' must be provided together".into(),
                        ))
                    }
                }
            };
            let inherit_rotation = parse_opt_bool_opt(args, "inherit_rotation")?;
            let inherit_scale = parse_opt_bool_opt(args, "inherit_scale")?;
            let connected = parse_opt_bool_opt(args, "connected")?;
            let deform = parse_opt_bool_opt(args, "deform")?;
            let spring_stiffness = match args.get("spring_stiffness") {
                None | Some(Value::Null) => None,
                Some(_) => {
                    let v = parse_opt_f32_finite(args, "spring_stiffness", 0.0)?;
                    if !(0.0..=200.0).contains(&v) {
                        return Err(AiError::InvalidArguments(
                            "'spring_stiffness' must be in 0.0..=200.0".into(),
                        ));
                    }
                    Some(v)
                }
            };
            let spring_damping = match args.get("spring_damping") {
                None | Some(Value::Null) => None,
                Some(_) => {
                    let v = parse_opt_f32_finite(args, "spring_damping", 0.5)?;
                    if !(0.01..=50.0).contains(&v) {
                        return Err(AiError::InvalidArguments(
                            "'spring_damping' must be in 0.01..=50.0".into(),
                        ));
                    }
                    Some(v)
                }
            };
            let lod_level = match args.get("lod_level") {
                None | Some(Value::Null) => None,
                Some(_) => {
                    let v = parse_opt_u32(args, "lod_level", 0)?;
                    if v > 8 {
                        return Err(AiError::InvalidArguments(
                            "'lod_level' must be in 0..=8".into(),
                        ));
                    }
                    Some(v as u8)
                }
            };
            let physics_collider = match args.get("physics_collider") {
                None => tessel_core::PropertyPatch::Unchanged,
                Some(Value::Null) => tessel_core::PropertyPatch::Clear,
                Some(obj) if obj.is_object() => {
                    let shape = obj.get("shape").and_then(Value::as_str).ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'physics_collider.shape' must be 'capsule' or 'box'".into(),
                        )
                    })?;
                    let parsed = match shape {
                        "capsule" => {
                            let radius = parse_opt_f32_finite(obj, "radius", 0.1)?;
                            let height = parse_opt_f32_finite(obj, "height", 0.3)?;
                            if radius <= 0.0 || height <= 0.0 || radius > 1000.0 || height > 1000.0
                            {
                                return Err(AiError::InvalidArguments(
                                    "capsule 'radius' and 'height' must be in (0, 1000]".into(),
                                ));
                            }
                            tessel_core::BoneColliderMeta::Capsule { radius, height }
                        }
                        "box" => {
                            let he = parse_opt_vec3(obj, "half_extents")?.ok_or_else(|| {
                                AiError::InvalidArguments(
                                    "box collider requires 'half_extents' [x,y,z]".into(),
                                )
                            })?;
                            if he.x <= 0.0
                                || he.y <= 0.0
                                || he.z <= 0.0
                                || he.x > 1000.0
                                || he.y > 1000.0
                                || he.z > 1000.0
                            {
                                return Err(AiError::InvalidArguments(
                                    "box 'half_extents' must be in (0, 1000]".into(),
                                ));
                            }
                            tessel_core::BoneColliderMeta::Box {
                                half_extents: he.to_array(),
                            }
                        }
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unsupported collider shape '{other}'; use 'capsule' or 'box'"
                            )));
                        }
                    };
                    tessel_core::PropertyPatch::Set(parsed)
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'physics_collider' must be an object or null".into(),
                    ));
                }
            };
            if rotation_limits_deg == tessel_core::PropertyPatch::Unchanged
                && inherit_rotation.is_none()
                && inherit_scale.is_none()
                && connected.is_none()
                && deform.is_none()
                && spring_stiffness.is_none()
                && spring_damping.is_none()
                && lod_level.is_none()
                && physics_collider == tessel_core::PropertyPatch::Unchanged
            {
                return Err(AiError::InvalidArguments(
                    "character_set_bone_properties requires at least one property field to update"
                        .into(),
                ));
            }
            history.execute(
                scene,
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
                },
            )?;
            Ok(json!({ "ok": true, "bone_id": bone_id.0 }))
        }
        "character_set_constraint" => {
            let cname = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'name'".into()))?
                .to_string();
            if parse_opt_bool_default(args, "remove", false)? {
                history.execute(
                    scene,
                    Command::RemoveRigConstraint {
                        name: cname.clone(),
                    },
                )?;
                return Ok(json!({ "ok": true, "name": cname, "removed": true }));
            }
            let kind = args
                .get("kind")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'kind'".into()))?;
            let weight = parse_opt_f32_finite(args, "weight", 1.0)?;
            if !(0.0..=1.0).contains(&weight) {
                return Err(AiError::InvalidArguments(
                    "'weight' must be finite in 0.0..=1.0".into(),
                ));
            }
            let constraint = match kind {
                "ik_fk_blend" => tessel_core::BoneConstraint::IkFkBlend {
                    name: cname.clone(),
                    root: parse_bone_id(args, "root")?,
                    mid: parse_bone_id(args, "mid")?,
                    end: parse_bone_id(args, "end")?,
                    target: parse_opt_vec3(args, "target")?
                        .ok_or_else(|| AiError::InvalidArguments("missing 'target'".into()))?,
                    pole: if args.get("pole").is_some_and(|v| !v.is_null()) {
                        parse_opt_vec3(args, "pole")?
                    } else {
                        None
                    },
                    weight,
                },
                "look_at" => {
                    let up = if args.get("up").is_some_and(|v| !v.is_null()) {
                        parse_opt_vec3(args, "up")?.unwrap_or(glam::Vec3::Y)
                    } else {
                        glam::Vec3::Y
                    };
                    if up.length_squared() <= 1e-8 {
                        return Err(AiError::InvalidArguments(
                            "'up' vector must be non-zero".into(),
                        ));
                    }
                    tessel_core::BoneConstraint::LookAt {
                        name: cname.clone(),
                        bone_id: parse_bone_id(args, "bone_id")?,
                        target: parse_opt_vec3(args, "target")?
                            .ok_or_else(|| AiError::InvalidArguments("missing 'target'".into()))?,
                        up,
                        influence: weight,
                    }
                }
                "copy_transform" => {
                    let copy_rotation = parse_opt_bool_default(args, "copy_rotation", true)?;
                    let copy_position = parse_opt_bool_default(args, "copy_position", true)?;
                    let copy_scale = parse_opt_bool_default(args, "copy_scale", true)?;
                    let world_space = match parse_opt_str(args, "space")? {
                        None => false,
                        Some(raw) => match normalize_strict_enum_str(raw, "space")?.as_str() {
                            "local" => false,
                            "world" => true,
                            other => {
                                return Err(AiError::InvalidArguments(format!(
                                    "unsupported 'space' '{other}'; expected 'local' or 'world'"
                                )));
                            }
                        },
                    };
                    tessel_core::BoneConstraint::CopyTransform {
                        name: cname.clone(),
                        bone_id: parse_bone_id(args, "bone_id")?,
                        source_bone_id: parse_bone_id(args, "source_bone_id")?,
                        influence: weight,
                        copy_rotation,
                        copy_position,
                        copy_scale,
                        world_space,
                    }
                }
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported constraint kind '{other}'"
                    )))
                }
            };
            history.execute(scene, Command::UpsertRigConstraint { constraint })?;
            Ok(json!({ "ok": true, "name": cname, "kind": kind }))
        }
        "character_set_socket" => {
            let sname = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'name'".into()))?
                .to_string();
            if parse_opt_bool_default(args, "remove", false)? {
                history.execute(
                    scene,
                    Command::RemoveRigSocket {
                        name: sname.clone(),
                    },
                )?;
                return Ok(json!({ "ok": true, "name": sname, "removed": true }));
            }
            let bone_id = parse_bone_id(args, "bone_id")?;
            let pos = parse_opt_vec3(args, "position")?.unwrap_or(glam::Vec3::ZERO);
            let rot = if args.get("rotation_deg").is_some_and(|v| !v.is_null()) {
                parse_rotation_deg(args)?
            } else {
                glam::Quat::IDENTITY
            };
            let scale = parse_opt_vec3(args, "scale")?.unwrap_or(glam::Vec3::ONE);
            if scale.x <= 1e-6 || scale.y <= 1e-6 || scale.z <= 1e-6 {
                return Err(AiError::InvalidArguments(
                    "'scale' components must be > 0".into(),
                ));
            }
            history.execute(
                scene,
                Command::UpsertRigSocket {
                    socket: tessel_core::RigSocket {
                        name: sname.clone(),
                        bone_id,
                        local_offset: tessel_core::Transform {
                            translation: pos,
                            rotation: rot,
                            scale,
                        },
                    },
                },
            )?;
            Ok(json!({ "ok": true, "name": sname, "bone_id": bone_id.0 }))
        }
        "character_pose_preset" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'action'".into()))?;
            match action {
                "save" => {
                    let pname = args
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                        .to_string();
                    history.execute(
                        scene,
                        Command::SavePosePreset {
                            name: pname.clone(),
                        },
                    )?;
                    Ok(json!({ "ok": true, "action": "save", "name": pname }))
                }
                "apply" => {
                    let pname = args
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                        .to_string();
                    let flipped = parse_opt_bool_default(args, "flipped", false)?;
                    history.execute(
                        scene,
                        Command::ApplyPosePreset {
                            name: pname.clone(),
                            flipped,
                        },
                    )?;
                    Ok(json!({ "ok": true, "action": "apply", "name": pname, "flipped": flipped }))
                }
                "delete" => {
                    let pname = args
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                        .to_string();
                    history.execute(
                        scene,
                        Command::DeletePosePreset {
                            name: pname.clone(),
                        },
                    )?;
                    Ok(json!({ "ok": true, "action": "delete", "name": pname }))
                }
                "mirror" => {
                    let left_to_right = parse_opt_bool_default(args, "left_to_right", true)?;
                    history.execute(scene, Command::MirrorRigPose { left_to_right })?;
                    Ok(json!({ "ok": true, "action": "mirror", "left_to_right": left_to_right }))
                }
                other => Err(AiError::InvalidArguments(format!(
                    "unsupported action '{other}'; use save|apply|mirror|delete"
                ))),
            }
        }
        "character_export_rig" => {
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'filename'".into()))?;
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig in scene".into()))?;
            std::fs::create_dir_all(allowed_export_dir).map_err(tessel_io::IoError::from)?;
            let canon_allowed =
                std::fs::canonicalize(allowed_export_dir).map_err(tessel_io::IoError::from)?;
            let target = tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            if target.is_dir()
                || target == allowed_export_dir
                || target == canon_allowed
                || !matches!(
                    target.components().next_back(),
                    Some(std::path::Component::Normal(_))
                )
            {
                return Err(AiError::InvalidArguments(
                    "'filename' must be a file path inside the export directory".into(),
                ));
            }
            let has_json_ext = target
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"));
            if !has_json_ext {
                return Err(AiError::InvalidArguments(
                    "'filename' must end with '.tesselrig.json' or '.json'".into(),
                ));
            }
            let fallback_name = target
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("TesselRig")
                .trim_end_matches(".tesselrig");
            let template_name = match args.get("name") {
                None | Some(Value::Null) => fallback_name,
                Some(Value::String(s)) => {
                    let t = s.trim();
                    if t.is_empty() {
                        fallback_name
                    } else {
                        t
                    }
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments("'name' must be a string".into()));
                }
            };
            let bytes = tessel_io::export_rig_json_bytes(rig, template_name)?;
            tessel_io::write_sandbox_bytes_atomic(allowed_export_dir, &target, &bytes, is_ws)?;
            let out_path = match active_workspace {
                Some(ws) => crate::mcp::workspace::rel_display(&ws.root_dir, &target),
                None => target.display().to_string(),
            };
            Ok(json!({
                "ok": true,
                "output_path": out_path,
                "file_size_bytes": bytes.len(),
                "bone_count": rig.bones.len(),
                "animation_count": rig.animations.len()
            }))
        }
        "character_import_rig" => {
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'filename'".into()))?;
            let preserve_unrigged = parse_opt_bool_default(args, "preserve_unrigged", true)?;
            let target = tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let mut imported = tessel_io::import_rig_from_path(&target)?;
            if preserve_unrigged {
                if let Some(existing) = scene.character_rig.as_ref() {
                    imported.unrigged_nodes = existing
                        .unrigged_nodes
                        .iter()
                        .copied()
                        .filter(|nid| scene.nodes.contains_key(nid))
                        .collect();
                    imported.smooth_skinned_voxel_nodes = existing
                        .smooth_skinned_voxel_nodes
                        .iter()
                        .copied()
                        .filter(|nid| scene.nodes.contains_key(nid))
                        .collect();
                    imported.skin_scope = existing.skin_scope.clone().map(|mut scope| {
                        scope
                            .explicit_skinned_nodes
                            .retain(|nid| scene.nodes.contains_key(nid));
                        scope
                    });
                }
            }
            let bone_count = imported.bones.len();
            let animation_count = imported.animations.len();
            let bone_names: Vec<String> = imported.bones.iter().map(|b| b.name.clone()).collect();
            history.execute(
                scene,
                Command::SetCharacterRig {
                    rig: Some(imported),
                },
            )?;
            let out_path = match active_workspace {
                Some(ws) => crate::mcp::workspace::rel_display(&ws.root_dir, &target),
                None => target.display().to_string(),
            };
            Ok(json!({
                "ok": true,
                "path": out_path,
                "bone_count": bone_count,
                "animation_count": animation_count,
                "bones": bone_names
            }))
        }
        "character_scope_rig" => {
            let sub_action = args
                .get("action")
                .or_else(|| args.get("rig_action"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing 'action' (or 'rig_action')".into())
                })?;
            match sub_action {
                "list" => {
                    let rigs: Vec<Value> = scene
                        .scoped_rigs
                        .values()
                        .map(|sr| {
                            let clips: Vec<&str> =
                                sr.rig.animations.iter().map(|c| c.name.as_str()).collect();
                            json!({
                                "rig_id": sr.rig_id,
                                "group_path": sr.group_path.as_str(),
                                "bone_count": sr.rig.bones.len(),
                                "clips": clips,
                                "active_animation": sr.rig.active_animation,
                                "playback_time": sr.rig.playback_time,
                                "playing": sr.rig.playing
                            })
                        })
                        .collect();
                    Ok(json!({
                        "ok": true,
                        "count": rigs.len(),
                        "scoped_rigs": rigs
                    }))
                }
                "create_biped" | "create_humanoid" => {
                    let rig_id = args
                        .get("rig_id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| AiError::InvalidArguments("missing 'rig_id'".into()))?;
                    let raw_gp = args
                        .get("group_path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| AiError::InvalidArguments("missing 'group_path'".into()))?;
                    let group_path = tessel_core::GroupPath::new(raw_gp.trim())?;
                    let include_default_clips =
                        parse_opt_bool_default(args, "include_default_clips", true)?;
                    let offset = parse_opt_vec3(args, "offset")?.unwrap_or(glam::Vec3::ZERO);
                    let mut rig = if sub_action == "create_humanoid" {
                        tessel_core::CharacterRig::humanoid_template()
                    } else {
                        tessel_core::CharacterRig::biped_template()
                    };
                    if !include_default_clips {
                        rig.animations.clear();
                    }
                    if offset.length_squared() > 1e-12 {
                        for bone in &mut rig.bones {
                            if bone.parent.is_none() {
                                bone.rest_local.translation += offset;
                                bone.pose_local.translation += offset;
                            }
                        }
                    }
                    rig.configure_scene_auto_skin_scope(
                        scene,
                        Some(&group_path),
                        None,
                        true,
                        false,
                    );
                    let bone_count = rig.bones.len();
                    let clip_count = rig.animations.len();
                    history.execute(
                        scene,
                        Command::UpsertScopedRig {
                            rig_id: rig_id.trim().to_string(),
                            group_path: group_path.clone(),
                            rig: Box::new(rig),
                        },
                    )?;
                    Ok(json!({
                        "ok": true,
                        "rig_id": rig_id.trim(),
                        "group_path": group_path.as_str(),
                        "bone_count": bone_count,
                        "clip_count": clip_count
                    }))
                }
                "attach_current" => {
                    let rig_id = args
                        .get("rig_id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| AiError::InvalidArguments("missing 'rig_id'".into()))?;
                    let raw_gp = args
                        .get("group_path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| AiError::InvalidArguments("missing 'group_path'".into()))?;
                    let group_path = tessel_core::GroupPath::new(raw_gp.trim())?;
                    let rig = scene.character_rig.clone().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "scene has no active global character_rig to attach".into(),
                        )
                    })?;
                    let bone_count = rig.bones.len();
                    history.execute(
                        scene,
                        Command::UpsertScopedRig {
                            rig_id: rig_id.trim().to_string(),
                            group_path: group_path.clone(),
                            rig: Box::new(rig),
                        },
                    )?;
                    Ok(json!({
                        "ok": true,
                        "rig_id": rig_id.trim(),
                        "group_path": group_path.as_str(),
                        "bone_count": bone_count
                    }))
                }
                "remove" => {
                    let rig_id = args
                        .get("rig_id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| AiError::InvalidArguments("missing 'rig_id'".into()))?;
                    history.execute(
                        scene,
                        Command::RemoveScopedRig {
                            rig_id: rig_id.trim().to_string(),
                        },
                    )?;
                    Ok(json!({
                        "ok": true,
                        "removed_rig_id": rig_id.trim(),
                        "remaining": scene.scoped_rigs.len()
                    }))
                }
                "pose_bone" => {
                    let rig_id = args
                        .get("rig_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| AiError::InvalidArguments("missing 'rig_id'".into()))?;
                    let sr = scene.scoped_rigs.get(rig_id).ok_or_else(|| {
                        AiError::InvalidArguments(format!("scoped rig '{rig_id}' not found"))
                    })?;
                    let bone_id = if let Some(raw_bid) = args.get("bone_id").and_then(Value::as_u64)
                    {
                        BoneId(u32::try_from(raw_bid).map_err(|_| {
                            AiError::InvalidArguments("'bone_id' out of u32 range".into())
                        })?)
                    } else if let Some(bname) = parse_opt_str(args, "bone_name")? {
                        sr.rig
                            .bones
                            .iter()
                            .find(|b| b.name.eq_ignore_ascii_case(bname.trim()))
                            .map(|b| b.id)
                            .ok_or_else(|| {
                                AiError::InvalidArguments(format!(
                                    "bone '{bname}' not found in scoped rig '{rig_id}'"
                                ))
                            })?
                    } else {
                        return Err(AiError::InvalidArguments(
                            "missing 'bone_id' or 'bone_name'".into(),
                        ));
                    };
                    let raw_rot = args.get("rotation_deg").ok_or_else(|| {
                        AiError::InvalidArguments("missing 'rotation_deg' [x, y, z]".into())
                    })?;
                    let rot = parse_rotation_deg(raw_rot)?;
                    history.execute(
                        scene,
                        Command::SetScopedRigBoneRotation {
                            rig_id: rig_id.to_string(),
                            bone_id,
                            rotation: rot,
                        },
                    )?;
                    Ok(json!({
                        "ok": true,
                        "rig_id": rig_id,
                        "bone_id": bone_id.0
                    }))
                }
                "set_playback" => {
                    let rig_id = args
                        .get("rig_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| AiError::InvalidArguments("missing 'rig_id'".into()))?;
                    let sr = scene.scoped_rigs.get(rig_id).ok_or_else(|| {
                        AiError::InvalidArguments(format!("scoped rig '{rig_id}' not found"))
                    })?;
                    let clip_index = if let Some(cname) = parse_opt_str(args, "clip_name")? {
                        let idx = sr
                            .rig
                            .animations
                            .iter()
                            .position(|c| c.name.eq_ignore_ascii_case(cname.trim()))
                            .ok_or_else(|| {
                                AiError::InvalidArguments(format!(
                                    "clip '{cname}' not found in scoped rig '{rig_id}'"
                                ))
                            })?;
                        Some(idx)
                    } else {
                        args.get("clip_index")
                            .and_then(Value::as_u64)
                            .map(|v| v as usize)
                    };
                    let time_secs = args
                        .get("time_secs")
                        .and_then(Value::as_f64)
                        .map(|t| t as f32);
                    let playing = parse_opt_bool_opt(args, "playing")?;
                    history.execute(
                        scene,
                        Command::SetScopedRigPlayback {
                            rig_id: rig_id.to_string(),
                            clip_index,
                            time_secs,
                            playing,
                        },
                    )?;
                    let updated = &scene.scoped_rigs[rig_id].rig;
                    Ok(json!({
                        "ok": true,
                        "rig_id": rig_id,
                        "active_animation": updated.active_animation,
                        "playback_time": updated.playback_time,
                        "playing": updated.playing
                    }))
                }
                other => Err(AiError::InvalidArguments(format!(
                    "unknown character_scope_rig action '{other}'"
                ))),
            }
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
