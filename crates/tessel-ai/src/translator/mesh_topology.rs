use serde_json::{json, Value};
use tessel_core::{
    compute_linear_array_transforms, compute_radial_array_transforms,
    compute_relative_instance_transforms, parse_facing_direction, safe_quat_normalize,
    select_faces_by_filter, select_vertices_by_filter, Command, DisplaceDirection,
    DisplaceNoiseKind, DisplaceNoiseParams, FaceId, HistoryStack, LinearArrayParams, LoopCutParams,
    LoopCutTarget, MeshModifier, MeshSpatialFilter, NodeId, ProportionalFalloff, RadialArrayParams,
    SceneState, Transform, MAX_ARRAY_COUNT, MAX_LOOP_CUTS,
};

use super::helpers::{
    parse_opt_bool_default, parse_opt_f32_finite, parse_opt_usize, parse_opt_vec3,
    MAX_VERTEX_EDIT_BATCH,
};
use crate::error::AiError;

fn resolve_target_lowpoly_node(args: &Value, scene: &SceneState) -> Result<NodeId, AiError> {
    match args.get("node_id") {
        None | Some(Value::Null) => scene
            .active_lowpoly_node()
            .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into())),
        Some(v) => Ok(NodeId(v.as_u64().ok_or_else(|| {
            AiError::InvalidArguments("'node_id' must be a non-negative integer".into())
        })?)),
    }
}

fn parse_axis_u8(args: &Value, key: &str, default: u8) -> Result<u8, AiError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::String(s)) => match super::helpers::normalize_strict_enum_str(s, key)?.as_str()
        {
            "x" => Ok(0),
            "y" => Ok(1),
            "z" => Ok(2),
            other => Err(AiError::InvalidArguments(format!(
                "invalid '{key}' value '{other}'; expected 'x', 'y', or 'z'"
            ))),
        },
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{key}' must be 'x', 'y', or 'z'"
        ))),
    }
}

/// Parses optional spatial filter fields (`normal_dir`, `facing`, `y_range`) shared across
/// mesh selection and face/vertex editing tools (`D1d`).
pub(super) fn parse_mesh_spatial_filter(
    args: &Value,
) -> Result<Option<MeshSpatialFilter>, AiError> {
    let has_normal_dir = args.get("normal_dir").is_some_and(|v| !v.is_null());
    let has_facing = args.get("facing").is_some_and(|v| !v.is_null());
    let has_y_range = args.get("y_range").is_some_and(|v| !v.is_null());

    if !has_normal_dir && !has_facing && !has_y_range {
        return Ok(None);
    }
    if has_normal_dir && has_facing {
        return Err(AiError::InvalidArguments(
            "specify at most one of 'normal_dir' or 'facing'".into(),
        ));
    }

    let normal_dir = if has_normal_dir {
        let dir = parse_opt_vec3(args, "normal_dir")?
            .ok_or_else(|| AiError::InvalidArguments("'normal_dir' must be [nx, ny, nz]".into()))?;
        if dir.length_squared() <= 1e-8 {
            return Err(AiError::InvalidArguments(
                "'normal_dir' must be a non-zero vector".into(),
            ));
        }
        Some(dir.normalize())
    } else if has_facing {
        let raw = args
            .get("facing")
            .and_then(Value::as_str)
            .ok_or_else(|| AiError::InvalidArguments("'facing' must be a string".into()))?;
        let dir = parse_facing_direction(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "invalid 'facing' value '{raw}'; expected +x|-x|+y|-y|+z|-z|top|bottom|front|back|left|right"
            ))
        })?;
        Some(dir)
    } else {
        None
    };

    let y_range = if has_y_range {
        let arr = args
            .get("y_range")
            .and_then(Value::as_array)
            .ok_or_else(|| AiError::InvalidArguments("'y_range' must be [y_min, y_max]".into()))?;
        if arr.len() != 2 {
            return Err(AiError::InvalidArguments(
                "'y_range' must contain exactly 2 finite numbers [y_min, y_max]".into(),
            ));
        }
        let ymin = arr[0]
            .as_f64()
            .ok_or_else(|| AiError::InvalidArguments("'y_range[0]' must be a number".into()))?
            as f32;
        let ymax = arr[1]
            .as_f64()
            .ok_or_else(|| AiError::InvalidArguments("'y_range[1]' must be a number".into()))?
            as f32;
        if !ymin.is_finite() || !ymax.is_finite() || ymin > ymax {
            return Err(AiError::InvalidArguments(
                "'y_range' must be finite numbers with y_min <= y_max".into(),
            ));
        }
        Some([ymin, ymax])
    } else {
        None
    };

    let filter = MeshSpatialFilter {
        normal_dir,
        y_range,
        ..MeshSpatialFilter::default()
    };
    filter
        .validate()
        .map_err(|_| AiError::InvalidArguments("invalid spatial filter parameters".into()))?;
    Ok(Some(filter))
}

