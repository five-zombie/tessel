use serde_json::{json, Value};
use tessel_core::{
    audit_mesh_uvs, evaluate_bridge_remesh_guard, evaluate_bridge_voxel_warnings,
    expand_faces_mirror_x, validate_mesh_topology, AlphaMode, AutoUnwrapParams, BillboardParams,
    BillboardStyle, BillboardTexturePreset, Command, CsgOperation, HistoryStack, MeshBridgeMode,
    MeshBridgeParams, NodeId, PaletteIndex, PolyGuardReport, PrimitiveAnchor, SceneState,
    Transform, ABSOLUTE_POLYGUARD_MAX_TRIANGLES, DEFAULT_AUTO_UNWRAP_ANGLE_DEG,
    DEFAULT_AUTO_UNWRAP_MARGIN, DEFAULT_BILLBOARD_TEX_SIZE, MAX_AUTO_UNWRAP_ANGLE_DEG,
    MAX_AUTO_UNWRAP_MARGIN, MAX_BILLBOARD_TEX_SIZE, MAX_BRIDGE_REMESH_RESOLUTION,
    MAX_BRIDGE_SEGMENTS, MAX_BRIDGE_SMOOTH_ITERATIONS, MIN_AUTO_UNWRAP_ANGLE_DEG,
    MIN_BILLBOARD_TEX_SIZE, MIN_BRIDGE_REMESH_RESOLUTION,
};

use super::helpers::{
    parse_opt_bool_default, parse_opt_bool_opt, parse_opt_f32_finite, parse_opt_palette_index,
    parse_opt_str, parse_opt_u32, parse_opt_usize, parse_opt_vec3, resolve_optional_single_node_id,
    resolve_single_node_id,
};
use crate::error::AiError;

/// Parses an optional `max_triangles` Polycount Guard ceiling in `1..=ABSOLUTE_POLYGUARD_MAX_TRIANGLES` (`D2c`).
pub(super) fn parse_opt_max_triangles(args: &Value) -> Result<Option<usize>, AiError> {
    match args.get("max_triangles").filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "'max_triangles' must be an integer in 1..={ABSOLUTE_POLYGUARD_MAX_TRIANGLES}"
                ))
            })?;
            let max_u64 = ABSOLUTE_POLYGUARD_MAX_TRIANGLES as u64;
            if !(1..=max_u64).contains(&raw) {
                return Err(AiError::InvalidArguments(format!(
                    "'max_triangles' must be in 1..={ABSOLUTE_POLYGUARD_MAX_TRIANGLES}"
                )));
            }
            Ok(Some(raw as usize))
        }
    }
}

/// Tightens an optional `max_triangles` override against the owning group's `GroupTypeFile` triangle ceiling (`D2c`).
pub(super) fn effective_node_max_triangles(
    scene: &SceneState,
    node_id: NodeId,
    explicit_max: Option<usize>,
) -> Option<usize> {
    let tier_cap = scene
        .render_ref_for_node(node_id)
        .filter(|entry| entry.type_file.is_poly())
        .map(|entry| entry.type_file.max_triangles_per_mesh())
        .filter(|&cap| cap > 0);
    match (explicit_max, tier_cap) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// Formats a [`PolyGuardReport`] into a compact structured JSON summary for MCP tool responses (`D2c`).
pub(super) fn polyguard_summary_json(report: &PolyGuardReport) -> Value {
    let mut obj = json!({
        "status": if report.blocked {
            "blocked"
        } else if !report.warnings.is_empty() {
            "warn"
        } else {
            "ok"
        },
        "current_triangles": report.current_triangles,
        "estimated_triangles": report.estimated_triangles,
        "warn_threshold": report.warn_threshold,
        "hard_limit": report.hard_limit,
    });
    if let Some(work) = report.estimated_work {
        obj["estimated_work"] = json!(work);
    }
    if let Some(limit) = report.work_limit {
        obj["work_limit"] = json!(limit);
    }
    obj
}

use tessel_core::count_mesh_boundary_edges;

fn parse_opt_vertex_loop(args: &Value, field: &str) -> Result<Option<Vec<usize>>, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) => {
            if arr.len() < 3 {
                return Err(AiError::InvalidArguments(format!(
                    "'{field}' must contain at least 3 vertex indices"
                )));
            }
            let mut out = Vec::with_capacity(arr.len());
            for (i, item) in arr.iter().enumerate() {
                let vi = item.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "'{field}[{i}]' must be a non-negative integer"
                    ))
                })? as usize;
                out.push(vi);
            }
            Ok(Some(out))
        }
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{field}' must be an array of vertex indices"
        ))),
    }
}

