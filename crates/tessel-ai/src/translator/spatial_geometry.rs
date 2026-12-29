//! MCP / Direct AI handlers for SG3 `scene_spatial` computational geometry actions (Issue #13):
//! - `scene_measure_distance` (`measure_distance`)
//! - `scene_check_collision` (`check_collision`)
//! - `scene_resolve_collision` (`resolve_collision`)
//! - `scene_measure_angle` (`measure_angle`)
//! - `scene_align_angle` (`align_angle`)
//! - `scene_measure_corners` (`measure_corners`)
//! - `scene_sweep_collision` (`sweep_collision`)
//! - `scene_measure_geometry` (`measure_geometry`)

use std::collections::BTreeSet;

use glam::Vec3;
use serde_json::{json, Value};
use tessel_core::math::{
    compute_align_angle_rotation, compute_match_plane_rotation, fit_tight_obb_mesh,
    measure_angle_segments, measure_angle_three_points, measure_angle_vectors,
    measure_dihedral_angle, measure_mesh_distance, measure_mesh_faces_dihedral,
    measure_mesh_geometry, measure_obb_pair_corners_and_edges, measure_point_to_mesh_distance,
    measure_relative_orientation, sweep_mesh_collision_with_options, CollisionMode,
    CollisionReport, SpatialRelation, SweepCollisionReport, SweepMotion, SweepOptions,
    TightObbReport,
};
use tessel_core::{
    area_weighted_node_face_normal, build_node_spatial_mesh, check_nodes_collision,
    check_scene_collisions, compute_align_angle_transform, compute_resolve_collision_transforms,
    node_world_origin, node_world_rotation, sweep_node_against_scene, CollisionMoveTarget, Command,
    CoreError, FaceId, HistoryStack, NodeId, SceneState,
};

use super::helpers::*;
use super::spatial::parse_optional_node_set;
use crate::error::AiError;

pub(super) fn is_spatial_geometry_tool(name: &str) -> bool {
    matches!(
        name,
        "scene_measure_distance"
            | "scene_check_collision"
            | "scene_resolve_collision"
            | "scene_measure_angle"
            | "scene_align_angle"
            | "scene_measure_corners"
            | "scene_sweep_collision"
            | "scene_measure_geometry"
    )
}

pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    match name {
        "scene_measure_distance" => execute_measure_distance(args, scene),
        "scene_check_collision" => execute_check_collision(args, scene),
        "scene_resolve_collision" => execute_resolve_collision(args, scene, history),
        "scene_measure_angle" => execute_measure_angle(args, scene),
        "scene_align_angle" => execute_align_angle(args, scene, history),
        "scene_measure_corners" => execute_measure_corners(args, scene),
        "scene_sweep_collision" => execute_sweep_collision(args, scene),
        "scene_measure_geometry" => execute_measure_geometry(args, scene),
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

fn node_name_str(scene: &SceneState, id: NodeId) -> &str {
    scene.nodes.get(&id).map(|n| n.name.as_str()).unwrap_or("")
}

fn relation_str(rel: SpatialRelation) -> &'static str {
    match rel {
        SpatialRelation::Separated => "separated",
        SpatialRelation::Touching => "touching",
        SpatialRelation::Penetrating => "penetrating",
    }
}

fn collision_mode_str(mode: CollisionMode) -> &'static str {
    match mode {
        CollisionMode::Obb => "obb",
        CollisionMode::TriangleBvh => "triangle_bvh",
    }
}

fn parse_collision_mode(args: &Value) -> Result<CollisionMode, AiError> {
    match parse_opt_str(args, "mode")? {
        None => Ok(CollisionMode::TriangleBvh),
        Some(raw) => match normalize_strict_enum_str(raw, "mode")?.as_str() {
            "triangle_bvh" | "triangle" | "bvh" => Ok(CollisionMode::TriangleBvh),
            "obb" => Ok(CollisionMode::Obb),
            other => Err(AiError::InvalidArguments(format!(
                "unsupported mode '{other}'; use 'triangle_bvh' or 'obb'"
            ))),
        },
    }
}

fn parse_collision_move_target(args: &Value) -> Result<CollisionMoveTarget, AiError> {
    match parse_opt_str(args, "move_target")? {
        None => Ok(CollisionMoveTarget::Source),
        Some(raw) => match normalize_strict_enum_str(raw, "move_target")?.as_str() {
            "source" => Ok(CollisionMoveTarget::Source),
            "target" => Ok(CollisionMoveTarget::Target),
            "split" => Ok(CollisionMoveTarget::Split),
            other => Err(AiError::InvalidArguments(format!(
                "unsupported move_target '{other}'; use 'source', 'target', or 'split'"
            ))),
        },
    }
}

fn parse_local_axis_vec(raw: &str, field: &str) -> Result<Vec3, AiError> {
    match normalize_strict_enum_str(raw, field)?.as_str() {
        "+x" | "x" => Ok(Vec3::X),
        "-x" => Ok(Vec3::NEG_X),
        "+y" | "y" => Ok(Vec3::Y),
        "-y" => Ok(Vec3::NEG_Y),
        "+z" | "z" => Ok(Vec3::Z),
        "-z" => Ok(Vec3::NEG_Z),
        other => Err(AiError::InvalidArguments(format!(
            "unsupported axis '{other}' for '{field}'; use +x|-x|+y|-y|+z|-z"
        ))),
    }
}

fn collision_contacts_json(report: &CollisionReport) -> Vec<Value> {
    report
        .contact_points
        .iter()
        .map(|c| {
            json!({
                "point": c.point.to_array(),
                "normal": c.normal.to_array(),
                "depth": c.depth,
                "face_id_a": c.face_id_a.map(|f| f.0),
                "face_id_b": c.face_id_b.map(|f| f.0),
            })
        })
        .collect()
}

fn tight_obb_json(report: &TightObbReport) -> Value {
    let corners: Vec<[f32; 3]> = report.corners.iter().map(|c| c.to_array()).collect();
    let edges: Vec<Value> = report
        .edges
        .iter()
        .map(|e| {
            json!({
                "index": e.index,
                "corner_a": e.corner_a,
                "corner_b": e.corner_b,
                "start": e.start.to_array(),
                "end": e.end.to_array(),
                "length": e.length,
            })
        })
        .collect();
    json!({
        "center": report.obb.center.to_array(),
        "half_extents": report.obb.half_extents.to_array(),
        "axes": [
            report.axes[0].to_array(),
            report.axes[1].to_array(),
            report.axes[2].to_array(),
        ],
        "rotation_deg": quat_to_degrees(report.obb.orientation),
        "pca_eigenvalues": report.pca_eigenvalues,
        "volume": report.volume,
        "surface_area": report.surface_area,
        "corners": corners,
        "edges": edges,
        "world_aabb": {
            "min": report.world_aabb.min.to_array(),
            "max": report.world_aabb.max.to_array(),
            "size": report.world_aabb.size().to_array(),
        }
    })
}