fn spatial_filter_miss_error(
    scene: &SceneState,
    node_id: NodeId,
    mesh: &tessel_core::PolyMesh,
    filter: &MeshSpatialFilter,
    element_label: &str,
) -> AiError {
    let (lmin, lmax) = mesh.bounds();
    let local_x = [lmin.x, lmax.x];
    let local_y = [lmin.y, lmax.y];
    let local_z = [lmin.z, lmax.z];
    let world_bounds = scene.node_world_bounds(node_id);
    let mut details = json!({
        "node_id": node_id.0,
        "coordinate_space": "local",
        "actual_local_x_range": local_x,
        "actual_local_y_range": local_y,
        "actual_local_z_range": local_z,
    });
    let world_msg = if let Some((wmin, wmax)) = world_bounds {
        let wx = [wmin.x, wmax.x];
        let wy = [wmin.y, wmax.y];
        let wz = [wmin.z, wmax.z];
        details["actual_world_x_range"] = json!(wx);
        details["actual_world_y_range"] = json!(wy);
        details["actual_world_z_range"] = json!(wz);
        format!(
            "; actual_world_x_range=[{:.4}, {:.4}], actual_world_y_range=[{:.4}, {:.4}], actual_world_z_range=[{:.4}, {:.4}]",
            wx[0], wx[1], wy[0], wy[1], wz[0], wz[1]
        )
    } else {
        String::new()
    };
    let req_msg = if let Some([ry0, ry1]) = filter.y_range {
        details["requested_y_range"] = json!([ry0, ry1]);
        format!(" (requested local y_range=[{ry0:.4}, {ry1:.4}])")
    } else {
        String::new()
    };
    crate::translator::sanitize_f32_json_value(&mut details);
    AiError::InvalidArgumentsWithDetails {
        message: format!(
            "spatial filter matched 0 {element_label} on node {}{req_msg}; filters use mesh-local space: actual_local_x_range=[{:.4}, {:.4}], actual_local_y_range=[{:.4}, {:.4}], actual_local_z_range=[{:.4}, {:.4}]{world_msg}",
            node_id.0,
            local_x[0], local_x[1], local_y[0], local_y[1], local_z[0], local_z[1]
        ),
        details,
    }
}

/// Resolves face targets from either explicit `face_id` OR spatial filter (`D1d`).
pub(super) fn resolve_single_or_filtered_faces(
    args: &Value,
    scene: &SceneState,
    node_id: NodeId,
) -> Result<Vec<FaceId>, AiError> {
    let explicit = match args.get("face_id") {
        None | Some(Value::Null) => None,
        Some(v) => Some(FaceId(v.as_u64().ok_or_else(|| {
            AiError::InvalidArguments("'face_id' must be a non-negative integer".into())
        })? as usize)),
    };
    let filter = parse_mesh_spatial_filter(args)?;
    if let Some(fid) = explicit {
        if filter.is_some() {
            return Err(AiError::InvalidArguments(
                "specify either 'face_id' or a spatial filter ('normal_dir'/'facing'/'y_range'), not both"
                    .into(),
            ));
        }
        return Ok(vec![fid]);
    }
    let Some(flt) = filter else {
        return Err(AiError::InvalidArguments(
            "missing 'face_id' or spatial filter ('normal_dir', 'facing', 'y_range')".into(),
        ));
    };
    let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
        AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
    })?;
    let matched = select_faces_by_filter(mesh, &flt)?;
    if matched.is_empty() {
        return Err(spatial_filter_miss_error(
            scene, node_id, mesh, &flt, "faces",
        ));
    }
    Ok(matched)
}