pub(super) fn execute_boolean(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let op_str = args
        .get("operation")
        .and_then(Value::as_str)
        .ok_or_else(|| AiError::InvalidArguments("missing string 'operation'".into()))?;
    let operation = CsgOperation::parse(op_str).ok_or_else(|| {
        AiError::InvalidArguments(format!(
            "unsupported 'operation' '{op_str}'; expected 'union', 'difference', or 'intersection'"
        ))
    })?;

    let target_node_id =
        resolve_single_node_id(args, "target_node_id", "target_node_name", scene, false)?;
    let operand_node_id =
        resolve_single_node_id(args, "operand_node_id", "operand_node_name", scene, false)?;

    if target_node_id == operand_node_id {
        return Err(AiError::InvalidArguments(
            "'target_node_id' and 'operand_node_id' must be different nodes".into(),
        ));
    }
    if !scene.lowpoly_meshes.contains_key(&target_node_id) {
        return Err(AiError::InvalidArguments(format!(
            "target node {} is not a Low-Poly mesh",
            target_node_id.0
        )));
    }
    if !scene.lowpoly_meshes.contains_key(&operand_node_id) {
        return Err(AiError::InvalidArguments(format!(
            "operand node {} is not a Low-Poly mesh",
            operand_node_id.0
        )));
    }

    let output_name = parse_opt_str(args, "output_name")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let default_delete = output_name.is_none();
    let delete_operand = parse_opt_bool_opt(args, "delete_operand")?.unwrap_or(default_delete);

    history.execute(
        scene,
        Command::BooleanLowPolyMesh {
            target_node_id,
            operand_node_id,
            operation,
            delete_operand,
            output_name: output_name.clone(),
        },
    )?;

    let result_node_id = if output_name.is_some() {
        scene.selected_node.unwrap_or(target_node_id)
    } else {
        target_node_id
    };

    let (verts, faces, tris, non_manifold, boundary, slivers, is_clean) = scene
        .lowpoly_meshes
        .get(&result_node_id)
        .map(|m| {
            let rep = validate_mesh_topology(m);
            let bnd = count_mesh_boundary_edges(m);
            (
                m.vertices.len(),
                m.faces.len(),
                rep.triangle_count,
                rep.non_manifold_edges,
                bnd,
                rep.sliver_triangles,
                rep.is_clean,
            )
        })
        .unwrap_or((0, 0, 0, 0, 0, 0, false));

    Ok(json!({
        "ok": true,
        "operation": operation.as_str(),
        "node_id": result_node_id.0,
        "target_node_id": target_node_id.0,
        "operand_node_id": operand_node_id.0,
        "deleted_operand": delete_operand,
        "vertices": verts,
        "faces": faces,
        "triangles": tris,
        "non_manifold_edges": non_manifold,
        "boundary_edges": boundary,
        "sliver_triangles": slivers,
        "is_clean": is_clean,
        "is_watertight": non_manifold == 0 && boundary == 0
    }))
}

