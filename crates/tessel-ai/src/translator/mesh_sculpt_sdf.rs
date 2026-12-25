//! MCP & Direct AI translator handlers for Phase M2 (`§2.1` lanjutan):
//! - `mesh_create_surface_deform` (`quad_sphere` | `half_cylinder` | `beveled_cube`)
//! - `mesh_sdf_cutout` (`box` | `cylinder_fraction` | `sphere_fraction` | `organic` | `thin_slit`)
//! - `mesh_engrave_knife_cut` (`v_groove` | `u_groove` straight & S-curve ribbon)
//! - `mesh_create_surface_relief` (`veins` | `creeping_roots` | `weld_seam` | `emboss`)
//! - `mesh_create_blade` (`flat` | `saber` | `hollow` | `convex` | `dagger` + tip + guard + handle)

use glam::{Mat4, Vec2, Vec3};
use serde_json::{json, Value};
use tessel_core::math::{
    apply_curve_emboss_to_mesh, apply_height_emboss_to_mesh, generate_beveled_cube_mesh,
    generate_blade_mesh, generate_creeping_roots_mesh, generate_half_cylinder_mesh,
    generate_knife_cut_mesh, generate_quad_sphere_mesh, generate_sdf_cutout_mesh,
    generate_surface_veins_mesh, generate_weld_seam_mesh, ridged_vein_noise_3d, BeveledCubeParams,
    BladeFullerParams, BladeGrindKind, BladeParams, BladeSerrationParams, BladeTipKind,
    CreepingRootParams, CutoutFaceAxis, GrooveProfileKind, HalfCylinderParams, KnifeCutParams,
    OrganicCutoutBase, QuadSphereParams, SdfCutoutKind, SdfCutoutParams, VeinProfileKind,
    WeldSeamParams, MAX_BEVEL_EDGE_SEGMENTS, MAX_CRAWL_STEPS, MAX_KNIFE_CUT_POINTS,
    MAX_RELIEF_BRANCH_DEPTH, MAX_SDF_LOCAL_AXIS_RES, MAX_SUPERELLIPSE_K,
    MAX_SURFACE_DEFORM_SUBDIVISIONS, MIN_SUPERELLIPSE_K,
};
use tessel_core::{
    apply_primitive_anchor, check_generated_triangle_limit, validate_mesh_topology, Command,
    GroupPath, HistoryStack, MeshBvh, NodeId, PaletteIndex, PolyMesh, PrimitiveAnchor, SceneState,
    Transform,
};

use super::guards::execute_node_creation;
use super::helpers::{
    parse_opt_bool_default, parse_opt_f32_finite, parse_opt_f32_opt, parse_opt_str, parse_opt_u32,
    parse_opt_usize, parse_opt_vec3, parse_palette_index, parse_rotation_deg,
    resolve_optional_single_node_id,
};
use super::mesh_csg_uv::{effective_node_max_triangles, parse_opt_max_triangles};
use super::mesh_deform_curve::effective_creation_max_triangles;
use crate::error::AiError;

use tessel_core::count_mesh_boundary_edges as count_boundary_edges;

fn parse_anchor(args: &Value, default: PrimitiveAnchor) -> Result<PrimitiveAnchor, AiError> {
    match args.get("anchor") {
        None | Some(Value::Null) => Ok(default),
        Some(Value::String(s)) => {
            match super::helpers::normalize_strict_enum_str(s, "anchor")?.as_str() {
                "bottom" => Ok(PrimitiveAnchor::Bottom),
                "center" => Ok(PrimitiveAnchor::Center),
                "top" => Ok(PrimitiveAnchor::Top),
                other => Err(AiError::InvalidArguments(format!(
                    "unknown 'anchor' '{other}'; expected 'bottom', 'center', or 'top'"
                ))),
            }
        }
        Some(_) => Err(AiError::InvalidArguments(
            "'anchor' must be a string ('bottom', 'center', or 'top')".into(),
        )),
    }
}

fn parse_vec2_array(args: &Value, field: &str, min_len: usize) -> Result<Vec<Vec2>, AiError> {
    let arr = args
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| AiError::InvalidArguments(format!("missing array '{field}'")))?;
    if arr.len() < min_len || arr.len() > MAX_KNIFE_CUT_POINTS {
        return Err(AiError::InvalidArguments(format!(
            "'{field}' must have {min_len}..={MAX_KNIFE_CUT_POINTS} 2D points"
        )));
    }
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let pair = item
            .as_array()
            .ok_or_else(|| AiError::InvalidArguments(format!("'{field}[{i}]' must be [u, v]")))?;
        if pair.len() != 2 {
            return Err(AiError::InvalidArguments(format!(
                "'{field}[{i}]' must have exactly 2 numbers [u, v]"
            )));
        }
        let u = pair[0].as_f64().ok_or_else(|| {
            AiError::InvalidArguments(format!("'{field}[{i}][0]' must be a number"))
        })? as f32;
        let v = pair[1].as_f64().ok_or_else(|| {
            AiError::InvalidArguments(format!("'{field}[{i}][1]' must be a number"))
        })? as f32;
        if !u.is_finite() || !v.is_finite() {
            return Err(AiError::InvalidArguments(format!(
                "'{field}[{i}]' must be finite"
            )));
        }
        out.push(Vec2::new(u, v));
    }
    Ok(out)
}

