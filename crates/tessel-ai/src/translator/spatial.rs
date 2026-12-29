use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{json, Value};
use tessel_core::{
    check_scene_overlaps, compute_align_to_node_transform, compute_ground_node_transform_cached,
    compute_snap_to_surface_transform, node_world_bounds_with_override, raycast_scene, AlignSide,
    Command, CoreError, HistoryStack, NodeId, SceneRaycastCache, SceneState,
};

use super::helpers::*;
use crate::error::AiError;

pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    _allowed_export_dir: &Path,
) -> Result<Value, AiError> {
    match name {
        "scene_raycast" => execute_raycast(args, scene),
        "scene_snap_to_surface" => execute_snap_to_surface(args, scene, history),
        "scene_ground_node" => execute_ground_node(args, scene, history),
        "scene_align_to_node" => execute_align_to_node(args, scene, history),
        "scene_check_overlaps" => execute_check_overlaps(args, scene),
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

pub(super) fn parse_optional_node_set(
    args: &Value,
    ids_key: &str,
    name_key: &str,
    scene: &SceneState,
) -> Result<Option<BTreeSet<NodeId>>, AiError> {
    let mut set = BTreeSet::new();
    let mut specified = false;
    if let Some(raw) = args.get(ids_key).filter(|v| !v.is_null()) {
        specified = true;
        let arr = raw.as_array().ok_or_else(|| {
            AiError::InvalidArguments(format!("'{ids_key}' must be an array of node IDs"))
        })?;
        for item in arr {
            let id = item.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                AiError::InvalidArguments(format!("'{ids_key}' entries must be integers >= 1"))
            })?;
            set.insert(NodeId(id));
        }
    }
    if let Some(pattern) = parse_opt_str(args, name_key)? {
        specified = true;
        let matched = match_node_ids_by_name_pattern(scene, pattern)?;
        for id in matched {
            set.insert(id);
        }
    }
    Ok(specified.then_some(set))
}

fn execute_raycast(args: &Value, scene: &SceneState) -> Result<Value, AiError> {
    let origin = parse_opt_vec3(args, "origin")?
        .ok_or_else(|| AiError::InvalidArguments("missing '[x,y,z]' vector 'origin'".into()))?;
    let direction = parse_opt_vec3(args, "direction")?
        .ok_or_else(|| AiError::InvalidArguments("missing '[x,y,z]' vector 'direction'".into()))?;
    if direction.length_squared() <= 1e-10 {
        return Err(AiError::InvalidArguments(
            "'direction' must be a non-zero vector".into(),
        ));
    }
    let max_distance = parse_opt_f32_finite(args, "max_distance", 1000.0)?;
    if max_distance <= 0.0 || max_distance > 100_000.0 {
        return Err(AiError::InvalidArguments(
            "'max_distance' must be finite in (0, 100000]".into(),
        ));
    }
    let include_hidden = parse_opt_bool(args, "include_hidden")?;
    let include_nodes = parse_optional_node_set(args, "node_ids", "node_name", scene)?;
    let ignore_nodes = parse_optional_node_set(args, "ignore_node_ids", "ignore_node_name", scene)?
        .unwrap_or_default();

    let hit = raycast_scene(
        scene,
        origin,
        direction,
        max_distance,
        include_nodes.as_ref(),
        &ignore_nodes,
        include_hidden,
    )?;

    match hit {
        Some(h) => {
            let node_name = scene
                .nodes
                .get(&h.node_id)
                .map(|n| n.name.as_str())
                .unwrap_or("");
            Ok(json!({
                "ok": true,
                "hit": true,
                "node_id": h.node_id.0,
                "node_name": node_name,
                "distance": h.distance,
                "point": h.point.to_array(),
                "normal": h.normal.to_array(),
                "face_id": h.face_id.map(|f| f.0)
            }))
        }
        None => Ok(json!({
            "ok": true,
            "hit": false
        })),
    }
}