pub(super) fn execute_bridge(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let mode = match parse_opt_str(args, "mode")? {
        None => MeshBridgeMode::EdgeLoop,
        Some(raw) => MeshBridgeMode::parse(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unsupported 'mode' '{raw}'; expected 'edge_loop' or 'voxel_remesh'"
            ))
        })?,
    };

    let target_node_id =
        match resolve_optional_single_node_id(args, "target_node_id", "target_node_name", scene)? {
            Some(id) => id,
            None => match resolve_optional_single_node_id(args, "node_id", "node_name", scene)? {
                Some(id) => id,
                None => scene
                    .active_lowpoly_node()
                    .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?,
            },
        };
    let other_node_id =
        resolve_optional_single_node_id(args, "other_node_id", "other_node_name", scene)?;

    if !scene.lowpoly_meshes.contains_key(&target_node_id) {
        return Err(AiError::InvalidArguments(format!(
            "target node {} is not a Low-Poly mesh",
            target_node_id.0
        )));
    }
    if let Some(oid) = other_node_id {
        if oid == target_node_id {
            return Err(AiError::InvalidArguments(
                "'other_node_id' must differ from 'target_node_id'".into(),
            ));
        }
        if !scene.lowpoly_meshes.contains_key(&oid) {
            return Err(AiError::InvalidArguments(format!(
                "other node {} is not a Low-Poly mesh",
                oid.0
            )));
        }
    } else if mode == MeshBridgeMode::VoxelRemesh {
        return Err(AiError::InvalidArguments(
            "'voxel_remesh' mode requires 'other_node_id' or 'other_node_name'".into(),
        ));
    }

    let loop_a = parse_opt_vertex_loop(args, "loop_a")?;
    let loop_b = parse_opt_vertex_loop(args, "loop_b")?;
    let defaults = MeshBridgeParams::default();
    let segments = parse_opt_usize(args, "segments", defaults.segments)?;
    if !(1..=MAX_BRIDGE_SEGMENTS).contains(&segments) {
        return Err(AiError::InvalidArguments(format!(
            "'segments' must be in 1..={MAX_BRIDGE_SEGMENTS}"
        )));
    }
    let smoothness = parse_opt_f32_finite(args, "smoothness", defaults.smoothness)?;
    if !(0.0..=1.0).contains(&smoothness) {
        return Err(AiError::InvalidArguments(
            "'smoothness' must be in 0.0..=1.0".into(),
        ));
    }
    let resolution = parse_opt_u32(args, "resolution", defaults.resolution)?;
    if !(MIN_BRIDGE_REMESH_RESOLUTION..=MAX_BRIDGE_REMESH_RESOLUTION).contains(&resolution) {
        return Err(AiError::InvalidArguments(format!(
            "'resolution' must be in {MIN_BRIDGE_REMESH_RESOLUTION}..={MAX_BRIDGE_REMESH_RESOLUTION}"
        )));
    }
    let blend_radius = parse_opt_f32_finite(args, "blend_radius", defaults.blend_radius)?;
    if !(0.0..=5.0).contains(&blend_radius) {
        return Err(AiError::InvalidArguments(
            "'blend_radius' must be in 0.0..=5.0".into(),
        ));
    }
    let smooth_iterations = parse_opt_u32(args, "smooth_iterations", defaults.smooth_iterations)?;
    if smooth_iterations > MAX_BRIDGE_SMOOTH_ITERATIONS {
        return Err(AiError::InvalidArguments(format!(
            "'smooth_iterations' must be in 0..={MAX_BRIDGE_SMOOTH_ITERATIONS}"
        )));
    }
    let material = parse_opt_palette_index(args, None)?;
    let explicit_max = parse_opt_max_triangles(args)?;
    let max_triangles = effective_node_max_triangles(scene, target_node_id, explicit_max);

    let output_name = parse_opt_str(args, "output_name")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let default_delete = output_name.is_none() && other_node_id.is_some();
    let delete_other = parse_opt_bool_opt(args, "delete_other")?.unwrap_or(default_delete);

    let params = MeshBridgeParams {
        mode,
        loop_a,
        loop_b,
        segments,
        smoothness,
        resolution,
        blend_radius,
        smooth_iterations,
        material,
        max_triangles,
    };

    let guard_report = {
        let target_mesh = scene
            .lowpoly_meshes
            .get(&target_node_id)
            .ok_or_else(|| AiError::InvalidArguments("target mesh not found".into()))?;
        let other_mesh =
            other_node_id.and_then(|oid| scene.lowpoly_meshes.get(&oid).map(|m| m.as_ref()));
        evaluate_bridge_remesh_guard(target_mesh, other_mesh, &params, max_triangles)
            .into_result()?
    };

    let voxel_warn_inputs = if mode == MeshBridgeMode::VoxelRemesh {
        other_node_id.and_then(|oid| {
            let tm = scene.lowpoly_meshes.get(&target_node_id)?.clone();
            let om = scene.lowpoly_meshes.get(&oid)?.clone();
            let tw = scene.node_world_matrix(target_node_id);
            let ow = scene.node_world_matrix(oid);
            Some((tm, tw, om, ow))
        })
    } else {
        None
    };

    history.execute(
        scene,
        Command::BridgeLowPolyMeshes {
            target_node_id,
            other_node_id,
            params: params.clone(),
            delete_other,
            output_name: output_name.clone(),
        },
    )?;

    let result_node_id = if output_name.is_some() {
        scene.selected_node.unwrap_or(target_node_id)
    } else {
        target_node_id
    };
    let (verts, faces, tris, non_manifold, boundary, slivers, is_clean, voxel_warnings) = scene
        .lowpoly_meshes
        .get(&result_node_id)
        .map(|m| {
            let rep = validate_mesh_topology(m);
            let bnd = count_mesh_boundary_edges(m);
            let vw = match voxel_warn_inputs.as_ref() {
                Some((tm, tw, om, ow)) => {
                    evaluate_bridge_voxel_warnings(tm, *tw, om, *ow, &params, m)
                }
                None => Vec::new(),
            };
            (
                m.vertices.len(),
                m.faces.len(),
                rep.triangle_count,
                rep.non_manifold_edges,
                bnd,
                rep.sliver_triangles,
                rep.is_clean,
                vw,
            )
        })
        .unwrap_or((0, 0, 0, 0, 0, 0, false, Vec::new()));

    let mut out = json!({
        "ok": true,
        "mode": mode.as_str(),
        "node_id": result_node_id.0,
        "target_node_id": target_node_id.0,
        "other_node_id": other_node_id.map(|n| n.0),
        "deleted_other": delete_other && other_node_id.is_some(),
        "vertices": verts,
        "faces": faces,
        "triangles": tris,
        "non_manifold_edges": non_manifold,
        "boundary_edges": boundary,
        "sliver_triangles": slivers,
        "is_clean": is_clean,
        "is_watertight": non_manifold == 0 && boundary == 0,
        "polyguard": polyguard_summary_json(&guard_report)
    });
    let mut all_warnings: Vec<Value> = guard_report
        .warnings
        .iter()
        .filter_map(|w| serde_json::to_value(w).ok())
        .collect();
    for msg in voxel_warnings {
        all_warnings.push(json!({
            "code": "VOXEL_REMESH_RESOLUTION",
            "message": msg
        }));
    }
    if !all_warnings.is_empty() {
        out["warnings"] = Value::Array(all_warnings);
    }
    Ok(out)
}