fn parse_vec3_array(args: &Value, field: &str, min_len: usize) -> Result<Vec<Vec3>, AiError> {
    let arr = args
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| AiError::InvalidArguments(format!("missing array '{field}'")))?;
    if arr.len() < min_len || arr.len() > MAX_KNIFE_CUT_POINTS {
        return Err(AiError::InvalidArguments(format!(
            "'{field}' must have {min_len}..={MAX_KNIFE_CUT_POINTS} 3D points"
        )));
    }
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let triple = item.as_array().ok_or_else(|| {
            AiError::InvalidArguments(format!("'{field}[{i}]' must be [x, y, z]"))
        })?;
        if triple.len() != 3 {
            return Err(AiError::InvalidArguments(format!(
                "'{field}[{i}]' must have exactly 3 numbers [x, y, z]"
            )));
        }
        let x = triple[0].as_f64().ok_or_else(|| {
            AiError::InvalidArguments(format!("'{field}[{i}][0]' must be a number"))
        })? as f32;
        let y = triple[1].as_f64().ok_or_else(|| {
            AiError::InvalidArguments(format!("'{field}[{i}][1]' must be a number"))
        })? as f32;
        let z = triple[2].as_f64().ok_or_else(|| {
            AiError::InvalidArguments(format!("'{field}[{i}][2]' must be a number"))
        })? as f32;
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return Err(AiError::InvalidArguments(format!(
                "'{field}[{i}]' must be finite"
            )));
        }
        out.push(Vec3::new(x, y, z));
    }
    Ok(out)
}

fn parse_f32_array(args: &Value, field: &str, min_len: usize) -> Result<Vec<f32>, AiError> {
    let arr = args
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| AiError::InvalidArguments(format!("missing array '{field}'")))?;
    if arr.len() < min_len || arr.len() > MAX_KNIFE_CUT_POINTS {
        return Err(AiError::InvalidArguments(format!(
            "'{field}' must have {min_len}..={MAX_KNIFE_CUT_POINTS} numbers"
        )));
    }
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let v = item
            .as_f64()
            .ok_or_else(|| AiError::InvalidArguments(format!("'{field}[{i}]' must be a number")))?
            as f32;
        if !v.is_finite() || v <= 0.0 {
            return Err(AiError::InvalidArguments(format!(
                "'{field}[{i}]' must be finite and > 0"
            )));
        }
        out.push(v);
    }
    Ok(out)
}

fn parse_opt_vec2_default(
    args: &Value,
    field: &str,
    default: [f32; 2],
) -> Result<[f32; 2], AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Array(a)) if a.len() == 2 => {
            let u = a[0].as_f64().ok_or_else(|| {
                AiError::InvalidArguments(format!("'{field}[0]' must be a number"))
            })? as f32;
            let v = a[1].as_f64().ok_or_else(|| {
                AiError::InvalidArguments(format!("'{field}[1]' must be a number"))
            })? as f32;
            if !u.is_finite() || !v.is_finite() {
                return Err(AiError::InvalidArguments(format!(
                    "'{field}' must be finite"
                )));
            }
            Ok([u, v])
        }
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{field}' must be [u, v]"
        ))),
    }
}

fn parse_palette_field(args: &Value, field: &str, default: u8) -> Result<PaletteIndex, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => PaletteIndex::new(default).map_err(AiError::Core),
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments(format!("'{field}' must be an integer in 1..=255"))
            })?;
            if !(1..=255).contains(&raw) {
                return Err(AiError::InvalidArguments(format!(
                    "'{field}' must be in 1..=255"
                )));
            }
            PaletteIndex::new(raw as u8).map_err(AiError::Core)
        }
    }
}

/// Returns `true` when `mesh` is an axis-aligned rectangular box whose faces are axis-aligned
/// and whose vertices lie on the 6 planes of its own AABB (`IM-10` non-destructive host guard).
fn is_axis_aligned_box_mesh(mesh: &PolyMesh) -> bool {
    if mesh.vertices.len() < 8 || mesh.faces.len() < 6 || mesh.triangle_count() > 12 {
        return false;
    }
    let (lo, hi) = mesh.bounds();
    let ext = hi - lo;
    if ext.min_element() <= 1e-5 {
        return false;
    }
    let tol = ext.max_element() * 1e-3 + 1e-4;
    for &v in &mesh.vertices {
        let on_x = (v.x - lo.x).abs() <= tol || (v.x - hi.x).abs() <= tol;
        let on_y = (v.y - lo.y).abs() <= tol || (v.y - hi.y).abs() <= tol;
        let on_z = (v.z - lo.z).abs() <= tol || (v.z - hi.z).abs() <= tol;
        if !(on_x && on_y && on_z) {
            return false;
        }
    }
    for face in &mesh.faces {
        if face.vertices.len() < 3 {
            return false;
        }
        let (Some(&p0), Some(&p1), Some(&p2)) = (
            mesh.vertices.get(face.vertices[0]),
            mesh.vertices.get(face.vertices[1]),
            mesh.vertices.get(face.vertices[2]),
        ) else {
            return false;
        };
        let n = (p1 - p0).cross(p2 - p0).normalize_or_zero();
        if n.length_squared() < 1e-6 || n.abs().max_element() < 0.995 {
            return false;
        }
    }
    true
}

fn parse_optional_transform_patch(
    args: &Value,
    base: Transform,
) -> Result<Option<Transform>, AiError> {
    let pos = parse_opt_vec3(args, "position")?;
    let rot = if args.get("rotation_deg").is_some_and(|v| !v.is_null()) {
        Some(parse_rotation_deg(args)?)
    } else {
        None
    };
    let sc = parse_opt_vec3(args, "scale")?;
    if pos.is_none() && rot.is_none() && sc.is_none() {
        return Ok(None);
    }
    let mut transform = base;
    if let Some(p) = pos {
        transform.translation = p;
    }
    if let Some(r) = rot {
        transform.rotation = r;
    }
    if let Some(s) = sc {
        transform.scale = s;
    }
    Ok(Some(transform))
}