/// Resolves face list targets from explicit `face_ids` OR spatial filter (`D1d`).
pub(super) fn resolve_multi_or_filtered_faces(
    args: &Value,
    scene: &SceneState,
    node_id: NodeId,
    allow_all_when_empty: bool,
) -> Result<Option<Vec<FaceId>>, AiError> {
    let explicit = match args.get("face_ids") {
        None | Some(Value::Null) => None,
        Some(Value::Array(arr)) => {
            if arr.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'face_ids' must not be empty".into(),
                ));
            }
            let mut out = Vec::with_capacity(arr.len());
            for v in arr {
                let idx = v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'face_ids' must be integers".into())
                })? as usize;
                out.push(FaceId(idx));
            }
            Some(out)
        }
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'face_ids' must be an array of integers".into(),
            ));
        }
    };
    let filter = parse_mesh_spatial_filter(args)?;
    if let Some(ids) = explicit {
        if filter.is_some() {
            return Err(AiError::InvalidArguments(
                "specify either 'face_ids' or a spatial filter, not both".into(),
            ));
        }
        return Ok(Some(ids));
    }
    if let Some(flt) = filter {
        let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
            AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
        })?;
        let matched = select_faces_by_filter(mesh, &flt)?;
        if matched.is_empty() {
            return Err(spatial_filter_miss_error(
                scene, node_id, mesh, &flt, "faces",
            ));
        }
        return Ok(Some(matched));
    }
    if allow_all_when_empty {
        Ok(None)
    } else {
        Err(AiError::InvalidArguments(
            "missing 'face_ids' or spatial filter ('normal_dir', 'facing', 'y_range')".into(),
        ))
    }
}

fn transform_to_mat4(t: &Transform) -> glam::Mat4 {
    glam::Mat4::from_scale_rotation_translation(
        t.scale,
        safe_quat_normalize(t.rotation),
        t.translation,
    )
}

pub(super) fn execute_array_linear(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_target_lowpoly_node(args, scene)?;
    if !scene.lowpoly_meshes.contains_key(&node_id) {
        return Err(AiError::InvalidArguments(format!(
            "low-poly mesh not found for node_id {}",
            node_id.0
        )));
    }
    let count = args
        .get("count")
        .and_then(Value::as_u64)
        .ok_or_else(|| AiError::InvalidArguments("missing integer 'count'".into()))?
        as usize;
    if !(2..=MAX_ARRAY_COUNT).contains(&count) {
        return Err(AiError::InvalidArguments(format!(
            "'count' must be in 2..={MAX_ARRAY_COUNT}"
        )));
    }
    let offset = parse_opt_vec3(args, "offset")?
        .ok_or_else(|| AiError::InvalidArguments("missing 'offset' [dx, dy, dz]".into()))?;
    let rotation_step_deg = parse_opt_vec3(args, "rotation_step_deg")?.unwrap_or(glam::Vec3::ZERO);
    let scale_step = parse_opt_vec3(args, "scale_step")?.unwrap_or(glam::Vec3::ONE);
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("instances");
    if !matches!(mode, "instances" | "nodes" | "merge") {
        return Err(AiError::InvalidArguments(format!(
            "unsupported 'mode' '{mode}'; expected 'instances', 'nodes', or 'merge'"
        )));
    }

    let params = LinearArrayParams {
        count,
        offset,
        rotation_step_deg,
        scale_step,
    };
    params
        .validate()
        .map_err(|_| AiError::InvalidArguments("invalid linear array parameters".into()))?;

    let base_node = scene
        .nodes
        .get(&node_id)
        .ok_or_else(|| AiError::InvalidArguments(format!("node {} not found", node_id.0)))?
        .clone();

    match mode {
        "merge" => {
            history.execute(scene, Command::ArrayLinearMesh { node_id, params })?;
            let (verts, faces) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or((0, 0), |m| (m.vertices.len(), m.faces.len()));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "mode": "merge",
                "count": count,
                "vertices": verts,
                "faces": faces
            }))
        }
        "instances" => {
            let transforms = compute_linear_array_transforms(&base_node.transform, &params)?;
            let base_mat = transform_to_mat4(&transforms[0]);
            let rel_instances = compute_relative_instance_transforms(base_mat, &transforms[1..])?;
            let instance_count = rel_instances.len();
            history.execute(
                scene,
                Command::SetMeshInstances {
                    node_id,
                    transforms: rel_instances,
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "mode": "instances",
                "count": count,
                "extra_instances": instance_count
            }))
        }
        "nodes" => {
            let transforms = compute_linear_array_transforms(&base_node.transform, &params)?;
            let start_id = scene.next_node_id();
            let mut cmds = Vec::with_capacity((count - 1) * 2);
            let mut created_ids = Vec::with_capacity(count - 1);
            for (idx, tr) in transforms.into_iter().enumerate().skip(1) {
                let predicted = NodeId(start_id + (idx as u64 - 1));
                let copy_name = format!("{}_{idx}", base_node.name);
                cmds.push(Command::DuplicateNode {
                    node_id,
                    name: Some(copy_name),
                });
                cmds.push(Command::SetNodeTransform {
                    node_id: predicted,
                    transform: tr,
                });
                created_ids.push(predicted.0);
            }
            history.execute(scene, Command::Transaction(cmds))?;
            let mut all_ids = Vec::with_capacity(count);
            all_ids.push(node_id.0);
            all_ids.extend_from_slice(&created_ids);
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "mode": "nodes",
                "count": count,
                "created_node_ids": created_ids,
                "node_ids": all_ids
            }))
        }
        _ => Err(AiError::InvalidArguments("unsupported 'mode'".into())),
    }
}