pub(super) fn execute_extrude_face(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = args
        .get("node_id")
        .and_then(Value::as_u64)
        .map(NodeId)
        .or_else(|| scene.active_lowpoly_node())
        .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
    let face_ids = super::mesh_topology::resolve_single_or_filtered_faces(args, scene, node_id)?;
    let distance =
        args.get("distance")
            .and_then(Value::as_f64)
            .ok_or_else(|| AiError::InvalidArguments("missing 'distance'".into()))? as f32;
    if !distance.is_finite() {
        return Err(AiError::InvalidArguments(
            "'distance' must be finite".into(),
        ));
    }
    let mirror_x = parse_opt_bool_default(args, "mirror_x", false)?;

    let effective_face_ids = {
        let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
            AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
        })?;
        expand_faces_mirror_x(mesh, &face_ids, mirror_x)?
    };

    if !mirror_x && face_ids.len() == 1 {
        history.execute(
            scene,
            Command::ExtrudeMeshFace {
                node_id,
                face_id: face_ids[0],
                distance,
            },
        )?;
    } else {
        history.execute(
            scene,
            Command::ExtrudeMeshFaces {
                node_id,
                face_ids,
                distance,
                mirror_x,
            },
        )?;
    }
    let face_count = scene
        .lowpoly_meshes
        .get(&node_id)
        .map_or(0, |m| m.faces.len());
    let ids_out: Vec<usize> = effective_face_ids.iter().map(|f| f.0).collect();
    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "face_id": ids_out[0],
        "face_ids": ids_out,
        "extruded_count": ids_out.len(),
        "mirror_x": mirror_x,
        "total_faces": face_count
    }))
}

