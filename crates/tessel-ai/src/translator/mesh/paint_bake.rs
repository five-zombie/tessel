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

fn mesh_needs_auto_uvs(mesh: &tessel_core::PolyMesh) -> bool {
    mesh.faces
        .iter()
        .any(|f| f.vertices.len() >= 3 && f.uvs.len() != f.vertices.len())
}

fn find_closest_hit_face(
    mesh: &tessel_core::PolyMesh,
    center: glam::Vec3,
    radius: f32,
    brush_normal: Option<glam::Vec3>,
) -> Option<usize> {
    let bn = brush_normal
        .map(glam::Vec3::normalize_or_zero)
        .filter(|n| n.length_squared() > 1e-6);
    let r2 = radius * radius;
    let mut best: Option<(usize, f32)> = None;
    for (fi, face) in mesh.faces.iter().enumerate() {
        if face.vertices.len() < 3 {
            continue;
        }
        let Some(&p0) = mesh.vertices.get(face.vertices[0]) else {
            continue;
        };
        let mut face_min_d2 = f32::INFINITY;
        for fan in 1..(face.vertices.len() - 1) {
            let (Some(&p1), Some(&p2)) = (
                mesh.vertices.get(face.vertices[fan]),
                mesh.vertices.get(face.vertices[fan + 1]),
            ) else {
                continue;
            };
            let tri_n = (p1 - p0).cross(p2 - p0).normalize_or_zero();
            if let Some(n) = bn {
                if tri_n.dot(n) < -0.15 {
                    continue;
                }
            }
            let closest = closest_point_on_triangle(center, p0, p1, p2);
            let d2 = (closest - center).length_squared();
            if d2 < face_min_d2 {
                face_min_d2 = d2;
            }
        }
        if face_min_d2 <= r2 && best.is_none_or(|(_, best_d2)| face_min_d2 < best_d2) {
            best = Some((fi, face_min_d2));
        }
    }
    best.map(|(fi, _)| fi)
}