fn execute_measure_distance(args: &Value, scene: &SceneState) -> Result<Value, AiError> {
    let query_point = parse_opt_vec3(args, "point")?;
    let primary_opt = resolve_optional_single_node_id(args, "node_id", "node_name", scene)?;
    let target_opt =
        resolve_optional_single_node_id(args, "target_node_id", "target_node_name", scene)?;

    if let Some(pt) = query_point {
        let node_id = match (primary_opt, target_opt) {
            (Some(_), Some(_)) => {
                return Err(AiError::InvalidArguments(
                    "pass either 'point' + a single node OR both 'node_id' and 'target_node_id', not all three".into(),
                ));
            }
            (Some(id), None) | (None, Some(id)) => id,
            (None, None) => scene.selected_node.ok_or_else(|| {
                AiError::InvalidArguments("missing 'node_id' (or 'node_name')".into())
            })?,
        };
        let mesh = build_node_spatial_mesh(scene, node_id)?;
        let report = measure_point_to_mesh_distance(pt, &mesh)?;
        let rel = if report.signed_distance < 0.0 {
            SpatialRelation::Penetrating
        } else if report.signed_distance == 0.0 {
            SpatialRelation::Touching
        } else {
            SpatialRelation::Separated
        };
        return Ok(json!({
            "ok": true,
            "query_kind": "point_to_node",
            "node_id": node_id.0,
            "node_name": node_name_str(scene, node_id),
            "query_point": report.query_point.to_array(),
            "distance": report.distance,
            "signed_distance": report.signed_distance,
            "is_inside": report.is_inside,
            "relation": relation_str(rel),
            "closest_point": report.closest_point.to_array(),
            "delta": report.delta.to_array(),
            "face_id": report.face_id.0,
            "vertex_id": report.vertex_id.0,
            "normal": report.normal.to_array(),
        }));
    }

    let node_a = match primary_opt {
        Some(id) => id,
        None => scene.selected_node.ok_or_else(|| {
            AiError::InvalidArguments("missing 'node_id' (or 'node_name')".into())
        })?,
    };
    let node_b = target_opt.ok_or_else(|| {
        AiError::InvalidArguments(
            "missing 'target_node_id'/'target_node_name' (or 'point' for point-to-mesh distance)"
                .into(),
        )
    })?;
    if node_a == node_b {
        return Err(AiError::InvalidArguments(
            "'node_id' and 'target_node_id' must refer to distinct nodes".into(),
        ));
    }

    let mesh_a = build_node_spatial_mesh(scene, node_a)?;
    let mesh_b = build_node_spatial_mesh(scene, node_b)?;
    let report = measure_mesh_distance(&mesh_a, &mesh_b)?;

    Ok(json!({
        "ok": true,
        "query_kind": "node_to_node",
        "node_id": node_a.0,
        "node_name": node_name_str(scene, node_a),
        "target_node_id": node_b.0,
        "target_node_name": node_name_str(scene, node_b),
        "distance": report.distance,
        "signed_distance": report.signed_distance,
        "relation": relation_str(report.relation),
        "closest_point_a": report.closest_point_a.to_array(),
        "closest_point_b": report.closest_point_b.to_array(),
        "delta": report.delta.to_array(),
        "face_id_a": report.face_id_a.0,
        "face_id_b": report.face_id_b.0,
        "vertex_id_a": report.vertex_id_a.0,
        "vertex_id_b": report.vertex_id_b.0,
        "normal_a": report.normal_a.to_array(),
        "normal_b": report.normal_b.to_array(),
    }))
}

fn execute_check_collision(args: &Value, scene: &SceneState) -> Result<Value, AiError> {
    let mode = parse_collision_mode(args)?;
    let target_opt =
        resolve_optional_single_node_id(args, "target_node_id", "target_node_name", scene)?;

    if let Some(node_b) = target_opt {
        let node_a = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
        if node_a == node_b {
            return Err(AiError::InvalidArguments(
                "'node_id' and 'target_node_id' must refer to distinct nodes".into(),
            ));
        }
        let report = check_nodes_collision(scene, node_a, node_b, mode)?;
        return Ok(json!({
            "ok": true,
            "query_kind": "pairwise",
            "mode": collision_mode_str(report.mode),
            "node_id": node_a.0,
            "node_name": node_name_str(scene, node_a),
            "target_node_id": node_b.0,
            "target_node_name": node_name_str(scene, node_b),
            "colliding": report.colliding,
            "touching": report.touching,
            "relation": relation_str(report.relation),
            "penetration_depth": report.penetration_depth,
            "overlap_volume": report.overlap_volume,
            "mtv": report.mtv.to_array(),
            "mtv_direction": report.mtv_direction.to_array(),
            "intersecting_triangle_pairs": report.intersecting_triangle_pairs,
            "contact_count": report.contact_points.len(),
            "contact_points": collision_contacts_json(&report),
        }));
    }

    // Scene-wide / filtered multi-pair collision scan using TLAS broadphase + exact narrowphase.
    let mut filter_nodes = parse_optional_node_set(args, "node_ids", "node_name", scene)?;
    if let Some(raw_id) = args.get("node_id").filter(|v| !v.is_null()) {
        let id = raw_id
            .as_u64()
            .filter(|&n| n >= 1)
            .ok_or_else(|| AiError::InvalidArguments("'node_id' must be an integer >= 1".into()))?;
        let nid = NodeId(id);
        if !scene.nodes.contains_key(&nid) {
            return Err(CoreError::NodeNotFound(nid).into());
        }
        filter_nodes.get_or_insert_with(BTreeSet::new).insert(nid);
    }
    if filter_nodes.as_ref().is_some_and(BTreeSet::is_empty) {
        return Err(AiError::InvalidArguments(
            "node filter matched 0 nodes; pass valid node_id/node_ids or a matching node_name pattern".into(),
        ));
    }

    let max_pairs = parse_opt_usize(args, "max_pairs", 64)?;
    if max_pairs == 0 || max_pairs > 256 {
        return Err(AiError::InvalidArguments(
            "'max_pairs' must be an integer in 1..=256".into(),
        ));
    }
    let ignore_parent_child = parse_opt_bool_default(args, "ignore_parent_child", true)?;
    let include_touching = parse_opt_bool_default(args, "include_touching", false)?;

    let hits = check_scene_collisions(
        scene,
        filter_nodes.as_ref(),
        mode,
        max_pairs,
        ignore_parent_child,
        include_touching,
    )?;

    let any_colliding = hits.iter().any(|(_, _, r)| r.colliding);
    let collisions: Vec<Value> = hits
        .into_iter()
        .map(|(id_a, id_b, r)| {
            json!({
                "node_a": id_a.0,
                "name_a": node_name_str(scene, id_a),
                "node_b": id_b.0,
                "name_b": node_name_str(scene, id_b),
                "colliding": r.colliding,
                "touching": r.touching,
                "relation": relation_str(r.relation),
                "penetration_depth": r.penetration_depth,
                "overlap_volume": r.overlap_volume,
                "mtv": r.mtv.to_array(),
                "mtv_direction": r.mtv_direction.to_array(),
                "intersecting_triangle_pairs": r.intersecting_triangle_pairs,
                "contact_count": r.contact_points.len(),
                "contact_points": collision_contacts_json(&r),
            })
        })
        .collect();

    Ok(json!({
        "ok": true,
        "query_kind": "scene",
        "mode": collision_mode_str(mode),
        "colliding": any_colliding,
        "collision_count": collisions.len(),
        "collisions": collisions,
    }))
}