pub(super) fn execute_inset_face(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = args
        .get("node_id")
        .and_then(Value::as_u64)
        .map(NodeId)
        .or_else(|| scene.active_lowpoly_node())
        .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
    let face_ids = super::mesh_topology::resolve_single_or_filtered_faces(args, scene, node_id)?;
    let factor =
        args.get("factor")
            .and_then(Value::as_f64)
            .ok_or_else(|| AiError::InvalidArguments("missing 'factor'".into()))? as f32;
    if !factor.is_finite() {
        return Err(AiError::InvalidArguments("'factor' must be finite".into()));
    }
    let mirror_x = parse_opt_bool_default(args, "mirror_x", false)?;

    let effective_face_ids = {
        let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
            AiError::InvalidArguments(format!("low-poly mesh not found for node_id {}", node_id.0))
        })?;
        expand_faces_mirror_x(mesh, &face_ids, mirror_x)?
    };

    if !mirror_x && face_ids.len() == 1 {
        history.execute(
            scene,
            Command::InsetMeshFace {
                node_id,
                face_id: face_ids[0],
                factor,
            },
        )?;
    } else {
        history.execute(
            scene,
            Command::InsetMeshFaces {
                node_id,
                face_ids,
                factor,
                mirror_x,
            },
        )?;
    }
    let face_count = scene
        .lowpoly_meshes
        .get(&node_id)
        .map_or(0, |m| m.faces.len());
    let ids_out: Vec<usize> = effective_face_ids.iter().map(|f| f.0).collect();
    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "face_id": ids_out[0],
        "face_ids": ids_out,
        "inset_count": ids_out.len(),
        "mirror_x": mirror_x,
        "total_faces": face_count
    }))
}