#[allow(clippy::too_many_arguments)]
fn commit_new_or_replaced_mesh_with_transform(
    args: &Value,
    default_name: &str,
    mesh: PolyMesh,
    replace_node_id: Option<NodeId>,
    default_new_transform: Option<Transform>,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<NodeId, AiError> {
    if let Some(nid) = replace_node_id {
        let base_tr = scene
            .nodes
            .get(&nid)
            .map(|n| n.transform)
            .unwrap_or_default();
        let replace_cmd = Command::ReplaceLowPolyMesh {
            node_id: nid,
            mesh: Box::new(mesh),
        };
        if let Some(transform) = parse_optional_transform_patch(args, base_tr)? {
            history.execute(
                scene,
                Command::Transaction(vec![
                    replace_cmd,
                    Command::SetNodeTransform {
                        node_id: nid,
                        transform,
                    },
                ]),
            )?;
        } else {
            history.execute(scene, replace_cmd)?;
        }
        Ok(nid)
    } else {
        let name = parse_opt_str(args, "name")?
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_name)
            .to_string();
        let import_cmd = Command::ImportLowPolyMesh {
            name,
            mesh: Box::new(mesh),
        };
        let base_tr = default_new_transform.unwrap_or_default();
        let transform_opt =
            parse_optional_transform_patch(args, base_tr)?.or(default_new_transform);
        if let Some(transform) = transform_opt {
            let predicted_id = NodeId(scene.next_node_id());
            let create_cmd = if scene.is_studio_workspace() {
                let resolved_child = target_group
                    .filter(|gp| gp.is_studio_direct_child_group())
                    .cloned()
                    .or_else(|| {
                        scene.selected_node.and_then(|nid| {
                            tessel_core::resolve_studio_child_group_for_node(scene, nid)
                        })
                    })
                    .ok_or_else(|| {
                        AiError::Core(tessel_core::CoreError::StudioHierarchyViolation(
                            "TesselStudio requires creating objects inside a registered Child Group ('group-scenes/<main>/<child>'); select a Child Group or pass group_path via tessel_change".into(),
                        ))
                    })?;
                Command::CreateInStudioChildGroup {
                    child_group_path: resolved_child,
                    parent_node: None,
                    command: Box::new(import_cmd),
                }
            } else {
                import_cmd
            };
            history.execute(
                scene,
                Command::Transaction(vec![
                    create_cmd,
                    Command::SetNodeTransform {
                        node_id: predicted_id,
                        transform,
                    },
                ]),
            )?;
            Ok(predicted_id)
        } else {
            execute_node_creation(history, scene, import_cmd, target_group, None)?;
            scene
                .selected_node
                .ok_or_else(|| AiError::InvalidArguments("failed to create low-poly mesh".into()))
        }
    }
}

fn commit_new_or_replaced_mesh(
    args: &Value,
    default_name: &str,
    mesh: PolyMesh,
    replace_node_id: Option<NodeId>,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<NodeId, AiError> {
    commit_new_or_replaced_mesh_with_transform(
        args,
        default_name,
        mesh,
        replace_node_id,
        None,
        scene,
        history,
        target_group,
    )
}

pub(super) fn execute_create_surface_deform(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let kind_raw = parse_opt_str(args, "kind")?.unwrap_or("quad_sphere");
    let kind = super::helpers::normalize_strict_enum_str(kind_raw, "kind")?;
    let material = parse_palette_index(args, 4)?;
    let max_triangles =
        effective_creation_max_triangles(scene, target_group, parse_opt_max_triangles(args)?);
    let anchor = parse_anchor(args, PrimitiveAnchor::Bottom)?;

    let (mut mesh, default_name) = match kind.as_str() {
        "quad_sphere" | "sphere" => {
            let radius = parse_opt_f32_finite(args, "radius", 0.5)?;
            let subdivisions = parse_opt_u32(args, "subdivisions", 8)?;
            if !(1..=MAX_SURFACE_DEFORM_SUBDIVISIONS).contains(&subdivisions) {
                return Err(AiError::InvalidArguments(format!(
                    "'subdivisions' must be in 1..={MAX_SURFACE_DEFORM_SUBDIVISIONS}"
                )));
            }
            let morph = parse_opt_f32_finite(args, "morph", 1.0)?;
            if !(0.0..=1.0).contains(&morph) {
                return Err(AiError::InvalidArguments(
                    "'morph' must be in 0.0..=1.0".into(),
                ));
            }
            let smooth_shading = parse_opt_bool_default(args, "smooth_shading", true)?;
            let m = generate_quad_sphere_mesh(&QuadSphereParams {
                center: Vec3::ZERO,
                radius,
                subdivisions,
                morph,
                material,
                smooth_shading,
                max_triangles,
            })?;
            (m, "QuadSphere")
        }
        "half_cylinder" | "half-cylinder" => {
            let radius = parse_opt_f32_finite(args, "radius", 0.5)?;
            let height = parse_opt_f32_finite(args, "height", 1.0)?;
            let radial_subdivisions = parse_opt_u32(args, "subdivisions", 8)?;
            let height_subdivisions = parse_opt_u32(args, "height_subdivisions", 1)?;
            if !(1..=MAX_SURFACE_DEFORM_SUBDIVISIONS).contains(&radial_subdivisions)
                || !(1..=MAX_SURFACE_DEFORM_SUBDIVISIONS).contains(&height_subdivisions)
            {
                return Err(AiError::InvalidArguments(format!(
                    "'subdivisions' and 'height_subdivisions' must be in 1..={MAX_SURFACE_DEFORM_SUBDIVISIONS}"
                )));
            }
            let morph = parse_opt_f32_finite(args, "morph", 1.0)?;
            if !(0.0..=1.0).contains(&morph) {
                return Err(AiError::InvalidArguments(
                    "'morph' must be in 0.0..=1.0".into(),
                ));
            }
            let m = generate_half_cylinder_mesh(&HalfCylinderParams {
                center: Vec3::ZERO,
                radius,
                height,
                radial_subdivisions,
                height_subdivisions,
                morph,
                material,
                max_triangles,
            })?;
            (m, "HalfCylinder")
        }
        "beveled_cube" | "bevel_cube" | "beveled-cube" => {
            let half_extents =
                parse_opt_vec3(args, "half_extents")?.unwrap_or_else(|| Vec3::splat(0.5));
            if half_extents.min_element() <= 1e-5 {
                return Err(AiError::InvalidArguments(
                    "'half_extents' components must be finite and > 0".into(),
                ));
            }
            let bevel_radius = parse_opt_f32_finite(args, "bevel_radius", 0.12)?;
            if bevel_radius < 0.0 {
                return Err(AiError::InvalidArguments(
                    "'bevel_radius' must be >= 0.0".into(),
                ));
            }
            let profile_k = parse_opt_f32_finite(args, "profile_k", 2.0)?;
            if !(MIN_SUPERELLIPSE_K..=MAX_SUPERELLIPSE_K).contains(&profile_k) {
                return Err(AiError::InvalidArguments(format!(
                    "'profile_k' must be in {MIN_SUPERELLIPSE_K}..={MAX_SUPERELLIPSE_K}"
                )));
            }
            let edge_segments = parse_opt_u32(args, "edge_segments", 3)?;
            if edge_segments > MAX_BEVEL_EDGE_SEGMENTS {
                return Err(AiError::InvalidArguments(format!(
                    "'edge_segments' must be in 0..={MAX_BEVEL_EDGE_SEGMENTS}"
                )));
            }
            let m = generate_beveled_cube_mesh(&BeveledCubeParams {
                center: Vec3::ZERO,
                half_extents,
                bevel_radius,
                profile_k,
                edge_segments,
                material,
                max_triangles,
            })?;
            (m, "BeveledCube")
        }
        other => {
            return Err(AiError::InvalidArguments(format!(
                "unsupported 'kind' '{other}'; expected 'quad_sphere', 'half_cylinder', or 'beveled_cube'"
            )));
        }
    };

    apply_primitive_anchor(&mut mesh, anchor);
    let node_id =
        commit_new_or_replaced_mesh(args, default_name, mesh, None, scene, history, target_group)?;
    let (verts, faces, tris, watertight, bounds) = scene
        .lowpoly_meshes
        .get(&node_id)
        .map(|m| {
            let rep = validate_mesh_topology(m);
            let bnd = count_boundary_edges(m);
            let (lo, hi) = m.bounds();
            (
                m.vertices.len(),
                m.faces.len(),
                rep.triangle_count,
                rep.non_manifold_edges == 0 && bnd == 0,
                json!({ "min": lo.to_array(), "max": hi.to_array() }),
            )
        })
        .unwrap_or((0, 0, 0, false, json!(null)));

    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "kind": kind,
        "vertices": verts,
        "faces": faces,
        "triangles": tris,
        "is_watertight": watertight,
        "bounds": bounds,
    }))
}