fn execute_snap_to_surface(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
    let target_nodes =
        match resolve_optional_single_node_id(args, "target_node_id", "target_node_name", scene)? {
            Some(tid) => {
                let mut set = BTreeSet::new();
                set.insert(tid);
                Some(set)
            }
            None => parse_optional_node_set(args, "target_node_ids", "target_node_glob", scene)?,
        };
    let custom_origin = parse_opt_vec3(args, "origin")?;
    let direction = parse_opt_vec3(args, "direction")?.unwrap_or(glam::Vec3::NEG_Y);
    if direction.length_squared() <= 1e-10 {
        return Err(AiError::InvalidArguments(
            "'direction' must be a non-zero vector".into(),
        ));
    }
    let max_distance = parse_opt_f32_finite(args, "max_distance", 1000.0)?;
    if max_distance <= 0.0 || max_distance > 100_000.0 {
        return Err(AiError::InvalidArguments(
            "'max_distance' must be finite in (0, 100000]".into(),
        ));
    }
    let offset = parse_opt_f32_finite(args, "offset", 0.0)?;
    let align_normal = parse_opt_bool(args, "align_normal")?;
    let dry_run = parse_opt_bool(args, "dry_run")?;

    let (transform, hit) = compute_snap_to_surface_transform(
        scene,
        node_id,
        target_nodes.as_ref(),
        custom_origin,
        direction,
        max_distance,
        offset,
        align_normal,
    )
    .map_err(|err| match err {
        CoreError::NodeNotFound(id) => AiError::Core(CoreError::NodeNotFound(id)),
        _ => AiError::InvalidArguments(format!(
            "no surface hit found when snapping node {} along {:?}",
            node_id.0,
            direction.to_array()
        )),
    })?;

    if !dry_run {
        history.execute(scene, Command::SetNodeTransform { node_id, transform })?;
    }
    let hit_name = scene
        .nodes
        .get(&hit.node_id)
        .map(|n| n.name.as_str())
        .unwrap_or("");
    Ok(json!({
        "ok": true,
        "dry_run": dry_run,
        "node_id": node_id.0,
        "position": transform.translation.to_array(),
        "rotation_deg": quat_to_degrees(transform.rotation),
        "hit_node_id": hit.node_id.0,
        "hit_node_name": hit_name,
        "hit_point": hit.point.to_array(),
        "hit_normal": hit.normal.to_array(),
        "distance": hit.distance
    }))
}

fn execute_ground_node(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let raw_target_ids = resolve_multi_node_ids(args, scene, true)?;
    let target_ids = filter_out_descendants(scene, &raw_target_ids);
    let target_y = parse_opt_f32_finite(args, "target_y", 0.0)?;
    let margin = parse_opt_f32_finite(args, "margin", 0.0)?;
    let dry_run = parse_opt_bool(args, "dry_run")?;

    let mut surface_nodes =
        parse_optional_node_set(args, "surface_node_ids", "surface_node_name", scene)?;
    if let Some(raw_sid) = args.get("surface_node_id").filter(|v| !v.is_null()) {
        let sid = raw_sid.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
            AiError::InvalidArguments("'surface_node_id' must be an integer >= 1".into())
        })?;
        let nid = NodeId(sid);
        if !scene.nodes.contains_key(&nid) {
            return Err(CoreError::NodeNotFound(nid).into());
        }
        surface_nodes.get_or_insert_with(BTreeSet::new).insert(nid);
    }

    let surface_cache = match surface_nodes.as_ref() {
        Some(surfaces) => {
            if surfaces.is_empty() {
                return Err(AiError::InvalidArguments(
                    "surface filter matched 0 nodes; cannot ground onto empty surface set".into(),
                ));
            }
            for &sid in surfaces {
                if !scene.nodes.contains_key(&sid) {
                    return Err(CoreError::NodeNotFound(sid).into());
                }
            }
            Some(SceneRaycastCache::build(scene, Some(surfaces), false))
        }
        None => None,
    };

    let mut cmds = Vec::with_capacity(target_ids.len());
    let mut results = Vec::with_capacity(target_ids.len());
    for node_id in target_ids {
        let (transform, landed_y) = compute_ground_node_transform_cached(
            scene,
            node_id,
            target_y,
            surface_cache.as_ref(),
            margin,
        )
        .map_err(|err| match err {
            CoreError::NodeNotFound(id) => AiError::Core(CoreError::NodeNotFound(id)),
            _ => AiError::InvalidArguments(format!(
                "cannot ground node {} (missing 3D bounds or no supporting surface hit)",
                node_id.0
            )),
        })?;
        results.push(json!({
            "node_id": node_id.0,
            "position": transform.translation.to_array(),
            "ground_y": landed_y
        }));
        cmds.push(Command::SetNodeTransform { node_id, transform });
    }

    if !dry_run {
        if cmds.len() == 1 {
            if let Some(c) = cmds.into_iter().next() {
                history.execute(scene, c)?;
            }
        } else if !cmds.is_empty() {
            history.execute(scene, Command::Transaction(cmds))?;
        }
    }

    if results.len() == 1 {
        let first = &results[0];
        Ok(json!({
            "ok": true,
            "dry_run": dry_run,
            "node_id": first["node_id"],
            "position": first["position"],
            "ground_y": first["ground_y"],
            "grounded_count": 1
        }))
    } else {
        Ok(json!({
            "ok": true,
            "dry_run": dry_run,
            "grounded_count": results.len(),
            "nodes": results
        }))
    }
}