fn execute_resolve_collision(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_a = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
    let node_b = resolve_single_node_id(args, "target_node_id", "target_node_name", scene, false)?;
    let clearance = parse_opt_f32_finite(args, "clearance", 0.0)?;
    if !(0.0..=1000.0).contains(&clearance) {
        return Err(AiError::InvalidArguments(
            "'clearance' must be finite in 0.0..=1000.0".into(),
        ));
    }
    let mode = parse_collision_mode(args)?;
    let move_target = parse_collision_move_target(args)?;
    let dry_run = parse_opt_bool(args, "dry_run")?;

    let resolved =
        compute_resolve_collision_transforms(scene, node_a, node_b, clearance, mode, move_target)?;

    if !dry_run && resolved.report.needs_move {
        for mv in &resolved.moves {
            if scene.is_node_effectively_locked(mv.node_id) {
                return Err(AiError::Core(CoreError::LockedNodeOrGroup(format!(
                    "node {} is locked",
                    mv.node_id.0
                ))));
            }
        }
        let cmds: Vec<Command> = resolved
            .moves
            .iter()
            .map(|mv| Command::SetNodeTransform {
                node_id: mv.node_id,
                transform: mv.transform,
            })
            .collect();
        execute_commands(history, scene, cmds)?;
    }

    let move_target_label = match move_target {
        CollisionMoveTarget::Source => "source",
        CollisionMoveTarget::Target => "target",
        CollisionMoveTarget::Split => "split",
    };
    let moved_nodes: Vec<Value> = resolved
        .moves
        .iter()
        .map(|mv| {
            json!({
                "node_id": mv.node_id.0,
                "node_name": node_name_str(scene, mv.node_id),
                "position": mv.transform.translation.to_array(),
                "rotation_deg": quat_to_degrees(mv.transform.rotation),
                "world_delta": mv.world_delta.to_array(),
            })
        })
        .collect();

    Ok(json!({
        "ok": true,
        "dry_run": dry_run,
        "mode": collision_mode_str(resolved.report.collision.mode),
        "move_target": move_target_label,
        "node_id": node_a.0,
        "node_name": node_name_str(scene, node_a),
        "target_node_id": node_b.0,
        "target_node_name": node_name_str(scene, node_b),
        "colliding": resolved.report.collision.colliding,
        "touching": resolved.report.collision.touching,
        "relation": relation_str(resolved.report.collision.relation),
        "penetration_depth": resolved.report.collision.penetration_depth,
        "overlap_volume": resolved.report.collision.overlap_volume,
        "mtv": resolved.report.collision.mtv.to_array(),
        "mtv_direction": resolved.report.collision.mtv_direction.to_array(),
        "clearance": resolved.report.clearance,
        "needs_move": resolved.report.needs_move,
        "applied": !dry_run && resolved.report.needs_move,
        "resolved_translation_a": resolved.report.resolved_translation_a.to_array(),
        "resolved_translation_b": resolved.report.resolved_translation_b.to_array(),
        "moved_nodes": moved_nodes,
    }))
}

fn execute_measure_angle(args: &Value, scene: &SceneState) -> Result<Value, AiError> {
    let raw_mode = parse_opt_str(args, "mode")?.ok_or_else(|| {
        AiError::InvalidArguments(
            "missing 'mode'; use 'relative_orientation', 'face_dihedral', 'edge_to_edge', or 'three_points'".into(),
        )
    })?;
    let mode = normalize_strict_enum_str(raw_mode, "mode")?;
    let reference_normal = parse_opt_vec3(args, "reference_normal")?;

    match mode.as_str() {
        "relative_orientation" => {
            let node_a = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
            let node_b =
                resolve_single_node_id(args, "target_node_id", "target_node_name", scene, false)?;
            let rot_a = node_world_rotation(scene, node_a)?;
            let rot_b = node_world_rotation(scene, node_b)?;
            let rep = measure_relative_orientation(rot_a, rot_b)?;
            Ok(json!({
                "ok": true,
                "mode": "relative_orientation",
                "node_id": node_a.0,
                "node_name": node_name_str(scene, node_a),
                "target_node_id": node_b.0,
                "target_node_name": node_name_str(scene, node_b),
                "angle_deg": rep.angle_deg,
                "angle_rad": rep.angle_rad,
                "axis": rep.axis.map(|a| a.to_array()),
                "euler_delta_deg": quat_to_degrees(rep.relative_rotation),
                "axis_angles_deg": rep.axis_angles_deg,
            }))
        }
        "face_dihedral" => {
            let shared_edge = parse_opt_vec3(args, "shared_edge_dir")?;
            let normal_a_opt = parse_opt_vec3(args, "normal_a")?;
            let normal_b_opt = parse_opt_vec3(args, "normal_b")?;
            if let (Some(na), Some(nb)) = (normal_a_opt, normal_b_opt) {
                let rep = measure_dihedral_angle(na, nb, shared_edge)?;
                return Ok(json!({
                    "ok": true,
                    "mode": "face_dihedral",
                    "normal_angle_deg": rep.normal_angle_deg,
                    "normal_angle_rad": rep.normal_angle_rad,
                    "interior_dihedral_deg": rep.interior_dihedral_deg,
                    "interior_dihedral_rad": rep.interior_dihedral_rad,
                    "signed_angle_deg": rep.signed_angle_deg,
                    "signed_angle_rad": rep.signed_angle_rad,
                }));
            }

            let face_a = parse_opt_usize_opt(args, "face_id_a")?.ok_or_else(|| {
                AiError::InvalidArguments(
                    "face_dihedral requires either ('normal_a' and 'normal_b') or ('face_id_a' and 'face_id_b')".into(),
                )
            })?;
            let face_b = parse_opt_usize_opt(args, "face_id_b")?.ok_or_else(|| {
                AiError::InvalidArguments(
                    "face_dihedral requires 'face_id_b' when using mesh face IDs".into(),
                )
            })?;
            let node_a = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
            let node_b =
                resolve_optional_single_node_id(args, "target_node_id", "target_node_name", scene)?
                    .unwrap_or(node_a);

            let mesh_a = build_node_spatial_mesh(scene, node_a)?;
            let rep = if let Some(edge_dir) = shared_edge {
                let na = area_weighted_node_face_normal(scene, node_a, FaceId(face_a))?;
                let nb = area_weighted_node_face_normal(scene, node_b, FaceId(face_b))?;
                measure_dihedral_angle(na, nb, Some(edge_dir))?
            } else if node_a == node_b {
                measure_mesh_faces_dihedral(&mesh_a, FaceId(face_a), &mesh_a, FaceId(face_b))?
            } else {
                let mesh_b = build_node_spatial_mesh(scene, node_b)?;
                measure_mesh_faces_dihedral(&mesh_a, FaceId(face_a), &mesh_b, FaceId(face_b))?
            };

            Ok(json!({
                "ok": true,
                "mode": "face_dihedral",
                "node_id": node_a.0,
                "node_name": node_name_str(scene, node_a),
                "target_node_id": node_b.0,
                "target_node_name": node_name_str(scene, node_b),
                "face_id_a": face_a,
                "face_id_b": face_b,
                "normal_angle_deg": rep.normal_angle_deg,
                "normal_angle_rad": rep.normal_angle_rad,
                "interior_dihedral_deg": rep.interior_dihedral_deg,
                "interior_dihedral_rad": rep.interior_dihedral_rad,
                "signed_angle_deg": rep.signed_angle_deg,
                "signed_angle_rad": rep.signed_angle_rad,
            }))
        }
        "edge_to_edge" => {
            let rep = if let (Some(va), Some(vb)) = (
                parse_opt_vec3(args, "vector_a")?,
                parse_opt_vec3(args, "vector_b")?,
            ) {
                measure_angle_vectors(va, vb, reference_normal)?
            } else {
                let a0 = parse_opt_vec3(args, "edge_a_start")?.ok_or_else(|| {
                    AiError::InvalidArguments(
                        "edge_to_edge requires either ('vector_a','vector_b') or ('edge_a_start','edge_a_end','edge_b_start','edge_b_end')".into(),
                    )
                })?;
                let a1 = parse_opt_vec3(args, "edge_a_end")?.ok_or_else(|| {
                    AiError::InvalidArguments("edge_to_edge missing 'edge_a_end'".into())
                })?;
                let b0 = parse_opt_vec3(args, "edge_b_start")?.ok_or_else(|| {
                    AiError::InvalidArguments("edge_to_edge missing 'edge_b_start'".into())
                })?;
                let b1 = parse_opt_vec3(args, "edge_b_end")?.ok_or_else(|| {
                    AiError::InvalidArguments("edge_to_edge missing 'edge_b_end'".into())
                })?;
                measure_angle_segments(a0, a1, b0, b1, reference_normal)?
            };
            Ok(json!({
                "ok": true,
                "mode": "edge_to_edge",
                "angle_deg": rep.angle_deg,
                "angle_rad": rep.angle_rad,
                "acute_angle_deg": rep.acute_angle_deg(),
                "signed_angle_deg": rep.signed_angle_deg,
                "signed_angle_rad": rep.signed_angle_rad,
                "plane_normal": rep.plane_normal.map(|n| n.to_array()),
            }))
        }
        "three_points" => {
            let pa = parse_opt_vec3(args, "point_a")?.ok_or_else(|| {
                AiError::InvalidArguments("three_points missing '[x,y,z]' 'point_a'".into())
            })?;
            let pb = parse_opt_vec3(args, "point_b")?.ok_or_else(|| {
                AiError::InvalidArguments("three_points missing '[x,y,z]' 'point_b'".into())
            })?;
            let pc = parse_opt_vec3(args, "point_c")?.ok_or_else(|| {
                AiError::InvalidArguments("three_points missing '[x,y,z]' 'point_c'".into())
            })?;
            let rep = measure_angle_three_points(pa, pb, pc, reference_normal)?;
            Ok(json!({
                "ok": true,
                "mode": "three_points",
                "angle_deg": rep.angle_deg,
                "angle_rad": rep.angle_rad,
                "acute_angle_deg": rep.acute_angle_deg(),
                "signed_angle_deg": rep.signed_angle_deg,
                "signed_angle_rad": rep.signed_angle_rad,
                "plane_normal": rep.plane_normal.map(|n| n.to_array()),
            }))
        }
        other => Err(AiError::InvalidArguments(format!(
            "unsupported mode '{other}'; use 'relative_orientation', 'face_dihedral', 'edge_to_edge', or 'three_points'"
        ))),
    }
}