pub(super) fn execute_array_radial(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_target_lowpoly_node(args, scene)?;
    if !scene.lowpoly_meshes.contains_key(&node_id) {
        return Err(AiError::InvalidArguments(format!(
            "low-poly mesh not found for node_id {}",
            node_id.0
        )));
    }
    let count = args
        .get("count")
        .and_then(Value::as_u64)
        .ok_or_else(|| AiError::InvalidArguments("missing integer 'count'".into()))?
        as usize;
    if !(2..=MAX_ARRAY_COUNT).contains(&count) {
        return Err(AiError::InvalidArguments(format!(
            "'count' must be in 2..={MAX_ARRAY_COUNT}"
        )));
    }
    let radius = args
        .get("radius")
        .and_then(Value::as_f64)
        .ok_or_else(|| AiError::InvalidArguments("missing number 'radius'".into()))?
        as f32;
    if !radius.is_finite() || radius < 0.0 {
        return Err(AiError::InvalidArguments(
            "'radius' must be finite and >= 0.0".into(),
        ));
    }
    let center = parse_opt_vec3(args, "center")?.unwrap_or(glam::Vec3::ZERO);
    let start_angle_deg = parse_opt_f32_finite(args, "start_angle_deg", 0.0)?;
    let angle_deg = parse_opt_f32_finite(args, "angle_deg", 360.0)?;
    let axis = parse_axis_u8(args, "axis", 1)?;
    let align_to_arc = parse_opt_bool_default(args, "align_to_arc", true)?;
    let include_end = parse_opt_bool_default(args, "include_end", false)?;
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("instances");
    if !matches!(mode, "instances" | "nodes" | "merge") {
        return Err(AiError::InvalidArguments(format!(
            "unsupported 'mode' '{mode}'; expected 'instances', 'nodes', or 'merge'"
        )));
    }

    let params = RadialArrayParams {
        count,
        radius,
        center,
        start_angle_deg,
        angle_deg,
        axis,
        align_to_arc,
        include_end,
    };
    params
        .validate()
        .map_err(|_| AiError::InvalidArguments("invalid radial array parameters".into()))?;

    let base_node = scene
        .nodes
        .get(&node_id)
        .ok_or_else(|| AiError::InvalidArguments(format!("node {} not found", node_id.0)))?
        .clone();

    match mode {
        "merge" => {
            history.execute(scene, Command::ArrayRadialMesh { node_id, params })?;
            let (verts, faces) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or((0, 0), |m| (m.vertices.len(), m.faces.len()));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "mode": "merge",
                "count": count,
                "vertices": verts,
                "faces": faces
            }))
        }
        "instances" => {
            let transforms = compute_radial_array_transforms(&base_node.transform, &params)?;
            let base_tr = transforms[0];
            let base_mat = transform_to_mat4(&base_tr);
            let rel_instances = compute_relative_instance_transforms(base_mat, &transforms[1..])?;
            let instance_count = rel_instances.len();
            history.execute(
                scene,
                Command::Transaction(vec![
                    Command::SetNodeTransform {
                        node_id,
                        transform: base_tr,
                    },
                    Command::SetMeshInstances {
                        node_id,
                        transforms: rel_instances,
                    },
                ]),
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "mode": "instances",
                "count": count,
                "extra_instances": instance_count
            }))
        }
        "nodes" => {
            let transforms = compute_radial_array_transforms(&base_node.transform, &params)?;
            let start_id = scene.next_node_id();
            let mut cmds = Vec::with_capacity(1 + (count - 1) * 2);
            cmds.push(Command::SetNodeTransform {
                node_id,
                transform: transforms[0],
            });
            let mut created_ids = Vec::with_capacity(count - 1);
            for (idx, tr) in transforms.into_iter().enumerate().skip(1) {
                let predicted = NodeId(start_id + (idx as u64 - 1));
                let copy_name = format!("{}_{idx}", base_node.name);
                cmds.push(Command::DuplicateNode {
                    node_id,
                    name: Some(copy_name),
                });
                cmds.push(Command::SetNodeTransform {
                    node_id: predicted,
                    transform: tr,
                });
                created_ids.push(predicted.0);
            }
            history.execute(scene, Command::Transaction(cmds))?;
            let mut all_ids = Vec::with_capacity(count);
            all_ids.push(node_id.0);
            all_ids.extend_from_slice(&created_ids);
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "mode": "nodes",
                "count": count,
                "created_node_ids": created_ids,
                "node_ids": all_ids
            }))
        }
        _ => Err(AiError::InvalidArguments("unsupported 'mode'".into())),
    }
}

