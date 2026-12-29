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
    let prim_undo_start = history.undo_len();
    match name {
        "mesh_create_primitive" => {
            let kind_str = args
                .get("kind")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AiError::InvalidArguments(
                        "missing required 'kind'; expected cube|plane|cylinder|cone|sphere|torus|capsule"
                            .into(),
                    )
                })?;
            let kind = match kind_str {
                "cube" => PrimitiveKind::Cube,
                "plane" => PrimitiveKind::Plane,
                "cylinder" => PrimitiveKind::Cylinder,
                "cone" => PrimitiveKind::Cone,
                "sphere" => PrimitiveKind::Sphere,
                "torus" => PrimitiveKind::Torus,
                "capsule" => PrimitiveKind::Capsule,
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unknown primitive '{other}'"
                    )));
                }
            };
            let (size, size_vec_scale) = match args.get("size") {
                None => (1.0f32, None),
                Some(Value::Array(_)) => {
                    let v = parse_opt_vec3(args, "size")?.ok_or_else(|| {
                        AiError::InvalidArguments("'size' array must be [sx, sy, sz]".into())
                    })?;
                    if v.x <= 0.0 || v.y <= 0.0 || v.z <= 0.0 {
                        return Err(AiError::InvalidArguments(
                            "'size' components must be finite and > 0".into(),
                        ));
                    }
                    (1.0f32, Some(v))
                }
                Some(v) => {
                    let s = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'size' must be a number or [sx, sy, sz]".into())
                    })? as f32;
                    if !s.is_finite() || s <= 0.0 {
                        return Err(AiError::InvalidArguments(
                            "'size' must be finite and > 0".into(),
                        ));
                    }
                    (s, None)
                }
            };
            let material = parse_palette_index(args, 4)?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(kind.label())
                .to_string();
            let pos = parse_opt_vec3(args, "position")?;
            let rot = if args.get("rotation_deg").is_some() {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            let sc = parse_opt_vec3(args, "scale")?;
            let anchor = match args.get("anchor") {
                None => PrimitiveAnchor::Bottom,
                Some(Value::String(s)) => match s.as_str() {
                    "bottom" => PrimitiveAnchor::Bottom,
                    "center" => PrimitiveAnchor::Center,
                    "top" => PrimitiveAnchor::Top,
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown anchor '{other}' (expected 'bottom', 'center', or 'top')"
                        )));
                    }
                },
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'anchor' must be a string ('bottom', 'center', or 'top')".into(),
                    ));
                }
            };
            let active_tier = target_group
                .and_then(|gp| scene.render_refs.get(gp).map(|e| e.type_file))
                .unwrap_or_else(|| scene.active_type_file());
            let segments = match args.get("segments") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let seg = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'segments' must be a positive integer".into())
                    })?;
                    let min_seg = u64::from(tessel_core::mesh::ops::MIN_PRIMITIVE_SEGMENTS);
                    let max_seg = u64::from(tessel_core::mesh::ops::MAX_PRIMITIVE_SEGMENTS);
                    if !(min_seg..=max_seg).contains(&seg) {
                        return Err(AiError::InvalidArguments(format!(
                            "'segments' must be in {min_seg}..={max_seg}"
                        )));
                    }
                    Some(seg as u32)
                }
            };
            let smooth_shading = match args.get("smooth_shading") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'smooth_shading' must be a boolean".into(),
                    ));
                }
            };
            let auto_smooth_angle_deg = match args.get("auto_smooth_angle_deg") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(v) => {
                    let deg = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'auto_smooth_angle_deg' must be a number in 0..=180 or null".into(),
                        )
                    })? as f32;
                    if !deg.is_finite() || !(0.0..=180.0).contains(&deg) {
                        return Err(AiError::InvalidArguments(
                            "'auto_smooth_angle_deg' must be finite and in 0..=180".into(),
                        ));
                    }
                    Some(Some(deg))
                }
            };
            let prim_opts = tessel_core::mesh::ops::PrimitiveOptions {
                segments,
                rings: None,
                smooth_shading,
                auto_smooth_angle_deg,
            };
            let min_s = tessel_core::mesh::ops::MIN_PRIMITIVE_SIZE;
            let use_custom_builder = active_tier != tessel_core::GroupTypeFile::LowPoly
                || prim_opts.has_overrides()
                || anchor != PrimitiveAnchor::Bottom;
            let check_primitive_tier_cap = |mesh: &tessel_core::PolyMesh| -> Result<(), AiError> {
                if active_tier.is_poly() {
                    let cap = active_tier.max_triangles_per_mesh();
                    if cap > 0 && mesh.triangle_count() > cap {
                        let gp_str = target_group
                            .map(|gp| gp.to_string())
                            .unwrap_or_else(|| tessel_core::SINGLE_ASSET_GROUP_PATH.to_string());
                        return Err(AiError::Core(tessel_core::CoreError::GroupTypeMismatch {
                            group_path: gp_str,
                            expected: active_tier.to_string(),
                            kind: tessel_core::NodeKind::PolyMesh,
                        }));
                    }
                }
                Ok(())
            };
            let (actual_size_json, clamped) = if let Some(v) = size_vec_scale {
                let actual_v = glam::Vec3::new(v.x.max(min_s), v.y.max(min_s), v.z.max(min_s));
                let mut mesh = tessel_core::mesh::ops::create_primitive_with_options(
                    kind,
                    1.0,
                    material,
                    active_tier,
                    prim_opts,
                );
                check_primitive_tier_cap(&mesh)?;
                for vert in &mut mesh.vertices {
                    *vert *= actual_v;
                }
                apply_primitive_anchor(&mut mesh, anchor);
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
                let was_clamped = (actual_v - v).abs().max_element() > 1e-6;
                (json!(actual_v.to_array()), was_clamped)
            } else if use_custom_builder {
                let actual_s = size.max(min_s);
                let mut mesh = tessel_core::mesh::ops::create_primitive_with_options(
                    kind,
                    actual_s,
                    material,
                    active_tier,
                    prim_opts,
                );
                check_primitive_tier_cap(&mesh)?;
                apply_primitive_anchor(&mut mesh, anchor);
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
                (json!(actual_s), (actual_s - size).abs() > 1e-6)
            } else {
                crate::translator::guards::execute_node_creation(
                    history,
                    scene,
                    Command::CreatePrimitiveMesh {
                        name,
                        kind,
                        size,
                        material,
                    },
                    target_group,
                    None,
                )?;
                let actual_s = size.max(min_s);
                (json!(actual_s), (actual_s - size).abs() > 1e-6)
            };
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
                history.coalesce_undo_range(prim_undo_start);
            }
            let (bounds, out_segments, out_smooth, out_auto_smooth) = created_id
                .and_then(|id| scene.lowpoly_meshes.get(&id))
                .map(|m| {
                    let (lo, hi) = m.bounds();
                    (
                        Some(json!({ "min": lo.to_array(), "max": hi.to_array() })),
                        m.primitive_segments,
                        m.smooth_shading,
                        m.auto_smooth_angle_deg,
                    )
                })
                .unwrap_or((None, None, false, None));
            Ok(json!({
                "ok": true,
                "node_id": created_id.map(|n| n.0),
                "type_file": active_tier.as_str(),
                "segments": out_segments,
                "smooth_shading": out_smooth,
                "auto_smooth_angle_deg": out_auto_smooth,
                "anchor": anchor.as_str(),
                "actual_size": actual_size_json,
                "clamped": clamped,
                "bounds": bounds
            }))
        }
        "mesh_create_terrain" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Terrain")
                .to_string();
            let width = parse_opt_f32_finite(args, "width", 10.0)?;
            let depth = parse_opt_f32_finite(args, "depth", 10.0)?;
            if width <= 0.0 || depth <= 0.0 {
                return Err(AiError::InvalidArguments(
                    "'width' and 'depth' must be > 0".into(),
                ));
            }
            let subdiv_x = parse_opt_u32(args, "subdiv_x", 16)?;
            let subdiv_z = parse_opt_u32(args, "subdiv_z", 16)?;
            if !(1..=128).contains(&subdiv_x) || !(1..=128).contains(&subdiv_z) {
                return Err(AiError::InvalidArguments(
                    "'subdiv_x' and 'subdiv_z' must be in 1..=128".into(),
                ));
            }
            let height_scale = parse_opt_f32_finite(args, "height_scale", 2.0)?;
            let seed = match args.get("seed") {
                None | Some(Value::Null) => 42,
                Some(v) => v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'seed' must be a non-negative integer".into())
                })?,
            };
            let octaves = parse_opt_u32(args, "octaves", 4)?.clamp(1, 8);
            let frequency = parse_opt_f32_finite(args, "frequency", 0.35)?;
            if frequency <= 0.0 {
                return Err(AiError::InvalidArguments("'frequency' must be > 0".into()));
            }
            let island_falloff = parse_opt_f32_finite(args, "island_falloff", 0.0)?;
            if island_falloff < 0.0 {
                return Err(AiError::InvalidArguments(
                    "'island_falloff' must be >= 0".into(),
                ));
            }
            let smooth_shading = parse_opt_bool_default(args, "smooth_shading", false)?;
            let default_material = parse_palette_index(args, scene.active_color.get())?;
            let heights = match args.get("heights") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let arr = v.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'heights' must be an array of numbers".into())
                    })?;
                    let expected_len = (subdiv_x.clamp(1, 128) as usize + 1)
                        * (subdiv_z.clamp(1, 128) as usize + 1);
                    if arr.len() != expected_len {
                        return Err(AiError::InvalidArguments(format!(
                            "'heights' length ({}) must equal (subdiv_x+1)*(subdiv_z+1) ({expected_len})",
                            arr.len()
                        )));
                    }
                    let mut out = Vec::with_capacity(arr.len());
                    for val in arr {
                        let f = val.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments("'heights' entries must be numbers".into())
                        })? as f32;
                        if !f.is_finite() {
                            return Err(AiError::InvalidArguments(
                                "'heights' entries must be finite".into(),
                            ));
                        }
                        out.push(f.clamp(-10_000.0, 10_000.0));
                    }
                    Some(out)
                }
            };
            let palette_bands = match args.get("palette_bands") {
                None | Some(Value::Null) => Vec::new(),
                Some(v) => {
                    let arr = v.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'palette_bands' must be an array".into())
                    })?;
                    if arr.len() > 256 {
                        return Err(AiError::InvalidArguments(
                            "'palette_bands' may contain at most 256 entries".into(),
                        ));
                    }
                    let mut bands = Vec::with_capacity(arr.len());
                    for val in arr {
                        let raw = val.as_u64().ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'palette_bands' entries must be integers 1..=255".into(),
                            )
                        })?;
                        let byte = u8::try_from(raw).map_err(|_| {
                            AiError::InvalidArguments("palette_bands index out of range".into())
                        })?;
                        bands.push(PaletteIndex::new(byte)?);
                    }
                    bands
                }
            };
            let mut transform = tessel_core::Transform::default();
            if let Some(pos) = parse_opt_vec3(args, "position")? {
                transform.translation = pos;
            }
            let params = tessel_core::TerrainParams {
                width,
                depth,
                subdiv_x,
                subdiv_z,
                height_scale,
                seed,
                octaves,
                frequency,
                island_falloff,
                heights,
                palette_bands,
                default_material,
                smooth_shading,
            };
            crate::translator::guards::execute_node_creation(
                history,
                scene,
                Command::CreateTerrainMesh {
                    name: name.clone(),
                    params,
                    transform,
                },
                target_group,
                None,
            )?;
            let node_id = scene.selected_node.ok_or_else(|| {
                AiError::InvalidArguments("terrain creation produced no node".into())
            })?;
            let (v_count, tri_count, bmin, bmax) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| {
                    let (mn, mx) = m.bounds();
                    (
                        m.vertices.len(),
                        m.triangle_count(),
                        (mn + transform.translation).to_array(),
                        (mx + transform.translation).to_array(),
                    )
                })
                .unwrap_or((0, 0, [0.0; 3], [0.0; 3]));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "name": name,
                "vertices": v_count,
                "triangles": tri_count,
                "bounds_min": bmin,
                "bounds_max": bmax
            }))
        }
        "mesh_create_lathe" => {
            let prof_arr = args
                .get("profile")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'profile' array".into()))?;
            let mut profile = Vec::with_capacity(prof_arr.len());
            for (i, item) in prof_arr.iter().enumerate() {
                let pair = item.as_array().ok_or_else(|| {
                    AiError::InvalidArguments(format!("profile[{i}] must be [radius, y]"))
                })?;
                if pair.len() != 2 {
                    return Err(AiError::InvalidArguments(format!(
                        "profile[{i}] must have 2 numbers [radius, y]"
                    )));
                }
                let r = pair[0].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("profile[{i}][0] must be a number"))
                })? as f32;
                let y = pair[1].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("profile[{i}][1] must be a number"))
                })? as f32;
                profile.push([r, y]);
            }
            let segments = args
                .get("segments")
                .and_then(Value::as_u64)
                .unwrap_or(16)
                .clamp(3, 64) as u32;
            let angle_deg = args
                .get("angle_deg")
                .and_then(Value::as_f64)
                .unwrap_or(360.0) as f32;
            let cap_ends = args
                .get("cap_ends")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let material = parse_palette_index(args, 4)?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("LatheMesh")
                .to_string();
            let pos = parse_opt_vec3(args, "position")?;
            let rot = if args.get("rotation_deg").is_some() {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            let sc = parse_opt_vec3(args, "scale")?;
            let mesh = tessel_core::mesh::ops::create_lathe_mesh(
                &profile, segments, angle_deg, cap_ends, material,
            )?;
            let vert_count = mesh.vertices.len();
            let face_count = mesh.faces.len();
            let (lo, hi) = mesh.bounds();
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
                history.coalesce_undo_range(prim_undo_start);
            }
            Ok(json!({
                "ok": true,
                "node_id": created_id.map(|n| n.0),
                "vertices": vert_count,
                "faces": face_count,
                "bounds": { "min": lo.to_array(), "max": hi.to_array() }
            }))
        }
        "mesh_create_extruded_polygon" => {
            let pts_arr = args
                .get("points")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'points' array".into()))?;
            let mut points = Vec::with_capacity(pts_arr.len());
            for (i, item) in pts_arr.iter().enumerate() {
                let pair = item.as_array().ok_or_else(|| {
                    AiError::InvalidArguments(format!("points[{i}] must be [x, y]"))
                })?;
                if pair.len() != 2 {
                    return Err(AiError::InvalidArguments(format!(
                        "points[{i}] must have 2 numbers [x, y]"
                    )));
                }
                let x = pair[0].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("points[{i}][0] must be a number"))
                })? as f32;
                let y = pair[1].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("points[{i}][1] must be a number"))
                })? as f32;
                points.push([x, y]);
            }
            let depth = args
                .get("depth")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'depth'".into()))?
                as f32;
            let material = parse_palette_index(args, 4)?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("ExtrudedPolygon")
                .to_string();
            let pos = parse_opt_vec3(args, "position")?;
            let rot = if args.get("rotation_deg").is_some() {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            let sc = parse_opt_vec3(args, "scale")?;
            let mesh = tessel_core::mesh::ops::create_extruded_polygon(&points, depth, material)?;
            let vert_count = mesh.vertices.len();
            let face_count = mesh.faces.len();
            let (lo, hi) = mesh.bounds();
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
                history.coalesce_undo_range(prim_undo_start);
            }
            Ok(json!({
                "ok": true,
                "node_id": created_id.map(|n| n.0),
                "vertices": vert_count,
                "faces": face_count,
                "bounds": { "min": lo.to_array(), "max": hi.to_array() }
            }))
        }
        "mesh_create_loft" => {
            let secs_arr = args
                .get("sections")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'sections' array".into()))?;
            let mut sections = Vec::with_capacity(secs_arr.len());
            for (si, sec_val) in secs_arr.iter().enumerate() {
                let ring_arr = sec_val.as_array().ok_or_else(|| {
                    AiError::InvalidArguments(format!("sections[{si}] must be an array of [x,y,z]"))
                })?;
                let mut ring = Vec::with_capacity(ring_arr.len());
                for (vi, pt) in ring_arr.iter().enumerate() {
                    let coords = pt.as_array().ok_or_else(|| {
                        AiError::InvalidArguments(format!("sections[{si}][{vi}] must be [x, y, z]"))
                    })?;
                    if coords.len() != 3 {
                        return Err(AiError::InvalidArguments(format!(
                            "sections[{si}][{vi}] must have 3 numbers"
                        )));
                    }
                    let x = coords[0].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!("sections[{si}][{vi}][0] must be number"))
                    })? as f32;
                    let y = coords[1].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!("sections[{si}][{vi}][1] must be number"))
                    })? as f32;
                    let z = coords[2].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!("sections[{si}][{vi}][2] must be number"))
                    })? as f32;
                    ring.push(glam::Vec3::new(x, y, z));
                }
                sections.push(ring);
            }
            let cap_ends = args
                .get("cap_ends")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let material = parse_palette_index(args, 4)?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("LoftMesh")
                .to_string();
            let pos = parse_opt_vec3(args, "position")?;
            let rot = if args.get("rotation_deg").is_some() {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            let sc = parse_opt_vec3(args, "scale")?;
            let mesh = tessel_core::mesh::ops::create_loft_mesh(&sections, cap_ends, material)?;
            let vert_count = mesh.vertices.len();
            let face_count = mesh.faces.len();
            let (lo, hi) = mesh.bounds();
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
                history.coalesce_undo_range(prim_undo_start);
            }
            Ok(json!({
                "ok": true,
                "node_id": created_id.map(|n| n.0),
                "vertices": vert_count,
                "faces": face_count,
                "bounds": { "min": lo.to_array(), "max": hi.to_array() }
            }))
        }
        "mesh_create_ribbon" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Ribbon")
                .to_string();
            let source_bone = args
                .get("source_bone")
                .and_then(Value::as_u64)
                .map(|b| BoneId(b as u32));
            let source_node = args.get("source_node").and_then(Value::as_u64).map(NodeId);
            let mut explicit_points = Vec::new();
            if let Some(val) = args.get("explicit_points") {
                let arr = val.as_array().ok_or_else(|| {
                    AiError::InvalidArguments("explicit_points must be an array of [x,y,z]".into())
                })?;
                if arr.len() > MAX_RIBBON_POINTS {
                    return Err(AiError::InvalidArguments(format!(
                        "'explicit_points' exceeds maximum of {MAX_RIBBON_POINTS}"
                    )));
                }
                for (i, pt) in arr.iter().enumerate() {
                    let a = pt.as_array().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "explicit_points[{i}] must be a 3-element array"
                        ))
                    })?;
                    if a.len() != 3 {
                        return Err(AiError::InvalidArguments(format!(
                            "explicit_points[{i}] must have exactly 3 numbers"
                        )));
                    }
                    let (Some(x), Some(y), Some(z)) = (a[0].as_f64(), a[1].as_f64(), a[2].as_f64())
                    else {
                        return Err(AiError::InvalidArguments(format!(
                            "explicit_points[{i}] elements must be numbers"
                        )));
                    };
                    let v = glam::Vec3::new(x as f32, y as f32, z as f32);
                    if !v.is_finite() {
                        return Err(AiError::InvalidArguments(format!(
                            "explicit_points[{i}] must be finite"
                        )));
                    }
                    explicit_points.push(v);
                }
            }
            let clip_index = parse_opt_usize(args, "clip_index", 0)?;
            let start_time = parse_opt_f32_finite(args, "start_time", 0.0)?;
            let end_time = parse_opt_f32_finite(args, "end_time", 1.0)?;
            let samples = parse_opt_usize(args, "samples", 16)?;
            if !(2..=256).contains(&samples) {
                return Err(AiError::InvalidArguments(
                    "'samples' must be in 2..=256".into(),
                ));
            }
            let width_start = parse_opt_f32_finite(args, "width_start", 0.16)?;
            let width_end = parse_opt_f32_finite(args, "width_end", 0.02)?;
            let mat_raw = parse_opt_u32(args, "material", 1)?;
            let mat_idx = u8::try_from(mat_raw)
                .map_err(|_| AiError::InvalidArguments("material must be 1..=255".into()))?;
            let material = PaletteIndex::new(mat_idx)
                .map_err(|_| AiError::InvalidArguments("material must be 1..=255".into()))?;
            let bake_visibility_track =
                parse_opt_bool_default(args, "bake_visibility_track", false)?;
            let params = tessel_core::RibbonParams {
                name,
                source_bone,
                source_node,
                explicit_points,
                clip_index,
                start_time,
                end_time,
                samples,
                width_start,
                width_end,
                material,
                bake_visibility_track,
            };
            crate::translator::guards::execute_node_creation(
                history,
                scene,
                Command::BakeProceduralRibbon { params },
                target_group,
                None,
            )?;
            let id = scene.selected_node.map(|n| n.0);
            Ok(json!({ "ok": true, "node_id": id }))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