pub(super) fn execute_create_billboard(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&tessel_core::GroupPath>,
) -> Result<Value, AiError> {
    let name = parse_opt_str(args, "name")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Billboard")
        .to_string();

    let width = parse_opt_f32_finite(args, "width", 1.0)?;
    if !(0.01..=100.0).contains(&width) {
        return Err(AiError::InvalidArguments(
            "'width' must be a finite number in 0.01..=100.0".into(),
        ));
    }
    let height = parse_opt_f32_finite(args, "height", 1.0)?;
    if !(0.01..=100.0).contains(&height) {
        return Err(AiError::InvalidArguments(
            "'height' must be a finite number in 0.01..=100.0".into(),
        ));
    }
    let style = match parse_opt_str(args, "style")? {
        None => BillboardStyle::Crossed,
        Some(raw) => BillboardStyle::parse(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unsupported 'style' '{raw}'; expected 'crossed', 'camera_cylindrical', or 'camera_spherical'"
            ))
        })?,
    };
    let planes = parse_opt_u32(args, "planes", 2)?;
    if !(2..=4).contains(&planes) {
        return Err(AiError::InvalidArguments(
            "'planes' must be an integer in 2..=4".into(),
        ));
    }
    let default_anchor = match style {
        BillboardStyle::CameraSpherical => PrimitiveAnchor::Center,
        BillboardStyle::Crossed | BillboardStyle::CameraCylindrical => PrimitiveAnchor::Bottom,
    };
    let anchor = match parse_opt_str(args, "anchor")? {
        None => default_anchor,
        Some(raw) => match super::helpers::normalize_strict_enum_str(raw, "anchor")?.as_str() {
            "bottom" => PrimitiveAnchor::Bottom,
            "center" => PrimitiveAnchor::Center,
            "top" => PrimitiveAnchor::Top,
            other => {
                return Err(AiError::InvalidArguments(format!(
                    "unsupported 'anchor' '{other}'; expected 'bottom', 'center', or 'top'"
                )))
            }
        },
    };
    let material = parse_opt_palette_index(args, Some(2))?.unwrap_or(PaletteIndex::DEFAULT_ACTIVE);
    let secondary_color = match args.get("secondary_palette_index").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments("'secondary_palette_index' must be an integer".into())
            })?;
            if !(1..=255).contains(&raw) {
                return Err(AiError::InvalidArguments(
                    "'secondary_palette_index' must be in 1..=255".into(),
                ));
            }
            let idx = PaletteIndex::new(raw as u8)
                .map_err(|_| AiError::InvalidArguments("invalid secondary_palette_index".into()))?;
            let col = scene.palette.get(idx).map(|e| e.color).ok_or_else(|| {
                AiError::InvalidArguments("secondary_palette_index not defined in palette".into())
            })?;
            Some(col)
        }
    };
    let preset = match parse_opt_str(args, "preset")? {
        None => BillboardTexturePreset::SoftPuff,
        Some(raw) => BillboardTexturePreset::parse(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unsupported 'preset' '{raw}'; expected 'soft_puff', 'foliage', 'flame', 'radial_glow', or 'solid'"
            ))
        })?,
    };
    let texture_size = parse_opt_u32(args, "texture_size", DEFAULT_BILLBOARD_TEX_SIZE)?;
    if !(MIN_BILLBOARD_TEX_SIZE..=MAX_BILLBOARD_TEX_SIZE).contains(&texture_size) {
        return Err(AiError::InvalidArguments(format!(
            "'texture_size' must be in {MIN_BILLBOARD_TEX_SIZE}..={MAX_BILLBOARD_TEX_SIZE}"
        )));
    }
    let alpha_cutoff = parse_opt_f32_finite(args, "alpha_cutoff", 0.45)?;
    if !(0.0..=1.0).contains(&alpha_cutoff) {
        return Err(AiError::InvalidArguments(
            "'alpha_cutoff' must be in 0.0..=1.0".into(),
        ));
    }
    let alpha_mode = match parse_opt_str(args, "alpha_mode")? {
        None => None,
        Some(raw) => match super::helpers::normalize_strict_enum_str(raw, "alpha_mode")?.as_str() {
            "opaque" => Some(AlphaMode::Opaque),
            "mask" => Some(AlphaMode::Mask {
                cutoff: alpha_cutoff,
            }),
            "blend" => Some(AlphaMode::Blend),
            other => {
                return Err(AiError::InvalidArguments(format!(
                    "unsupported 'alpha_mode' '{other}'; expected 'opaque', 'mask', or 'blend'"
                )))
            }
        },
    };
    let opacity = parse_opt_f32_finite(args, "opacity", 1.0)?;
    if !(0.01..=1.0).contains(&opacity) {
        return Err(AiError::InvalidArguments(
            "'opacity' must be in 0.01..=1.0".into(),
        ));
    }
    let unlit = parse_opt_bool_opt(args, "unlit")?;
    let cast_shadow = parse_opt_bool_opt(args, "cast_shadow")?;
    let seed = parse_opt_u32(args, "seed", 0)?;
    let position = parse_opt_vec3(args, "position")?.unwrap_or(glam::Vec3::ZERO);

    let params = BillboardParams {
        width,
        height,
        style,
        planes,
        anchor,
        material,
        secondary_color,
        preset,
        texture_size,
        alpha_mode,
        opacity,
        unlit,
        cast_shadow,
        seed,
    };
    let transform = Transform {
        translation: position,
        ..Transform::default()
    };

    super::guards::execute_node_creation(
        history,
        scene,
        Command::CreateBillboardMesh {
            name: name.clone(),
            params,
            transform,
        },
        target_group,
        None,
    )?;

    let node_id = scene
        .selected_node
        .ok_or_else(|| AiError::InvalidArguments("billboard node was not created".into()))?;
    let (verts, faces, billboard_mode, has_texture) = scene
        .lowpoly_meshes
        .get(&node_id)
        .map(|m| {
            (
                m.vertices.len(),
                m.faces.len(),
                m.material.billboard_mode.as_str(),
                m.texture.is_some(),
            )
        })
        .unwrap_or((0, 0, "none", false));

    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "name": name,
        "style": style.as_str(),
        "billboard_mode": billboard_mode,
        "preset": preset.as_str(),
        "width": width,
        "height": height,
        "vertices": verts,
        "faces": faces,
        "has_texture": has_texture
    }))
}