pub(super) fn execute_loop_cut(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_target_lowpoly_node(args, scene)?;
    let cuts = parse_opt_usize(args, "cuts", 1)?;
    if !(1..=MAX_LOOP_CUTS).contains(&cuts) {
        return Err(AiError::InvalidArguments(format!(
            "'cuts' must be in 1..={MAX_LOOP_CUTS}"
        )));
    }
    let factor = parse_opt_f32_finite(args, "factor", 0.5)?;
    if !(0.05..=0.95).contains(&factor) {
        return Err(AiError::InvalidArguments(
            "'factor' must be in 0.05..=0.95".into(),
        ));
    }

    let has_edge = args.get("edge").is_some_and(|v| !v.is_null());
    let has_face = args.get("face_id").is_some_and(|v| !v.is_null());
    let has_axis = args.get("axis").is_some_and(|v| !v.is_null());
    let selector_count = usize::from(has_edge) + usize::from(has_face) + usize::from(has_axis);
    if selector_count > 1 {
        return Err(AiError::InvalidArguments(
            "specify at most one of 'edge', 'face_id', or 'axis'".into(),
        ));
    }

    let target = if has_edge {
        let arr = args
            .get("edge")
            .and_then(Value::as_array)
            .ok_or_else(|| AiError::InvalidArguments("'edge' must be [v0, v1]".into()))?;
        if arr.len() != 2 {
            return Err(AiError::InvalidArguments(
                "'edge' must contain exactly 2 vertex indices".into(),
            ));
        }
        let v0 = arr[0]
            .as_u64()
            .ok_or_else(|| AiError::InvalidArguments("'edge[0]' must be an integer".into()))?
            as usize;
        let v1 = arr[1]
            .as_u64()
            .ok_or_else(|| AiError::InvalidArguments("'edge[1]' must be an integer".into()))?
            as usize;
        LoopCutTarget::Edge(v0, v1)
    } else if has_face {
        let fid = args
            .get("face_id")
            .and_then(Value::as_u64)
            .ok_or_else(|| AiError::InvalidArguments("'face_id' must be an integer".into()))?
            as usize;
        let edge_index = parse_opt_usize(args, "edge_index", 0)?;
        if edge_index >= 4 {
            return Err(AiError::InvalidArguments(
                "'edge_index' must be in 0..=3".into(),
            ));
        }
        LoopCutTarget::FaceEdge {
            face_id: FaceId(fid),
            edge_index,
        }
    } else {
        let axis = parse_axis_u8(args, "axis", 1)?;
        let position = match args.get("position") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let p = v.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'position' must be a finite number".into())
                })? as f32;
                if !p.is_finite() {
                    return Err(AiError::InvalidArguments(
                        "'position' must be finite".into(),
                    ));
                }
                Some(p)
            }
        };
        LoopCutTarget::Axis { axis, position }
    };

    let params = LoopCutParams {
        target,
        cuts,
        factor,
    };
    let mesh_before = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
        AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
    })?;
    let preview = tessel_core::loop_cut_mesh(mesh_before, &params).map_err(|_| {
        AiError::InvalidArguments(
            "failed to find a valid quad edge ring for loop cut on target mesh".into(),
        )
    })?;
    let cut_edges = preview.cut_edges;
    let split_faces = preview.split_faces;
    let added_vertices = preview.added_vertices;
    let closed_loop = preview.closed_loop;

    history.execute(scene, Command::LoopCutMesh { node_id, params })?;
    let (verts, faces) = scene
        .lowpoly_meshes
        .get(&node_id)
        .map_or((0, 0), |m| (m.vertices.len(), m.faces.len()));
    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "cuts": cuts,
        "factor": factor,
        "cut_edges": cut_edges,
        "split_faces": split_faces,
        "added_vertices": added_vertices,
        "closed_loop": closed_loop,
        "vertices": verts,
        "faces": faces
    }))
}