fn execute_align_angle(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
    let mode = match parse_opt_str(args, "mode")? {
        None => "match_plane".to_string(),
        Some(raw) => normalize_strict_enum_str(raw, "mode")?,
    };
    if !matches!(mode.as_str(), "match_plane" | "target_angle") {
        return Err(AiError::InvalidArguments(format!(
            "unsupported mode '{mode}'; use 'match_plane' or 'target_angle'"
        )));
    }

    let current_world_rot = node_world_rotation(scene, node_id)?;

    // Resolve source vector in world space.
    let source_vec = if let Some(explicit_src) = parse_opt_vec3(args, "source_normal")? {
        explicit_src
    } else if let Some(face_idx) = parse_opt_usize_opt(args, "source_face_id")? {
        area_weighted_node_face_normal(scene, node_id, FaceId(face_idx))?
    } else {
        let local_axis = match parse_opt_str(args, "source_axis")? {
            Some(raw) => parse_local_axis_vec(raw, "source_axis")?,
            None => Vec3::Y,
        };
        current_world_rot * local_axis
    };

    // Resolve target vector in world space.
    let target_node_opt =
        resolve_optional_single_node_id(args, "target_node_id", "target_node_name", scene)?;
    let target_vec = if let Some(explicit_dst) = parse_opt_vec3(args, "target_normal")? {
        explicit_dst
    } else if let Some(tid) = target_node_opt {
        if let Some(face_idx) = parse_opt_usize_opt(args, "target_face_id")? {
            area_weighted_node_face_normal(scene, tid, FaceId(face_idx))?
        } else {
            let local_axis = match parse_opt_str(args, "target_axis")? {
                Some(raw) => parse_local_axis_vec(raw, "target_axis")?,
                None => Vec3::Y,
            };
            let target_world_rot = node_world_rotation(scene, tid)?;
            target_world_rot * local_axis
        }
    } else {
        return Err(AiError::InvalidArguments(
            "missing 'target_normal' or 'target_node_id'/'target_node_name'".into(),
        ));
    };

    let target_world_rot = if mode == "match_plane" {
        let anti_parallel = parse_opt_bool(args, "anti_parallel")?;
        compute_match_plane_rotation(current_world_rot, source_vec, target_vec, anti_parallel)?
    } else {
        let target_angle_deg = parse_opt_f32_opt(args, "target_angle_deg")?.ok_or_else(|| {
            AiError::InvalidArguments(
                "mode 'target_angle' requires 'target_angle_deg' in 0..=180".into(),
            )
        })?;
        if !(0.0..=180.0).contains(&target_angle_deg) {
            return Err(AiError::InvalidArguments(
                "'target_angle_deg' must be finite in 0.0..=180.0".into(),
            ));
        }
        let pivot_axis = parse_opt_vec3(args, "pivot_axis")?;
        compute_align_angle_rotation(
            current_world_rot,
            source_vec,
            target_vec,
            target_angle_deg,
            pivot_axis,
        )?
    };

    let pivot_point = parse_opt_vec3(args, "pivot_point")?;
    let dry_run = parse_opt_bool(args, "dry_run")?;

    let next_transform =
        compute_align_angle_transform(scene, node_id, target_world_rot, pivot_point)?;
    let rel = measure_relative_orientation(current_world_rot, target_world_rot)?;
    let rotated_source = rel.relative_rotation * source_vec;
    let resulting = measure_angle_vectors(rotated_source, target_vec, None)?;

    if !dry_run {
        if scene.is_node_effectively_locked(node_id) {
            return Err(AiError::Core(CoreError::LockedNodeOrGroup(format!(
                "node {} is locked",
                node_id.0
            ))));
        }
        history.execute(
            scene,
            Command::SetNodeTransform {
                node_id,
                transform: next_transform,
            },
        )?;
    }

    Ok(json!({
        "ok": true,
        "dry_run": dry_run,
        "applied": !dry_run,
        "mode": mode,
        "node_id": node_id.0,
        "node_name": node_name_str(scene, node_id),
        "position": next_transform.translation.to_array(),
        "rotation_deg": quat_to_degrees(next_transform.rotation),
        "delta_angle_deg": rel.angle_deg,
        "resulting_angle_deg": resulting.angle_deg,
        "source_vector": source_vec.normalize_or_zero().to_array(),
        "target_vector": target_vec.normalize_or_zero().to_array(),
    }))
}

