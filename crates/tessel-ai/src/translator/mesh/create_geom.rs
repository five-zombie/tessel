#![allow(unused_imports, unused_variables)]

use std::path::Path;

use serde_json::{json, Value};
use tessel_core::voxel::ops as voxel_ops;
use tessel_core::{
    apply_primitive_anchor, bake_mesh_maps, bake_mesh_maps_in_scene,
    generate_smart_material_texture, AppMode, BakeMapKind, BakeParams, BoneId, Command, FrameIndex,
    GiBakeParams, HistoryStack, Keyframe, LayerId, NodeId, PaletteEntry, PaletteIndex, PixelCoord,
    PixelEdit, PrimitiveAnchor, PrimitiveKind, Rgba8, SceneState, SmartMaterialParams, VoxelCoord,
};
use tessel_io::{
    export_mesh_texture_png_bytes, export_scene_to_dir, export_sprite_sheet_bytes,
    import_mesh_from_path, import_mesh_texture_from_path, load_tessel_project,
    resolve_safe_export_path, save_tessel_project_atomic, ExportFormat, ExportPreset,
};

use super::MeshTranslateCtx;
use crate::error::AiError;
use crate::translator::helpers::*;
use crate::translator::{execute_tool_call, palette_summary_json, scene_summary_json};