fn closest_point_on_triangle(
    p: glam::Vec3,
    a: glam::Vec3,
    b: glam::Vec3,
    c: glam::Vec3,
) -> glam::Vec3 {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return a + ab * v;
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return a + ac * w;
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return b + (c - b) * w;
    }
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    a + ab * v + ac * w
}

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
        "mesh_bake_maps" => {
            let node_id = match args.get("node_id") {
                None | Some(Value::Null) => scene
                    .active_lowpoly_node()
                    .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?,
                Some(v) => NodeId(v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'node_id' must be a positive integer".into())
                })?),
            };
            let defaults = BakeParams::default();
            let maps = match args.get("maps") {
                None | Some(Value::Null) => defaults.maps,
                Some(v) => {
                    let arr = v.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'maps' must be an array of map names".into())
                    })?;
                    let mut parsed = Vec::with_capacity(arr.len());
                    for item in arr {
                        let s = item.as_str().ok_or_else(|| {
                            AiError::InvalidArguments("'maps' entries must be strings".into())
                        })?;
                        let kind = match s.to_ascii_lowercase().as_str() {
                            "ao" => BakeMapKind::Ao,
                            "curvature" => BakeMapKind::Curvature,
                            "thickness" => BakeMapKind::Thickness,
                            "normal" => BakeMapKind::Normal,
                            "lightmap" => BakeMapKind::Lightmap,
                            "vertex_gi" => BakeMapKind::VertexGi,
                            other => {
                                return Err(AiError::InvalidArguments(format!(
                                    "unknown bake map '{other}', expected ao|curvature|thickness|normal|lightmap|vertex_gi"
                                )))
                            }
                        };
                        if !parsed.contains(&kind) {
                            parsed.push(kind);
                        }
                    }
                    if parsed.is_empty() {
                        return Err(AiError::InvalidArguments(
                            "'maps' must contain at least one map kind".into(),
                        ));
                    }
                    parsed
                }
            };
            let resolution = match args.get("resolution") {
                None | Some(Value::Null) => defaults.resolution,
                Some(v) => {
                    let r = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'resolution' must be an integer in 16..={}",
                            tessel_core::MAX_MESH_TEX_SIZE
                        ))
                    })?;
                    if !(16..=u64::from(tessel_core::MAX_MESH_TEX_SIZE)).contains(&r) {
                        return Err(AiError::InvalidArguments(format!(
                            "'resolution' must be in 16..={}",
                            tessel_core::MAX_MESH_TEX_SIZE
                        )));
                    }
                    r as u32
                }
            };
            let samples = match args.get("samples") {
                None | Some(Value::Null) => defaults.samples,
                Some(v) => {
                    let s = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'samples' must be an integer in 4..=64".into())
                    })?;
                    if !(4..=64).contains(&s) {
                        return Err(AiError::InvalidArguments(
                            "'samples' must be in 4..=64".into(),
                        ));
                    }
                    s as u32
                }
            };
            let max_distance = match args.get("max_distance") {
                None | Some(Value::Null) => defaults.max_distance,
                Some(v) => {
                    let f = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'max_distance' must be a number".into())
                    })? as f32;
                    if !f.is_finite() || !(0.0..=100.0).contains(&f) {
                        return Err(AiError::InvalidArguments(
                            "'max_distance' must be a finite number in 0.0..=100.0".into(),
                        ));
                    }
                    f
                }
            };
            let bias = match args.get("bias") {
                None | Some(Value::Null) => defaults.bias,
                Some(v) => {
                    let f = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'bias' must be a number".into())
                    })? as f32;
                    if !f.is_finite() || !(0.0..=1.0).contains(&f) {
                        return Err(AiError::InvalidArguments(
                            "'bias' must be a finite number in 0.0..=1.0".into(),
                        ));
                    }
                    f
                }
            };
            let dilation_px = match args.get("dilation_px") {
                None | Some(Value::Null) => defaults.dilation_px,
                Some(v) => {
                    let d = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'dilation_px' must be an integer in 0..=16".into(),
                        )
                    })?;
                    if d > 16 {
                        return Err(AiError::InvalidArguments(
                            "'dilation_px' must be in 0..=16".into(),
                        ));
                    }
                    d as u32
                }
            };
            let attach_ao = match args.get("attach_ao") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'attach_ao' must be a boolean".into(),
                    ))
                }
            };
            let attach_normal = match args.get("attach_normal") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'attach_normal' must be a boolean".into(),
                    ))
                }
            };
            let attach_lightmap = parse_opt_bool_default(args, "attach_lightmap", true)?;
            let attach_vertex_gi = parse_opt_bool_default(args, "attach_vertex_gi", true)?;
            let gi_defaults = GiBakeParams::default();
            let direct_intensity =
                crate::translator::scene::read_opt_bounded_f32(args, "direct_intensity", 0.0, 4.0)?
                    .unwrap_or(gi_defaults.direct_intensity);
            let bounce_intensity =
                crate::translator::scene::read_opt_bounded_f32(args, "bounce_intensity", 0.0, 4.0)?
                    .unwrap_or(gi_defaults.bounce_intensity);
            let sky_intensity =
                crate::translator::scene::read_opt_bounded_f32(args, "sky_intensity", 0.0, 4.0)?
                    .unwrap_or(gi_defaults.sky_intensity);
            let include_scene_occluders = parse_opt_bool_default(
                args,
                "include_scene_occluders",
                gi_defaults.include_scene_occluders,
            )?;
            let lightmap_intensity_override = crate::translator::scene::read_opt_bounded_f32(
                args,
                "lightmap_intensity",
                0.0,
                4.0,
            )?;
            let hdr_lightmap =
                parse_opt_bool_default(args, "hdr_lightmap", gi_defaults.hdr_lightmap)?;
            let hdr_max_range =
                crate::translator::scene::read_opt_bounded_f32(args, "hdr_max_range", 1.0, 64.0)?
                    .unwrap_or(gi_defaults.hdr_max_range);
            let bounces = match args.get("bounces") {
                None | Some(Value::Null) => gi_defaults.bounces,
                Some(v) => {
                    let b = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'bounces' must be an integer (1 or 2)".into())
                    })?;
                    if !(1..=2).contains(&b) {
                        return Err(AiError::InvalidArguments("'bounces' must be 1 or 2".into()));
                    }
                    b as u8
                }
            };
            let gi_params = GiBakeParams {
                direct_intensity,
                bounce_intensity,
                sky_intensity,
                include_scene_occluders,
                hdr_lightmap,
                hdr_max_range,
                bounces,
            };
            let output_prefix = match args.get("output_prefix") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => {
                    let trimmed = s.trim();
                    (!trimmed.is_empty()).then_some(trimmed)
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'output_prefix' must be a string".into(),
                    ))
                }
            };

            let explicit_max = crate::translator::mesh_csg_uv::parse_opt_max_triangles(args)?;
            let max_triangles = crate::translator::mesh_csg_uv::effective_node_max_triangles(
                scene,
                node_id,
                explicit_max,
            );
            let ray_maps = u32::from(maps.contains(&BakeMapKind::Ao))
                + u32::from(maps.contains(&BakeMapKind::Thickness))
                + if maps.contains(&BakeMapKind::Lightmap) {
                    2
                } else {
                    0
                };
            let params = BakeParams {
                resolution,
                samples,
                max_distance,
                bias,
                dilation_px,
                maps,
                max_triangles,
            };
            let mesh_tri_count = scene
                .lowpoly_meshes
                .get(&node_id)
                .ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "low-poly mesh not found for node_id {}",
                        node_id.0
                    ))
                })?
                .triangle_count();
            let guard_report = tessel_core::evaluate_texture_bake_guard(
                "mesh_bake_maps",
                mesh_tri_count,
                resolution,
                samples,
                ray_maps,
                max_triangles,
            )
            .into_result()?;
            let bakes_uv_maps = params
                .maps
                .iter()
                .any(|k| !matches!(k, BakeMapKind::VertexGi));
            let needs_uv = bakes_uv_maps
                && scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .is_some_and(|m| mesh_needs_auto_uvs(m));
            // Bake using the exact UVs that Command::ProjectMeshUvs(Box) will persist so baked
            // texels and stored face UVs stay 1:1 aligned even on non-planar quads/n-gons.
            let baked = if needs_uv {
                let original_arc = scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .cloned()
                    .ok_or(tessel_core::CoreError::LowPolyMeshNotFound(node_id))?;
                let projected = tessel_core::mesh::ops::project_uvs(
                    &original_arc,
                    tessel_core::mesh::UvProjection::Box,
                )?;
                scene
                    .lowpoly_meshes
                    .insert(node_id, std::sync::Arc::new(projected));
                let res = bake_mesh_maps_in_scene(scene, node_id, &params, &gi_params);
                scene.lowpoly_meshes.insert(node_id, original_arc);
                res?
            } else {
                bake_mesh_maps_in_scene(scene, node_id, &params, &gi_params)?
            };

            // Pre-validate all output paths and encode PNG bytes BEFORE mutating scene or writing disk
            // so any validation/command failure leaves zero orphaned files and zero partial mutations.
            let mut pending_writes: Vec<(&'static str, std::path::PathBuf, Vec<u8>)> = Vec::new();
            if let Some(prefix) = output_prefix {
                let candidates = [
                    ("ao", baked.ao.as_ref()),
                    ("curvature", baked.curvature.as_ref()),
                    ("thickness", baked.thickness.as_ref()),
                    ("normal", baked.normal.as_ref()),
                    ("lightmap", baked.lightmap.as_ref()),
                ];
                for (suffix, maybe_tex) in candidates {
                    if let Some(tex) = maybe_tex {
                        let rel = format!("{prefix}_{suffix}.png");
                        let target =
                            tessel_io::resolve_sandbox_file_path(allowed_export_dir, &rel, is_ws)?;
                        let png = export_mesh_texture_png_bytes(tex)?;
                        pending_writes.push((suffix, target, png));
                    }
                }
            }

            let mut attach_cmds = Vec::new();
            let mut ao_attached = false;
            let mut normal_attached = false;
            let mut lightmap_attached = false;
            let mut vertex_gi_attached = false;
            let vertex_gi_vertices = baked.vertex_gi.as_ref().map_or(0, |m| m.len());
            if needs_uv {
                attach_cmds.push(Command::ProjectMeshUvs {
                    node_id,
                    mode: tessel_core::mesh::UvProjection::Box,
                });
            }
            if attach_ao {
                if let Some(ao_tex) = baked.ao {
                    attach_cmds.push(Command::SetMeshAoMap {
                        node_id,
                        ao_map: Some(ao_tex),
                    });
                    ao_attached = true;
                }
            }
            if attach_normal {
                if let Some(norm_tex) = baked.normal {
                    attach_cmds.push(Command::SetMeshNormalMap {
                        node_id,
                        normal_map: Some(norm_tex),
                    });
                    normal_attached = true;
                }
            }
            if attach_lightmap {
                if let Some(lm_tex) = baked.lightmap {
                    attach_cmds.push(Command::SetMeshLightmap {
                        node_id,
                        lightmap: Some(lm_tex),
                    });
                    lightmap_attached = true;
                    if let Some(mut mat) = scene.lowpoly_meshes.get(&node_id).map(|m| m.material) {
                        let mut mat_changed = false;
                        if let Some(lm_int) = lightmap_intensity_override {
                            mat.lightmap_intensity = lm_int;
                            mat_changed = true;
                        }
                        if (mat.lightmap_hdr_range - baked.lightmap_hdr_range).abs() > 1e-5 {
                            mat.lightmap_hdr_range = baked.lightmap_hdr_range;
                            mat_changed = true;
                        }
                        if mat_changed {
                            attach_cmds.push(Command::SetMeshMaterial {
                                node_id,
                                material: mat,
                            });
                        }
                    }
                }
            }
            if attach_vertex_gi {
                if let Some(vgi_colors) = baked.vertex_gi {
                    attach_cmds.push(Command::SetMeshVertexColors {
                        node_id,
                        updates: vgi_colors.into_iter().collect(),
                    });
                    vertex_gi_attached = true;
                }
            }
            let executed_attach = !attach_cmds.is_empty();
            execute_commands(history, scene, attach_cmds)?;

            let mut files = serde_json::Map::new();
            let mut written_paths: Vec<std::path::PathBuf> = Vec::new();
            for (suffix, target, png) in pending_writes {
                let write_res =
                    tessel_io::write_sandbox_bytes_atomic(allowed_export_dir, &target, &png, is_ws);
                if let Err(err) = write_res {
                    for p in &written_paths {
                        let _ = std::fs::remove_file(p);
                    }
                    if executed_attach {
                        let _ = history.undo(scene);
                    }
                    return Err(err.into());
                }
                written_paths.push(target.clone());
                let out_path = match active_workspace {
                    Some(ws) => crate::mcp::workspace::rel_display(&ws.root_dir, &target),
                    None => target.display().to_string(),
                };
                files.insert(suffix.into(), json!(out_path));
            }

            let mut resp = json!({
                "ok": true,
                "node_id": node_id.0,
                "resolution": resolution,
                "samples": samples,
                "covered_texels": baked.covered_texels,
                "ao_attached": ao_attached,
                "normal_attached": normal_attached,
                "lightmap_attached": lightmap_attached,
                "vertex_gi_attached": vertex_gi_attached,
                "vertex_gi_vertices": vertex_gi_vertices,
                "auto_unwrapped": needs_uv,
                "gi_scene_triangles": baked.gi_scene_triangles,
                "gi_scene_lights": baked.gi_scene_lights,
                "files": files,
                "polyguard": crate::translator::mesh_csg_uv::polyguard_summary_json(&guard_report)
            });
            if !guard_report.warnings.is_empty() {
                resp["warnings"] = json!(guard_report.warnings);
            }
            Ok(resp)
        }
        "mesh_layer_add" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let opacity = args
                .get("opacity")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.0, 1.0))
                .unwrap_or(1.0);
            let fill_color = if let Some(raw) = args.get("palette_index").and_then(Value::as_u64) {
                let idx = u8::try_from(raw)
                    .ok()
                    .and_then(|v| PaletteIndex::new(v).ok())
                    .ok_or_else(|| AiError::InvalidArguments("invalid 'palette_index'".into()))?;
                let c =
                    scene.palette.get(idx).map(|e| e.color).ok_or_else(|| {
                        AiError::InvalidArguments("palette index not defined".into())
                    })?;
                Some(c)
            } else {
                None
            };
            history.execute(
                scene,
                Command::AddMeshPaintLayer {
                    node_id,
                    name,
                    opacity,
                    fill_color,
                },
            )?;
            let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "low-poly mesh not found for node_id {}",
                    node_id.0
                ))
            })?;
            let active_id = mesh.active_paint_layer.unwrap_or(0);
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "layer_id": active_id,
                "layer_count": mesh.paint_layers.len()
            }))
        }
        "mesh_layer_set" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let layer_id = args
                .get("layer_id")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| AiError::InvalidArguments("missing valid 'layer_id'".into()))?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let visible = args.get("visible").and_then(Value::as_bool);
            let opacity = args
                .get("opacity")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.0, 1.0));
            let set_active = args.get("active").and_then(Value::as_bool).unwrap_or(false);
            history.execute(
                scene,
                Command::SetMeshPaintLayer {
                    node_id,
                    layer_id,
                    name,
                    visible,
                    opacity,
                    set_active,
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "layer_id": layer_id }))
        }
        "mesh_layer_delete" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let layer_id = args
                .get("layer_id")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| AiError::InvalidArguments("missing valid 'layer_id'".into()))?;
            history.execute(scene, Command::DeleteMeshPaintLayer { node_id, layer_id })?;
            let (remaining, active_layer_id) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| (m.paint_layers.len(), m.active_paint_layer))
                .unwrap_or((0, None));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "deleted_layer_id": layer_id,
                "active_layer_id": active_layer_id,
                "layer_count": remaining
            }))
        }
        "mesh_layer_list" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "low-poly mesh not found for node_id {}",
                    node_id.0
                ))
            })?;
            let layers: Vec<Value> = mesh
                .paint_layers
                .iter()
                .map(|l| {
                    json!({
                        "id": l.id,
                        "name": l.name,
                        "visible": l.visible,
                        "opacity": l.opacity,
                        "active": mesh.active_paint_layer == Some(l.id),
                        "width": l.texture.width,
                        "height": l.texture.height
                    })
                })
                .collect();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "active_layer_id": mesh.active_paint_layer,
                "layers": layers
            }))
        }
        "mesh_paint_spot" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let idx = parse_palette_index(args, 3)?;
            let color = scene
                .palette
                .get(idx)
                .map(|e| e.color)
                .ok_or_else(|| AiError::InvalidArguments("palette index not defined".into()))?;
            let radius_px = args
                .get("radius_px")
                .and_then(Value::as_f64)
                .unwrap_or(10.0) as f32;
            let mirror_x = match args.get("mirror_x").filter(|v| !v.is_null()) {
                None => false,
                Some(v) => v.as_bool().ok_or_else(|| {
                    AiError::InvalidArguments("'mirror_x' must be a boolean".into())
                })?,
            };
            let radius_world_arg = args
                .get("radius_world")
                .and_then(Value::as_f64)
                .map(|v| v as f32);
            let camera_pos = parse_opt_vec3(args, "camera_pos")?;
            let across_seams = args
                .get("across_seams")
                .and_then(Value::as_bool)
                .unwrap_or(radius_world_arg.is_some() || camera_pos.is_some());
            let parsed_falloff = match args.get("falloff").filter(|v| !v.is_null()) {
                None => None,
                Some(v) => {
                    let s = v.as_str().ok_or_else(|| {
                        AiError::InvalidArguments("'falloff' must be a string".into())
                    })?;
                    let f = match crate::translator::helpers::normalize_strict_enum_str(s, "falloff")?.as_str() {
                        "constant" | "hard" => tessel_core::SculptFalloff::Constant,
                        "smooth" | "soft" => tessel_core::SculptFalloff::Smooth,
                        "linear" => tessel_core::SculptFalloff::Linear,
                        "sharp" => tessel_core::SculptFalloff::Sharp,
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unknown paint falloff '{other}', expected constant|smooth|linear|sharp"
                            )))
                        }
                    };
                    Some(f)
                }
            };
            let parsed_hardness = match args.get("hardness").filter(|v| !v.is_null()) {
                None => None,
                Some(v) => {
                    let h = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'hardness' must be a number".into())
                    })? as f32;
                    if !h.is_finite() || !(0.0..=1.0).contains(&h) {
                        return Err(AiError::InvalidArguments(
                            "'hardness' must be a finite number in 0.0..=1.0".into(),
                        ));
                    }
                    Some(h)
                }
            };
            let opacity = match args.get("opacity").filter(|v| !v.is_null()) {
                None => 1.0_f32,
                Some(v) => {
                    let o = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'opacity' must be a number".into())
                    })? as f32;
                    if !o.is_finite() || !(0.0..=1.0).contains(&o) {
                        return Err(AiError::InvalidArguments(
                            "'opacity' must be a finite number in 0.0..=1.0".into(),
                        ));
                    }
                    o
                }
            };
            let (falloff, hardness) = match (parsed_falloff, parsed_hardness) {
                (Some(f), Some(h)) => (f, h),
                (Some(f), None) => (
                    f,
                    if f == tessel_core::SculptFalloff::Constant {
                        1.0
                    } else {
                        0.0
                    },
                ),
                (None, Some(h)) => (
                    if h < 0.9999 {
                        tessel_core::SculptFalloff::Smooth
                    } else {
                        tessel_core::SculptFalloff::Constant
                    },
                    h,
                ),
                (None, None) => (tessel_core::SculptFalloff::Constant, 1.0),
            };
            let falloff_label = match falloff {
                tessel_core::SculptFalloff::Constant => "constant",
                tessel_core::SculptFalloff::Smooth => "smooth",
                tessel_core::SculptFalloff::Linear => "linear",
                tessel_core::SculptFalloff::Sharp => "sharp",
            };

            let space_label = match args.get("space").filter(|v| !v.is_null()) {
                None => "local",
                Some(v) => {
                    let s = v.as_str().ok_or_else(|| {
                        AiError::InvalidArguments("'space' must be 'local' or 'world'".into())
                    })?;
                    match crate::translator::helpers::normalize_strict_enum_str(s, "space")?
                        .as_str()
                    {
                        "local" => "local",
                        "world" => "world",
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unknown coordinate space '{other}', expected 'local' or 'world'"
                            )))
                        }
                    }
                }
            };
            let is_world_space = space_label == "world";

            let needs_uv = scene
                .lowpoly_meshes
                .get(&node_id)
                .is_some_and(|m| mesh_needs_auto_uvs(m));

            if across_seams && args.get("uv").is_none() {
                let raw_point = parse_opt_vec3(args, "point")?.ok_or_else(|| {
                    AiError::InvalidArguments("missing 'point' for 3D seam-aware paint".into())
                })?;
                let raw_normal = parse_opt_vec3(args, "normal")?;
                let world_mat = scene.node_world_matrix(node_id);
                let inv_world = world_mat.inverse();
                let (point, brush_normal, world_scale_factor) =
                    if is_world_space && inv_world.is_finite() {
                        let lp = inv_world.transform_point3(raw_point);
                        let ln = raw_normal.map(|n| {
                            world_mat
                                .transpose()
                                .transform_vector3(n)
                                .normalize_or_zero()
                        });
                        let avg_scale = ((world_mat.x_axis.length()
                            + world_mat.y_axis.length()
                            + world_mat.z_axis.length())
                            / 3.0)
                            .max(1e-4);
                        (lp, ln, avg_scale)
                    } else {
                        (raw_point, raw_normal, 1.0)
                    };
                let mesh = scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .ok_or_else(|| AiError::InvalidArguments("low-poly mesh not found".into()))?;
                let (min_b, max_b) = mesh.bounds();
                let diag = (max_b - min_b).length().max(1e-3);
                let tex_size = mesh
                    .texture
                    .as_ref()
                    .map(|t| t.width.max(t.height) as f32)
                    .unwrap_or(tessel_core::DEFAULT_MESH_TEX_SIZE as f32);
                let radius = radius_world_arg
                    .map(|rw| rw / world_scale_factor)
                    .unwrap_or_else(|| ((radius_px / tex_size) * diag * 1.2).max(1e-3))
                    .clamp(1e-4, 100.0);

                // Transform world-space camera_pos into mesh-local space if node has a transform.
                let local_cam = camera_pos.map(|cam| {
                    if inv_world.is_finite() {
                        inv_world.transform_point3(cam)
                    } else {
                        cam
                    }
                });

                let mut cmds = Vec::with_capacity(3);
                if needs_uv {
                    cmds.push(Command::ProjectMeshUvs {
                        node_id,
                        mode: tessel_core::mesh::UvProjection::Box,
                    });
                }
                cmds.push(Command::PaintMeshSpot3D {
                    node_id,
                    center: point,
                    radius,
                    color,
                    brush_normal,
                    camera_pos: local_cam,
                    falloff,
                    hardness,
                    opacity,
                });
                if mirror_x {
                    let mirrored_center = glam::Vec3::new(-point.x, point.y, point.z);
                    let mirrored_normal = brush_normal.map(|n| glam::Vec3::new(-n.x, n.y, n.z));
                    let mirrored_cam = local_cam.map(|c| glam::Vec3::new(-c.x, c.y, c.z));
                    cmds.push(Command::PaintMeshSpot3D {
                        node_id,
                        center: mirrored_center,
                        radius,
                        color,
                        brush_normal: mirrored_normal,
                        camera_pos: mirrored_cam,
                        falloff,
                        hardness,
                        opacity,
                    });
                }
                execute_commands(history, scene, cmds)?;
                let painted_pixels = history.last_painted_pixels();
                let hit = painted_pixels > 0;
                let (active_layer_id, hit_face_id) = scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .map(|m| {
                        let face = if hit {
                            find_closest_hit_face(m, point, radius, brush_normal)
                        } else {
                            None
                        };
                        (m.active_paint_layer, face)
                    })
                    .unwrap_or((None, None));
                let mut resp = json!({
                    "ok": true,
                    "node_id": node_id.0,
                    "across_seams": true,
                    "space": space_label,
                    "center": [point.x, point.y, point.z],
                    "radius_world": radius * world_scale_factor,
                    "camera_culled": local_cam.is_some(),
                    "mirror_x": mirror_x,
                    "falloff": falloff_label,
                    "hardness": hardness,
                    "opacity": opacity,
                    "painted_pixels": painted_pixels,
                    "covered_texels": painted_pixels,
                    "hit": hit,
                    "hit_face_id": hit_face_id,
                    "active_layer_id": active_layer_id,
                    "auto_unwrapped": needs_uv
                });
                if !hit {
                    resp["warnings"] = json!([format!(
                        "stroke painted 0 texels (target point fell outside mesh surface in space='{space_label}'; verify coordinate space 'local' vs 'world' or increase radius_world)"
                    )]);
                }
                return Ok(resp);
            }

            let mut mirror_uv: Option<[f32; 2]> = None;
            let uv = if let Some(uv_arr) = args.get("uv").and_then(Value::as_array) {
                if uv_arr.len() != 2 {
                    return Err(AiError::InvalidArguments("'uv' must have 2 numbers".into()));
                }
                [
                    uv_arr[0].as_f64().unwrap_or(0.5) as f32,
                    uv_arr[1].as_f64().unwrap_or(0.5) as f32,
                ]
            } else {
                let p_arr = args
                    .get("point")
                    .and_then(Value::as_array)
                    .ok_or_else(|| AiError::InvalidArguments("missing 'uv' or 'point'".into()))?;
                let n_arr = args
                    .get("normal")
                    .and_then(Value::as_array)
                    .ok_or_else(|| AiError::InvalidArguments("missing 'normal'".into()))?;
                if p_arr.len() != 3 || n_arr.len() != 3 {
                    return Err(AiError::InvalidArguments(
                        "'point' and 'normal' must have 3 numbers".into(),
                    ));
                }
                let raw_point = glam::Vec3::new(
                    p_arr[0].as_f64().unwrap_or(0.0) as f32,
                    p_arr[1].as_f64().unwrap_or(0.0) as f32,
                    p_arr[2].as_f64().unwrap_or(0.0) as f32,
                );
                let raw_normal = glam::Vec3::new(
                    n_arr[0].as_f64().unwrap_or(0.0) as f32,
                    n_arr[1].as_f64().unwrap_or(1.0) as f32,
                    n_arr[2].as_f64().unwrap_or(0.0) as f32,
                );
                let (point, normal) = if is_world_space {
                    let world_mat = scene.node_world_matrix(node_id);
                    let inv_world = world_mat.inverse();
                    if inv_world.is_finite() {
                        (
                            inv_world.transform_point3(raw_point),
                            world_mat
                                .transpose()
                                .transform_vector3(raw_normal)
                                .normalize_or_zero(),
                        )
                    } else {
                        (raw_point, raw_normal)
                    }
                } else {
                    (raw_point, raw_normal)
                };
                let (min_b, max_b) = scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .map(|m| m.bounds())
                    .ok_or_else(|| AiError::InvalidArguments("low-poly mesh not found".into()))?;
                if mirror_x {
                    mirror_uv = Some(tessel_core::box_atlas_uv(
                        glam::Vec3::new(-point.x, point.y, point.z),
                        glam::Vec3::new(-normal.x, normal.y, normal.z),
                        min_b,
                        max_b,
                    ));
                }
                tessel_core::box_atlas_uv(point, normal, min_b, max_b)
            };
            let mut cmds = Vec::with_capacity(3);
            if needs_uv {
                cmds.push(Command::ProjectMeshUvs {
                    node_id,
                    mode: tessel_core::mesh::UvProjection::Box,
                });
            }
            cmds.push(Command::PaintMeshTexture {
                node_id,
                uv,
                radius_px,
                color,
                falloff,
                hardness,
                opacity,
            });
            if let Some(muv) = mirror_uv {
                cmds.push(Command::PaintMeshTexture {
                    node_id,
                    uv: muv,
                    radius_px,
                    color,
                    falloff,
                    hardness,
                    opacity,
                });
            }
            execute_commands(history, scene, cmds)?;
            let painted_pixels = history.last_painted_pixels();
            let hit = painted_pixels > 0;
            let active_layer_id = scene
                .lowpoly_meshes
                .get(&node_id)
                .and_then(|m| m.active_paint_layer);
            let mut resp = json!({
                "ok": true,
                "node_id": node_id.0,
                "space": space_label,
                "uv": uv,
                "mirror_x": mirror_x,
                "falloff": falloff_label,
                "hardness": hardness,
                "opacity": opacity,
                "painted_pixels": painted_pixels,
                "covered_texels": painted_pixels,
                "hit": hit,
                "active_layer_id": active_layer_id,
                "auto_unwrapped": needs_uv
            });
            if !hit {
                resp["warnings"] = json!([format!(
                    "stroke painted 0 texels (target uv/point fell outside texture bounds in space='{space_label}'; verify coordinate space 'local' vs 'world' or uv range [0, 1])"
                )]);
            }
            Ok(resp)
        }
        "mesh_paint_line" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let idx = parse_palette_index(args, 3)?;
            let color = scene
                .palette
                .get(idx)
                .map(|e| e.color)
                .ok_or_else(|| AiError::InvalidArguments("palette index not defined".into()))?;
            let parse_uv = |key: &str| -> Result<[f32; 2], AiError> {
                let arr = args
                    .get(key)
                    .and_then(Value::as_array)
                    .ok_or_else(|| AiError::InvalidArguments(format!("missing '{key}'")))?;
                if arr.len() != 2 {
                    return Err(AiError::InvalidArguments(format!(
                        "'{key}' must have 2 numbers"
                    )));
                }
                let u = arr[0].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'{key}[0]' must be number"))
                })? as f32;
                let v = arr[1].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'{key}[1]' must be number"))
                })? as f32;
                if !u.is_finite() || !v.is_finite() {
                    return Err(AiError::InvalidArguments(format!("'{key}' must be finite")));
                }
                Ok([u, v])
            };
            let uv_start = parse_uv("uv_start")?;
            let uv_end = parse_uv("uv_end")?;
            let width_px = args.get("width_px").and_then(Value::as_f64).unwrap_or(4.0) as f32;
            if !width_px.is_finite() || width_px <= 0.0 {
                return Err(AiError::InvalidArguments(
                    "'width_px' must be finite and > 0".into(),
                ));
            }
            history.execute(
                scene,
                Command::PaintMeshLine {
                    node_id,
                    uv_start,
                    uv_end,
                    width_px,
                    color,
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0 }))
        }
        "mesh_paint_rect" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let idx = parse_palette_index(args, 3)?;
            let color = scene
                .palette
                .get(idx)
                .map(|e| e.color)
                .ok_or_else(|| AiError::InvalidArguments("palette index not defined".into()))?;
            let parse_uv = |key: &str| -> Result<[f32; 2], AiError> {
                let arr = args
                    .get(key)
                    .and_then(Value::as_array)
                    .ok_or_else(|| AiError::InvalidArguments(format!("missing '{key}'")))?;
                if arr.len() != 2 {
                    return Err(AiError::InvalidArguments(format!(
                        "'{key}' must have 2 numbers"
                    )));
                }
                let u = arr[0].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'{key}[0]' must be number"))
                })? as f32;
                let v = arr[1].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'{key}[1]' must be number"))
                })? as f32;
                if !u.is_finite() || !v.is_finite() {
                    return Err(AiError::InvalidArguments(format!("'{key}' must be finite")));
                }
                Ok([u, v])
            };
            let uv_min = parse_uv("uv_min")?;
            let uv_max = parse_uv("uv_max")?;
            history.execute(
                scene,
                Command::PaintMeshRect {
                    node_id,
                    uv_min,
                    uv_max,
                    color,
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0 }))
        }
        "mesh_paint_gradient" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or(scene.selected_node)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            let parse_rgba = |key: &str| -> Result<[f32; 4], AiError> {
                let arr = args
                    .get(key)
                    .and_then(Value::as_array)
                    .ok_or_else(|| AiError::InvalidArguments(format!("missing '{key}' array")))?;
                if arr.len() != 3 && arr.len() != 4 {
                    return Err(AiError::InvalidArguments(format!(
                        "'{key}' must have 3 or 4 numbers in 0.0..=1.0"
                    )));
                }
                let mut out = [1.0f32; 4];
                for (i, item) in arr.iter().enumerate() {
                    let v = item.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!("'{key}[{i}]' must be a number"))
                    })? as f32;
                    if !v.is_finite() {
                        return Err(AiError::InvalidArguments(format!(
                            "'{key}[{i}]' must be finite"
                        )));
                    }
                    out[i] = v.clamp(0.0, 1.0);
                }
                Ok(out)
            };
            let start_color = parse_rgba("start_color")?;
            let end_color = parse_rgba("end_color")?;
            let axis = match args.get("axis").filter(|v| !v.is_null()) {
                None => [0.0, 1.0, 0.0],
                Some(val) => {
                    let arr = val.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'axis' must be a 3-number array [x,y,z]".into())
                    })?;
                    if arr.len() != 3 {
                        return Err(AiError::InvalidArguments(
                            "'axis' must have 3 numbers".into(),
                        ));
                    }
                    let mut out = [0.0f32; 3];
                    for (i, item) in arr.iter().enumerate() {
                        let v = item.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(format!("'axis[{i}]' must be a number"))
                        })? as f32;
                        if !v.is_finite() {
                            return Err(AiError::InvalidArguments(format!(
                                "'axis[{i}]' must be finite"
                            )));
                        }
                        out[i] = v;
                    }
                    out
                }
            };
            let min_t = parse_opt_f32_opt(args, "min_t")?;
            let max_t = parse_opt_f32_opt(args, "max_t")?;
            let power = parse_opt_f32_opt(args, "power")?.unwrap_or(1.0);
            let blend_mode = match args
                .get("blend_mode")
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_str().ok_or_else(|| {
                        AiError::InvalidArguments("'blend_mode' must be a string".into())
                    })
                })
                .transpose()?
                .unwrap_or("replace")
            {
                "replace" => tessel_core::GradientBlendMode::Replace,
                "multiply" => tessel_core::GradientBlendMode::Multiply,
                "mix" => tessel_core::GradientBlendMode::Mix,
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported blend_mode '{other}'; use replace|multiply|mix"
                    )));
                }
            };
            let blend_factor = parse_opt_f32_opt(args, "blend_factor")?.unwrap_or(1.0);
            let params = tessel_core::PaintGradientParams {
                axis,
                start_color,
                end_color,
                min_t,
                max_t,
                power,
                blend_mode,
                blend_factor,
            };
            history.execute(scene, Command::PaintMeshGradient { node_id, params })?;
            let vertex_count = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.vertex_colors.len());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "colored_vertices": vertex_count
            }))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