pub(super) fn execute_sdf_cutout(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let replace_node_id = resolve_optional_single_node_id(args, "node_id", "node_name", scene)?;
    if let Some(nid) = replace_node_id {
        let Some(existing) = scene.lowpoly_meshes.get(&nid) else {
            return Err(AiError::InvalidArguments(format!(
                "node {} is not a Low-Poly mesh",
                nid.0
            )));
        };
        if !is_axis_aligned_box_mesh(existing) {
            return Err(AiError::InvalidArguments(format!(
                "node {} is not an axis-aligned box host; refusing destructive overwrite of existing geometry with a regenerated cutout box (omit 'node_id' to create a new cutout box or use CSG boolean)",
                nid.0
            )));
        }
    }

    let (default_center, default_extents) = replace_node_id
        .and_then(|nid| scene.lowpoly_meshes.get(&nid))
        .map(|m| {
            let (lo, hi) = m.bounds();
            ((lo + hi) * 0.5, ((hi - lo) * 0.5).max(Vec3::splat(0.05)))
        })
        .unwrap_or((Vec3::ZERO, Vec3::splat(1.0)));

    let host_center = parse_opt_vec3(args, "host_center")?.unwrap_or(default_center);
    let host_half_extents = parse_opt_vec3(args, "host_half_extents")?.unwrap_or(default_extents);
    if host_half_extents.min_element() <= 1e-4 {
        return Err(AiError::InvalidArguments(
            "'host_half_extents' components must be finite and > 0".into(),
        ));
    }
    let smooth_k = parse_opt_f32_finite(args, "smooth_k", 0.0)?;
    if smooth_k < 0.0 {
        return Err(AiError::InvalidArguments(
            "'smooth_k' must be >= 0.0".into(),
        ));
    }
    let local_resolution = parse_opt_usize(args, "resolution", 16)?;
    if !(8..=MAX_SDF_LOCAL_AXIS_RES).contains(&local_resolution) {
        return Err(AiError::InvalidArguments(format!(
            "'resolution' must be in 8..={MAX_SDF_LOCAL_AXIS_RES}"
        )));
    }
    let material = parse_palette_index(args, 4)?;
    let explicit_max = parse_opt_max_triangles(args)?;
    let max_triangles = replace_node_id
        .map(|nid| effective_node_max_triangles(scene, nid, explicit_max))
        .unwrap_or_else(|| effective_creation_max_triangles(scene, target_group, explicit_max));

    let cutout_kind_raw = parse_opt_str(args, "cutout_kind")?.ok_or_else(|| {
        AiError::InvalidArguments(
            "missing string 'cutout_kind' ('box', 'cylinder_fraction', 'sphere_fraction', 'organic', or 'thin_slit')"
                .into(),
        )
    })?;
    let face_axis = match parse_opt_str(args, "face_axis")? {
        None => CutoutFaceAxis::PosZ,
        Some(raw) => CutoutFaceAxis::parse(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "invalid 'face_axis' '{raw}'; expected +x|-x|+y|-y|+z|-z"
            ))
        })?,
    };

    let cutout = match super::helpers::normalize_strict_enum_str(cutout_kind_raw, "cutout_kind")?
        .as_str()
    {
        "box" => {
            let center = parse_opt_vec3(args, "cutout_center")?
                .unwrap_or_else(|| Vec3::new(0.0, 0.0, host_half_extents.z));
            let half_extents = parse_opt_vec3(args, "cutout_half_extents")?
                .unwrap_or_else(|| (host_half_extents * 0.25).max(Vec3::splat(0.1)));
            let corner_radius = parse_opt_f32_finite(args, "corner_radius", 0.0)?;
            SdfCutoutKind::Box {
                center,
                half_extents,
                corner_radius,
            }
        }
        "cylinder_fraction" => {
            let center_uv = parse_opt_vec2_default(args, "center_uv", [0.0, 0.0])?;
            let radius = parse_opt_f32_finite(args, "radius", 0.35)?;
            let fraction = parse_opt_f32_finite(args, "fraction", 0.5)?;
            let axis_length = parse_opt_f32_finite(args, "axis_length", host_half_extents.y * 1.5)?;
            SdfCutoutKind::CylinderFraction {
                face_axis,
                center_uv,
                radius,
                fraction,
                axis_length,
            }
        }
        "sphere_fraction" => {
            let center_uv = parse_opt_vec2_default(args, "center_uv", [0.0, 0.0])?;
            let radius = parse_opt_f32_finite(args, "radius", 0.35)?;
            let fraction = parse_opt_f32_finite(args, "fraction", 0.5)?;
            SdfCutoutKind::SphereFraction {
                face_axis,
                center_uv,
                radius,
                fraction,
            }
        }
        "organic" => {
            let noise_amplitude = parse_opt_f32_finite(args, "noise_amplitude", 0.08)?;
            let noise_frequency = parse_opt_f32_finite(args, "noise_frequency", 2.5)?;
            let octaves = parse_opt_u32(args, "octaves", 3)?;
            let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(42);
            let base = if args.get("curve_points").is_some_and(|v| !v.is_null()) {
                let points = parse_vec3_array(args, "curve_points", 2)?;
                let radii = if args.get("radii").is_some_and(|v| !v.is_null()) {
                    parse_f32_array(args, "radii", 1)?
                } else {
                    vec![parse_opt_f32_finite(args, "radius", 0.25)?]
                };
                OrganicCutoutBase::SplineSwept { points, radii }
            } else {
                let center = parse_opt_vec3(args, "cutout_center")?
                    .unwrap_or_else(|| Vec3::new(0.0, 0.0, host_half_extents.z));
                let radius = parse_opt_f32_finite(args, "radius", 0.35)?;
                OrganicCutoutBase::Sphere { center, radius }
            };
            SdfCutoutKind::Organic {
                base: Box::new(base),
                noise_amplitude,
                noise_frequency,
                octaves,
                seed,
            }
        }
        "thin_slit" => {
            let curve_points = if args.get("curve_points").is_some_and(|v| !v.is_null()) {
                parse_vec3_array(args, "curve_points", 2)?
            } else {
                let (u_ax, _, n_ax) = face_axis.basis();
                let u_ext = u_ax.abs().dot(host_half_extents);
                let face_d = face_axis.face_coord(host_half_extents);
                vec![
                    u_ax * (-u_ext * 0.4) + n_ax * face_d,
                    u_ax * (u_ext * 0.4) + n_ax * face_d,
                ]
            };
            let slit_width = parse_opt_f32_finite(args, "slit_width", 0.08)?;
            let depth = parse_opt_f32_finite(args, "depth", 0.2)?;
            SdfCutoutKind::ThinSlit {
                curve_points,
                slit_width,
                depth,
            }
        }
        other => {
            return Err(AiError::InvalidArguments(format!(
                "unsupported 'cutout_kind' '{other}'; expected 'box', 'cylinder_fraction', 'sphere_fraction', 'organic', or 'thin_slit'"
            )));
        }
    };

    let res = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center,
        host_half_extents,
        cutout,
        smooth_k,
        local_resolution,
        material,
        max_triangles,
    })?;

    let node_id = commit_new_or_replaced_mesh(
        args,
        "SdfCutoutBox",
        res.mesh,
        replace_node_id,
        scene,
        history,
        target_group,
    )?;

    let (verts, faces, tris, watertight) = scene
        .lowpoly_meshes
        .get(&node_id)
        .map(|m| {
            let rep = validate_mesh_topology(m);
            let bnd = count_boundary_edges(m);
            (
                m.vertices.len(),
                m.faces.len(),
                rep.triangle_count,
                rep.non_manifold_edges == 0 && bnd == 0,
            )
        })
        .unwrap_or((0, 0, 0, false));

    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "cutout_kind": cutout_kind_raw,
        "opening_metric": res.opening_metric,
        "local_cell_size": res.local_cell_size,
        "grid_dims": res.grid_dims,
        "vertices": verts,
        "faces": faces,
        "triangles": tris,
        "is_watertight": watertight,
    }))
}