pub(super) fn execute_unwrap_auto(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = args
        .get("node_id")
        .and_then(Value::as_u64)
        .map(NodeId)
        .or_else(|| scene.active_lowpoly_node())
        .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
    if !scene.lowpoly_meshes.contains_key(&node_id) {
        return Err(AiError::InvalidArguments(format!(
            "low-poly mesh not found for node_id {}",
            node_id.0
        )));
    }

    let angle_limit_deg =
        parse_opt_f32_finite(args, "angle_limit_deg", DEFAULT_AUTO_UNWRAP_ANGLE_DEG)?;
    if !(MIN_AUTO_UNWRAP_ANGLE_DEG..=MAX_AUTO_UNWRAP_ANGLE_DEG).contains(&angle_limit_deg) {
        return Err(AiError::InvalidArguments(format!(
            "'angle_limit_deg' must be in {MIN_AUTO_UNWRAP_ANGLE_DEG}..={MAX_AUTO_UNWRAP_ANGLE_DEG}"
        )));
    }
    let island_margin = parse_opt_f32_finite(args, "island_margin", DEFAULT_AUTO_UNWRAP_MARGIN)?;
    if !(0.0..=MAX_AUTO_UNWRAP_MARGIN).contains(&island_margin) {
        return Err(AiError::InvalidArguments(format!(
            "'island_margin' must be in 0.0..={MAX_AUTO_UNWRAP_MARGIN}"
        )));
    }
    let conformal = parse_opt_bool_default(args, "conformal", true)?;
    let normalize_texel_density = parse_opt_bool_default(args, "normalize_texel_density", true)?;
    let respect_manual_seams = parse_opt_bool_default(args, "respect_manual_seams", true)?;
    let write_seams = parse_opt_bool_default(args, "write_seams", false)?;
    let margin_px = match args.get("margin_px").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => {
            let px = v.as_f64().ok_or_else(|| {
                AiError::InvalidArguments("'margin_px' must be a finite number".into())
            })? as f32;
            if !px.is_finite() || !(0.0..=128.0).contains(&px) {
                return Err(AiError::InvalidArguments(
                    "'margin_px' must be in 0.0..=128.0".into(),
                ));
            }
            Some(px)
        }
    };
    let target_texture_size = match args.get("target_texture_size").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => {
            let sz = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments("'target_texture_size' must be an integer".into())
            })?;
            if !(16..=u64::from(tessel_core::MAX_MESH_TEX_SIZE)).contains(&sz) {
                return Err(AiError::InvalidArguments(
                    "'target_texture_size' must be in 16..=4096".into(),
                ));
            }
            Some(sz as u32)
        }
    };

    let params = AutoUnwrapParams {
        angle_limit_deg,
        island_margin,
        conformal,
        normalize_texel_density,
        respect_manual_seams,
        write_seams,
        margin_px,
        target_texture_size,
    };

    history.execute(scene, Command::AutoUnwrapMesh { node_id, params })?;

    let audit = scene
        .lowpoly_meshes
        .get(&node_id)
        .map(|m| audit_mesh_uvs(m))
        .unwrap_or(tessel_core::AutoUnwrapReport {
            face_count: 0,
            island_count: 0,
            seam_edge_count: 0,
            uv_coverage: 0.0,
            max_stretch: 1.0,
            overlapping_triangles: 0,
            used_conformal_islands: 0,
            split_overlap_islands: 0,
        });

    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "angle_limit_deg": angle_limit_deg,
        "island_margin": island_margin,
        "conformal": conformal,
        "normalize_texel_density": normalize_texel_density,
        "write_seams": write_seams,
        "face_count": audit.face_count,
        "island_count": audit.island_count,
        "seam_edge_count": audit.seam_edge_count,
        "uv_coverage": audit.uv_coverage,
        "max_stretch": audit.max_stretch,
        "overlapping_triangles": audit.overlapping_triangles
    }))
}