fn execute_measure_corners(args: &Value, scene: &SceneState) -> Result<Value, AiError> {
    let node_a = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
    let target_opt =
        resolve_optional_single_node_id(args, "target_node_id", "target_node_name", scene)?;
    if target_opt == Some(node_a) {
        return Err(AiError::InvalidArguments(
            "'node_id' and 'target_node_id' must refer to distinct nodes".into(),
        ));
    }

    let mesh_a = build_node_spatial_mesh(scene, node_a)?;
    let obb_a = fit_tight_obb_mesh(&mesh_a)?;
    let mut out = json!({
        "ok": true,
        "node_id": node_a.0,
        "node_name": node_name_str(scene, node_a),
        "obb": tight_obb_json(&obb_a),
        "corners": obb_a.corners.iter().map(|c| c.to_array()).collect::<Vec<_>>(),
        "edges": obb_a.edges.iter().map(|e| json!({
            "index": e.index,
            "corner_a": e.corner_a,
            "corner_b": e.corner_b,
            "start": e.start.to_array(),
            "end": e.end.to_array(),
            "length": e.length,
        })).collect::<Vec<_>>(),
    });

    if let Some(node_b) = target_opt {
        let mesh_b = build_node_spatial_mesh(scene, node_b)?;
        let obb_b = fit_tight_obb_mesh(&mesh_b)?;
        let pair = measure_obb_pair_corners_and_edges(&obb_a.obb, &obb_b.obb);
        out["target_node_id"] = json!(node_b.0);
        out["target_node_name"] = json!(node_name_str(scene, node_b));
        out["target_obb"] = tight_obb_json(&obb_b);
        out["pair_measurements"] = json!({
            "closest_corner_pair": {
                "corner_index_a": pair.closest_corner_pair.corner_index_a,
                "corner_index_b": pair.closest_corner_pair.corner_index_b,
                "point_a": pair.closest_corner_pair.point_a.to_array(),
                "point_b": pair.closest_corner_pair.point_b.to_array(),
                "distance": pair.closest_corner_pair.distance,
                "delta": pair.closest_corner_pair.delta.to_array(),
            },
            "farthest_corner_pair": {
                "corner_index_a": pair.farthest_corner_pair.corner_index_a,
                "corner_index_b": pair.farthest_corner_pair.corner_index_b,
                "point_a": pair.farthest_corner_pair.point_a.to_array(),
                "point_b": pair.farthest_corner_pair.point_b.to_array(),
                "distance": pair.farthest_corner_pair.distance,
                "delta": pair.farthest_corner_pair.delta.to_array(),
            },
            "closest_edge_pair": {
                "edge_index_a": pair.closest_edge_pair.edge_index_a,
                "edge_index_b": pair.closest_edge_pair.edge_index_b,
                "point_a": pair.closest_edge_pair.point_a.to_array(),
                "point_b": pair.closest_edge_pair.point_b.to_array(),
                "distance": pair.closest_edge_pair.distance,
                "delta": pair.closest_edge_pair.delta.to_array(),
            },
            "obb_clearance": {
                "overlaps": pair.obb_clearance.overlaps,
                "clearance": pair.obb_clearance.clearance,
                "penetration_depth": pair.obb_clearance.penetration_depth,
                "axis": pair.obb_clearance.axis.to_array(),
            }
        });
    }

    Ok(out)
}

fn sweep_report_json(
    node_a: NodeId,
    hit_node: Option<NodeId>,
    scene: &SceneState,
    report: &SweepCollisionReport,
    tested_obstacles: usize,
) -> Value {
    json!({
        "ok": true,
        "node_id": node_a.0,
        "node_name": node_name_str(scene, node_a),
        "hit": report.hit,
        "initially_colliding": report.initially_colliding,
        "hit_node_id": hit_node.map(|id| id.0),
        "hit_node_name": hit_node.map(|id| node_name_str(scene, id)),
        "toi": report.toi,
        "safe_t": report.safe_t,
        "total_distance": report.total_distance,
        "safe_distance": report.safe_distance,
        "total_angle_deg": report.total_angle_deg,
        "safe_angle_deg": report.safe_angle_deg,
        "safe_translation": report.safe_translation.to_array(),
        "contact_point": report.contact_point.map(|p| p.to_array()),
        "contact_normal": report.contact_normal.map(|n| n.to_array()),
        "face_id_a": report.face_id_a.map(|f| f.0),
        "face_id_b": report.face_id_b.map(|f| f.0),
        "minimum_clearance": report.minimum_clearance,
        "tested_obstacles": tested_obstacles,
    })
}

fn execute_sweep_collision(args: &Value, scene: &SceneState) -> Result<Value, AiError> {
    let node_a = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
    let translation = parse_opt_vec3(args, "translation")?.unwrap_or(Vec3::ZERO);
    let angle_deg = parse_opt_f32_finite(args, "angle_deg", 0.0)?;
    if !(-3600.0..=3600.0).contains(&angle_deg) {
        return Err(AiError::InvalidArguments(
            "'angle_deg' must be finite in -3600.0..=3600.0".into(),
        ));
    }
    let rotation_axis = match parse_opt_vec3(args, "rotation_axis")? {
        Some(ax) => ax,
        None if angle_deg.abs() > 1e-6 => {
            return Err(AiError::InvalidArguments(
                "'rotation_axis' is required when 'angle_deg' is non-zero".into(),
            ));
        }
        None => Vec3::Y,
    };
    let pivot = match parse_opt_vec3(args, "pivot")? {
        Some(p) => p,
        None => node_world_origin(scene, node_a)?,
    };
    let clearance = parse_opt_f32_finite(args, "clearance", 0.0)?;
    if !(0.0..=100.0).contains(&clearance) {
        return Err(AiError::InvalidArguments(
            "'clearance' must be finite in 0.0..=100.0".into(),
        ));
    }
    let tolerance = parse_opt_f32_finite(args, "tolerance", 1e-4)?;
    if !(1e-6..=0.1).contains(&tolerance) {
        return Err(AiError::InvalidArguments(
            "'tolerance' must be finite in 1e-6..=0.1".into(),
        ));
    }
    let max_iterations = parse_opt_usize(args, "max_iterations", 256)?;
    if max_iterations == 0 || max_iterations > 1024 {
        return Err(AiError::InvalidArguments(
            "'max_iterations' must be an integer in 1..=1024".into(),
        ));
    }

    let motion = SweepMotion::rigid(translation, pivot, rotation_axis, angle_deg.to_radians())?;
    let options = SweepOptions {
        clearance,
        tolerance,
        max_iterations,
    };
    // Single target obstacle mode.
    if let Some(node_b) =
        resolve_optional_single_node_id(args, "target_node_id", "target_node_name", scene)?
    {
        if node_b == node_a {
            return Err(AiError::InvalidArguments(
                "'node_id' and 'target_node_id' must refer to distinct nodes".into(),
            ));
        }
        let mesh_a = build_node_spatial_mesh(scene, node_a)?;
        let mesh_b = build_node_spatial_mesh(scene, node_b)?;
        let report = sweep_mesh_collision_with_options(&mesh_a, &mesh_b, motion, options)?;
        let hit_node = report.hit.then_some(node_b);
        return Ok(sweep_report_json(node_a, hit_node, scene, &report, 1));
    }

    // Scene-wide obstacle sweep mode.
    let include_set = parse_optional_node_set(args, "target_node_ids", "target_node_glob", scene)?;
    let ignore_set = parse_optional_node_set(args, "ignore_node_ids", "ignore_node_name", scene)?;
    let res = sweep_node_against_scene(
        scene,
        node_a,
        motion,
        options,
        include_set.as_ref(),
        ignore_set.as_ref(),
    )?;
    Ok(sweep_report_json(
        node_a,
        res.hit_node_id,
        scene,
        &res.report,
        res.tested_obstacles,
    ))
}

