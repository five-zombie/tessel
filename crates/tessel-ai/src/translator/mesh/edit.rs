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
        "mesh_sculpt_stroke" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let brush_str = args
                .get("brush")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'brush'".into()))?;
            let brush = match brush_str.to_ascii_lowercase().as_str() {
                "smooth" => tessel_core::SculptBrushKind::Smooth,
                "inflate" => tessel_core::SculptBrushKind::Inflate,
                "grab" => tessel_core::SculptBrushKind::Grab,
                "crease" => tessel_core::SculptBrushKind::Crease,
                "flatten" => tessel_core::SculptBrushKind::Flatten,
                "pinch" => tessel_core::SculptBrushKind::Pinch,
                "draw_sharp" => tessel_core::SculptBrushKind::DrawSharp,
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unknown sculpt brush '{other}', expected smooth|inflate|grab|crease|flatten|pinch|draw_sharp"
                    )))
                }
            };
            let parse_vec3 = |key: &str, default: Option<[f32; 3]>| -> Result<[f32; 3], AiError> {
                match args.get(key).filter(|v| !v.is_null()) {
                    None => default.ok_or_else(|| {
                        AiError::InvalidArguments(format!("missing '{key}' [x, y, z]"))
                    }),
                    Some(val) => {
                        let arr = val.as_array().ok_or_else(|| {
                            AiError::InvalidArguments(format!("'{key}' must be [x, y, z]"))
                        })?;
                        if arr.len() != 3 {
                            return Err(AiError::InvalidArguments(format!(
                                "'{key}' must have 3 numbers"
                            )));
                        }
                        let mut out = [0.0f32; 3];
                        for (i, item) in arr.iter().enumerate() {
                            let f = item.as_f64().ok_or_else(|| {
                                AiError::InvalidArguments(format!("'{key}[{i}]' must be number"))
                            })? as f32;
                            if !f.is_finite() {
                                return Err(AiError::InvalidArguments(format!(
                                    "'{key}[{i}]' must be finite"
                                )));
                            }
                            out[i] = f;
                        }
                        Ok(out)
                    }
                }
            };
            let center = parse_vec3("center", None)?;
            let normal = parse_vec3("normal", Some([0.0, 1.0, 0.0]))?;
            let drag_delta = parse_vec3("drag_delta", Some([0.0, 0.0, 0.0]))?;
            let radius = args
                .get("radius")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .ok_or_else(|| AiError::InvalidArguments("missing finite 'radius'".into()))?;
            if !radius.is_finite() || !(0.001..=50.0).contains(&radius) {
                return Err(AiError::InvalidArguments(
                    "'radius' must be a finite number in 0.001..=50.0".into(),
                ));
            }
            let strength = match args.get("strength").filter(|v| !v.is_null()) {
                None => 0.5f32,
                Some(v) => {
                    let f = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'strength' must be a number".into())
                    })? as f32;
                    if !f.is_finite() || !(-1.0..=1.0).contains(&f) {
                        return Err(AiError::InvalidArguments(
                            "'strength' must be a finite number in -1.0..=1.0".into(),
                        ));
                    }
                    f
                }
            };
            let mirror_x = match args.get("mirror_x").filter(|v| !v.is_null()) {
                None => false,
                Some(v) => v.as_bool().ok_or_else(|| {
                    AiError::InvalidArguments("'mirror_x' must be a boolean".into())
                })?,
            };
            let falloff = match args.get("falloff").filter(|v| !v.is_null()) {
                None => tessel_core::SculptFalloff::Smooth,
                Some(v) => match v
                    .as_str()
                    .ok_or_else(|| AiError::InvalidArguments("'falloff' must be a string".into()))?
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "smooth" => tessel_core::SculptFalloff::Smooth,
                    "linear" => tessel_core::SculptFalloff::Linear,
                    "sharp" => tessel_core::SculptFalloff::Sharp,
                    "constant" => tessel_core::SculptFalloff::Constant,
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown falloff '{other}', expected smooth|linear|sharp|constant"
                        )));
                    }
                },
            };
            history.execute(
                scene,
                Command::SculptMeshStroke {
                    node_id,
                    params: tessel_core::SculptStrokeParams {
                        brush,
                        center,
                        normal,
                        drag_delta,
                        radius,
                        strength,
                        mirror_x,
                        falloff,
                    },
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "brush": brush_str,
                "falloff": falloff,
                "radius": radius,
                "strength": strength,
                "mirror_x": mirror_x
            }))
        }
        "mesh_subdivide_face" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let mut face_ids = crate::translator::mesh_topology::resolve_single_or_filtered_faces(
                args, scene, node_id,
            )?;
            // Sort descending so splicing faces never invalidates earlier indices.
            face_ids.sort_by_key(|a| std::cmp::Reverse(a.0));
            face_ids.dedup();
            if face_ids.len() == 1 {
                history.execute(
                    scene,
                    Command::SubdivideMeshFace {
                        node_id,
                        face_id: face_ids[0],
                    },
                )?;
            } else {
                let cmds: Vec<Command> = face_ids
                    .iter()
                    .map(|&face_id| Command::SubdivideMeshFace { node_id, face_id })
                    .collect();
                history.execute(scene, Command::Transaction(cmds))?;
            }
            let (verts, faces) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or((0, 0), |m| (m.vertices.len(), m.faces.len()));
            let ids_out: Vec<usize> = face_ids.iter().rev().map(|f| f.0).collect();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "face_ids": ids_out,
                "subdivided_count": ids_out.len(),
                "vertices": verts,
                "faces": faces
            }))
        }
        "mesh_inspect" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let filter = crate::translator::mesh_topology::parse_mesh_spatial_filter(args)?;
            let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "low-poly mesh not found for node_id {}",
                    node_id.0
                ))
            })?;
            let (min_b, max_b) = mesh.bounds();
            let candidate_indices: Vec<usize> = if let Some(flt) = filter {
                tessel_core::select_faces_by_filter(mesh, &flt)?
                    .into_iter()
                    .map(|f| f.0)
                    .collect()
            } else {
                (0..mesh.faces.len()).collect()
            };
            let matched_count = candidate_indices.len();
            let faces: Vec<Value> = candidate_indices
                .iter()
                .copied()
                .take(64)
                .map(|fi| {
                    let f = &mesh.faces[fi];
                    let mut center = glam::Vec3::ZERO;
                    for &vi in &f.vertices {
                        if let Some(&p) = mesh.vertices.get(vi) {
                            center += p;
                        }
                    }
                    if !f.vertices.is_empty() {
                        center /= f.vertices.len() as f32;
                    }
                    let normal = if f.vertices.len() >= 3 {
                        let p0 = mesh
                            .vertices
                            .get(f.vertices[0])
                            .copied()
                            .unwrap_or_default();
                        let p1 = mesh
                            .vertices
                            .get(f.vertices[1])
                            .copied()
                            .unwrap_or_default();
                        let p2 = mesh
                            .vertices
                            .get(f.vertices[2])
                            .copied()
                            .unwrap_or_default();
                        (p1 - p0).cross(p2 - p0).normalize_or_zero()
                    } else {
                        glam::Vec3::Y
                    };
                    json!({
                        "face_id": fi,
                        "center": center.to_array(),
                        "normal": normal.to_array(),
                        "vertices": f.vertices.len(),
                        "palette_index": f.material.get()
                    })
                })
                .collect();
            let node_tf = scene.resolve_node_type_file(node_id);
            let missing_uv_face_count = mesh
                .faces
                .iter()
                .filter(|f| f.vertices.len() >= 3 && f.uvs.len() != f.vertices.len())
                .count();
            let has_uvs = !mesh.faces.is_empty() && missing_uv_face_count == 0;
            let mat = &mesh.material;
            let npr_slots = json!({
                "matcap": mesh.matcap_map.is_some(),
                "matcap_resolution": mesh.matcap_map.as_ref().map(|t| [t.width, t.height]),
                "face_sdf": mesh.face_sdf_map.is_some(),
                "face_sdf_resolution": mesh.face_sdf_map.as_ref().map(|t| [t.width, t.height]),
                "hatching_ramp": mesh.hatching_ramp_map.is_some(),
                "hatching_ramp_resolution": mesh.hatching_ramp_map.as_ref().map(|t| [t.width, t.height])
            });
            let material_meta = json!({
                "metallic": mat.metallic,
                "roughness": mat.roughness,
                "emissive": mat.emissive,
                "emissive_intensity": mat.emissive_intensity,
                "transmission": mat.transmission,
                "ior": mat.ior,
                "thin_walled": mat.thin_walled,
                "double_sided": mat.double_sided,
                "cast_shadow": mat.cast_shadow,
                "receive_shadow": mat.receive_shadow,
                "alpha_mode": mat.alpha_mode,
                "unlit": mat.unlit,
                "triplanar_mapping": mat.triplanar_mapping,
                "triplanar_scale": mat.triplanar_scale,
                "triplanar_sharpness": mat.triplanar_sharpness,
                "lightmap_intensity": mat.lightmap_intensity,
                "lightmap_hdr_range": mat.lightmap_hdr_range,
                "matcap_strength": mat.matcap_strength,
                "hatching_scale": mat.hatching_scale
            });
            let mut out = json!({
                "ok": true,
                "node_id": node_id.0,
                "type_file": node_tf.as_str(),
                "entity_kind": tessel_core::NodeKind::PolyMesh.entity_label_for_tier(Some(node_tf)),
                "max_triangles_per_mesh": node_tf.max_triangles_per_mesh(),
                "vertex_count": mesh.vertices.len(),
                "face_count": mesh.faces.len(),
                "smooth_shading": mesh.smooth_shading,
                "auto_smooth_angle_deg": mesh.auto_smooth_angle_deg,
                "modifier_count": mesh.modifiers.len(),
                "manual_weights": mesh.skin_weights.len(),
                "morphs": mesh.morphs.iter().map(|m| &m.name).collect::<Vec<_>>(),
                "bounds": { "min": min_b.to_array(), "max": max_b.to_array() },
                "faces_preview": faces
            });
            if let Some(obj) = out.as_object_mut() {
                obj.insert("has_uvs".into(), json!(has_uvs));
                obj.insert("missing_uv_face_count".into(), json!(missing_uv_face_count));
                obj.insert("has_texture".into(), json!(mesh.texture.is_some()));
                obj.insert(
                    "texture_resolution".into(),
                    json!(mesh.texture.as_ref().map(|t| [t.width, t.height])),
                );
                obj.insert("has_normal_map".into(), json!(mesh.normal_map.is_some()));
                obj.insert(
                    "normal_map_resolution".into(),
                    json!(mesh.normal_map.as_ref().map(|t| [t.width, t.height])),
                );
                obj.insert("has_ao_map".into(), json!(mesh.ao_map.is_some()));
                obj.insert(
                    "ao_map_resolution".into(),
                    json!(mesh.ao_map.as_ref().map(|t| [t.width, t.height])),
                );
                obj.insert("has_lightmap".into(), json!(mesh.lightmap.is_some()));
                obj.insert(
                    "lightmap_resolution".into(),
                    json!(mesh.lightmap.as_ref().map(|t| [t.width, t.height])),
                );
                obj.insert(
                    "has_roughness_map".into(),
                    json!(mesh.roughness_map.is_some()),
                );
                obj.insert(
                    "roughness_map_resolution".into(),
                    json!(mesh.roughness_map.as_ref().map(|t| [t.width, t.height])),
                );
                obj.insert("gpu_triplanar".into(), json!(mat.triplanar_mapping));
                obj.insert("layer_count".into(), json!(mesh.paint_layers.len()));
                obj.insert("active_layer_id".into(), json!(mesh.active_paint_layer));
                obj.insert("npr_slots".into(), npr_slots);
                obj.insert("material".into(), material_meta);
            }
            if filter.is_some() {
                out["matched_face_count"] = json!(matched_count);
                out["matched_face_ids"] = json!(candidate_indices);
            }
            Ok(out)
        }
        "mesh_list_vertices" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let filter = crate::translator::mesh_topology::parse_mesh_spatial_filter(args)?;
            let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "low-poly mesh not found for node_id {}",
                    node_id.0
                ))
            })?;
            let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(64)
                .clamp(1, 512) as usize;
            let candidate_ids: Vec<usize> = if let Some(flt) = filter {
                tessel_core::select_vertices_by_filter(mesh, &flt)?
            } else {
                (0..mesh.vertices.len()).collect()
            };
            let matched_count = candidate_ids.len();
            let vertices: Vec<Value> = candidate_ids
                .iter()
                .copied()
                .skip(offset)
                .take(limit)
                .map(|vi| json!({ "vertex_id": vi, "position": mesh.vertices[vi].to_array() }))
                .collect();
            let mut out = json!({
                "ok": true,
                "node_id": node_id.0,
                "vertex_count": mesh.vertices.len(),
                "offset": offset,
                "vertices": vertices
            });
            if filter.is_some() {
                out["matched_vertex_count"] = json!(matched_count);
                out["matched_vertex_ids"] = json!(candidate_ids);
            }
            Ok(out)
        }
        "mesh_extrude_face" => {
            crate::translator::mesh_csg_uv::execute_extrude_face(args, scene, history)
        }
        "mesh_inset_face" => {
            crate::translator::mesh_csg_uv::execute_inset_face(args, scene, history)
        }
        "mesh_translate_face" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let face_ids = crate::translator::mesh_topology::resolve_single_or_filtered_faces(
                args, scene, node_id,
            )?;
            let delta = parse_opt_vec3(args, "delta")?
                .ok_or_else(|| AiError::InvalidArguments("missing 'delta'".into()))?;
            if face_ids.len() == 1 {
                history.execute(
                    scene,
                    Command::TranslateMeshFace {
                        node_id,
                        face_id: face_ids[0],
                        delta,
                    },
                )?;
            } else {
                // Collect unique vertices across all matched faces so shared corners translate once.
                let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "low-poly mesh not found for node_id {}",
                        node_id.0
                    ))
                })?;
                let mut unique_verts = std::collections::BTreeSet::new();
                for &fid in &face_ids {
                    if let Some(f) = mesh.faces.get(fid.0) {
                        unique_verts.extend(f.vertices.iter().copied());
                    }
                }
                let vertex_ids: Vec<usize> = unique_verts.into_iter().collect();
                history.execute(
                    scene,
                    Command::MoveMeshVertices {
                        node_id,
                        vertex_ids,
                        delta,
                        falloff_radius: None,
                        falloff_type: tessel_core::ProportionalFalloff::Smooth,
                        mirror_x: false,
                    },
                )?;
            }
            let ids_out: Vec<usize> = face_ids.iter().map(|f| f.0).collect();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "face_id": ids_out[0],
                "face_ids": ids_out,
                "translated_count": ids_out.len()
            }))
        }
        "mesh_move_vertices" => {
            crate::translator::mesh_topology::execute_move_vertices(args, scene, history)
        }
        "mesh_set_vertex" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let vertex_idx = args
                .get("vertex_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'vertex_id'".into()))?
                as usize;
            let p_arr = args
                .get("position")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'position'".into()))?;
            if p_arr.len() != 3 {
                return Err(AiError::InvalidArguments(
                    "'position' must have 3 numbers".into(),
                ));
            }
            let position = glam::Vec3::new(
                p_arr[0].as_f64().unwrap_or(0.0) as f32,
                p_arr[1].as_f64().unwrap_or(0.0) as f32,
                p_arr[2].as_f64().unwrap_or(0.0) as f32,
            );
            history.execute(
                scene,
                Command::SetMeshVertex {
                    node_id,
                    vertex_id: vertex_idx,
                    position,
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "vertex_id": vertex_idx }))
        }
        "mesh_set_vertices" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let upd_arr = args
                .get("updates")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'updates' array".into()))?;
            let mut updates = Vec::with_capacity(upd_arr.len());
            for (i, item) in upd_arr.iter().enumerate() {
                let vid = item
                    .get("vertex_id")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| {
                        AiError::InvalidArguments(format!("'updates[{i}].vertex_id' missing"))
                    })? as usize;
                let pos = parse_opt_vec3(item, "position")?.ok_or_else(|| {
                    AiError::InvalidArguments(format!("'updates[{i}].position' missing"))
                })?;
                updates.push((vid, pos));
            }
            let count = updates.len();
            history.execute(scene, Command::SetMeshVerticesBatch { node_id, updates })?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "updated": count }))
        }
        "mesh_join" => {
            let target_node_id =
                resolve_single_node_id(args, "target_node_id", "target_node_name", scene, false)?;
            let exclude_pattern = parse_opt_str(args, "exclude_pattern")?;
            let mut raw_source_node_ids = Vec::new();
            if let Some(src_val) = args.get("source_node_ids") {
                if !src_val.is_null() {
                    let src_arr = src_val.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'source_node_ids' must be an array".into())
                    })?;
                    for v in src_arr {
                        let id = v.as_u64().ok_or_else(|| {
                            AiError::InvalidArguments("'source_node_ids' must be integers".into())
                        })?;
                        let nid = NodeId(id);
                        if nid != target_node_id && !raw_source_node_ids.contains(&nid) {
                            raw_source_node_ids.push(nid);
                        }
                    }
                }
            }
            if let Some(sname) = parse_opt_str(args, "source_node_name")? {
                let matched = match_node_ids_by_name_pattern(scene, sname)?;
                for nid in matched {
                    if nid != target_node_id
                        && scene.lowpoly_meshes.contains_key(&nid)
                        && !raw_source_node_ids.contains(&nid)
                    {
                        raw_source_node_ids.push(nid);
                    }
                }
            }
            let (source_node_ids, excluded_ids) =
                filter_excluded_node_ids(scene, raw_source_node_ids, exclude_pattern)?;
            if source_node_ids.is_empty() {
                return Err(AiError::InvalidArguments(if exclude_pattern.is_some() {
                    "no source Poly mesh nodes remained after applying 'exclude_pattern'".into()
                } else {
                    "missing 'source_node_ids' or matching 'source_node_name'".into()
                }));
            }
            let matched_ids: Vec<u64> = source_node_ids.iter().map(|id| id.0).collect();
            let matched_names: Vec<String> = source_node_ids
                .iter()
                .map(|id| {
                    scene
                        .nodes
                        .get(id)
                        .map(|n| n.name.clone())
                        .unwrap_or_default()
                })
                .collect();
            let joined_count = source_node_ids.len();
            history.execute(
                scene,
                Command::JoinLowPolyMeshes {
                    target_node_id,
                    source_node_ids,
                },
            )?;
            let (verts, faces) = scene
                .lowpoly_meshes
                .get(&target_node_id)
                .map_or((0, 0), |m| (m.vertices.len(), m.faces.len()));
            let mut out = json!({
                "ok": true,
                "target_node_id": target_node_id.0,
                "joined_sources": joined_count,
                "matched_count": joined_count,
                "matched_node_ids": matched_ids,
                "matched_names": matched_names,
                "vertices": verts,
                "faces": faces
            });
            if !excluded_ids.is_empty() {
                out["excluded_node_ids"] =
                    json!(excluded_ids.iter().map(|id| id.0).collect::<Vec<_>>());
            }
            Ok(out)
        }
        "mesh_mirror" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let axis = match args.get("axis").and_then(Value::as_str).unwrap_or("x") {
                "x" => 0u8,
                "y" => 1u8,
                "z" => 2u8,
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "invalid axis '{other}'; use 'x', 'y', or 'z'"
                    )));
                }
            };
            let merge_original = parse_opt_bool_default(args, "merge_original", true)?;
            let weld_seam = parse_opt_bool_default(args, "weld_seam", true)?;
            let remove_internal_faces =
                parse_opt_bool_default(args, "remove_internal_faces", true)?;
            let merge_threshold = parse_opt_f32_finite(
                args,
                "merge_threshold",
                tessel_core::mesh::ops::DEFAULT_MIRROR_MERGE_THRESHOLD,
            )?;
            if merge_threshold < 0.0 {
                return Err(AiError::InvalidArguments(
                    "'merge_threshold' must be >= 0.0".into(),
                ));
            }
            let use_default_cmd = weld_seam
                && remove_internal_faces
                && (merge_threshold - tessel_core::mesh::ops::DEFAULT_MIRROR_MERGE_THRESHOLD).abs()
                    <= 1e-7;
            if use_default_cmd {
                history.execute(
                    scene,
                    Command::MirrorLowPolyMesh {
                        node_id,
                        axis,
                        merge_original,
                    },
                )?;
            } else {
                let current = scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .ok_or(tessel_core::CoreError::LowPolyMeshNotFound(node_id))?
                    .clone();
                let next = tessel_core::mesh::ops::mirror_mesh_with_options(
                    &current,
                    axis,
                    merge_original,
                    merge_threshold,
                    weld_seam,
                    remove_internal_faces,
                )?;
                if merge_original {
                    let hard_limit = crate::translator::mesh_csg_uv::effective_node_max_triangles(
                        scene, node_id, None,
                    );
                    tessel_core::mesh::check_generated_triangle_limit(
                        "mirror_lowpoly_mesh",
                        next.triangle_count(),
                        hard_limit,
                    )?;
                }
                history.execute(
                    scene,
                    Command::ReplaceLowPolyMesh {
                        node_id,
                        mesh: Box::new(next),
                    },
                )?;
            }
            let (verts, faces) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or((0, 0), |m| (m.vertices.len(), m.faces.len()));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "vertices": verts,
                "faces": faces,
                "weld_seam": weld_seam,
                "remove_internal_faces": remove_internal_faces,
                "merge_threshold": merge_threshold
            }))
        }
        "mesh_taper" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let axis = match args.get("axis").and_then(Value::as_str).unwrap_or("y") {
                "x" => 0u8,
                "y" => 1u8,
                "z" => 2u8,
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "invalid axis '{other}'; use 'x', 'y', or 'z'"
                    )));
                }
            };
            let start_scale = args
                .get("start_scale")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'start_scale'".into()))?
                as f32;
            let end_scale = args
                .get("end_scale")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'end_scale'".into()))?
                as f32;
            history.execute(
                scene,
                Command::TaperLowPolyMesh {
                    node_id,
                    axis,
                    start_scale,
                    end_scale,
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0 }))
        }
        "mesh_bend" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let parse_ax = |key: &str| -> Result<u8, AiError> {
                match args.get(key).and_then(Value::as_str) {
                    Some("x") => Ok(0),
                    Some("y") => Ok(1),
                    Some("z") => Ok(2),
                    _ => Err(AiError::InvalidArguments(format!(
                        "'{key}' must be 'x', 'y', or 'z'"
                    ))),
                }
            };
            let bend_axis = parse_ax("bend_axis")?;
            let curve_axis = parse_ax("curve_axis")?;
            let angle_deg = args
                .get("angle_deg")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'angle_deg'".into()))?
                as f32;
            history.execute(
                scene,
                Command::BendLowPolyMesh {
                    node_id,
                    bend_axis,
                    curve_axis,
                    angle_rad: angle_deg.to_radians(),
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "angle_deg": angle_deg }))
        }
        "mesh_set_origin" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let origin_local = if let Some(explicit) = parse_opt_vec3(args, "origin")? {
                explicit
            } else {
                let (lo, hi) = scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .map(|m| m.bounds())
                    .ok_or_else(|| AiError::InvalidArguments("low-poly mesh not found".into()))?;
                match args.get("mode").and_then(Value::as_str).unwrap_or("center") {
                    "center" => (lo + hi) * 0.5,
                    "bottom" => glam::Vec3::new((lo.x + hi.x) * 0.5, lo.y, (lo.z + hi.z) * 0.5),
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown mode '{other}'; use 'center', 'bottom', or 'origin'"
                        )));
                    }
                }
            };
            history.execute(
                scene,
                Command::SetMeshOrigin {
                    node_id,
                    origin_local,
                },
            )?;
            let pos = scene
                .nodes
                .get(&node_id)
                .map(|n| n.transform.translation.to_array())
                .unwrap_or([0.0; 3]);
            Ok(json!({ "ok": true, "node_id": node_id.0, "position": pos }))
        }
        "mesh_apply_transform" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            history.execute(scene, Command::ApplyMeshTransform { node_id })?;
            let bounds = scene.lowpoly_meshes.get(&node_id).map(|m| {
                let (lo, hi) = m.bounds();
                json!({ "min": lo.to_array(), "max": hi.to_array() })
            });
            Ok(json!({ "ok": true, "node_id": node_id.0, "bounds": bounds }))
        }
        "mesh_weld_vertices" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let tolerance = args
                .get("tolerance")
                .and_then(Value::as_f64)
                .unwrap_or(0.001) as f32;
            let before = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.vertices.len());
            history.execute(scene, Command::WeldMeshVertices { node_id, tolerance })?;
            let after = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.vertices.len());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "vertices_before": before,
                "vertices_after": after,
                "removed": before.saturating_sub(after)
            }))
        }
        "mesh_flip_normals" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let face_ids = crate::translator::mesh_topology::resolve_multi_or_filtered_faces(
                args, scene, node_id, true,
            )?;
            history.execute(scene, Command::FlipMeshNormals { node_id, face_ids })?;
            Ok(json!({ "ok": true, "node_id": node_id.0 }))
        }
        "mesh_recalculate_normals" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let inside = match args.get("inside") {
                None | Some(Value::Null) => false,
                Some(v) => v.as_bool().ok_or_else(|| {
                    AiError::InvalidArguments("'inside' must be a boolean".into())
                })?,
            };
            let stats = {
                let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "low-poly mesh not found for node_id {}",
                        node_id.0
                    ))
                })?;
                let (_, stats) = tessel_core::recalculate_normals(mesh, inside)?;
                stats
            };
            history.execute(scene, Command::RecalculateMeshNormals { node_id, inside })?;
            let report = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| tessel_core::validate_mesh_topology(m));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "inside": inside,
                "flipped_faces": stats.flipped_faces,
                "shell_count": stats.shell_count,
                "closed_shells": stats.closed_shells,
                "open_shells": stats.open_shells,
                "is_clean": report.as_ref().is_some_and(|r| r.is_clean),
                "inconsistent_winding_edges": report.as_ref().map_or(0, |r| r.inconsistent_winding_edges),
                "inverted_shell_count": report.as_ref().map_or(0, |r| r.inverted_shell_count),
            }))
        }
        "mesh_bevel" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let amount = args
                .get("amount")
                .and_then(Value::as_f64)
                .unwrap_or(0.18)
                .clamp(0.05, 0.45) as f32;
            history.execute(scene, Command::BevelMesh { node_id, amount })?;
            let faces = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.faces.len());
            Ok(json!({ "ok": true, "node_id": node_id.0, "faces": faces, "amount": amount }))
        }
        "mesh_smooth_subdivide" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let iterations = args
                .get("iterations")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 3) as usize;
            let explicit_max = crate::translator::mesh_csg_uv::parse_opt_max_triangles(args)?;
            let max_triangles = crate::translator::mesh_csg_uv::effective_node_max_triangles(
                scene,
                node_id,
                explicit_max,
            );
            let guard_report = {
                let mesh = scene.lowpoly_meshes.get(&node_id).ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "low-poly mesh not found for node_id {}",
                        node_id.0
                    ))
                })?;
                tessel_core::evaluate_smooth_subdivide_guard(mesh, iterations as u32, max_triangles)
                    .into_result()?
            };
            let cmds = vec![
                Command::SmoothSubdivideMesh {
                    node_id,
                    max_triangles,
                };
                iterations
            ];
            history.execute(scene, Command::Transaction(cmds))?;
            let (faces, triangles) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or((0, 0), |m| (m.faces.len(), m.triangle_count()));
            let mut resp = json!({
                "ok": true,
                "node_id": node_id.0,
                "iterations": iterations,
                "faces": faces,
                "triangles": triangles,
                "polyguard": crate::translator::mesh_csg_uv::polyguard_summary_json(&guard_report)
            });
            if !guard_report.warnings.is_empty() {
                resp["warnings"] = json!(guard_report.warnings);
            }
            Ok(resp)
        }
        "mesh_decimate" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let ratio = args
                .get("ratio")
                .and_then(Value::as_f64)
                .unwrap_or(0.5)
                .clamp(0.1, 0.9) as f32;
            history.execute(scene, Command::DecimateMesh { node_id, ratio })?;
            let (verts, faces) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or((0, 0), |m| (m.vertices.len(), m.faces.len()));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "vertices": verts,
                "faces": faces
            }))
        }
        "mesh_convert_poly_tier" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no poly mesh node found".into()))?;
            let orig_mesh = scene
                .lowpoly_meshes
                .get(&node_id)
                .ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "poly mesh not found for node_id {}",
                        node_id.0
                    ))
                })?
                .clone();

            let raw_target_tf = args
                .get("target_type_file")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AiError::InvalidArguments(
                        "missing required 'target_type_file' (low-poly|low-mid-poly|mid-poly|mid-high-poly)"
                            .into(),
                    )
                })?;
            let target_tf = tessel_core::GroupTypeFile::parse(raw_target_tf)?;
            if !target_tf.is_poly() {
                return Err(AiError::InvalidArguments(format!(
                    "'target_type_file' must be a polygonal tier (low-poly|low-mid-poly|mid-poly|mid-high-poly), got '{}'",
                    target_tf.as_str()
                )));
            }
            let target_cap = target_tf.max_triangles_per_mesh();
            let auto_decimate = parse_opt_bool_default(args, "auto_decimate", false)?;
            let decimate_ratio = match args.get("decimate_ratio").filter(|v| !v.is_null()) {
                None => None,
                Some(v) => {
                    let r = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'decimate_ratio' must be a number".into())
                    })? as f32;
                    if !r.is_finite() || !(0.05..=0.99).contains(&r) {
                        return Err(AiError::InvalidArguments(
                            "'decimate_ratio' must be finite in 0.05..=0.99".into(),
                        ));
                    }
                    Some(r)
                }
            };
            let update_shading = parse_opt_bool_default(args, "update_shading", false)?;
            let explicit_dest_gp: Option<tessel_core::GroupPath> =
                match args.get("target_group_path").filter(|v| !v.is_null()) {
                    None => None,
                    Some(Value::String(raw)) => {
                        let trimmed = raw.trim();
                        if trimmed.is_empty() {
                            return Err(AiError::InvalidArguments(
                                "'target_group_path' must be a non-empty GroupPath string".into(),
                            ));
                        }
                        let gp = tessel_core::GroupPath::new(trimmed)?;
                        if !scene.render_refs.contains_key(&gp) {
                            return Err(AiError::Core(tessel_core::CoreError::RenderRefNotFound(
                                gp.to_string(),
                            )));
                        }
                        if scene.is_group_effectively_locked(&gp) {
                            return Err(AiError::Core(tessel_core::CoreError::LockedNodeOrGroup(
                                format!("target studio group '{}' is locked", gp.as_str()),
                            )));
                        }
                        Some(gp)
                    }
                    Some(_) => {
                        return Err(AiError::InvalidArguments(
                            "'target_group_path' must be a string".into(),
                        ));
                    }
                };

            let from_tf = scene.resolve_node_type_file(node_id);
            let source_gp = scene.group_path_for_node(node_id).cloned();
            let tris_before = orig_mesh.triangle_count();
            let mut next_mesh = (*orig_mesh).clone();
            let mut decimated = false;

            if let Some(ratio) = decimate_ratio {
                next_mesh = tessel_core::decimate_mesh_for_lod(&next_mesh, ratio)?;
                decimated = true;
            }
            if next_mesh.triangle_count() > target_cap {
                if !auto_decimate {
                    return Err(AiError::Core(
                        tessel_core::CoreError::PolycountGuardExceeded {
                            operation: format!(
                                "mesh_convert_poly_tier({} -> {})",
                                from_tf.as_str(),
                                target_tf.as_str()
                            ),
                            estimated: next_mesh.triangle_count() as u64,
                            limit: target_cap as u64,
                            reason: format!(
                                "mesh triangle count exceeds '{}' ceiling ({target_cap}); pass auto_decimate=true to decimate",
                                target_tf.as_str()
                            ),
                        },
                    ));
                }
                for _ in 0..3 {
                    let cur = next_mesh.triangle_count();
                    if cur <= target_cap {
                        break;
                    }
                    let desired_ratio = ((target_cap as f32 / cur as f32) * 0.90).clamp(0.10, 0.95);
                    let reduced = tessel_core::decimate_mesh_for_lod(&next_mesh, desired_ratio)?;
                    let reduced_tris = reduced.triangle_count();
                    decimated = true;
                    next_mesh = reduced;
                    if reduced_tris >= cur {
                        break;
                    }
                }
                if next_mesh.triangle_count() > target_cap {
                    return Err(AiError::Core(
                        tessel_core::CoreError::PolycountGuardExceeded {
                            operation: format!(
                                "mesh_convert_poly_tier({} -> {})",
                                from_tf.as_str(),
                                target_tf.as_str()
                            ),
                            estimated: next_mesh.triangle_count() as u64,
                            limit: target_cap as u64,
                            reason: format!(
                                "mesh still exceeds '{}' ceiling ({target_cap}) after manifold-safe decimation",
                                target_tf.as_str()
                            ),
                        },
                    ));
                }
            }

            let mut mesh_changed = decimated;
            if update_shading {
                if let Some(profile) = target_tf.poly_tier_profile() {
                    next_mesh.smooth_shading = profile.default_smooth_shading;
                    next_mesh.auto_smooth_angle_deg = if profile.default_smooth_shading
                        && profile.default_auto_smooth_angle_deg > 0.0
                    {
                        Some(profile.default_auto_smooth_angle_deg)
                    } else {
                        None
                    };
                    mesh_changed = true;
                }
            }

            let topo = tessel_core::validate_mesh_topology(&next_mesh);
            let tris_after = next_mesh.triangle_count();
            let mut tx_cmds: Vec<Command> = Vec::new();
            if mesh_changed {
                tx_cmds.push(Command::ReplaceLowPolyMesh {
                    node_id,
                    mesh: Box::new(next_mesh),
                });
            }

            let final_group_path: Option<tessel_core::GroupPath> = if let Some(dest_gp) =
                explicit_dest_gp
            {
                if !scene.is_studio_workspace() {
                    if dest_gp != tessel_core::GroupPath::single_asset_root() {
                        return Err(AiError::InvalidArguments(
                                "'target_group_path' on standalone .tessel must be 'group-scene' or omitted"
                                    .into(),
                            ));
                    }
                    tx_cmds.push(Command::SetGroupTypeFile {
                        group_path: dest_gp.clone(),
                        type_file: target_tf,
                    });
                    Some(dest_gp)
                } else if dest_gp.is_studio_direct_child_group() {
                    let dest_entry = scene.render_refs.get(&dest_gp).ok_or_else(|| {
                        AiError::Core(tessel_core::CoreError::RenderRefNotFound(
                            dest_gp.to_string(),
                        ))
                    })?;
                    if dest_entry.type_file != target_tf {
                        return Err(AiError::Core(tessel_core::CoreError::GroupTypeMismatch {
                            group_path: dest_gp.to_string(),
                            expected: dest_entry.type_file.to_string(),
                            kind: tessel_core::NodeKind::PolyMesh,
                        }));
                    }
                    let dest_root_id = dest_entry.root_node_id.ok_or_else(|| {
                        AiError::Core(tessel_core::CoreError::StudioHierarchyViolation(format!(
                            "destination Child Group '{}' has no root node",
                            dest_gp.as_str()
                        )))
                    })?;
                    if source_gp.as_ref() != Some(&dest_gp) {
                        tx_cmds.push(Command::SetNodeParent {
                            node_id,
                            parent: Some(dest_root_id),
                        });
                    }
                    Some(dest_gp)
                } else if dest_gp.is_studio_main_group() {
                    let node_label = scene
                        .nodes
                        .get(&node_id)
                        .map(|n| n.name.as_str())
                        .unwrap_or("migrated");
                    let child_gp = tessel_core::next_unique_studio_group_path(
                        scene,
                        Some(&dest_gp),
                        &format!("{node_label}_{}", target_tf.as_str().replace('-', "_")),
                    )?;
                    let predicted_child_root = NodeId(scene.next_node_id());
                    tx_cmds.push(Command::CreateStudioGroup {
                        group_path: child_gp.clone(),
                        name: child_gp.leaf().to_string(),
                        type_file: target_tf,
                        transform: tessel_core::Transform::default(),
                    });
                    tx_cmds.push(Command::SetNodeParent {
                        node_id,
                        parent: Some(predicted_child_root),
                    });
                    Some(child_gp)
                } else {
                    return Err(AiError::Core(
                            tessel_core::CoreError::StudioHierarchyViolation(format!(
                                "target_group_path '{}' must be a registered Child Group ('group-scenes/<main>/<child>') or Main Group ('group-scenes/<main>')",
                                dest_gp.as_str()
                            )),
                        ));
                }
            } else if let Some(owning_gp) = source_gp.or_else(|| {
                scene
                    .render_refs
                    .contains_key(&tessel_core::GroupPath::single_asset_root())
                    .then_some(tessel_core::GroupPath::single_asset_root())
            }) {
                if scene.render_refs.get(&owning_gp).map(|e| e.type_file) != Some(target_tf) {
                    tx_cmds.push(Command::SetGroupTypeFile {
                        group_path: owning_gp.clone(),
                        type_file: target_tf,
                    });
                }
                Some(owning_gp)
            } else {
                None
            };

            if tx_cmds.len() == 1 {
                if let Some(cmd) = tx_cmds.pop() {
                    history.execute(scene, cmd)?;
                }
            } else if tx_cmds.len() > 1 {
                history.execute(scene, Command::Transaction(tx_cmds))?;
            }

            let mut out = json!({
                "ok": true,
                "node_id": node_id.0,
                "from_type_file": from_tf.as_str(),
                "to_type_file": target_tf.as_str(),
                "triangles_before": tris_before,
                "triangles_after": tris_after,
                "max_triangles_per_mesh": target_cap,
                "decimated": decimated,
                "is_clean": topo.is_clean,
                "non_manifold_edges": topo.non_manifold_edges,
            });
            if let Some(gp) = final_group_path {
                out["group_path"] = json!(gp.as_str());
            }
            Ok(out)
        }
        "mesh_cleanup" => {
            let node_id = match args.get("node_id") {
                None | Some(Value::Null) => scene
                    .active_lowpoly_node()
                    .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?,
                Some(v) => NodeId(v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'node_id' must be a non-negative integer".into())
                })?),
            };
            let weld_epsilon = parse_opt_f32_finite(args, "weld_epsilon", 1e-4)?;
            if !(1e-5..=1.0).contains(&weld_epsilon) {
                return Err(AiError::InvalidArguments(
                    "'weld_epsilon' must be in 1e-5..=1.0".into(),
                ));
            }
            history.execute(
                scene,
                Command::CleanupMesh {
                    node_id,
                    weld_epsilon,
                },
            )?;
            let mesh = scene.lowpoly_meshes.get(&node_id);
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "vertices": mesh.map_or(0, |m| m.vertices.len()),
                "faces": mesh.map_or(0, |m| m.faces.len())
            }))
        }
        "mesh_add_modifier" => {
            let node_id = match args.get("node_id") {
                None | Some(Value::Null) => scene
                    .active_lowpoly_node()
                    .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?,
                Some(v) => NodeId(v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'node_id' must be a non-negative integer".into())
                })?),
            };
            let kind = args
                .get("kind")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'kind'".into()))?;
            let modifier = match kind {
                "mirror" => {
                    let axis = parse_opt_u32(args, "axis", 0)?;
                    if axis > 2 {
                        return Err(AiError::InvalidArguments(
                            "'axis' must be 0, 1, or 2".into(),
                        ));
                    }
                    tessel_core::MeshModifier::Mirror {
                        axis: axis as u8,
                        enabled: true,
                    }
                }
                "bevel" => {
                    let width = parse_opt_f32_finite(args, "width", 0.05)?;
                    if !(0.001..=0.5).contains(&width) {
                        return Err(AiError::InvalidArguments(
                            "'width' must be in 0.001..=0.5".into(),
                        ));
                    }
                    tessel_core::MeshModifier::Bevel {
                        width,
                        enabled: true,
                    }
                }
                "solidify" => {
                    let thickness = parse_opt_f32_finite(args, "thickness", 0.05)?;
                    if !(-1.0..=1.0).contains(&thickness) {
                        return Err(AiError::InvalidArguments(
                            "'thickness' must be in -1.0..=1.0".into(),
                        ));
                    }
                    tessel_core::MeshModifier::Solidify {
                        thickness,
                        enabled: true,
                    }
                }
                "decimate" => {
                    let ratio = parse_opt_f32_finite(args, "ratio", 0.5)?;
                    if !(0.05..=0.99).contains(&ratio) {
                        return Err(AiError::InvalidArguments(
                            "'ratio' must be in 0.05..=0.99".into(),
                        ));
                    }
                    tessel_core::MeshModifier::Decimate {
                        ratio,
                        enabled: true,
                    }
                }
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported modifier kind '{other}'"
                    )))
                }
            };
            history.execute(scene, Command::AddMeshModifier { node_id, modifier })?;
            let count = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.modifiers.len());
            Ok(json!({ "ok": true, "node_id": node_id.0, "modifier_count": count }))
        }
        "mesh_validate_topology" => {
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
            let report = tessel_core::validate_mesh_topology(mesh);
            Ok(json!({ "ok": true, "node_id": node_id.0, "report": report }))
        }
        "mesh_preflight" => {
            let default_max_tris = scene.active_preflight_max_triangles();
            let max_tris = parse_opt_usize(args, "max_triangles", default_max_tris)?;
            let abs_max = tessel_core::ABSOLUTE_POLYGUARD_MAX_TRIANGLES;
            if !(1..=abs_max).contains(&max_tris) {
                return Err(AiError::InvalidArguments(format!(
                    "'max_triangles' must be in 1..={abs_max}"
                )));
            }
            let top_n = parse_opt_usize(args, "top_n", 10)?;
            if !(1..=50).contains(&top_n) {
                return Err(AiError::InvalidArguments(
                    "'top_n' must be in 1..=50".into(),
                ));
            }
            let max_vram_bytes = match (args.get("max_vram_mb"), args.get("vram_preset")) {
                (Some(v), _) if !v.is_null() => {
                    let mb = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'max_vram_mb' must be a number".into())
                    })?;
                    if !mb.is_finite() || mb <= 0.0 || mb > 65_536.0 {
                        return Err(AiError::InvalidArguments(
                            "'max_vram_mb' must be in (0, 65536]".into(),
                        ));
                    }
                    Some((mb * 1024.0 * 1024.0).round() as usize)
                }
                (_, Some(v)) if !v.is_null() => {
                    let raw = v.as_str().ok_or_else(|| {
                        AiError::InvalidArguments("'vram_preset' must be a string".into())
                    })?;
                    let preset = tessel_core::PreflightVramPreset::parse(raw).ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "unsupported 'vram_preset' '{raw}'; expected mobile|godot|unity|unreal|desktop"
                        ))
                    })?;
                    Some(preset.max_texture_vram_bytes())
                }
                _ => None,
            };
            let report = tessel_core::preflight_check_scene_with_options(
                scene,
                max_tris,
                top_n,
                max_vram_bytes,
            );
            Ok(serde_json::to_value(report)?)
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