pub(super) fn execute_engrave_knife_cut(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let replace_node_id = resolve_optional_single_node_id(args, "node_id", "node_name", scene)?;
    if let Some(nid) = replace_node_id {
        let Some(existing) = scene.lowpoly_meshes.get(&nid) else {
            return Err(AiError::InvalidArguments(format!(
                "node {} is not a Low-Poly mesh",
                nid.0
            )));
        };
        if !is_axis_aligned_box_mesh(existing) {
            return Err(AiError::InvalidArguments(format!(
                "node {} is not an axis-aligned box host; refusing destructive overwrite of existing geometry with a regenerated cutout box (omit 'node_id' to create a new cutout box or use CSG boolean)",
                nid.0
            )));
        }
    }

    let (default_center, default_extents) = replace_node_id
        .and_then(|nid| scene.lowpoly_meshes.get(&nid))
        .map(|m| {
            let (lo, hi) = m.bounds();
            ((lo + hi) * 0.5, ((hi - lo) * 0.5).max(Vec3::splat(0.05)))
        })
        .unwrap_or((Vec3::ZERO, Vec3::splat(0.5)));

    let host_center = parse_opt_vec3(args, "host_center")?.unwrap_or(default_center);
    let host_half_extents = parse_opt_vec3(args, "host_half_extents")?.unwrap_or(default_extents);
    let face_axis = match parse_opt_str(args, "face_axis")? {
        None => CutoutFaceAxis::PosZ,
        Some(raw) => CutoutFaceAxis::parse(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "invalid 'face_axis' '{raw}'; expected +x|-x|+y|-y|+z|-z"
            ))
        })?,
    };
    let points_2d = parse_vec2_array(args, "points_2d", 2)?;
    let profile = match parse_opt_str(args, "profile")? {
        None => GrooveProfileKind::VGroove,
        Some(raw) => GrooveProfileKind::parse(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unsupported 'profile' '{raw}'; expected 'v_groove' or 'u_groove'"
            ))
        })?,
    };
    let max_depth = parse_opt_f32_finite(args, "max_depth", 0.06)?;
    let half_width = parse_opt_f32_opt(args, "half_width")?;
    let blade_angle_deg = parse_opt_f32_finite(args, "blade_angle_deg", 60.0)?;
    let tip_taper = parse_opt_f32_finite(args, "tip_taper", 0.15)?;
    let lip_ridge_height = parse_opt_f32_finite(args, "lip_ridge_height", 0.0)?;
    let subdivisions_per_segment = parse_opt_u32(args, "subdivisions_per_segment", 4)?;
    let material = parse_palette_index(args, 4)?;
    let explicit_max = parse_opt_max_triangles(args)?;
    let max_triangles = replace_node_id
        .map(|nid| effective_node_max_triangles(scene, nid, explicit_max))
        .unwrap_or_else(|| effective_creation_max_triangles(scene, target_group, explicit_max));

    let res = generate_knife_cut_mesh(&KnifeCutParams {
        host_center,
        host_half_extents,
        face_axis,
        points_2d,
        profile,
        max_depth,
        half_width,
        blade_angle_deg,
        tip_taper,
        lip_ridge_height,
        subdivisions_per_segment,
        material,
        max_triangles,
    })?;

    let node_id = commit_new_or_replaced_mesh(
        args,
        "EngravedBlock",
        res.mesh,
        replace_node_id,
        scene,
        history,
        target_group,
    )?;

    let (verts, faces, tris, creases) = scene
        .lowpoly_meshes
        .get(&node_id)
        .map(|m| {
            (
                m.vertices.len(),
                m.faces.len(),
                m.triangle_count(),
                m.crease_edges.len(),
            )
        })
        .unwrap_or((0, 0, 0, 0));

    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "profile": profile.as_str(),
        "groove_length": res.groove_length,
        "effective_half_width": res.effective_half_width,
        "ribbon_segments": res.ribbon_segments,
        "vertices": verts,
        "faces": faces,
        "triangles": tris,
        "crease_edges": creases,
    }))
}