pub(super) fn execute(
    name: &str,
    args: &Value,
    ctx: &mut MeshTranslateCtx<'_>,
) -> Result<Value, AiError> {
    let MeshTranslateCtx {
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
        "mesh_create_raw" => {
            let verts_arr = args
                .get("vertices")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'vertices' array".into()))?;
            let faces_arr = args
                .get("faces")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'faces' array".into()))?;
            if verts_arr.len() > MAX_RAW_VERTICES {
                return Err(AiError::InvalidArguments(format!(
                    "'vertices' exceeds maximum of {MAX_RAW_VERTICES}"
                )));
            }
            if faces_arr.len() > MAX_RAW_FACES {
                return Err(AiError::InvalidArguments(format!(
                    "'faces' exceeds maximum of {MAX_RAW_FACES}"
                )));
            }
            let default_mat = parse_palette_index(args, 4)?;
            let smooth = parse_opt_bool_default(args, "smooth", false)?;
            let mut vertices = Vec::with_capacity(verts_arr.len());
            for (i, item) in verts_arr.iter().enumerate() {
                let arr = item.as_array().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'vertices[{i}]' must be [x,y,z]"))
                })?;
                if arr.len() != 3 {
                    return Err(AiError::InvalidArguments(format!(
                        "'vertices[{i}]' must have 3 numbers"
                    )));
                }
                let x = arr[0].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'vertices[{i}][0]' must be number"))
                })? as f32;
                let y = arr[1].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'vertices[{i}][1]' must be number"))
                })? as f32;
                let z = arr[2].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'vertices[{i}][2]' must be number"))
                })? as f32;
                let v = glam::Vec3::new(x, y, z);
                if !v.is_finite() {
                    return Err(AiError::InvalidArguments(format!(
                        "'vertices[{i}]' must be finite"
                    )));
                }
                vertices.push(v);
            }
            let mut faces = Vec::with_capacity(faces_arr.len());
            for (fi, item) in faces_arr.iter().enumerate() {
                let v_ids_arr =
                    item.get("vertices")
                        .and_then(Value::as_array)
                        .ok_or_else(|| {
                            AiError::InvalidArguments(format!("'faces[{fi}].vertices' missing"))
                        })?;
                let mut f_verts = Vec::with_capacity(v_ids_arr.len());
                for v in v_ids_arr {
                    let idx = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'faces[{fi}].vertices' entries must be integers"
                        ))
                    })? as usize;
                    f_verts.push(idx);
                }
                if f_verts.len() < 3 {
                    return Err(AiError::InvalidArguments(format!(
                        "'faces[{fi}].vertices' must have at least 3 distinct vertex indices"
                    )));
                }
                let mut seen_face_verts = std::collections::BTreeSet::new();
                for &idx in &f_verts {
                    if idx >= vertices.len() {
                        return Err(AiError::InvalidArguments(format!(
                            "'faces[{fi}].vertices' index {idx} out of bounds for {} vertices",
                            vertices.len()
                        )));
                    }
                    if !seen_face_verts.insert(idx) {
                        return Err(AiError::InvalidArguments(format!(
                            "'faces[{fi}].vertices' contains duplicate vertex index {idx}; faces must have at least 3 distinct vertices"
                        )));
                    }
                }
                let mat = if item.get("palette_index").is_some() {
                    parse_palette_index(item, default_mat.get())?
                } else {
                    default_mat
                };
                let mut face = tessel_core::mesh::Face::new(f_verts, mat);
                if let Some(uvs_arr) = item.get("uvs").and_then(Value::as_array) {
                    let mut uvs = Vec::with_capacity(uvs_arr.len());
                    for pair in uvs_arr {
                        let p = pair.as_array().ok_or_else(|| {
                            AiError::InvalidArguments(format!(
                                "'faces[{fi}].uvs' entries must be [u,v]"
                            ))
                        })?;
                        if p.len() != 2 {
                            return Err(AiError::InvalidArguments(format!(
                                "'faces[{fi}].uvs' entries must be [u,v]"
                            )));
                        }
                        let u = p[0].as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(format!("'faces[{fi}].uvs' must be numbers"))
                        })? as f32;
                        let v = p[1].as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(format!("'faces[{fi}].uvs' must be numbers"))
                        })? as f32;
                        uvs.push([u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)]);
                    }
                    face.uvs = uvs;
                }
                faces.push(face);
            }
            let mesh = tessel_core::mesh::ops::create_raw_mesh(vertices, faces, smooth)?;
            let v_count = mesh.vertices.len();
            let f_count = mesh.faces.len();
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("CustomMesh")
                .to_string();
            let pos = parse_opt_vec3(args, "position")?;
            let rot = if args.get("rotation_deg").is_some() {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            let sc = parse_opt_vec3(args, "scale")?;
            crate::translator::guards::execute_node_creation(
                history,
                scene,
                Command::ImportLowPolyMesh {
                    name,
                    mesh: Box::new(mesh),
                },
                target_group,
                None,
            )?;
            let created_id = scene.selected_node;
            if let (Some(node_id), true) =
                (created_id, pos.is_some() || rot.is_some() || sc.is_some())
            {
                let mut transform = scene
                    .nodes
                    .get(&node_id)
                    .map(|n| n.transform)
                    .unwrap_or_default();
                if let Some(p) = pos {
                    transform.translation = p;
                }
                if let Some(r) = rot {
                    transform.rotation = r;
                }
                if let Some(s) = sc {
                    transform.scale = s;
                }
                history.execute(scene, Command::SetNodeTransform { node_id, transform })?;
            }
            Ok(json!({
                "ok": true,
                "node_id": created_id.map(|n| n.0),
                "vertices": v_count,
                "faces": f_count
            }))
        }
        "mesh_create_curve_tube" => {
            let pts_arr = args
                .get("points")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'points' array".into()))?;
            if pts_arr.len() < 2 {
                return Err(AiError::InvalidArguments(
                    "'points' must have at least 2 [x,y,z] points".into(),
                ));
            }
            let mut points = Vec::with_capacity(pts_arr.len());
            for (i, item) in pts_arr.iter().enumerate() {
                let Some(arr) = item.as_array() else {
                    return Err(AiError::InvalidArguments(format!(
                        "'points[{i}]' must be [x,y,z]"
                    )));
                };
                if arr.len() != 3 {
                    return Err(AiError::InvalidArguments(format!(
                        "'points[{i}]' must have 3 numbers"
                    )));
                }
                let x = arr[0].as_f64().unwrap_or(0.0) as f32;
                let y = arr[1].as_f64().unwrap_or(0.0) as f32;
                let z = arr[2].as_f64().unwrap_or(0.0) as f32;
                points.push(glam::Vec3::new(x, y, z));
            }
            let min_radius = tessel_core::mesh::ops::MIN_PRIMITIVE_SIZE;
            let radius = match args.get("radius").filter(|v| !v.is_null()) {
                None => 0.06f32,
                Some(v) => {
                    let r = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'radius' must be a number".into())
                    })? as f32;
                    if !r.is_finite() || r < min_radius {
                        return Err(AiError::InvalidArguments(format!(
                            "'radius' must be finite and >= {min_radius}"
                        )));
                    }
                    r
                }
            };
            let radii = if let Some(radii_val) = args.get("radii").filter(|v| !v.is_null()) {
                let arr = radii_val.as_array().ok_or_else(|| {
                    AiError::InvalidArguments("'radii' must be an array of numbers".into())
                })?;
                if arr.len() != points.len() {
                    return Err(AiError::InvalidArguments(format!(
                        "'radii' length ({}) must match 'points' length ({})",
                        arr.len(),
                        points.len()
                    )));
                }
                let mut rs = Vec::with_capacity(arr.len());
                for (i, item) in arr.iter().enumerate() {
                    let r = item.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!("'radii[{i}]' must be a number"))
                    })? as f32;
                    if !r.is_finite() || r < min_radius {
                        return Err(AiError::InvalidArguments(format!(
                            "'radii[{i}]' must be finite and >= {min_radius}"
                        )));
                    }
                    rs.push(r);
                }
                Some(rs)
            } else if args.get("radius_start").is_some_and(|v| !v.is_null())
                || args.get("radius_end").is_some_and(|v| !v.is_null())
            {
                let parse_r = |key: &str| -> Result<f32, AiError> {
                    match args.get(key).filter(|v| !v.is_null()) {
                        None => Ok(radius),
                        Some(v) => {
                            let r = v.as_f64().ok_or_else(|| {
                                AiError::InvalidArguments(format!("'{key}' must be a number"))
                            })? as f32;
                            if !r.is_finite() || r < min_radius {
                                return Err(AiError::InvalidArguments(format!(
                                    "'{key}' must be finite and >= {min_radius}"
                                )));
                            }
                            Ok(r)
                        }
                    }
                };
                let r_start = parse_r("radius_start")?;
                let r_end = parse_r("radius_end")?;
                let denom = (points.len() - 1).max(1) as f32;
                let rs: Vec<f32> = (0..points.len())
                    .map(|i| {
                        let t = i as f32 / denom;
                        r_start + (r_end - r_start) * t
                    })
                    .collect();
                Some(rs)
            } else {
                None
            };
            let flatness = args.get("flatness").and_then(Value::as_f64).unwrap_or(0.3) as f32;
            let material = parse_palette_index(args, 4)?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("StrapCurve")
                .to_string();
            crate::translator::guards::execute_node_creation(
                history,
                scene,
                Command::CreateCurveTubeMesh {
                    name,
                    points,
                    radius,
                    radii,
                    flatness,
                    material,
                },
                target_group,
                None,
            )?;
            let node_id = scene.selected_node;
            let faces = node_id
                .and_then(|id| scene.lowpoly_meshes.get(&id))
                .map_or(0, |m| m.faces.len());
            Ok(json!({
                "ok": true,
                "node_id": node_id.map(|n| n.0),
                "faces": faces
            }))
        }
        "mesh_create_sweep" => {
            let prof_arr = args
                .get("profile")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'profile' array".into()))?;
            if prof_arr.len() < 2 {
                return Err(AiError::InvalidArguments(
                    "'profile' must have at least 2 [x,y] points".into(),
                ));
            }
            let mut profile = Vec::with_capacity(prof_arr.len());
            for (i, item) in prof_arr.iter().enumerate() {
                let Some(arr) = item.as_array() else {
                    return Err(AiError::InvalidArguments(format!(
                        "'profile[{i}]' must be [x,y]"
                    )));
                };
                if arr.len() != 2 {
                    return Err(AiError::InvalidArguments(format!(
                        "'profile[{i}]' must have 2 numbers"
                    )));
                }
                let x = arr[0].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'profile[{i}][0]' must be a number"))
                })? as f32;
                let y = arr[1].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'profile[{i}][1]' must be a number"))
                })? as f32;
                profile.push([x, y]);
            }
            let path_arr = args
                .get("path")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'path' array".into()))?;
            if path_arr.len() < 2 {
                return Err(AiError::InvalidArguments(
                    "'path' must have at least 2 [x,y,z] points".into(),
                ));
            }
            let mut path = Vec::with_capacity(path_arr.len());
            for (i, item) in path_arr.iter().enumerate() {
                let Some(arr) = item.as_array() else {
                    return Err(AiError::InvalidArguments(format!(
                        "'path[{i}]' must be [x,y,z]"
                    )));
                };
                if arr.len() != 3 {
                    return Err(AiError::InvalidArguments(format!(
                        "'path[{i}]' must have 3 numbers"
                    )));
                }
                let x = arr[0].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'path[{i}][0]' must be a number"))
                })? as f32;
                let y = arr[1].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'path[{i}][1]' must be a number"))
                })? as f32;
                let z = arr[2].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'path[{i}][2]' must be a number"))
                })? as f32;
                path.push(glam::Vec3::new(x, y, z));
            }
            let closed_profile = args
                .get("closed_profile")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let cap_ends = args
                .get("cap_ends")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let smooth_path = args
                .get("smooth_path")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let scale_end = match args.get("scale_end").filter(|v| !v.is_null()) {
                None => 1.0f32,
                Some(v) => {
                    let s = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'scale_end' must be a finite number".into())
                    })? as f32;
                    if !s.is_finite() || s <= 0.001 {
                        return Err(AiError::InvalidArguments(
                            "'scale_end' must be finite and > 0.001".into(),
                        ));
                    }
                    s
                }
            };
            let material = parse_palette_index(args, 4)?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("SweepMesh")
                .to_string();
            crate::translator::guards::execute_node_creation(
                history,
                scene,
                Command::CreateSweepMesh {
                    name,
                    profile,
                    path,
                    closed_profile,
                    cap_ends,
                    smooth_path,
                    scale_end,
                    material,
                },
                target_group,
                None,
            )?;
            let node_id = scene.selected_node;
            let faces = node_id
                .and_then(|id| scene.lowpoly_meshes.get(&id))
                .map_or(0, |m| m.faces.len());
            Ok(json!({
                "ok": true,
                "node_id": node_id.map(|n| n.0),
                "faces": faces
            }))
        }
        "mesh_import" => {
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'filename'".into()))?;
            let target = tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let material = parse_palette_index(args, 4)?;
            let target_height = match args.get("target_height").filter(|v| !v.is_null()) {
                None => None,
                Some(v) => {
                    let h = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'target_height' must be a positive number".into(),
                        )
                    })? as f32;
                    if !h.is_finite() || h <= 1e-4 {
                        return Err(AiError::InvalidArguments(
                            "'target_height' must be finite and > 0.0001".into(),
                        ));
                    }
                    Some(h)
                }
            };
            let center_pivot = match args.get("center_pivot").filter(|v| !v.is_null()) {
                None => None,
                Some(Value::Bool(true)) => Some(tessel_core::PrimitiveAnchor::Bottom),
                Some(Value::Bool(false)) => None,
                Some(Value::String(s)) => {
                    match crate::translator::helpers::normalize_strict_enum_str(s, "center_pivot")?
                        .as_str()
                    {
                        "bottom" | "bottom_center" => Some(tessel_core::PrimitiveAnchor::Bottom),
                        "center" => Some(tessel_core::PrimitiveAnchor::Center),
                        "top" => Some(tessel_core::PrimitiveAnchor::Top),
                        "none" => None,
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unsupported center_pivot '{other}'; use bottom|center|top|none"
                            )));
                        }
                    }
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'center_pivot' must be a boolean or 'bottom'|'center'|'top'|'none'".into(),
                    ));
                }
            };
            let auto_up_axis = args
                .get("auto_up_axis")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let weld_vertices = match args.get("weld_vertices").filter(|v| !v.is_null()) {
                None => true,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'weld_vertices' must be a boolean".into(),
                    ));
                }
            };
            let import_info =
                tessel_io::import_mesh_from_path_with_options(&target, material, weld_vertices)?;
            let default_name = import_info.name;
            let source_format = import_info.source_format;
            let part_count = import_info.part_count;
            let applied_weld = import_info.welded_vertices;
            let mut mesh = import_info.mesh;
            let has_texture = mesh.texture.is_some();
            let has_normal_map = mesh.normal_map.is_some();
            let has_ao_map = mesh.ao_map.is_some();
            let norm_report = if target_height.is_some() || center_pivot.is_some() || auto_up_axis {
                Some(tessel_core::normalize_imported_mesh(
                    &mut mesh,
                    &tessel_core::MeshImportNormalizeOptions {
                        target_height,
                        center_pivot,
                        auto_up_axis,
                    },
                )?)
            } else {
                None
            };
            let verts = mesh.vertices.len();
            let faces = mesh.faces.len();
            let mesh_tris = mesh.triangle_count();
            let requested_type_file = match parse_opt_str(args, "type_file")? {
                Some(raw) => {
                    let tf = tessel_core::GroupTypeFile::parse(raw)?;
                    if !tf.is_poly() {
                        return Err(AiError::InvalidArguments(format!(
                            "'type_file' for mesh_import must be a poly tier, got '{}'",
                            tf.as_str()
                        )));
                    }
                    Some(tf)
                }
                None => None,
            };
            let check_existing_group_cap = |gp: &tessel_core::GroupPath| -> Result<(), AiError> {
                if let Some(entry) = scene.render_refs.get(gp) {
                    if entry.type_file.is_poly() {
                        let cap = entry.type_file.max_triangles_per_mesh();
                        if cap > 0 && mesh_tris > cap {
                            return Err(AiError::Core(tessel_core::CoreError::GroupTypeMismatch {
                                group_path: entry.group_path.to_string(),
                                expected: entry.type_file.to_string(),
                                kind: tessel_core::NodeKind::PolyMesh,
                            }));
                        }
                    }
                }
                Ok(())
            };
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .unwrap_or(default_name);
            let mut studio_import_meta: Option<(String, String, Option<u64>)> = None;
            let imported_node_id = if scene.is_studio_workspace() {
                if let Some(child_gp) = target_group.filter(|gp| gp.is_studio_direct_child_group())
                {
                    check_existing_group_cap(child_gp)?;
                    crate::translator::guards::execute_node_creation(
                        history,
                        scene,
                        Command::ImportLowPolyMesh {
                            name,
                            mesh: Box::new(mesh),
                        },
                        Some(child_gp),
                        None,
                    )?;
                    let main_str = child_gp
                        .studio_main_group()
                        .map(|m| m.as_str().to_string())
                        .unwrap_or_default();
                    studio_import_meta = Some((main_str, child_gp.as_str().to_string(), None));
                    scene.selected_node
                } else {
                    let chosen_type_file = if let Some(tf) = requested_type_file {
                        let cap = tf.max_triangles_per_mesh();
                        if cap > 0 && mesh_tris > cap {
                            return Err(AiError::InvalidArguments(format!(
                                "imported mesh has {mesh_tris} triangles, exceeding '{}' cap of {cap}",
                                tf.as_str()
                            )));
                        }
                        tf
                    } else if mesh_tris
                        <= tessel_core::GroupTypeFile::LowPoly.max_triangles_per_mesh()
                    {
                        tessel_core::GroupTypeFile::LowPoly
                    } else if mesh_tris
                        <= tessel_core::GroupTypeFile::LowMidPoly.max_triangles_per_mesh()
                    {
                        tessel_core::GroupTypeFile::LowMidPoly
                    } else if mesh_tris
                        <= tessel_core::GroupTypeFile::MidPoly.max_triangles_per_mesh()
                    {
                        tessel_core::GroupTypeFile::MidPoly
                    } else if mesh_tris
                        <= tessel_core::GroupTypeFile::MidHighPoly.max_triangles_per_mesh()
                    {
                        tessel_core::GroupTypeFile::MidHighPoly
                    } else {
                        return Err(AiError::InvalidArguments(format!(
                            "imported mesh has {mesh_tris} triangles, exceeding maximum poly tier cap of {}",
                            tessel_core::GroupTypeFile::MidHighPoly.max_triangles_per_mesh()
                        )));
                    };
                    let existing_main = scene.selected_node.and_then(|nid| {
                        tessel_core::resolve_studio_main_group_for_node(scene, nid)
                    });
                    let (main_gp, child_gp, root_parent, create_main_group) = if let Some(mgp) =
                        existing_main
                    {
                        let cgp =
                            tessel_core::next_unique_studio_group_path(scene, Some(&mgp), &name)?;
                        let main_root = scene.render_refs.get(&mgp).and_then(|e| e.root_node_id);
                        let create_main = if main_root.is_none() {
                            Some(mgp.leaf().to_string())
                        } else {
                            None
                        };
                        (mgp, cgp, main_root, create_main)
                    } else {
                        let mgp = tessel_core::next_unique_studio_group_path(scene, None, &name)?;
                        let cgp =
                            tessel_core::next_unique_studio_group_path(scene, Some(&mgp), &name)?;
                        (mgp, cgp, None, Some(name.clone()))
                    };
                    let child_label = child_gp.leaf().to_string();
                    let nodes = vec![
                        tessel_core::PrefabSubtreeNode {
                            local_id: 1,
                            name: child_label,
                            kind: tessel_core::NodeKind::Group,
                            visible: true,
                            parent_local_id: None,
                            transform: tessel_core::Transform::default(),
                            lowpoly_mesh: None,
                            voxel_volume: None,
                            pixel_canvas: None,
                            material_override: None,
                            extras: None,
                            collision_hull: None,
                            mesh_instances: None,
                            scene_light: None,
                            decal: None,
                        },
                        tessel_core::PrefabSubtreeNode {
                            local_id: 2,
                            name: name.clone(),
                            kind: tessel_core::NodeKind::PolyMesh,
                            visible: true,
                            parent_local_id: Some(1),
                            transform: tessel_core::Transform::default(),
                            lowpoly_mesh: Some(mesh),
                            voxel_volume: None,
                            pixel_canvas: None,
                            material_override: None,
                            extras: None,
                            collision_hull: None,
                            mesh_instances: None,
                            scene_light: None,
                            decal: None,
                        },
                    ];
                    history.execute(
                        scene,
                        Command::ImportModuleGroup {
                            group_path: child_gp.clone(),
                            type_file: chosen_type_file,
                            nodes,
                            palette_entries: Vec::new(),
                            root_parent,
                            root_transform: None,
                            rig: None,
                            replace_existing_rig: false,
                            render_ref_template: None,
                            create_main_group,
                        },
                    )?;
                    let child_root = scene
                        .render_refs
                        .get(&child_gp)
                        .and_then(|e| e.root_node_id);
                    let mesh_id = scene
                        .render_refs
                        .get(&child_gp)
                        .and_then(|e| {
                            e.member_node_ids
                                .iter()
                                .copied()
                                .find(|id| scene.lowpoly_meshes.contains_key(id))
                        })
                        .or(scene.selected_node);
                    studio_import_meta = Some((
                        main_gp.as_str().to_string(),
                        child_gp.as_str().to_string(),
                        child_root.map(|n| n.0),
                    ));
                    mesh_id
                }
            } else {
                if let Some(gp) = target_group {
                    check_existing_group_cap(gp)?;
                } else {
                    let root_gp = tessel_core::GroupPath::single_asset_root();
                    check_existing_group_cap(&root_gp)?;
                }
                history.execute(
                    scene,
                    Command::ImportLowPolyMesh {
                        name,
                        mesh: Box::new(mesh),
                    },
                )?;
                scene.selected_node
            };
            let mut out = json!({
                "ok": true,
                "node_id": imported_node_id.map(|n| n.0),
                "format": source_format,
                "vertices": verts,
                "faces": faces,
                "welded_vertices": applied_weld,
                "has_texture": has_texture,
                "has_normal_map": has_normal_map,
                "has_ao_map": has_ao_map,
                "part_count": part_count
            });
            if source_format == "glb" && part_count > 1 {
                out["note"] = json!(
                    "Multi-node GLB flattened into 1 mesh (with merged textures/UVs where unit-square); use project(action='import_module') to preserve separate scene nodes & hierarchy."
                );
            }
            if let Some((main_gp, child_gp, child_root)) = studio_import_meta {
                out["main_group_path"] = json!(main_gp);
                out["group_path"] = json!(child_gp);
                if let Some(cr) = child_root {
                    out["child_group_node_id"] = json!(cr);
                }
            }
            if let Some(rep) = norm_report {
                out["normalized"] = json!({
                    "rotated_z_to_y": rep.rotated_z_to_y,
                    "applied_scale": rep.applied_scale,
                    "pivot_shift": rep.pivot_shift,
                    "bounds_min": rep.bounds_min,
                    "bounds_max": rep.bounds_max,
                });
            }
            Ok(out)
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