pub(super) fn execute_displace_noise(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_target_lowpoly_node(args, scene)?;
    let strength = parse_opt_f32_finite(args, "strength", 0.15)?;
    if !(-10.0..=10.0).contains(&strength) {
        return Err(AiError::InvalidArguments(
            "'strength' must be in -10.0..=10.0".into(),
        ));
    }
    let scale = parse_opt_f32_finite(args, "scale", 2.0)?;
    if !(0.01..=100.0).contains(&scale) {
        return Err(AiError::InvalidArguments(
            "'scale' must be in 0.01..=100.0".into(),
        ));
    }
    let octaves = parse_opt_usize(args, "octaves", 3)? as u32;
    if !(1..=6).contains(&octaves) {
        return Err(AiError::InvalidArguments(
            "'octaves' must be in 1..=6".into(),
        ));
    }
    let persistence = parse_opt_f32_finite(args, "persistence", 0.5)?;
    if !(0.1..=1.0).contains(&persistence) {
        return Err(AiError::InvalidArguments(
            "'persistence' must be in 0.1..=1.0".into(),
        ));
    }
    let lacunarity = parse_opt_f32_finite(args, "lacunarity", 2.0)?;
    if !(1.1..=4.0).contains(&lacunarity) {
        return Err(AiError::InvalidArguments(
            "'lacunarity' must be in 1.1..=4.0".into(),
        ));
    }
    let seed = match args.get("seed") {
        None | Some(Value::Null) => 0u32,
        Some(v) => v.as_u64().ok_or_else(|| {
            AiError::InvalidArguments("'seed' must be a non-negative integer".into())
        })? as u32,
    };
    let noise_type = match args.get("noise_type") {
        None | Some(Value::Null) => DisplaceNoiseKind::Perlin,
        Some(Value::String(s)) => DisplaceNoiseKind::parse(s).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unsupported 'noise_type' '{s}'; expected 'perlin' or 'simplex'"
            ))
        })?,
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'noise_type' must be 'perlin' or 'simplex'".into(),
            ));
        }
    };
    let direction = match args.get("direction") {
        None | Some(Value::Null) => DisplaceDirection::Normal,
        Some(Value::String(s)) => DisplaceDirection::parse(s).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unsupported 'direction' '{s}'; expected normal|xyz|x|y|z"
            ))
        })?,
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'direction' must be normal|xyz|x|y|z".into(),
            ));
        }
    };

    let explicit_verts = match args.get("vertex_ids") {
        None | Some(Value::Null) => None,
        Some(Value::Array(arr)) => {
            if arr.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'vertex_ids' must not be empty".into(),
                ));
            }
            let mut ids = Vec::with_capacity(arr.len());
            for v in arr {
                ids.push(v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'vertex_ids' must be integers".into())
                })? as usize);
            }
            Some(ids)
        }
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'vertex_ids' must be an array of integers".into(),
            ));
        }
    };
    let filter = parse_mesh_spatial_filter(args)?;
    if explicit_verts.is_some() && filter.is_some() {
        return Err(AiError::InvalidArguments(
            "specify either 'vertex_ids' or a spatial filter, not both".into(),
        ));
    }
    let vertex_ids = if let Some(ids) = explicit_verts {
        Some(ids)
    } else if let Some(flt) = filter {
        let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
            AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
        })?;
        let matched = select_vertices_by_filter(mesh, &flt)?;
        if matched.is_empty() {
            return Err(spatial_filter_miss_error(
                scene, node_id, mesh, &flt, "vertices",
            ));
        }
        Some(matched)
    } else {
        None
    };

    let affected_count = vertex_ids.as_ref().map_or_else(
        || {
            scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.vertices.len())
        },
        Vec::len,
    );

    let params = DisplaceNoiseParams {
        strength,
        scale,
        octaves,
        persistence,
        lacunarity,
        seed,
        noise_type,
        direction,
        vertex_ids,
    };
    history.execute(scene, Command::DisplaceMeshNoise { node_id, params })?;
    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "noise_type": noise_type.as_str(),
        "direction": direction.as_str(),
        "strength": strength,
        "scale": scale,
        "octaves": octaves,
        "seed": seed,
        "affected_vertices": affected_count
    }))
}