fn execute_measure_geometry(args: &Value, scene: &SceneState) -> Result<Value, AiError> {
    let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
    let support_tolerance = parse_opt_f32_opt(args, "support_tolerance")?;
    if support_tolerance.is_some_and(|t| !(0.0..=10.0).contains(&t)) {
        return Err(AiError::InvalidArguments(
            "'support_tolerance' must be finite in 0.0..=10.0".into(),
        ));
    }

    let mesh = build_node_spatial_mesh(scene, node_id)?;
    let rep = measure_mesh_geometry(&mesh, support_tolerance)?;
    let obb_axes = rep.obb.axes();
    let hull_xz: Vec<[f32; 2]> = rep
        .support_polygon
        .hull_xz
        .iter()
        .map(|p| [p.x, p.y])
        .collect();

    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "node_name": node_name_str(scene, node_id),
        "vertex_count": rep.vertex_count,
        "triangle_count": rep.triangle_count,
        "surface_area": rep.surface_area,
        "signed_volume": rep.signed_volume,
        "volume": rep.volume,
        "has_inverted_winding": rep.has_inverted_winding,
        "is_watertight": rep.is_watertight,
        "center_of_mass": rep.center_of_mass.to_array(),
        "pca_axes": [
            rep.pca_axes[0].to_array(),
            rep.pca_axes[1].to_array(),
            rep.pca_axes[2].to_array(),
        ],
        "pca_eigenvalues": rep.pca_eigenvalues,
        "aabb": {
            "min": rep.aabb.min.to_array(),
            "max": rep.aabb.max.to_array(),
            "size": rep.aabb.size().to_array(),
        },
        "obb": {
            "center": rep.obb.center.to_array(),
            "half_extents": rep.obb.half_extents.to_array(),
            "axes": [
                obb_axes[0].to_array(),
                obb_axes[1].to_array(),
                obb_axes[2].to_array(),
            ],
            "rotation_deg": quat_to_degrees(rep.obb.orientation),
        },
        "support_polygon": {
            "support_y": rep.support_polygon.support_y,
            "contact_tolerance": rep.support_polygon.contact_tolerance,
            "hull_xz": hull_xz,
            "support_area": rep.support_polygon.support_area,
            "com_xz": [rep.support_polygon.com_xz.x, rep.support_polygon.com_xz.y],
            "is_stable": rep.support_polygon.is_stable,
            "stability_margin": rep.support_polygon.stability_margin,
        }
    }))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;
    use tessel_core::{HistoryStack, NodeId, SceneState};

    use crate::mcp::dispatch_mcp_message;
    use crate::translator::execute_tool_call;

    fn tmp_dir() -> PathBuf {
        std::env::temp_dir().join("tessel_sg3_spatial_geometry_tests")
    }

    fn create_box(
        scene: &mut SceneState,
        history: &mut HistoryStack,
        name: &str,
        size: [f32; 3],
        pos: [f32; 3],
        rot_deg: [f32; 3],
    ) -> u64 {
        let export_dir = tmp_dir();
        let res = execute_tool_call(
            "mesh_create_primitive",
            &json!({
                "name": name,
                "kind": "cube",
                "size": size,
                "anchor": "center"
            }),
            scene,
            history,
            &export_dir,
        )
        .expect("create cube");
        let id = res["node_id"].as_u64().expect("node_id");
        execute_tool_call(
            "scene_set_node_transform",
            &json!({
                "node_id": id,
                "position": pos,
                "rotation_deg": rot_deg
            }),
            scene,
            history,
            &export_dir,
        )
        .expect("set transform");
        id
    }

    #[test]
    fn sg3_tilted_separated_bars_zero_aabb_false_positive_and_signed_distance() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = tmp_dir();

        // Two long 45-deg tilted bars whose world AABBs overlap strongly,
        // while the actual tilted bars are cleanly separated.
        let bar_a = create_box(
            &mut scene,
            &mut history,
            "TiltedBarA",
            [4.0, 0.4, 0.4],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 45.0],
        );
        let bar_b = create_box(
            &mut scene,
            &mut history,
            "TiltedBarB",
            [4.0, 0.4, 0.4],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 45.0],
        );

        // Confirm naive AABB check WOULD flag an overlap, proving OBB/BVH eliminates the false positive.
        let aabb_overlaps = execute_tool_call(
            "scene_spatial",
            &json!({ "action": "check_overlaps" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("check_overlaps");
        assert!(
            aabb_overlaps["overlap_count"].as_u64().unwrap_or(0) >= 1,
            "expected tilted bars' world AABBs to overlap"
        );

        // Exact triangle_bvh and obb collision must both report colliding=false!
        for mode in ["triangle_bvh", "obb"] {
            let col = execute_tool_call(
                "scene_spatial",
                &json!({
                    "action": "check_collision",
                    "node_id": bar_a,
                    "target_node_id": bar_b,
                    "mode": mode
                }),
                &mut scene,
                &mut history,
                &export_dir,
            )
            .expect("check_collision");
            assert_eq!(col["colliding"], json!(false), "mode={mode}");
            assert_eq!(col["relation"], json!("separated"), "mode={mode}");
            assert_eq!(col["penetration_depth"].as_f64().unwrap(), 0.0);
        }

        // Scene-wide check_collision also reports 0 collisions.
        let scene_col = execute_tool_call(
            "scene_spatial",
            &json!({ "action": "check_collision", "mode": "triangle_bvh" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene-wide check_collision");
        assert_eq!(scene_col["colliding"], json!(false));
        assert_eq!(scene_col["collision_count"], json!(0));

        // Exact signed_distance = 1.0 * cos(45deg) - 0.4 = 0.70710678 - 0.4 = 0.30710678m.
        let dist = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "measure_distance",
                "node_name": "TiltedBarA",
                "target_node_name": "TiltedBarB"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("measure_distance");
        let expected_gap = std::f64::consts::FRAC_1_SQRT_2 - 0.4;
        let sd = dist["signed_distance"].as_f64().unwrap();
        assert!(
            (sd - expected_gap).abs() < 1e-3,
            "expected gap {expected_gap}, got {sd}"
        );
        assert_eq!(dist["relation"], json!("separated"));

        // Point-to-mesh signed distance: interior point yields negative signed_distance.
        let pt_in = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "measure_distance",
                "node_id": bar_a,
                "point": [0.0, 0.0, 0.0]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("point_to_mesh inside");
        assert_eq!(pt_in["query_kind"], json!("point_to_node"));
        assert_eq!(pt_in["is_inside"], json!(true));
        assert!((pt_in["signed_distance"].as_f64().unwrap() + 0.2).abs() < 1e-3);
    }

    #[test]
    fn sg3_collision_mtv_resolve_dry_run_clearance_and_undo_redo() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = tmp_dir();

        let box_a = create_box(
            &mut scene,
            &mut history,
            "BoxA",
            [2.0, 2.0, 2.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        );
        let box_b = create_box(
            &mut scene,
            &mut history,
            "BoxB",
            [2.0, 2.0, 2.0],
            [1.5, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        );

        // Penetration depth along X is 0.5m, overlap volume is 0.5 * 2 * 2 = 2.0 m^3.
        let col = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "check_collision",
                "node_id": box_a,
                "target_node_id": box_b
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("check_collision overlap");
        assert_eq!(col["colliding"], json!(true));
        assert!((col["penetration_depth"].as_f64().unwrap() - 0.5).abs() < 1e-3);
        assert!((col["overlap_volume"].as_f64().unwrap() - 2.0).abs() < 1e-2);
        let mtv = col["mtv"].as_array().unwrap();
        assert!((mtv[0].as_f64().unwrap() + 0.5).abs() < 1e-3);

        // Signed distance must be negative (-0.5m).
        let sd = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "measure_distance",
                "node_id": box_a,
                "target_node_id": box_b
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("measure_distance penetrating");
        assert_eq!(sd["relation"], json!("penetrating"));
        assert!((sd["signed_distance"].as_f64().unwrap() + 0.5).abs() < 1e-3);

        // dry_run=true must NOT mutate BoxA or record undo entries.
        let pos_before = scene.nodes[&NodeId(box_a)].transform.translation;
        let undo_before = history.undo_len();
        let preview = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "resolve_collision",
                "node_id": box_a,
                "target_node_id": box_b,
                "clearance": 0.25,
                "dry_run": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("resolve_collision dry_run");
        assert_eq!(preview["dry_run"], json!(true));
        assert_eq!(preview["applied"], json!(false));
        assert_eq!(preview["needs_move"], json!(true));
        assert_eq!(
            scene.nodes[&NodeId(box_a)].transform.translation,
            pos_before
        );
        assert_eq!(history.undo_len(), undo_before);

        // Apply resolve_collision with clearance=0.25 -> BoxA moves to x = -0.75 (gap 0.25m).
        let applied = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "resolve_collision",
                "node_id": box_a,
                "target_node_id": box_b,
                "clearance": 0.25
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("resolve_collision apply");
        assert_eq!(applied["applied"], json!(true));
        let pos_after = scene.nodes[&NodeId(box_a)].transform.translation;
        assert!((pos_after.x + 0.75).abs() < 1e-3, "pos_after={pos_after:?}");

        let post_dist = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "measure_distance",
                "node_id": box_a,
                "target_node_id": box_b
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("post distance");
        assert!((post_dist["signed_distance"].as_f64().unwrap() - 0.25).abs() < 2e-3);

        // Undo restores exact original overlapping position; Redo restores exact resolved position.
        history.undo(&mut scene).expect("undo resolve_collision");
        assert!((scene.nodes[&NodeId(box_a)].transform.translation - pos_before).length() < 1e-5);
        history.redo(&mut scene).expect("redo resolve_collision");
        assert!((scene.nodes[&NodeId(box_a)].transform.translation - pos_after).length() < 1e-5);
    }

    #[test]
    fn sg3_sweep_collision_translation_and_rotation_toi() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = tmp_dir();

        // Mover cube x in [-0.5, 0.5], Wall cube x in [2.5, 3.5] -> gap = 2.0m.
        // Translating +4.0m along +X hits at exact toi = 0.5 (safe_distance = 2.0m).
        let mover = create_box(
            &mut scene,
            &mut history,
            "Mover",
            [1.0, 1.0, 1.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        );
        let wall = create_box(
            &mut scene,
            &mut history,
            "Wall",
            [1.0, 2.0, 2.0],
            [3.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        );

        let sweep_t = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "sweep_collision",
                "node_id": mover,
                "target_node_id": wall,
                "translation": [4.0, 0.0, 0.0]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("sweep translation");
        assert_eq!(sweep_t["hit"], json!(true));
        assert_eq!(sweep_t["hit_node_id"], json!(wall));
        let toi = sweep_t["toi"].as_f64().unwrap();
        assert!((toi - 0.5).abs() < 2e-3, "expected toi=0.5, got {toi}");
        assert!((sweep_t["safe_distance"].as_f64().unwrap() - 2.0).abs() < 5e-3);
        let normal = sweep_t["contact_normal"].as_array().unwrap();
        assert!(
            normal[0].as_f64().unwrap() < -0.9,
            "expected -X normal, got {normal:?}"
        );

        // Scene-wide sweep (without target_node_id) finds the same wall obstacle.
        let sweep_scene = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "sweep_collision",
                "node_id": mover,
                "translation": [4.0, 0.0, 0.0]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene-wide sweep");
        assert_eq!(sweep_scene["hit"], json!(true));
        assert_eq!(sweep_scene["hit_node_id"], json!(wall));
        assert!((sweep_scene["toi"].as_f64().unwrap() - 0.5).abs() < 2e-3);

        // Rotational sweep: Door swings +90 deg around Y pivot at origin toward a Post at z=1.0.
        let door = create_box(
            &mut scene,
            &mut history,
            "Door",
            [2.0, 1.0, 0.2],
            [1.0, 5.0, 0.0],
            [0.0, 0.0, 0.0],
        );
        let post = create_box(
            &mut scene,
            &mut history,
            "Post",
            [0.4, 1.0, 0.4],
            [1.0, 5.0, -1.0],
            [0.0, 0.0, 0.0],
        );
        let sweep_rot = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "sweep_collision",
                "node_id": door,
                "target_node_id": post,
                "pivot": [0.0, 5.0, 0.0],
                "rotation_axis": [0.0, 1.0, 0.0],
                "angle_deg": 90.0
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("rotational sweep");
        assert_eq!(sweep_rot["hit"], json!(true));
        let rot_toi = sweep_rot["toi"].as_f64().unwrap();
        assert!(
            rot_toi > 0.1 && rot_toi < 0.7,
            "expected mid-swing TOI, got {rot_toi}"
        );
        assert!(sweep_rot["safe_angle_deg"].as_f64().unwrap() < 90.0);
    }

    #[test]
    fn sg3_measure_angle_align_angle_undo_redo_corners_and_geometry_metrics() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = tmp_dir();

        let ramp = create_box(
            &mut scene,
            &mut history,
            "Ramp",
            [2.0, 2.0, 2.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 30.0],
        );
        let crate_id = create_box(
            &mut scene,
            &mut history,
            "Crate",
            [2.0, 2.0, 2.0],
            [5.0, 1.0, 0.0],
            [0.0, 0.0, 0.0],
        );

        // 1. measure_geometry analytical volume (8.0) & surface area (24.0) & stable support polygon.
        let geom = execute_tool_call(
            "scene_spatial",
            &json!({ "action": "measure_geometry", "node_id": crate_id }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("measure_geometry");
        assert_eq!(geom["is_watertight"], json!(true));
        assert!((geom["volume"].as_f64().unwrap() - 8.0).abs() < 1e-3);
        assert!((geom["surface_area"].as_f64().unwrap() - 24.0).abs() < 1e-3);
        assert_eq!(geom["support_polygon"]["is_stable"], json!(true));
        assert!((geom["support_polygon"]["support_area"].as_f64().unwrap() - 4.0).abs() < 1e-3);

        // 2. measure_corners: 8 corners, 12 edges, tight OBB volume=8.0 even when rotated 30 deg,
        //    plus pairwise corner/edge measurements.
        let corners = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "measure_corners",
                "node_id": ramp,
                "target_node_id": crate_id
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("measure_corners");
        assert_eq!(corners["corners"].as_array().unwrap().len(), 8);
        assert_eq!(corners["edges"].as_array().unwrap().len(), 12);
        assert!((corners["obb"]["volume"].as_f64().unwrap() - 8.0).abs() < 1e-2);
        assert!(
            corners["pair_measurements"]["closest_corner_pair"]["distance"]
                .as_f64()
                .unwrap()
                > 2.0
        );
        assert!(
            corners["pair_measurements"]["closest_edge_pair"]["distance"]
                .as_f64()
                .unwrap()
                > 2.0
        );

        // 3. measure_angle: all 4 modes.
        let rel_ang = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "measure_angle",
                "mode": "relative_orientation",
                "node_id": crate_id,
                "target_node_id": ramp
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("measure_angle relative_orientation");
        assert!((rel_ang["angle_deg"].as_f64().unwrap() - 30.0).abs() < 1e-2);

        let tri_ang = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "measure_angle",
                "mode": "three_points",
                "point_a": [1.0, 0.0, 0.0],
                "point_b": [0.0, 0.0, 0.0],
                "point_c": [0.0, 1.0, 0.0],
                "reference_normal": [0.0, 0.0, 1.0]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("measure_angle three_points");
        assert!((tri_ang["angle_deg"].as_f64().unwrap() - 90.0).abs() < 1e-3);
        assert!((tri_ang["signed_angle_deg"].as_f64().unwrap() - 90.0).abs() < 1e-3);

        let edge_ang = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "measure_angle",
                "mode": "edge_to_edge",
                "edge_a_start": [0.0, 0.0, 0.0],
                "edge_a_end": [1.0, 0.0, 0.0],
                "edge_b_start": [0.0, 0.0, 0.0],
                "edge_b_end": [1.0, 1.0, 0.0]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("measure_angle edge_to_edge");
        assert!((edge_ang["angle_deg"].as_f64().unwrap() - 45.0).abs() < 1e-3);

        let dih_ang = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "measure_angle",
                "mode": "face_dihedral",
                "node_id": crate_id,
                "face_id_a": 0,
                "face_id_b": 2
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("measure_angle face_dihedral");
        assert!(
            (dih_ang["normal_angle_deg"].as_f64().unwrap() - 90.0).abs() < 1e-2
                || (dih_ang["normal_angle_deg"].as_f64().unwrap() - 180.0).abs() < 1e-2
        );

        // 4. align_angle (match_plane) dry_run + apply + Undo/Redo.
        let rot_before = scene.nodes[&NodeId(crate_id)].transform.rotation;
        let undo_before = history.undo_len();
        let dry = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "align_angle",
                "mode": "match_plane",
                "node_id": crate_id,
                "source_axis": "+y",
                "target_node_id": ramp,
                "target_axis": "+y",
                "dry_run": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("align_angle dry_run");
        assert_eq!(dry["dry_run"], json!(true));
        assert_eq!(dry["applied"], json!(false));
        assert_eq!(
            scene.nodes[&NodeId(crate_id)].transform.rotation,
            rot_before
        );
        assert_eq!(history.undo_len(), undo_before);

        let aligned = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "align_angle",
                "mode": "match_plane",
                "node_id": crate_id,
                "source_axis": "+y",
                "target_node_id": ramp,
                "target_axis": "+y"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("align_angle apply");
        assert_eq!(aligned["applied"], json!(true));
        assert!(aligned["resulting_angle_deg"].as_f64().unwrap() < 1e-2);
        let rot_after = scene.nodes[&NodeId(crate_id)].transform.rotation;

        // Verify relative orientation is now 0 deg.
        let rel_after = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "measure_angle",
                "mode": "relative_orientation",
                "node_id": crate_id,
                "target_node_id": ramp
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("relative_orientation after align");
        assert!(rel_after["angle_deg"].as_f64().unwrap() < 1e-2);

        // Undo & Redo roundtrip on align_angle.
        history.undo(&mut scene).expect("undo align_angle");
        assert!(
            (scene.nodes[&NodeId(crate_id)]
                .transform
                .rotation
                .dot(rot_before))
            .abs()
                > 0.9999
        );
        history.redo(&mut scene).expect("redo align_angle");
        assert!(
            (scene.nodes[&NodeId(crate_id)]
                .transform
                .rotation
                .dot(rot_after))
            .abs()
                > 0.9999
        );

        // 5. align_angle (target_angle=45 deg around Z).
        let target_ang = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "align_angle",
                "mode": "target_angle",
                "node_id": crate_id,
                "source_axis": "+y",
                "target_normal": [0.0, 1.0, 0.0],
                "target_angle_deg": 45.0,
                "pivot_axis": [0.0, 0.0, 1.0]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("align_angle target_angle");
        assert!((target_ang["resulting_angle_deg"].as_f64().unwrap() - 45.0).abs() < 1e-2);
    }

    #[test]
    fn sg3_view_renderer_readonly_whitelist_locked_guards_and_mcp_describe() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = tmp_dir();

        let a = create_box(
            &mut scene,
            &mut history,
            "StaticA",
            [1.0, 1.0, 1.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        );
        let b = create_box(
            &mut scene,
            &mut history,
            "MovableB",
            [1.0, 1.0, 1.0],
            [0.5, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        );

        // Lock StaticA: resolving with move_target="source" fails, while move_target="target" moves MovableB!
        execute_tool_call(
            "scene_set_node_locked",
            &json!({ "node_id": a, "locked": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("lock StaticA");

        assert!(execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "resolve_collision",
                "node_id": a,
                "target_node_id": b,
                "move_target": "source"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        // dry_run=true on locked node is allowed for preview.
        let dry_locked = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "resolve_collision",
                "node_id": a,
                "target_node_id": b,
                "move_target": "source",
                "dry_run": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("dry_run on locked source allowed");
        assert_eq!(dry_locked["dry_run"], json!(true));

        // move_target="target" moves unlocked MovableB out of locked StaticA.
        let moved_b = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "resolve_collision",
                "node_id": a,
                "target_node_id": b,
                "move_target": "target"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("resolve moving unlocked target");
        assert_eq!(moved_b["applied"], json!(true));
        assert!((scene.nodes[&NodeId(b)].transform.translation.x - 1.0).abs() < 1e-3);

        // Enable View Renderer read-only mode: all 6 read-only actions succeed; 2 mutating fail.
        scene.view_renderer.active = true;
        for (act, payload) in [
            (
                "measure_distance",
                json!({ "action": "measure_distance", "node_id": a, "target_node_id": b }),
            ),
            (
                "check_collision",
                json!({ "action": "check_collision", "node_id": a, "target_node_id": b }),
            ),
            (
                "measure_angle",
                json!({ "action": "measure_angle", "mode": "relative_orientation", "node_id": a, "target_node_id": b }),
            ),
            (
                "measure_corners",
                json!({ "action": "measure_corners", "node_id": a }),
            ),
            (
                "sweep_collision",
                json!({ "action": "sweep_collision", "node_id": a, "target_node_id": b, "translation": [2.0, 0.0, 0.0] }),
            ),
            (
                "measure_geometry",
                json!({ "action": "measure_geometry", "node_id": a }),
            ),
        ] {
            let ok = execute_tool_call(
                "scene_spatial",
                &payload,
                &mut scene,
                &mut history,
                &export_dir,
            )
            .unwrap_or_else(|e| panic!("read-only {act} should succeed in View Renderer: {e}"));
            assert_eq!(ok["ok"], json!(true));
        }

        for payload in [
            json!({ "action": "resolve_collision", "node_id": a, "target_node_id": b }),
            json!({ "action": "align_angle", "node_id": b, "target_normal": [0.0, 1.0, 0.0] }),
        ] {
            assert!(execute_tool_call(
                "scene_spatial",
                &payload,
                &mut scene,
                &mut history,
                &export_dir,
            )
            .is_err());
        }

        // Verify MCP tools/call describe and resources/read tessel://tools/scene_spatial/<action>.
        for act in [
            "measure_distance",
            "check_collision",
            "resolve_collision",
            "measure_angle",
            "align_angle",
            "measure_corners",
            "sweep_collision",
            "measure_geometry",
        ] {
            let resp = dispatch_mcp_message(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "resources/read",
                    "params": { "uri": format!("tessel://tools/scene_spatial/{act}") }
                }),
                &mut scene,
                &mut history,
                &export_dir,
            )
            .expect("mcp resource reply");
            assert!(
                resp.get("result").is_some(),
                "tessel://tools/scene_spatial/{act} failed: {resp}"
            );
        }
    }
}
