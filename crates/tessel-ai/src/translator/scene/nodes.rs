#![allow(unused_imports, unused_variables)]

use std::path::Path;

use serde_json::{json, Value};
use tessel_core::{
    AppMode, Command, HistoryStack, NodeId, PaletteEntry, PaletteIndex, Rgba8, SceneState,
};

use super::{read_opt_bounded_f32, read_opt_rgb, SceneTranslateCtx};
use crate::error::AiError;
use crate::tools::ToolMode;
use crate::translator::helpers::*;
use crate::translator::{
    palette_summary_json, scene_summary_json_with_options, SceneInspectOptions,
};

pub(super) fn execute(
    name: &str,
    args: &Value,
    ctx: &mut SceneTranslateCtx<'_>,
) -> Result<Value, AiError> {
    let SceneTranslateCtx {
        scene,
        history,
        allowed_export_dir,
        tool_modes,
        active_workspace,
        target_group,
        session_mode,
        ..
    } = ctx;
    let scene = &mut **scene;
    let history = &mut **history;
    let allowed_export_dir: &Path = allowed_export_dir;
    let tool_modes: &[ToolMode] = tool_modes;
    let active_workspace = *active_workspace;
    let target_group = *target_group;
    let session_mode = *session_mode;
    match name {
        "scene_set_mode" => {
            let mode_str = args
                .get("mode")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'mode'".into()))?;
            let normalized: String = mode_str
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            let mode = match normalized.as_str() {
                "pixel" => AppMode::Pixel,
                "voxel" => AppMode::Voxel,
                "poly" | "lowpoly" => AppMode::Poly,
                "character" => AppMode::Character,
                _ => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported mode '{mode_str}'"
                    )));
                }
            };
            history.execute(scene, Command::SetMode(mode))?;
            Ok(json!({
                "ok": true,
                "active_mode": scene.active_mode_label(),
                "type_file": scene.active_type_file().as_str()
            }))
        }
        "scene_inspect" | "scene_list_nodes" => {
            const MAX_INSPECT_LIMIT: usize = 500;
            let parent_filter = match args.get("parent_id") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(v) => {
                    let raw = v.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'parent_id' must be an integer >= 1 or null".into(),
                        )
                    })?;
                    Some(Some(NodeId(raw)))
                }
            };
            let name_glob = parse_opt_str(args, "name_glob")?.or(parse_opt_str(args, "node_name")?);
            let group_path = match parse_opt_str(args, "group_path")? {
                None => None,
                Some(raw) => {
                    let gp = tessel_core::GroupPath::new(raw.trim())?;
                    if !scene.render_refs.contains_key(&gp) {
                        return Err(
                            tessel_core::CoreError::RenderRefNotFound(gp.to_string()).into()
                        );
                    }
                    Some(gp)
                }
            };
            let limit = match parse_opt_usize_opt(args, "limit")? {
                None => None,
                Some(0) => {
                    return Err(AiError::InvalidArguments(format!(
                        "'limit' must be an integer in 1..={MAX_INSPECT_LIMIT}"
                    )));
                }
                Some(n) if n > MAX_INSPECT_LIMIT => {
                    return Err(AiError::InvalidArguments(format!(
                        "'limit' must be an integer in 1..={MAX_INSPECT_LIMIT}"
                    )));
                }
                Some(n) => Some(n),
            };
            let offset = parse_opt_usize(args, "offset", 0)?;
            let include_bounds = parse_opt_bool_default(args, "include_bounds", true)?;
            let include_groups = parse_opt_bool_opt(args, "include_groups")?;
            let summary_only = parse_opt_bool(args, "summary_only")?;
            let include_palette = match args.get("include_palette") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'include_palette' must be a boolean".into(),
                    ))
                }
            };
            let opts = SceneInspectOptions {
                parent_filter,
                name_glob,
                group_path: group_path.as_ref(),
                limit,
                offset,
                include_bounds,
                include_groups,
                summary_only,
                session_mode,
                walkthrough_summary: None,
            };
            let mut out = if let Some(ws) = active_workspace {
                json!({
                    "ok": true,
                    "session_mode": session_mode.as_str(),
                    "export_dir": ".",
                    "workspace_name": ws.name,
                    "scene": scene_summary_json_with_options(scene, opts),
                })
            } else {
                json!({
                    "ok": true,
                    "session_mode": session_mode.as_str(),
                    "export_dir": canonical_export_dir_string(allowed_export_dir),
                    "scene": scene_summary_json_with_options(scene, opts),
                })
            };
            if include_palette {
                out["palette"] = palette_summary_json(scene)["colors"].clone();
            }
            Ok(out)
        }
        "scene_set_node_tint" => {
            let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
            let reset = parse_opt_bool_opt(args, "reset")?.unwrap_or(false);
            let next_ov = if reset {
                None
            } else {
                let mut ov = scene
                    .node_material_overrides
                    .get(&node_id)
                    .copied()
                    .unwrap_or_default();
                if let Some(rgb) = read_opt_rgb(args, "color_tint", 0.0, 2.0)? {
                    ov.color_tint = rgb;
                }
                if let Some(ro) = read_opt_bounded_f32(args, "roughness_offset", -1.0, 1.0)? {
                    ov.roughness_offset = ro;
                }
                Some(ov)
            };
            history.execute(
                scene,
                Command::SetNodeMaterialOverride {
                    node_id,
                    override_data: next_ov,
                },
            )?;
            let effective = scene
                .node_material_overrides
                .get(&node_id)
                .copied()
                .unwrap_or_default();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "color_tint": effective.color_tint,
                "roughness_offset": effective.roughness_offset
            }))
        }
        "scene_set_node_shading" => {
            let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
            let reset = parse_opt_bool_opt(args, "reset")?.unwrap_or(false);
            let next_ov = if reset {
                None
            } else {
                let mut ov = scene
                    .node_material_overrides
                    .get(&node_id)
                    .copied()
                    .unwrap_or_default();
                if let Some(v) = read_opt_bounded_f32(args, "wrap_sss_strength", 0.0, 1.0)? {
                    ov.wrap_sss_strength = v;
                }
                if let Some(rgb) = read_opt_rgb(args, "sss_tint", 0.0, 1.0)? {
                    ov.sss_tint = rgb;
                }
                if let Some(v) = read_opt_bounded_f32(args, "fresnel_fade_power", 0.0, 8.0)? {
                    ov.fresnel_fade_power = v;
                }
                if let Some(v) = read_opt_bounded_f32(args, "dissolve_noise_scale", 0.5, 64.0)? {
                    ov.dissolve_noise_scale = v;
                }
                if let Some(v) = read_opt_bounded_f32(args, "dissolve_threshold", 0.0, 1.0)? {
                    ov.dissolve_threshold = v;
                }
                if let Some(rgb) = read_opt_rgb(args, "color_tint", 0.0, 2.0)? {
                    ov.color_tint = rgb;
                }
                if let Some(ro) = read_opt_bounded_f32(args, "roughness_offset", -1.0, 1.0)? {
                    ov.roughness_offset = ro;
                }
                Some(ov)
            };
            history.execute(
                scene,
                Command::SetNodeMaterialOverride {
                    node_id,
                    override_data: next_ov,
                },
            )?;
            let effective = scene
                .node_material_overrides
                .get(&node_id)
                .copied()
                .unwrap_or_default();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "wrap_sss_strength": effective.wrap_sss_strength,
                "sss_tint": effective.sss_tint,
                "fresnel_fade_power": effective.fresnel_fade_power,
                "dissolve_noise_scale": effective.dissolve_noise_scale,
                "dissolve_threshold": effective.dissolve_threshold,
                "color_tint": effective.color_tint,
                "roughness_offset": effective.roughness_offset
            }))
        }
        "scene_select_node" => {
            let target = match args.get("node_id") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'node_id' must be integer or null".into())
                    })?;
                    let id = NodeId(raw);
                    if !scene.nodes.contains_key(&id) {
                        return Err(AiError::InvalidArguments(format!(
                            "node {} not found",
                            id.0
                        )));
                    }
                    Some(id)
                }
            };
            history.execute(scene, Command::SelectNode(target))?;
            Ok(json!({ "ok": true, "selected_node_id": target.map(|n| n.0) }))
        }
        "scene_delete_node" => {
            let target_ids = resolve_multi_node_ids(args, scene, false)?;
            let recursive = parse_opt_bool(args, "recursive")?;
            let mut to_delete: Vec<NodeId> = Vec::new();
            let mut seen = std::collections::BTreeSet::new();
            for node_id in &target_ids {
                if recursive {
                    let subtree = scene.collect_subtree_postorder(*node_id);
                    if subtree.is_empty() {
                        return Err(tessel_core::CoreError::NodeNotFound(*node_id).into());
                    }
                    for nid in subtree {
                        if seen.insert(nid) {
                            to_delete.push(nid);
                        }
                    }
                } else {
                    if !scene.nodes.contains_key(node_id) {
                        return Err(tessel_core::CoreError::NodeNotFound(*node_id).into());
                    }
                    if seen.insert(*node_id) {
                        to_delete.push(*node_id);
                    }
                }
            }
            let cmds: Vec<Command> = to_delete.iter().copied().map(Command::DeleteNode).collect();
            execute_commands(history, scene, cmds)?;
            let deleted_ids: Vec<u64> = to_delete.iter().map(|id| id.0).collect();
            let primary_deleted = target_ids[0].0;
            Ok(json!({
                "ok": true,
                "deleted_node_id": primary_deleted,
                "recursive": recursive,
                "deleted_node_ids": deleted_ids,
                "deleted_count": deleted_ids.len()
            }))
        }
        "scene_rename_node" => {
            let raw_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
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
                Command::RenameNode {
                    node_id: NodeId(raw_id),
                    name: name.clone(),
                },
            )?;
            Ok(json!({ "ok": true, "node_id": raw_id, "name": name }))
        }
        "scene_clear" => {
            let removed = scene.nodes.len();
            history.execute(scene, Command::ClearScene)?;
            Ok(json!({ "ok": true, "removed_nodes": removed }))
        }
        "scene_create_group" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Group")
                .to_string();
            let mut transform = tessel_core::Transform::default();
            if let Some(pos) = parse_opt_vec3(args, "position")? {
                transform.translation = pos;
            }
            if args.get("rotation_deg").is_some() {
                transform.rotation = parse_rotation_deg(args)?;
            }
            if let Some(sc) = parse_opt_vec3(args, "scale")? {
                transform.scale = sc;
            }
            let parent =
                resolve_optional_single_node_id(args, "parent_node_id", "parent_node_name", scene)?;
            crate::translator::guards::execute_node_creation(
                history,
                scene,
                Command::CreateGroupNode {
                    name: name.clone(),
                    transform,
                    parent,
                },
                target_group,
                parent,
            )?;
            let id = scene.selected_node.ok_or_else(|| {
                AiError::InvalidArguments("group creation produced no node".into())
            })?;
            Ok(json!({
                "ok": true,
                "node_id": id.0,
                "name": name,
                "parent_node_id": parent.map(|p| p.0)
            }))
        }
        "scene_set_node_transform" | "set_node_transform" => {
            let target_ids = resolve_multi_node_ids(args, scene, true)?;
            let space = match parse_opt_str(args, "space")? {
                None => "world",
                Some("world") => "world",
                Some("local") => "local",
                Some(other) => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported space '{other}'; expected 'world' or 'local'"
                    )));
                }
            };
            let abs_pos = parse_opt_vec3(args, "position")?;
            let abs_rot = if args.get("rotation_deg").is_some_and(|v| !v.is_null()) {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            let abs_scale = parse_opt_vec3(args, "scale")?;
            let delta_pos = parse_opt_vec3(args, "delta_position")?;
            let delta_rot = parse_euler_deg_field(args, "delta_rotation_deg")?;
            let delta_scale = parse_opt_vec3(args, "delta_scale")?;
            let dry_run = parse_opt_bool(args, "dry_run")?;

            let compute_next = |node_id: NodeId| -> Result<tessel_core::Transform, AiError> {
                let node = scene.nodes.get(&node_id).ok_or_else(|| {
                    AiError::InvalidArguments(format!("node {} not found", node_id.0))
                })?;
                let mut transform = node.transform;
                if let Some(pos) = abs_pos {
                    transform.translation = pos;
                }
                if let Some(rot) = abs_rot {
                    transform.rotation = rot;
                }
                if let Some(sc) = abs_scale {
                    transform.scale = sc;
                }
                if let Some(dp) = delta_pos {
                    if space == "local" {
                        transform.translation += transform.rotation * dp;
                    } else {
                        let local_dp =
                            tessel_core::world_delta_to_local_translation(scene, node_id, dp)?;
                        transform.translation += local_dp;
                    }
                }
                if let Some(dr) = delta_rot {
                    if space == "local" {
                        transform.rotation =
                            tessel_core::safe_quat_normalize(transform.rotation * dr);
                    } else {
                        let parent_rot = node
                            .parent
                            .map(|pid| {
                                let (_, r, _) =
                                    tessel_core::safe_decompose_trs(scene.node_world_matrix(pid));
                                tessel_core::safe_quat_normalize(r)
                            })
                            .unwrap_or(glam::Quat::IDENTITY);
                        let world_rot =
                            tessel_core::safe_quat_normalize(dr * parent_rot * transform.rotation);
                        transform.rotation =
                            tessel_core::safe_quat_normalize(parent_rot.inverse() * world_rot);
                    }
                }
                if let Some(ds) = delta_scale {
                    transform.scale += ds;
                }
                if transform.scale.x.abs() < 1e-4
                    || transform.scale.y.abs() < 1e-4
                    || transform.scale.z.abs() < 1e-4
                {
                    return Err(AiError::InvalidArguments(
                        "resulting scale components must have magnitude >= 0.0001 (non-singular)"
                            .into(),
                    ));
                }
                Ok(transform)
            };

            if target_ids.len() == 1 {
                let node_id = target_ids[0];
                let transform = compute_next(node_id)?;
                let parent_mat = scene
                    .nodes
                    .get(&node_id)
                    .and_then(|n| n.parent)
                    .map(|pid| scene.node_world_matrix(pid))
                    .unwrap_or(glam::Mat4::IDENTITY);
                let local_mat = glam::Mat4::from_scale_rotation_translation(
                    transform.scale,
                    transform.rotation,
                    transform.translation,
                );
                let world_mat = parent_mat * local_mat;
                let world_pos = world_mat.transform_point3(glam::Vec3::ZERO);
                if dry_run {
                    let world_up = world_mat
                        .transform_vector3(glam::Vec3::Y)
                        .normalize_or_zero();
                    let world_fwd = world_mat
                        .transform_vector3(glam::Vec3::Z)
                        .normalize_or_zero();
                    let world_bounds = tessel_core::node_world_bounds_with_override(
                        scene, node_id, transform,
                    )
                    .map(|(bmin, bmax)| json!({ "min": bmin.to_array(), "max": bmax.to_array() }));
                    return Ok(json!({
                        "ok": true,
                        "dry_run": true,
                        "space": space,
                        "node_id": node_id.0,
                        "position": transform.translation.to_array(),
                        "rotation_deg": quat_to_degrees(transform.rotation),
                        "scale": transform.scale.to_array(),
                        "world_position": world_pos.to_array(),
                        "world_up_dir": world_up.to_array(),
                        "world_forward_dir": world_fwd.to_array(),
                        "world_bounds": world_bounds
                    }));
                }
                history.execute(scene, Command::SetNodeTransform { node_id, transform })?;
                return Ok(json!({
                    "ok": true,
                    "space": space,
                    "node_id": node_id.0,
                    "position": transform.translation.to_array(),
                    "world_position": world_pos.to_array(),
                    "rotation_deg": quat_to_degrees(transform.rotation),
                    "scale": transform.scale.to_array()
                }));
            }

            let effective_ids = if space == "world"
                && (delta_pos.is_some() || delta_rot.is_some())
                && abs_pos.is_none()
                && abs_rot.is_none()
            {
                filter_out_descendants(scene, &target_ids)
            } else {
                target_ids
            };
            let mut cmds = Vec::with_capacity(effective_ids.len());
            let mut updated = Vec::with_capacity(effective_ids.len());
            for node_id in effective_ids {
                let transform = compute_next(node_id)?;
                updated.push(json!({
                    "node_id": node_id.0,
                    "position": transform.translation.to_array(),
                    "rotation_deg": quat_to_degrees(transform.rotation),
                    "scale": transform.scale.to_array()
                }));
                cmds.push(Command::SetNodeTransform { node_id, transform });
            }
            if !dry_run && !cmds.is_empty() {
                history.execute(scene, Command::Transaction(cmds))?;
            }
            Ok(json!({
                "ok": true,
                "dry_run": dry_run,
                "space": space,
                "updated_count": updated.len(),
                "nodes": updated
            }))
        }
        "scene_set_parent" => {
            let raw_node_name = parse_opt_str(args, "node_name")?;
            let is_glob_expansion = args.get("node_id").is_none_or(Value::is_null)
                && raw_node_name.is_some_and(pattern_has_glob_wildcard);
            let exclude_pattern = parse_opt_str(args, "exclude_pattern")?;
            let raw_target_ids = resolve_multi_node_ids(args, scene, false)?;
            let parent =
                resolve_optional_single_node_id(args, "parent_node_id", "parent_node_name", scene)?;

            let (mut target_ids, excluded_ids) =
                filter_excluded_node_ids(scene, raw_target_ids, exclude_pattern)?;

            let mut skipped_parent_ids: Vec<u64> = Vec::new();
            if is_glob_expansion {
                if let Some(pid) = parent {
                    let mut forbidden = std::collections::BTreeSet::new();
                    let mut cur = Some(pid);
                    let mut hops = 0usize;
                    while let Some(anc) = cur {
                        forbidden.insert(anc);
                        hops += 1;
                        if hops > scene.nodes.len() {
                            break;
                        }
                        cur = scene.nodes.get(&anc).and_then(|n| n.parent);
                    }
                    let mut filtered = Vec::with_capacity(target_ids.len());
                    for id in target_ids {
                        if forbidden.contains(&id) {
                            skipped_parent_ids.push(id.0);
                        } else {
                            filtered.push(id);
                        }
                    }
                    target_ids = filtered;
                }
            }

            if target_ids.is_empty() {
                return Err(AiError::InvalidArguments(
                    "no target nodes remained to reparent after applying 'exclude_pattern' / skipping parent"
                        .into(),
                ));
            }

            let matched_ids: Vec<u64> = target_ids.iter().map(|id| id.0).collect();
            let matched_names: Vec<String> = target_ids
                .iter()
                .map(|id| {
                    scene
                        .nodes
                        .get(id)
                        .map(|n| n.name.clone())
                        .unwrap_or_default()
                })
                .collect();

            if target_ids.len() == 1 {
                let node_id = target_ids[0];
                history.execute(scene, Command::SetNodeParent { node_id, parent })?;
                let mut out = json!({
                    "ok": true,
                    "node_id": node_id.0,
                    "node_ids": matched_ids,
                    "matched_node_ids": matched_ids,
                    "matched_names": matched_names,
                    "matched_count": 1,
                    "updated_count": 1,
                    "parent_node_id": parent.map(|p| p.0)
                });
                if !excluded_ids.is_empty() {
                    out["excluded_node_ids"] =
                        json!(excluded_ids.iter().map(|id| id.0).collect::<Vec<_>>());
                }
                if !skipped_parent_ids.is_empty() {
                    out["skipped_parent_node_ids"] = json!(skipped_parent_ids);
                }
                Ok(out)
            } else {
                let cmds: Vec<Command> = target_ids
                    .iter()
                    .copied()
                    .map(|node_id| Command::SetNodeParent { node_id, parent })
                    .collect();
                history.execute(scene, Command::Transaction(cmds))?;
                let mut out = json!({
                    "ok": true,
                    "node_ids": matched_ids,
                    "matched_node_ids": matched_ids,
                    "matched_names": matched_names,
                    "matched_count": matched_ids.len(),
                    "updated_count": matched_ids.len(),
                    "parent_node_id": parent.map(|p| p.0)
                });
                if !excluded_ids.is_empty() {
                    out["excluded_node_ids"] =
                        json!(excluded_ids.iter().map(|id| id.0).collect::<Vec<_>>());
                }
                if !skipped_parent_ids.is_empty() {
                    out["skipped_parent_node_ids"] = json!(skipped_parent_ids);
                }
                Ok(out)
            }
        }
        "scene_duplicate_node" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no node found".into()))?;
            let name = args.get("name").and_then(Value::as_str).map(str::to_string);
            let pos_override = parse_opt_vec3(args, "position")?;
            let rot_override = if args.get("rotation_deg").is_some() {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            let scale_override = parse_opt_vec3(args, "scale")?;
            let has_transform =
                pos_override.is_some() || rot_override.is_some() || scale_override.is_some();

            if has_transform {
                let mut transform = scene
                    .nodes
                    .get(&node_id)
                    .ok_or_else(|| {
                        AiError::InvalidArguments(format!("node {} not found", node_id.0))
                    })?
                    .transform;
                if let Some(p) = pos_override {
                    transform.translation = p;
                } else {
                    transform.translation += glam::Vec3::new(0.5, 0.0, 0.0);
                }
                if let Some(r) = rot_override {
                    transform.rotation = r;
                }
                if let Some(s) = scale_override {
                    transform.scale = s;
                }
                history.execute(scene, Command::DuplicateNode { node_id, name })?;
                let new_id = scene.selected_node.ok_or_else(|| {
                    AiError::InvalidArguments("duplicate produced no node".into())
                })?;
                history.execute(
                    scene,
                    Command::SetNodeTransform {
                        node_id: new_id,
                        transform,
                    },
                )?;
                Ok(json!({ "ok": true, "node_id": new_id.0 }))
            } else {
                history.execute(scene, Command::DuplicateNode { node_id, name })?;
                let new_id = scene.selected_node.ok_or_else(|| {
                    AiError::InvalidArguments("duplicate produced no node".into())
                })?;
                Ok(json!({ "ok": true, "node_id": new_id.0 }))
            }
        }
        "scene_instance_node" => {
            let node_id =
                match resolve_optional_single_node_id(args, "node_id", "node_name", scene)? {
                    Some(id) => id,
                    None => scene
                        .active_lowpoly_node()
                        .ok_or_else(|| AiError::InvalidArguments("no lowpoly node found".into()))?,
                };
            if !scene.lowpoly_meshes.contains_key(&node_id) {
                return Err(AiError::InvalidArguments(format!(
                    "node {} is not a PolyMesh; scene_instance_node requires a PolyMesh node",
                    node_id.0
                )));
            }
            let source_node = scene
                .nodes
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments(format!("node {} not found", node_id.0)))?
                .clone();
            let mode = parse_opt_str(args, "mode")?.unwrap_or("instance");
            match mode {
                "linked_node" => {
                    let name = parse_opt_str(args, "name")?.map(str::to_string);
                    let pos_override = parse_opt_vec3(args, "position")?;
                    let rot_override = if args.get("rotation_deg").is_some() {
                        Some(parse_rotation_deg(args)?)
                    } else {
                        None
                    };
                    let scale_override = parse_opt_vec3(args, "scale")?;
                    let mut transform = source_node.transform;
                    if let Some(p) = pos_override {
                        transform.translation = p;
                    } else {
                        transform.translation += glam::Vec3::new(0.5, 0.0, 0.0);
                    }
                    if let Some(r) = rot_override {
                        transform.rotation = r;
                    }
                    if let Some(s) = scale_override {
                        transform.scale = s;
                    }
                    let predicted = NodeId(scene.next_node_id());
                    history.execute(
                        scene,
                        Command::Transaction(vec![
                            Command::DuplicateNode { node_id, name },
                            Command::SetNodeTransform {
                                node_id: predicted,
                                transform,
                            },
                        ]),
                    )?;
                    let new_id = scene.selected_node.unwrap_or(predicted);
                    Ok(json!({
                        "ok": true,
                        "mode": "linked_node",
                        "source_node_id": node_id.0,
                        "node_id": new_id.0,
                        "shared_mesh": true
                    }))
                }
                "instance" => {
                    let clear = parse_opt_bool_default(args, "clear", false)?;
                    if clear {
                        history.execute(
                            scene,
                            Command::SetMeshInstances {
                                node_id,
                                transforms: Vec::new(),
                            },
                        )?;
                        return Ok(json!({
                            "ok": true,
                            "mode": "instance",
                            "node_id": node_id.0,
                            "extra_instances": 0,
                            "total_instances": 1
                        }));
                    }
                    let space = parse_opt_str(args, "space")?.unwrap_or("parent");
                    if !matches!(space, "parent" | "local") {
                        return Err(AiError::InvalidArguments(format!(
                            "unsupported 'space' '{space}'; expected 'parent' or 'local'"
                        )));
                    }
                    let replace = parse_opt_bool_default(args, "replace", false)?;
                    let mut requested: Vec<tessel_core::Transform> = Vec::new();
                    if let Some(arr_val) = args.get("transforms") {
                        let arr = arr_val.as_array().ok_or_else(|| {
                            AiError::InvalidArguments("'transforms' must be an array".into())
                        })?;
                        if arr.is_empty() || arr.len() > 512 {
                            return Err(AiError::InvalidArguments(
                                "'transforms' must contain 1..=512 entries".into(),
                            ));
                        }
                        for (idx, item) in arr.iter().enumerate() {
                            if !item.is_object() {
                                return Err(AiError::InvalidArguments(format!(
                                    "'transforms[{idx}]' must be an object"
                                )));
                            }
                            let pos = parse_opt_vec3(item, "position")?;
                            let rot = if item.get("rotation_deg").is_some() {
                                Some(parse_rotation_deg(item)?)
                            } else {
                                None
                            };
                            let sc = parse_opt_vec3(item, "scale")?;
                            let tr = if space == "local" {
                                tessel_core::Transform {
                                    translation: pos.unwrap_or(glam::Vec3::ZERO),
                                    rotation: rot.unwrap_or(glam::Quat::IDENTITY),
                                    scale: sc.unwrap_or(glam::Vec3::ONE),
                                }
                            } else {
                                tessel_core::Transform {
                                    translation: pos.unwrap_or(source_node.transform.translation),
                                    rotation: rot.unwrap_or(source_node.transform.rotation),
                                    scale: sc.unwrap_or(source_node.transform.scale),
                                }
                            };
                            requested.push(tr);
                        }
                    } else {
                        let pos = parse_opt_vec3(args, "position")?;
                        let rot = if args.get("rotation_deg").is_some() {
                            Some(parse_rotation_deg(args)?)
                        } else {
                            None
                        };
                        let sc = parse_opt_vec3(args, "scale")?;
                        let tr = if space == "local" {
                            tessel_core::Transform {
                                translation: pos.unwrap_or(glam::Vec3::new(0.5, 0.0, 0.0)),
                                rotation: rot.unwrap_or(glam::Quat::IDENTITY),
                                scale: sc.unwrap_or(glam::Vec3::ONE),
                            }
                        } else {
                            tessel_core::Transform {
                                translation: pos.unwrap_or(
                                    source_node.transform.translation
                                        + glam::Vec3::new(0.5, 0.0, 0.0),
                                ),
                                rotation: rot.unwrap_or(source_node.transform.rotation),
                                scale: sc.unwrap_or(source_node.transform.scale),
                            }
                        };
                        requested.push(tr);
                    }

                    let new_rel: Vec<tessel_core::Transform> = if space == "local" {
                        requested
                    } else {
                        let base_mat = glam::Mat4::from_scale_rotation_translation(
                            source_node.transform.scale,
                            tessel_core::safe_quat_normalize(source_node.transform.rotation),
                            source_node.transform.translation,
                        );
                        tessel_core::compute_relative_instance_transforms(base_mat, &requested)?
                    };

                    let mut combined = if replace {
                        Vec::with_capacity(new_rel.len())
                    } else {
                        scene
                            .mesh_instances
                            .get(&node_id)
                            .cloned()
                            .unwrap_or_default()
                    };
                    if combined.len().saturating_add(new_rel.len()) > 4096 {
                        return Err(AiError::InvalidArguments(
                            "total extra mesh_instances per node cannot exceed 4096".into(),
                        ));
                    }
                    let added = new_rel.len();
                    combined.extend(new_rel);
                    let extra_count = combined.len();
                    history.execute(
                        scene,
                        Command::SetMeshInstances {
                            node_id,
                            transforms: combined,
                        },
                    )?;
                    Ok(json!({
                        "ok": true,
                        "mode": "instance",
                        "node_id": node_id.0,
                        "added_instances": added,
                        "extra_instances": extra_count,
                        "total_instances": extra_count + 1
                    }))
                }
                other => Err(AiError::InvalidArguments(format!(
                    "unsupported 'mode' '{other}'; expected 'instance' or 'linked_node'"
                ))),
            }
        }
        "scene_set_node_visibility" => {
            let target_ids = resolve_multi_node_ids(args, scene, false)?;
            let visible = args
                .get("visible")
                .and_then(Value::as_bool)
                .ok_or_else(|| AiError::InvalidArguments("missing boolean 'visible'".into()))?;
            if target_ids.len() == 1 {
                let node_id = target_ids[0];
                history.execute(scene, Command::SetNodeVisibility { node_id, visible })?;
                Ok(json!({ "ok": true, "node_id": node_id.0, "visible": visible }))
            } else {
                let cmds: Vec<Command> = target_ids
                    .iter()
                    .copied()
                    .map(|node_id| Command::SetNodeVisibility { node_id, visible })
                    .collect();
                history.execute(scene, Command::Transaction(cmds))?;
                let ids: Vec<u64> = target_ids.iter().map(|id| id.0).collect();
                Ok(json!({
                    "ok": true,
                    "node_ids": ids,
                    "updated_count": ids.len(),
                    "visible": visible
                }))
            }
        }
        "scene_diff" => {
            let current = tessel_core::SceneDiffSnapshot::capture(scene);
            let since_cp = parse_opt_str(args, "since_checkpoint")?;
            let since_rev_raw = args.get("since_revision").filter(|v| !v.is_null());
            if since_cp.is_some() && since_rev_raw.is_some() {
                return Err(AiError::InvalidArguments(
                    "pass either 'since_checkpoint' or 'since_revision', not both".into(),
                ));
            }
            let mut requested_revision: Option<u64> = None;
            let mut exact_match = true;
            let baseline = if let Some(cp_name) = since_cp {
                let cp = history.get_checkpoint(cp_name).ok_or_else(|| {
                    AiError::InvalidArguments(format!("checkpoint '{}' not found", cp_name.trim()))
                })?;
                requested_revision = Some(cp.revision);
                tessel_core::SceneDiffSnapshot::capture(&cp.snapshot)
            } else if let Some(since_val) = since_rev_raw {
                let rev = since_val.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments(
                        "'since_revision' must be a non-negative integer".into(),
                    )
                })?;
                if rev > scene.revision {
                    return Err(AiError::InvalidArguments(format!(
                        "'since_revision' ({rev}) exceeds current scene revision ({})",
                        scene.revision
                    )));
                }
                requested_revision = Some(rev);
                if rev == scene.revision {
                    current.clone()
                } else {
                    let snap = history
                        .diff_snapshot_at_or_before(rev)
                        .cloned()
                        .ok_or_else(|| {
                            AiError::InvalidArguments(format!(
                                "no recorded revision snapshot at or before {rev}; available revisions: {:?}",
                                history.recorded_revisions()
                            ))
                        })?;
                    exact_match = snap.revision == rev;
                    snap
                }
            } else {
                history
                    .earliest_diff_snapshot()
                    .cloned()
                    .unwrap_or_else(|| current.clone())
            };
            let diff = tessel_core::compute_scene_diff(&baseline, &current);
            Ok(json!({
                "ok": true,
                "requested_revision": requested_revision,
                "exact_match": exact_match,
                "diff": diff,
                "available_revisions": history.recorded_revisions()
            }))
        }
        "camera_list_bookmarks" => {
            let bookmarks: Vec<Value> = scene
                .camera_bookmarks
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    json!({
                        "index": i,
                        "name": b.name,
                        "target": b.target,
                        "yaw": b.yaw,
                        "yaw_deg": b.yaw.to_degrees(),
                        "pitch": b.pitch,
                        "pitch_deg": b.pitch.to_degrees(),
                        "distance": b.distance
                    })
                })
                .collect();
            Ok(json!({
                "ok": true,
                "count": bookmarks.len(),
                "bookmarks": bookmarks
            }))
        }
        "history_undo" => {
            history.undo(scene)?;
            Ok(json!({ "ok": true, "undo_remaining": history.undo_len() }))
        }
        "history_redo" => {
            history.redo(scene)?;
            Ok(json!({ "ok": true, "redo_remaining": history.redo_len() }))
        }
        "scene_set_node_metadata" => {
            let raw_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            let node_id = NodeId(raw_id);
            if !scene.nodes.contains_key(&node_id) {
                return Err(AiError::InvalidArguments(format!(
                    "node {} not found",
                    node_id.0
                )));
            }
            let mut cmds = Vec::new();
            match args.get("extras") {
                None | Some(Value::Null) => {}
                Some(Value::Object(obj)) => {
                    if obj.len() > 64 {
                        return Err(AiError::InvalidArguments(
                            "'extras' must contain at most 64 keys".into(),
                        ));
                    }
                    let mut map = std::collections::BTreeMap::new();
                    for (k, v) in obj {
                        let s = v.as_str().ok_or_else(|| {
                            AiError::InvalidArguments(format!("extras['{k}'] must be a string"))
                        })?;
                        map.insert(k.clone(), s.to_string());
                    }
                    cmds.push(Command::SetNodeExtras {
                        node_id,
                        extras: map,
                    });
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'extras' must be a JSON object of string values".into(),
                    ));
                }
            }
            match args.get("collision_shape") {
                None | Some(Value::Null) => {}
                Some(Value::String(shape)) => {
                    let hull = match shape.as_str() {
                        "none" => None,
                        "box" => {
                            let he = parse_opt_vec3(args, "half_extents")?
                                .unwrap_or(glam::Vec3::splat(0.5));
                            if !he.is_finite() || he.x <= 0.0 || he.y <= 0.0 || he.z <= 0.0 {
                                return Err(AiError::InvalidArguments(
                                    "'half_extents' must have finite components > 0".into(),
                                ));
                            }
                            Some(tessel_core::CollisionHull::Box {
                                half_extents: he.to_array(),
                                offset: [0.0, 0.0, 0.0],
                            })
                        }
                        "capsule" => {
                            let radius = parse_opt_f32_finite(args, "radius", 0.35)?;
                            let height = parse_opt_f32_finite(args, "height", 1.8)?;
                            if radius <= 0.0 || height <= 0.0 {
                                return Err(AiError::InvalidArguments(
                                    "'radius' and 'height' must be > 0".into(),
                                ));
                            }
                            Some(tessel_core::CollisionHull::Capsule {
                                radius,
                                height,
                                offset: [0.0, 0.0, 0.0],
                            })
                        }
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unsupported collision_shape '{other}'"
                            )))
                        }
                    };
                    cmds.push(Command::SetCollisionHull { node_id, hull });
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'collision_shape' must be a string".into(),
                    ));
                }
            }
            execute_commands(history, scene, cmds)?;
            Ok(json!({ "ok": true, "node_id": node_id.0 }))
        }
        "scene_create_studio_group" => {
            if !scene.is_studio_workspace() {
                return Err(tessel_core::CoreError::StudioHierarchyViolation(
                    "scene_create_studio_group is only allowed in a TesselStudio workspace; initialize with project_new(workspace_kind='tesselstudio') first".into(),
                )
                .into());
            }
            let main_group_name = parse_opt_str(args, "main_group_name")?
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing non-empty 'main_group_name'".into())
                })?;
            let child_group_name = parse_opt_str(args, "child_group_name")?
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing non-empty 'child_group_name'".into())
                })?;
            let raw_tf = parse_opt_str(args, "type_file")?
                .ok_or_else(|| AiError::InvalidArguments("missing 'type_file'".into()))?;
            let type_file = tessel_core::GroupTypeFile::parse(raw_tf)?;

            let zone_id = parse_opt_str(args, "zone_id")?.map(|s| s.trim().to_string());
            let occluder_role = match parse_opt_str(args, "occluder_role")? {
                None => None,
                Some(raw) => Some(match raw.trim().to_ascii_lowercase().as_str() {
                    "occluder" => tessel_core::OccluderRole::Occluder,
                    "transparent_divider" => tessel_core::OccluderRole::TransparentDivider,
                    "occludee" => tessel_core::OccluderRole::Occludee,
                    "ignore_occlusion" => tessel_core::OccluderRole::IgnoreOcclusion,
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown occluder_role '{other}'; expected occluder|transparent_divider|occludee|ignore_occlusion"
                        )));
                    }
                }),
            };
            let collision_profile = match parse_opt_str(args, "collision_profile")? {
                None => None,
                Some(raw) => Some(match raw.trim().to_ascii_lowercase().as_str() {
                    "none" => tessel_core::CollisionProfile::None,
                    "static_trimesh" => tessel_core::CollisionProfile::StaticTrimesh,
                    "convex_or_box" => tessel_core::CollisionProfile::ConvexOrBox,
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown collision_profile '{other}'; expected none|static_trimesh|convex_or_box"
                        )));
                    }
                }),
            };

            let main_gp = tessel_core::GroupPath::studio_group(main_group_name)?;
            let child_gp = main_gp.join(child_group_name)?;
            if scene.render_refs.contains_key(&child_gp) {
                return Err(tessel_core::CoreError::StudioHierarchyViolation(format!(
                    "studio child group '{}' already exists",
                    child_gp.as_str()
                ))
                .into());
            }

            let created_main_group = !scene.render_refs.contains_key(&main_gp);
            let expected_child_node_id = NodeId(if created_main_group {
                scene.next_node_id().saturating_add(1)
            } else {
                scene.next_node_id()
            });
            let mut cmds = if created_main_group {
                tessel_core::build_studio_group_init_commands(
                    main_group_name,
                    Some(child_group_name),
                    type_file,
                )?
            } else {
                vec![Command::CreateStudioGroup {
                    group_path: child_gp.clone(),
                    name: child_group_name.to_string(),
                    type_file,
                    transform: tessel_core::Transform::default(),
                }]
            };

            if zone_id.is_some() || occluder_role.is_some() || collision_profile.is_some() {
                let mut entry = tessel_core::RenderRefEntry::new(child_gp.clone(), type_file);
                entry.root_node_id = Some(expected_child_node_id);
                entry.member_node_ids.insert(expected_child_node_id);
                if let Some(z) = zone_id {
                    entry.zone_id = z;
                }
                if let Some(r) = occluder_role {
                    entry.occluder_role = r;
                }
                if let Some(c) = collision_profile {
                    entry.collision_profile = c;
                }
                entry.dirty = true;
                cmds.push(Command::UpsertRenderRef(entry));
            }
            history.execute(scene, Command::Transaction(cmds))?;

            let main_root_id = scene
                .render_refs
                .get(&main_gp)
                .and_then(|e| e.root_node_id)
                .map(|id| id.0);
            let child_root_id = scene
                .render_refs
                .get(&child_gp)
                .and_then(|e| e.root_node_id)
                .map(|id| id.0);
            Ok(json!({
                "ok": true,
                "created_main_group": created_main_group,
                "main_group_path": main_gp.as_str(),
                "child_group_path": child_gp.as_str(),
                "main_group_node_id": main_root_id,
                "child_group_node_id": child_root_id,
                "type_file": type_file.as_str(),
                "max_triangles_per_mesh": type_file.max_triangles_per_mesh()
            }))
        }
        "scene_set_group_type_file" => {
            let raw_tf = parse_opt_str(args, "type_file")?
                .ok_or_else(|| AiError::InvalidArguments("missing 'type_file'".into()))?;
            let target_type_file = tessel_core::GroupTypeFile::parse(raw_tf)?;

            let group_path = match parse_opt_str(args, "group_path")? {
                Some(raw) => tessel_core::GroupPath::new(raw.trim())?,
                None if scene.is_studio_workspace() => scene
                    .selected_node
                    .and_then(|nid| {
                        tessel_core::resolve_studio_child_group_for_node(scene, nid)
                            .or_else(|| scene.group_path_for_node(nid).cloned())
                    })
                    .ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'group_path' is required in TesselStudio when no studio group or member node is selected".into(),
                        )
                    })?,
                None => tessel_core::GroupPath::single_asset_root(),
            };

            if !scene.is_studio_workspace()
                && group_path == tessel_core::GroupPath::single_asset_root()
            {
                tessel_core::validate_type_file_for_mode(scene.active_mode, target_type_file)?;
            }
            tessel_core::validate_group_type_file_transition(scene, &group_path, target_type_file)?;

            let mut entry =
                scene.render_refs.get(&group_path).cloned().ok_or_else(|| {
                    tessel_core::CoreError::RenderRefNotFound(group_path.to_string())
                })?;
            let previous_type_file = entry.type_file;
            entry.type_file = target_type_file;
            entry.dirty = true;
            history.execute(scene, Command::UpsertRenderRef(entry))?;

            Ok(json!({
                "ok": true,
                "group_path": group_path.as_str(),
                "previous_type_file": previous_type_file.as_str(),
                "type_file": target_type_file.as_str(),
                "max_triangles_per_mesh": target_type_file.max_triangles_per_mesh()
            }))
        }
        "scene_set_node_locked" => {
            let target_ids = resolve_multi_node_ids(args, scene, false)?;
            let locked = args
                .get("locked")
                .and_then(Value::as_bool)
                .ok_or_else(|| AiError::InvalidArguments("missing boolean 'locked'".into()))?;
            if target_ids.len() == 1 {
                let node_id = target_ids[0];
                history.execute(scene, Command::SetNodeLocked { node_id, locked })?;
                Ok(json!({
                    "ok": true,
                    "node_id": node_id.0,
                    "locked": scene.is_node_locked(node_id),
                    "effectively_locked": scene.is_node_effectively_locked(node_id)
                }))
            } else {
                let cmds: Vec<Command> = target_ids
                    .iter()
                    .copied()
                    .map(|node_id| Command::SetNodeLocked { node_id, locked })
                    .collect();
                history.execute(scene, Command::Transaction(cmds))?;
                let ids: Vec<u64> = target_ids.iter().map(|id| id.0).collect();
                Ok(json!({
                    "ok": true,
                    "node_ids": ids,
                    "updated_count": ids.len(),
                    "locked": locked
                }))
            }
        }
        "scene_set_group_locked" => {
            let raw_gp = parse_opt_str(args, "group_path")?
                .ok_or_else(|| AiError::InvalidArguments("missing string 'group_path'".into()))?;
            let group_path = tessel_core::GroupPath::new(raw_gp.trim())?;
            let locked = args
                .get("locked")
                .and_then(Value::as_bool)
                .ok_or_else(|| AiError::InvalidArguments("missing boolean 'locked'".into()))?;
            history.execute(
                scene,
                Command::SetGroupLocked {
                    group_path: group_path.clone(),
                    locked,
                },
            )?;
            Ok(json!({
                "ok": true,
                "group_path": group_path.as_str(),
                "locked": locked,
                "effectively_locked": scene.is_group_effectively_locked(&group_path)
            }))
        }
        "scene_set_group_load_state" => {
            let raw_gp = parse_opt_str(args, "group_path")?
                .ok_or_else(|| AiError::InvalidArguments("missing string 'group_path'".into()))?;
            let group_path = tessel_core::GroupPath::new(raw_gp.trim())?;
            let raw_state = parse_opt_str(args, "load_state")?
                .ok_or_else(|| AiError::InvalidArguments("missing string 'load_state'".into()))?;
            let load_state = tessel_core::GroupLoadState::parse(raw_state)?;
            let evict_payloads = parse_opt_bool(args, "evict_payloads")?;
            let bundle_path = parse_opt_str(args, "bundle_path")?
                .map(str::trim)
                .filter(|s| !s.is_empty());

            history.execute(
                scene,
                Command::SetGroupLoadState {
                    group_path: group_path.clone(),
                    load_state,
                },
            )?;

            let mut evicted_payloads = 0usize;
            let mut streamed_payloads = 0usize;
            if !load_state.is_loaded() && evict_payloads {
                evicted_payloads = scene.evict_unloaded_group_payloads(&group_path);
            } else if load_state.is_loaded() {
                if let Some(bp) = bundle_path {
                    let resolved = tessel_io::resolve_sandbox_file_path(
                        allowed_export_dir,
                        bp,
                        active_workspace.is_some(),
                    )?;
                    streamed_payloads =
                        tessel_io::stream_reload_studio_group(&resolved, scene, &group_path)?;
                }
            }

            Ok(json!({
                "ok": true,
                "group_path": group_path.as_str(),
                "load_state": load_state.as_str(),
                "effective_load_state": scene.effective_group_load_state(&group_path).as_str(),
                "evicted_payloads": evicted_payloads,
                "streamed_payloads": streamed_payloads,
                "has_evicted_payloads": scene.group_has_evicted_payloads(&group_path),
            }))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