pub(super) fn execute_set_shading(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_target_lowpoly_node(args, scene)?;
    let existing = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
        AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
    })?;

    let smooth_arg = match args.get("smooth") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'smooth' must be a boolean".into(),
            ));
        }
    };
    let angle_key_present = args.get("auto_smooth_angle_deg").is_some();
    let angle_arg: Option<Option<f32>> = match args.get("auto_smooth_angle_deg") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => {
            let deg = v.as_f64().ok_or_else(|| {
                AiError::InvalidArguments(
                    "'auto_smooth_angle_deg' must be a number in 0.0..=180.0 or null".into(),
                )
            })? as f32;
            if !deg.is_finite() || !(0.0..=180.0).contains(&deg) {
                return Err(AiError::InvalidArguments(
                    "'auto_smooth_angle_deg' must be finite and in 0.0..=180.0".into(),
                ));
            }
            Some(Some(deg))
        }
    };

    if smooth_arg.is_none() && !angle_key_present {
        return Err(AiError::InvalidArguments(
            "missing 'smooth' or 'auto_smooth_angle_deg'".into(),
        ));
    }

    let smooth = match (smooth_arg, angle_arg) {
        (Some(b), _) => b,
        (None, Some(Some(_))) => true,
        (None, _) => existing.smooth_shading,
    };
    let auto_smooth_angle_deg = if !smooth {
        None
    } else if let Some(explicit) = angle_arg {
        explicit
    } else {
        existing.auto_smooth_angle_deg
    };

    history.execute(
        scene,
        Command::SetMeshSmoothShading {
            node_id,
            smooth,
            auto_smooth_angle_deg,
        },
    )?;
    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "smooth": smooth,
        "auto_smooth_angle_deg": auto_smooth_angle_deg
    }))
}

fn modifier_entry_json(index: usize, m: &MeshModifier) -> Value {
    match *m {
        MeshModifier::Mirror { axis, enabled } => json!({
            "index": index,
            "kind": "mirror",
            "axis": axis,
            "enabled": enabled
        }),
        MeshModifier::Bevel { width, enabled } => json!({
            "index": index,
            "kind": "bevel",
            "width": width,
            "enabled": enabled
        }),
        MeshModifier::Solidify { thickness, enabled } => json!({
            "index": index,
            "kind": "solidify",
            "thickness": thickness,
            "enabled": enabled
        }),
        MeshModifier::Decimate { ratio, enabled } => json!({
            "index": index,
            "kind": "decimate",
            "ratio": ratio,
            "enabled": enabled
        }),
    }
}

pub(super) fn execute_list_modifiers(args: &Value, scene: &SceneState) -> Result<Value, AiError> {
    let node_id = resolve_target_lowpoly_node(args, scene)?;
    let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
        AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
    })?;
    let modifiers: Vec<Value> = mesh
        .modifiers
        .iter()
        .enumerate()
        .map(|(i, m)| modifier_entry_json(i, m))
        .collect();
    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "modifier_count": modifiers.len(),
        "modifiers": modifiers
    }))
}

pub(super) fn execute_remove_modifier(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_target_lowpoly_node(args, scene)?;
    let index = args
        .get("index")
        .and_then(Value::as_u64)
        .ok_or_else(|| AiError::InvalidArguments("missing integer 'index'".into()))?
        as usize;
    let current_len = scene
        .lowpoly_meshes
        .get(&node_id)
        .ok_or_else(|| {
            AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
        })?
        .modifiers
        .len();
    if index >= current_len {
        return Err(AiError::InvalidArguments(format!(
            "modifier index {index} out of range (modifier_count={current_len})"
        )));
    }
    history.execute(scene, Command::RemoveMeshModifier { node_id, index })?;
    let remaining = scene
        .lowpoly_meshes
        .get(&node_id)
        .map_or(0, |m| m.modifiers.len());
    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "removed_index": index,
        "modifier_count": remaining
    }))
}