pub(super) fn execute_create_surface_relief(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let kind_raw = parse_opt_str(args, "kind")?.unwrap_or("creeping_roots");
    let kind = super::helpers::normalize_strict_enum_str(kind_raw, "kind")?;
    let target_id =
        resolve_optional_single_node_id(args, "target_node_id", "target_node_name", scene)?;
    let host_mesh = match target_id {
        Some(tid) => {
            let m = scene.lowpoly_meshes.get(&tid).ok_or_else(|| {
                AiError::InvalidArguments(format!("target node {} is not a Low-Poly mesh", tid.0))
            })?;
            Some(m.clone())
        }
        None => None,
    };
    let material = parse_palette_index(args, 4)?;
    let max_triangles =
        effective_creation_max_triangles(scene, target_group, parse_opt_max_triangles(args)?);

    match kind.as_str() {
        "creeping_roots" | "roots" | "vines" | "veins" => {
            let start_point = parse_opt_vec3(args, "start_point")?
                .unwrap_or_else(|| Vec3::new(0.0, 0.0, 0.5));
            let start_direction =
                parse_opt_vec3(args, "direction")?.unwrap_or(Vec3::Y);
            let base_radius = parse_opt_f32_finite(args, "base_radius", 0.035)?;
            let taper_exponent = parse_opt_f32_finite(args, "taper_exponent", 0.65)?;
            let step_size = parse_opt_f32_finite(args, "step_size", 0.08)?;
            let steps = parse_opt_usize(args, "steps", 14)?;
            if !(1..=MAX_CRAWL_STEPS).contains(&steps) {
                return Err(AiError::InvalidArguments(format!(
                    "'steps' must be in 1..={MAX_CRAWL_STEPS}"
                )));
            }
            let branch_depth = parse_opt_u32(args, "branch_depth", 2)?;
            if branch_depth > MAX_RELIEF_BRANCH_DEPTH {
                return Err(AiError::InvalidArguments(format!(
                    "'branch_depth' must be in 0..={MAX_RELIEF_BRANCH_DEPTH}"
                )));
            }
            let branch_angle_deg = parse_opt_f32_finite(args, "branch_angle_deg", 28.0)?;
            let branch_ratio = parse_opt_f32_finite(args, "branch_ratio", 0.5)?;
            let embed_fraction = parse_opt_f32_finite(
                args,
                "embed_fraction",
                if kind == "veins" { 0.45 } else { 0.25 },
            )?;
            let radial_sides = parse_opt_usize(args, "radial_sides", 6)?;
            let curl_strength = parse_opt_f32_finite(args, "curl_strength", 0.18)?;
            let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(42);

            let crawl_params = CreepingRootParams {
                start_point,
                start_direction,
                base_radius,
                taper_exponent,
                step_size,
                steps,
                branch_depth,
                branch_angle_deg,
                branch_ratio,
                embed_fraction,
                radial_sides,
                curl_strength,
                seed,
                material,
                max_triangles,
            };
            let res = if kind == "veins" {
                generate_surface_veins_mesh(
                    host_mesh.as_deref(),
                    &crawl_params,
                    VeinProfileKind::Cosine,
                )?
            } else {
                generate_creeping_roots_mesh(host_mesh.as_deref(), &crawl_params)?
            };
            let default_name = if kind == "veins" {
                "SurfaceVeins"
            } else {
                "CreepingRoots"
            };
            let node_id = commit_new_or_replaced_mesh(
                args,
                default_name,
                res.mesh,
                None,
                scene,
                history,
                target_group,
            )?;
            let (verts, faces, tris) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| (m.vertices.len(), m.faces.len(), m.triangle_count()))
                .unwrap_or((0, 0, 0));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "kind": kind,
                "branch_count": res.branch_count,
                "point_count": res.point_count,
                "vertices": verts,
                "faces": faces,
                "triangles": tris,
            }))
        }
        "weld_seam" => {
            let points = parse_vec3_array(args, "points_3d", 2)?;
            let surface_normal = parse_opt_vec3(args, "surface_normal")?.unwrap_or(Vec3::Y);
            let base_radius = parse_opt_f32_finite(args, "base_radius", 0.02)?;
            let ripple_amplitude = parse_opt_f32_finite(args, "ripple_amplitude", 0.25)?;
            let ripple_frequency = parse_opt_f32_finite(args, "ripple_frequency", 8.0)?;
            let embed_fraction = parse_opt_f32_finite(args, "embed_fraction", 0.25)?;
            let radial_sides = parse_opt_usize(args, "radial_sides", 6)?;
            let res = generate_weld_seam_mesh(&WeldSeamParams {
                points,
                surface_normal,
                base_radius,
                ripple_amplitude,
                ripple_frequency,
                embed_fraction,
                radial_sides,
                material,
                max_triangles,
            })?;
            let node_id = commit_new_or_replaced_mesh(
                args,
                "WeldSeam",
                res.mesh,
                None,
                scene,
                history,
                target_group,
            )?;
            let (verts, faces, tris) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| (m.vertices.len(), m.faces.len(), m.triangle_count()))
                .unwrap_or((0, 0, 0));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "kind": "weld_seam",
                "branch_count": res.branch_count,
                "point_count": res.point_count,
                "vertices": verts,
                "faces": faces,
                "triangles": tris,
            }))
        }
        "emboss" => {
            let Some(host) = host_mesh else {
                return Err(AiError::InvalidArguments(
                    "'emboss' requires 'target_node_id' or 'target_node_name'".into(),
                ));
            };
            let height = parse_opt_f32_finite(args, "height", 0.04)?;
            let replace_in_place = parse_opt_bool_default(args, "in_place", false)?;
            let hard_limit = if replace_in_place {
                target_id
                    .map(|tid| effective_node_max_triangles(scene, tid, max_triangles))
                    .unwrap_or(max_triangles)
            } else {
                max_triangles
            };

            let target_world = target_id
                .map(|tid| scene.node_world_matrix(tid))
                .unwrap_or(Mat4::IDENTITY);
            let has_points_3d = args.get("points_3d").is_some_and(|v| !v.is_null());

            let embossed = if has_points_3d {
                let raw_points = parse_vec3_array(args, "points_3d", 1)?;
                let bvh = MeshBvh::from_mesh(&host);
                let avg_dist = |pts: &[Vec3]| -> f32 {
                    let sum: f32 = pts
                        .iter()
                        .map(|&p| {
                            bvh.closest_point(p)
                                .map(|(cp, _)| cp.distance(p))
                                .unwrap_or(f32::INFINITY)
                        })
                        .sum();
                    sum / (pts.len().max(1) as f32)
                };
                let (local_points, used_world_space) = if target_world.determinant().abs() > 1e-8 {
                    let inv_world = target_world.inverse();
                    let transformed: Vec<Vec3> = raw_points
                        .iter()
                        .map(|&p| inv_world.transform_point3(p))
                        .collect();
                    let d_local = avg_dist(&raw_points);
                    let d_world = avg_dist(&transformed);
                    if d_world + 1e-4 < d_local {
                        (transformed, true)
                    } else {
                        (raw_points, false)
                    }
                } else {
                    (raw_points, false)
                };

                let (bmin, bmax) = host.bounds();
                let default_radius = ((bmax - bmin).max_element() * 0.12).clamp(0.015, 0.25);
                let mut radius = if args.get("base_radius").is_some_and(|v| !v.is_null()) {
                    let r = parse_opt_f32_finite(args, "base_radius", default_radius)?;
                    if r <= 1e-5 {
                        return Err(AiError::InvalidArguments(
                            "'base_radius' must be finite and > 0".into(),
                        ));
                    }
                    r
                } else {
                    default_radius
                };
                if used_world_space && args.get("base_radius").is_some_and(|v| !v.is_null()) {
                    let (scale, _, _) = tessel_core::safe_decompose_trs(target_world);
                    let avg_scale = ((scale.x.abs() + scale.y.abs() + scale.z.abs()) / 3.0)
                        .max(1e-4);
                    radius /= avg_scale;
                }
                apply_curve_emboss_to_mesh(&host, &local_points, height, radius, hard_limit)?
            } else {
                let freq = parse_opt_f32_finite(args, "noise_frequency", 3.0)?;
                let power = parse_opt_f32_finite(args, "ridge_power", 6.0)?;
                let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(42);
                apply_height_emboss_to_mesh(&host, height, |uv| {
                    ridged_vein_noise_3d(Vec3::new(uv.x, uv.y, 0.0), freq, power, seed)
                })?
            };
            check_generated_triangle_limit(
                "surface_relief_emboss",
                embossed.triangle_count(),
                hard_limit,
            )?;

            let effective_group = target_group.cloned().or_else(|| {
                if !replace_in_place && scene.is_studio_workspace() {
                    target_id.and_then(|tid| {
                        tessel_core::resolve_studio_child_group_for_node(scene, tid)
                    })
                } else {
                    None
                }
            });
            let inherited_transform = if !replace_in_place {
                let parent_world = if scene.is_studio_workspace() {
                    let child_gp = effective_group
                        .as_ref()
                        .filter(|gp| gp.is_studio_direct_child_group())
                        .cloned()
                        .or_else(|| {
                            scene.selected_node.and_then(|nid| {
                                tessel_core::resolve_studio_child_group_for_node(scene, nid)
                            })
                        });
                    child_gp
                        .and_then(|gp| {
                            scene.nodes.values().find_map(|n| {
                                (tessel_core::is_node_studio_child_group_root(scene, n.id).as_ref()
                                    == Some(&gp))
                                .then(|| scene.node_world_matrix(n.id))
                            })
                        })
                        .unwrap_or(Mat4::IDENTITY)
                } else {
                    Mat4::IDENTITY
                };
                let local_mat = if parent_world.determinant().abs() > 1e-8 {
                    parent_world.inverse() * target_world
                } else {
                    target_world
                };
                let (scale, rot, translation) = tessel_core::safe_decompose_trs(local_mat);
                Some(Transform {
                    translation,
                    rotation: tessel_core::safe_quat_normalize(rot),
                    scale,
                })
            } else {
                None
            };

            let replace_id = if replace_in_place { target_id } else { None };
            let node_id = commit_new_or_replaced_mesh_with_transform(
                args,
                "EmbossedSurface",
                embossed,
                replace_id,
                inherited_transform,
                scene,
                history,
                effective_group.as_ref(),
            )?;
            let (verts, faces, tris) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| (m.vertices.len(), m.faces.len(), m.triangle_count()))
                .unwrap_or((0, 0, 0));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "kind": "emboss",
                "localized": has_points_3d,
                "branch_count": 0,
                "vertices": verts,
                "faces": faces,
                "triangles": tris,
            }))
        }
        other => Err(AiError::InvalidArguments(format!(
            "unsupported 'kind' '{other}'; expected 'creeping_roots', 'veins', 'weld_seam', or 'emboss'"
        ))),
    }
}