fn execute_align_to_node(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
    let reference_id = resolve_single_node_id(
        args,
        "reference_node_id",
        "reference_node_name",
        scene,
        false,
    )?;
    let side_raw = args
        .get("side")
        .and_then(Value::as_str)
        .ok_or_else(|| AiError::InvalidArguments("missing string 'side'".into()))?;
    let side = AlignSide::parse(side_raw).ok_or_else(|| {
        AiError::InvalidArguments(format!(
            "unsupported side '{side_raw}'; use +x|-x|+y|-y|+z|-z|top|bottom|left|right|front|back"
        ))
    })?;
    let margin = parse_opt_f32_finite(args, "margin", 0.0)?;
    let dry_run = parse_opt_bool(args, "dry_run")?;

    let mut center_axes = [false; 3];
    if let Some(val) = args.get("align_axes").filter(|v| !v.is_null()) {
        let arr = val.as_array().ok_or_else(|| {
            AiError::InvalidArguments("'align_axes' must be an array of 'x'|'y'|'z'".into())
        })?;
        for item in arr {
            let ax = item.as_str().ok_or_else(|| {
                AiError::InvalidArguments("'align_axes' entries must be 'x'|'y'|'z'".into())
            })?;
            match ax.to_ascii_lowercase().as_str() {
                "x" => center_axes[0] = true,
                "y" => center_axes[1] = true,
                "z" => center_axes[2] = true,
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported axis '{other}' in 'align_axes'; use x|y|z"
                    )))
                }
            }
        }
    }

    let transform =
        compute_align_to_node_transform(scene, node_id, reference_id, side, margin, center_axes)
            .map_err(|err| match err {
                CoreError::NodeNotFound(id) => AiError::Core(CoreError::NodeNotFound(id)),
                _ => AiError::InvalidArguments(format!(
                    "cannot align node {} to reference node {} (nodes must be distinct, non-ancestor, and have 3D bounds)",
                    node_id.0, reference_id.0
                )),
            })?;

    if !dry_run {
        history.execute(scene, Command::SetNodeTransform { node_id, transform })?;
    }
    let world_bounds = if dry_run {
        node_world_bounds_with_override(scene, node_id, transform)
            .map(|(wmin, wmax)| json!({ "min": wmin.to_array(), "max": wmax.to_array() }))
    } else {
        scene
            .node_world_bounds(node_id)
            .map(|(wmin, wmax)| json!({ "min": wmin.to_array(), "max": wmax.to_array() }))
    };

    Ok(json!({
        "ok": true,
        "dry_run": dry_run,
        "node_id": node_id.0,
        "reference_node_id": reference_id.0,
        "side": side.as_str(),
        "position": transform.translation.to_array(),
        "world_bounds": world_bounds
    }))
}

fn execute_check_overlaps(args: &Value, scene: &SceneState) -> Result<Value, AiError> {
    let filter_nodes = parse_optional_node_set(args, "node_ids", "node_name", scene)?;
    if let Some(ref set) = filter_nodes {
        if set.is_empty() {
            return Err(AiError::InvalidArguments(
                "node filter matched 0 nodes; pass valid node_ids or a matching node_name pattern"
                    .into(),
            ));
        }
    }
    let epsilon = parse_opt_f32_finite(args, "epsilon", 1e-3)?;
    if !(0.0..=10.0).contains(&epsilon) {
        return Err(AiError::InvalidArguments(
            "'epsilon' must be finite in 0.0..=10.0".into(),
        ));
    }
    let max_pairs = parse_opt_usize(args, "max_pairs", 64)?;
    if max_pairs == 0 || max_pairs > 512 {
        return Err(AiError::InvalidArguments(
            "'max_pairs' must be an integer in 1..=512".into(),
        ));
    }
    let ignore_parent_child = parse_opt_bool_default(args, "ignore_parent_child", true)?;

    let pairs = check_scene_overlaps(
        scene,
        filter_nodes.as_ref(),
        epsilon,
        max_pairs,
        ignore_parent_child,
    )?;

    let overlaps: Vec<Value> = pairs
        .into_iter()
        .map(|p| {
            let name_a = scene
                .nodes
                .get(&p.node_a)
                .map(|n| n.name.as_str())
                .unwrap_or("");
            let name_b = scene
                .nodes
                .get(&p.node_b)
                .map(|n| n.name.as_str())
                .unwrap_or("");
            json!({
                "node_a": p.node_a.0,
                "name_a": name_a,
                "node_b": p.node_b.0,
                "name_b": name_b,
                "penetration": p.penetration.to_array(),
                "volume": p.volume,
                "overlap_bounds": {
                    "min": p.overlap_min.to_array(),
                    "max": p.overlap_max.to_array()
                }
            })
        })
        .collect();

    Ok(json!({
        "ok": true,
        "overlap_count": overlaps.len(),
        "overlaps": overlaps
    }))
}