pub(super) fn execute_apply_modifiers(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_target_lowpoly_node(args, scene)?;
    let applied_count = scene
        .lowpoly_meshes
        .get(&node_id)
        .ok_or_else(|| {
            AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
        })?
        .modifiers
        .len();
    history.execute(scene, Command::ApplyMeshModifiers { node_id })?;
    let (verts, faces, tris) = scene.lowpoly_meshes.get(&node_id).map_or((0, 0, 0), |m| {
        (m.vertices.len(), m.faces.len(), m.triangle_count())
    });
    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "applied_count": applied_count,
        "vertices": verts,
        "faces": faces,
        "triangles": tris
    }))
}

pub(super) fn execute_move_vertices(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_target_lowpoly_node(args, scene)?;
    let explicit_ids = match args.get("vertex_ids") {
        None | Some(Value::Null) => None,
        Some(Value::Array(arr)) => {
            if arr.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'vertex_ids' must not be empty".into(),
                ));
            }
            if arr.len() > MAX_VERTEX_EDIT_BATCH {
                return Err(AiError::InvalidArguments(format!(
                    "'vertex_ids' exceeds maximum of {MAX_VERTEX_EDIT_BATCH}"
                )));
            }
            let mut ids = Vec::with_capacity(arr.len());
            for id in arr {
                ids.push(id.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'vertex_ids' must be integers".into())
                })? as usize);
            }
            Some(ids)
        }
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'vertex_ids' must be an array of integers".into(),
            ));
        }
    };
    let filter = parse_mesh_spatial_filter(args)?;
    if explicit_ids.is_some() && filter.is_some() {
        return Err(AiError::InvalidArguments(
            "specify either 'vertex_ids' or a spatial filter, not both".into(),
        ));
    }
    let vertex_ids = if let Some(ids) = explicit_ids {
        ids
    } else if let Some(flt) = filter {
        let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
            AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
        })?;
        let matched = select_vertices_by_filter(mesh, &flt)?;
        if matched.is_empty() {
            return Err(spatial_filter_miss_error(
                scene, node_id, mesh, &flt, "vertices",
            ));
        }
        matched
    } else {
        return Err(AiError::InvalidArguments(
            "missing 'vertex_ids' or spatial filter ('normal_dir', 'facing', 'y_range')".into(),
        ));
    };

    let delta = parse_opt_vec3(args, "delta")?
        .ok_or_else(|| AiError::InvalidArguments("missing 'delta'".into()))?;
    let falloff_radius = match args.get("falloff_radius") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let r = v.as_f64().ok_or_else(|| {
                AiError::InvalidArguments("'falloff_radius' must be a positive number".into())
            })? as f32;
            if !r.is_finite() || r <= 0.0 {
                return Err(AiError::InvalidArguments(
                    "'falloff_radius' must be finite and > 0".into(),
                ));
            }
            Some(r)
        }
    };
    let falloff_type = match args.get("falloff_type") {
        None | Some(Value::Null) => ProportionalFalloff::Smooth,
        Some(Value::String(s)) => ProportionalFalloff::parse(s).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unsupported 'falloff_type' '{s}'; expected 'smooth', 'linear', or 'sharp'"
            ))
        })?,
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'falloff_type' must be 'smooth', 'linear', or 'sharp'".into(),
            ));
        }
    };

    let mirror_x = parse_opt_bool_default(args, "mirror_x", false)?;

    let (affected_vertices, effective_vertex_ids) = {
        let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
            AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
        })?;
        let (_, cnt, eff) = tessel_core::move_mesh_vertices_symmetric(
            mesh,
            &vertex_ids,
            delta,
            falloff_radius,
            falloff_type,
            mirror_x,
        )?;
        (cnt, eff)
    };

    history.execute(
        scene,
        Command::MoveMeshVertices {
            node_id,
            vertex_ids: vertex_ids.clone(),
            delta,
            falloff_radius,
            falloff_type,
            mirror_x,
        },
    )?;
    let mut resp = json!({
        "ok": true,
        "node_id": node_id.0,
        "vertex_ids": effective_vertex_ids,
        "affected_vertices": affected_vertices,
        "mirror_x": mirror_x
    });
    if let Some(r) = falloff_radius {
        resp["falloff_radius"] = json!(r);
        resp["falloff_type"] = json!(falloff_type.as_str());
    }
    Ok(resp)
}