pub(super) fn execute_create_blade(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let defaults = BladeParams::default();
    let length = parse_opt_f32_finite(args, "length", defaults.length)?;
    let width = parse_opt_f32_finite(args, "width", defaults.width)?;
    let spine_thickness = parse_opt_f32_finite(args, "spine_thickness", defaults.spine_thickness)?;
    let distal_taper_beta =
        parse_opt_f32_finite(args, "distal_taper_beta", defaults.distal_taper_beta)?;
    let bevel_ratio = parse_opt_f32_finite(args, "bevel_ratio", defaults.bevel_ratio)?;
    let length_segments = parse_opt_u32(args, "length_segments", defaults.length_segments)?;
    let width_segments = parse_opt_u32(args, "width_segments", defaults.width_segments)?;

    let grind_raw = parse_opt_str(args, "grind")?.unwrap_or("saber");
    let grind_power = if args.get("grind_power").is_some_and(|v| !v.is_null()) {
        Some(parse_opt_f32_finite(args, "grind_power", 1.0)?)
    } else {
        None
    };
    let grind = BladeGrindKind::parse(grind_raw, grind_power).ok_or_else(|| {
        AiError::InvalidArguments(format!(
            "unsupported 'grind' '{grind_raw}'; expected 'flat', 'saber', 'hollow', 'convex', or 'dagger'"
        ))
    })?;

    let tip = match parse_opt_str(args, "tip")? {
        None => defaults.tip,
        Some(raw) => BladeTipKind::parse(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unsupported 'tip' '{raw}'; expected 'drop_point', 'clip_point', 'tanto', or 'spear_dagger'"
            ))
        })?,
    };

    let fuller = if parse_opt_bool_default(args, "fuller", false)? {
        Some(BladeFullerParams::default())
    } else {
        None
    };
    let serration = if parse_opt_bool_default(args, "serration", false)? {
        Some(BladeSerrationParams::default())
    } else {
        None
    };

    let include_guard = parse_opt_bool_default(args, "include_guard", defaults.include_guard)?;
    let include_handle = parse_opt_bool_default(args, "include_handle", defaults.include_handle)?;
    let handle_length = parse_opt_f32_finite(args, "handle_length", defaults.handle_length)?;
    let handle_superellipse_k = parse_opt_f32_finite(
        args,
        "handle_superellipse_k",
        defaults.handle_superellipse_k,
    )?;

    let blade_material = parse_palette_field(args, "blade_palette_index", 1)?;
    let guard_material = parse_palette_field(args, "guard_palette_index", 2)?;
    let handle_material = parse_palette_field(args, "handle_palette_index", 3)?;
    let max_triangles =
        effective_creation_max_triangles(scene, target_group, parse_opt_max_triangles(args)?);

    let mesh = generate_blade_mesh(&BladeParams {
        length,
        width,
        spine_thickness,
        distal_taper_beta,
        grind,
        bevel_ratio,
        tip,
        length_segments,
        width_segments,
        fuller,
        serration,
        include_guard,
        include_handle,
        handle_length,
        handle_superellipse_k,
        blade_material,
        guard_material,
        handle_material,
        max_triangles,
        ..defaults
    })?;

    let node_id =
        commit_new_or_replaced_mesh(args, "Blade", mesh, None, scene, history, target_group)?;
    let (verts, faces, tris, creases, bounds) = scene
        .lowpoly_meshes
        .get(&node_id)
        .map(|m| {
            let (lo, hi) = m.bounds();
            (
                m.vertices.len(),
                m.faces.len(),
                m.triangle_count(),
                m.crease_edges.len(),
                json!({ "min": lo.to_array(), "max": hi.to_array() }),
            )
        })
        .unwrap_or((0, 0, 0, 0, json!(null)));

    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "grind": grind_raw,
        "tip": tip.as_str(),
        "vertices": verts,
        "faces": faces,
        "triangles": tris,
        "crease_edges": creases,
        "bounds": bounds,
    }))
}
