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
        "mesh_set_uv_seams" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let raw_edges = args
                .get("edges")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'edges' array".into()))?;
            if raw_edges.len() > 65_536 {
                return Err(AiError::InvalidArguments(
                    "'edges' exceeds 65536 limit".into(),
                ));
            }
            let mut edges = Vec::with_capacity(raw_edges.len());
            for entry in raw_edges {
                let pair = entry.as_array().ok_or_else(|| {
                    AiError::InvalidArguments("each seam edge must be [v0, v1]".into())
                })?;
                if pair.len() != 2 {
                    return Err(AiError::InvalidArguments(
                        "each seam edge must have exactly 2 vertex indices".into(),
                    ));
                }
                let a = pair[0].as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("seam vertex index must be non-negative int".into())
                })? as usize;
                let b = pair[1].as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("seam vertex index must be non-negative int".into())
                })? as usize;
                edges.push((a, b));
            }
            let replace = match args.get("replace").filter(|v| !v.is_null()) {
                None => false,
                Some(v) => v.as_bool().ok_or_else(|| {
                    AiError::InvalidArguments("'replace' must be a boolean".into())
                })?,
            };
            let unwrap = match args.get("unwrap").filter(|v| !v.is_null()) {
                None => false,
                Some(v) => v.as_bool().ok_or_else(|| {
                    AiError::InvalidArguments("'unwrap' must be a boolean".into())
                })?,
            };
            history.execute(
                scene,
                Command::SetMeshUvSeams {
                    node_id,
                    edges,
                    replace,
                    unwrap,
                },
            )?;
            let seam_count = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.uv_seams.len());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "seam_count": seam_count,
                "unwrapped": unwrap
            }))
        }
        "mesh_normalize_texel_density" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let texture_size = match args.get("texture_size").filter(|v| !v.is_null()) {
                None => 256u32,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'texture_size' must be an integer".into())
                    })?;
                    if !(16..=4096).contains(&raw) {
                        return Err(AiError::InvalidArguments(
                            "'texture_size' must be within 16..=4096".into(),
                        ));
                    }
                    raw as u32
                }
            };
            let target_px_per_unit = match args.get("target_px_per_unit").filter(|v| !v.is_null()) {
                None => None,
                Some(v) => {
                    let f = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'target_px_per_unit' must be a number".into())
                    })? as f32;
                    if !f.is_finite() || f <= 0.0 {
                        return Err(AiError::InvalidArguments(
                            "'target_px_per_unit' must be > 0".into(),
                        ));
                    }
                    Some(f)
                }
            };
            let padding_uv = match args.get("padding_uv").filter(|v| !v.is_null()) {
                None => 0.01f32,
                Some(v) => {
                    let f = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'padding_uv' must be a number".into())
                    })? as f32;
                    if !f.is_finite() {
                        return Err(AiError::InvalidArguments(
                            "'padding_uv' must be finite".into(),
                        ));
                    }
                    f.clamp(0.0, 0.05)
                }
            };
            history.execute(
                scene,
                Command::NormalizeMeshTexelDensity {
                    node_id,
                    texture_size,
                    target_px_per_unit,
                    padding_uv,
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "texture_size": texture_size,
                "padding_uv": padding_uv
            }))
        }
        "mesh_project_uvs" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let mode_str = args
                .get("mode")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'mode'".into()))?;
            let mode = match mode_str {
                "box" => tessel_core::mesh::UvProjection::Box,
                "planar_x" => tessel_core::mesh::UvProjection::PlanarX,
                "planar_y" => tessel_core::mesh::UvProjection::PlanarY,
                "planar_z" => tessel_core::mesh::UvProjection::PlanarZ,
                "cylindrical" => tessel_core::mesh::UvProjection::CylindricalY,
                "spherical" => tessel_core::mesh::UvProjection::Spherical,
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unknown UV projection '{other}'"
                    )));
                }
            };
            history.execute(scene, Command::ProjectMeshUvs { node_id, mode })?;
            let face_count = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.faces.len());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "mode": mode_str,
                "faces_projected": face_count
            }))
        }
        "mesh_set_face_uvs" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let face_idx = args
                .get("face_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'face_id'".into()))?
                as usize;
            let uvs_arr = args
                .get("uvs")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'uvs'".into()))?;
            if uvs_arr.len() < 3 {
                return Err(AiError::InvalidArguments(
                    "'uvs' must carry one [u, v] pair per face corner".into(),
                ));
            }
            let mut uvs = Vec::with_capacity(uvs_arr.len());
            for pair in uvs_arr {
                let pair = pair.as_array().ok_or_else(|| {
                    AiError::InvalidArguments("'uvs' entries must be [u, v] pairs".into())
                })?;
                if pair.len() != 2 {
                    return Err(AiError::InvalidArguments(
                        "'uvs' entries must be [u, v] pairs".into(),
                    ));
                }
                uvs.push([
                    pair[0].as_f64().unwrap_or(0.0) as f32,
                    pair[1].as_f64().unwrap_or(0.0) as f32,
                ]);
            }
            history.execute(
                scene,
                Command::SetMeshFaceUvs {
                    node_id,
                    face_id: tessel_core::FaceId(face_idx),
                    uvs: uvs.clone(),
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "face_id": face_idx }))
        }
        "mesh_set_face_material" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let face_ids = crate::translator::mesh_topology::resolve_multi_or_filtered_faces(
                args, scene, node_id, false,
            )?
            .unwrap_or_default();
            let material = parse_palette_index(args, 4)?;
            let count = face_ids.len();
            let ids_out: Vec<usize> = face_ids.iter().map(|f| f.0).collect();
            history.execute(
                scene,
                Command::SetMeshFaceMaterials {
                    node_id,
                    face_ids,
                    material,
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "face_ids": ids_out,
                "faces_updated": count,
                "palette_index": material.get()
            }))
        }
        "mesh_set_shading" => {
            crate::translator::mesh_topology::execute_set_shading(args, scene, history)
        }
        "mesh_set_material" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let mut mat = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| m.material)
                .ok_or_else(|| AiError::InvalidArguments("low-poly mesh not found".into()))?;
            let applied_preset = match args.get("preset") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => {
                    let p = tessel_core::PbrMaterialPreset::parse(s).ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "unknown preset '{s}'; expected stone_weathered|terracotta|dark_iron|organic_matte|water"
                        ))
                    })?;
                    p.apply_to_mesh_material(&mut mat);
                    Some(p)
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'preset' must be a string".into(),
                    ));
                }
            };
            match args.get("metallic") {
                None | Some(Value::Null) => {}
                Some(v) => {
                    let m = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'metallic' must be a finite number".into())
                    })? as f32;
                    if !m.is_finite() {
                        return Err(AiError::InvalidArguments(
                            "'metallic' must be a finite number".into(),
                        ));
                    }
                    mat.metallic = m;
                }
            }
            match args.get("roughness") {
                None | Some(Value::Null) => {}
                Some(v) => {
                    let r = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'roughness' must be a finite number".into())
                    })? as f32;
                    if !r.is_finite() {
                        return Err(AiError::InvalidArguments(
                            "'roughness' must be a finite number".into(),
                        ));
                    }
                    mat.roughness = r;
                }
            }
            match args.get("emissive") {
                None | Some(Value::Null) => {}
                Some(v) => {
                    let arr = v.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'emissive' must be an array [r, g, b]".into())
                    })?;
                    if arr.len() != 3 {
                        return Err(AiError::InvalidArguments(
                            "'emissive' must have 3 numbers [r, g, b]".into(),
                        ));
                    }
                    let mut em = [0.0f32; 3];
                    for (i, item) in arr.iter().enumerate() {
                        let c = item.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'emissive' entries must be finite numbers".into(),
                            )
                        })? as f32;
                        if !c.is_finite() {
                            return Err(AiError::InvalidArguments(
                                "'emissive' entries must be finite numbers".into(),
                            ));
                        }
                        em[i] = c.max(0.0);
                    }
                    mat.emissive = em;
                }
            }
            match args.get("double_sided") {
                None | Some(Value::Null) => {}
                Some(Value::Bool(ds)) => mat.double_sided = *ds,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'double_sided' must be a boolean".into(),
                    ))
                }
            }
            match args.get("cast_shadow") {
                None | Some(Value::Null) => {}
                Some(Value::Bool(cs)) => mat.cast_shadow = *cs,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'cast_shadow' must be a boolean".into(),
                    ))
                }
            }
            match args.get("receive_shadow") {
                None | Some(Value::Null) => {}
                Some(Value::Bool(rs)) => mat.receive_shadow = *rs,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'receive_shadow' must be a boolean".into(),
                    ))
                }
            }
            let parsed_cutoff = match args.get("alpha_cutoff") {
                None | Some(Value::Null) => None,
                Some(val) => {
                    let c = val.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'alpha_cutoff' must be a finite number".into())
                    })? as f32;
                    if !c.is_finite() {
                        return Err(AiError::InvalidArguments(
                            "'alpha_cutoff' must be a finite number".into(),
                        ));
                    }
                    Some(c.clamp(0.0, 1.0))
                }
            };
            if let Some(am) = args.get("alpha_mode").and_then(Value::as_str) {
                let cutoff = parsed_cutoff.unwrap_or(0.5);
                mat.alpha_mode = match am.to_ascii_lowercase().as_str() {
                    "opaque" => tessel_core::AlphaMode::Opaque,
                    "mask" => tessel_core::AlphaMode::Mask { cutoff },
                    "blend" => tessel_core::AlphaMode::Blend,
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown alpha_mode '{other}', expected opaque|mask|blend"
                        )))
                    }
                };
            } else if let Some(cutoff) = parsed_cutoff {
                if let tessel_core::AlphaMode::Mask { cutoff: cur } = &mut mat.alpha_mode {
                    *cur = cutoff;
                }
            }
            if let Some(unlit) = args.get("unlit").and_then(Value::as_bool) {
                mat.unlit = unlit;
            }
            if let Some(val) = args.get("emissive_intensity").filter(|v| !v.is_null()) {
                let ei = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'emissive_intensity' must be a finite number".into())
                })? as f32;
                if !ei.is_finite() || !(0.0..=20.0).contains(&ei) {
                    return Err(AiError::InvalidArguments(
                        "'emissive_intensity' must be a finite number in 0.0..=20.0".into(),
                    ));
                }
                mat.emissive_intensity = ei;
            }
            if let Some(val) = args.get("transmission").filter(|v| !v.is_null()) {
                let tr = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'transmission' must be a finite number".into())
                })? as f32;
                if !tr.is_finite() || !(0.0..=1.0).contains(&tr) {
                    return Err(AiError::InvalidArguments(
                        "'transmission' must be a finite number in 0.0..=1.0".into(),
                    ));
                }
                mat.transmission = tr;
            }
            if let Some(val) = args.get("ior").filter(|v| !v.is_null()) {
                let ior = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'ior' must be a finite number".into())
                })? as f32;
                if !ior.is_finite() || !(1.0..=2.5).contains(&ior) {
                    return Err(AiError::InvalidArguments(
                        "'ior' must be a finite number in 1.0..=2.5".into(),
                    ));
                }
                mat.ior = ior;
            }
            match args.get("thin_walled") {
                None | Some(Value::Null) => {}
                Some(Value::Bool(tw)) => mat.thin_walled = *tw,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'thin_walled' must be a boolean".into(),
                    ));
                }
            }
            if let Some(v) =
                crate::translator::scene::read_opt_bounded_f32(args, "wrap_sss_strength", 0.0, 1.0)?
            {
                mat.wrap_sss_strength = v;
            }
            if let Some(rgb) = crate::translator::scene::read_opt_rgb(args, "sss_tint", 0.0, 1.0)? {
                mat.sss_tint = rgb;
            }
            if let Some(v) = crate::translator::scene::read_opt_bounded_f32(
                args,
                "fresnel_fade_power",
                0.0,
                8.0,
            )? {
                mat.fresnel_fade_power = v;
            }
            if let Some(v) = crate::translator::scene::read_opt_bounded_f32(
                args,
                "dissolve_noise_scale",
                0.5,
                64.0,
            )? {
                mat.dissolve_noise_scale = v;
            }
            if let Some(v) = crate::translator::scene::read_opt_bounded_f32(
                args,
                "dissolve_threshold",
                0.0,
                1.0,
            )? {
                mat.dissolve_threshold = v;
            }
            match args.get("triplanar_mapping") {
                None | Some(Value::Null) => {}
                Some(Value::Bool(tm)) => mat.triplanar_mapping = *tm,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'triplanar_mapping' must be a boolean".into(),
                    ));
                }
            }
            match args.get("triplanar_local_space") {
                None | Some(Value::Null) => {}
                Some(Value::Bool(tls)) => mat.triplanar_local_space = *tls,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'triplanar_local_space' must be a boolean".into(),
                    ));
                }
            }
            if let Some(v) =
                crate::translator::scene::read_opt_bounded_f32(args, "triplanar_scale", 0.05, 64.0)?
            {
                mat.triplanar_scale = v;
            }
            if let Some(v) = crate::translator::scene::read_opt_bounded_f32(
                args,
                "triplanar_sharpness",
                1.0,
                16.0,
            )? {
                mat.triplanar_sharpness = v;
            }
            match args.get("billboard_mode") {
                None | Some(Value::Null) => {}
                Some(Value::String(s)) => {
                    mat.billboard_mode = tessel_core::BillboardMode::parse(s).ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "invalid 'billboard_mode' '{s}'; expected none|cylindrical|spherical"
                        ))
                    })?;
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'billboard_mode' must be a string".into(),
                    ));
                }
            }
            if let Some(v) = crate::translator::scene::read_opt_bounded_f32(
                args,
                "lightmap_intensity",
                0.0,
                4.0,
            )? {
                mat.lightmap_intensity = v;
            }
            let clear_lightmap = parse_opt_bool_default(args, "clear_lightmap", false)?;
            let mut cmds = vec![Command::SetMeshMaterial {
                node_id,
                material: mat,
            }];
            if clear_lightmap {
                cmds.push(Command::SetMeshLightmap {
                    node_id,
                    lightmap: None,
                });
            }
            execute_commands(history, scene, cmds)?;
            let has_lightmap = scene
                .lowpoly_meshes
                .get(&node_id)
                .is_some_and(|m| m.lightmap.is_some());
            let mut resp = json!({
                "ok": true,
                "node_id": node_id.0,
                "preset": applied_preset.map(tessel_core::PbrMaterialPreset::as_str),
                "metallic": mat.metallic,
                "roughness": mat.roughness,
                "emissive": mat.emissive,
                "emissive_intensity": mat.emissive_intensity,
                "transmission": mat.transmission,
                "ior": mat.ior,
                "double_sided": mat.double_sided,
                "cast_shadow": mat.cast_shadow,
                "receive_shadow": mat.receive_shadow,
                "alpha_mode": mat.alpha_mode,
                "unlit": mat.unlit,
                "wrap_sss_strength": mat.wrap_sss_strength,
                "sss_tint": mat.sss_tint,
                "fresnel_fade_power": mat.fresnel_fade_power,
                "dissolve_noise_scale": mat.dissolve_noise_scale,
                "dissolve_threshold": mat.dissolve_threshold,
                "triplanar_mapping": mat.triplanar_mapping,
                "triplanar_scale": mat.triplanar_scale,
                "triplanar_sharpness": mat.triplanar_sharpness,
                "billboard_mode": mat.billboard_mode.as_str(),
                "lightmap_intensity": mat.lightmap_intensity,
                "has_lightmap": has_lightmap
            });
            if let Some(obj) = resp.as_object_mut() {
                obj.insert("thin_walled".into(), json!(mat.thin_walled));
            }
            Ok(resp)
        }
        "mesh_set_vertex_colors" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let vert_count = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| m.vertices.len())
                .ok_or_else(|| AiError::InvalidArguments("low-poly mesh not found".into()))?;
            let mut updates = Vec::new();
            if let Some(fill_arr) = args.get("fill").and_then(Value::as_array) {
                if fill_arr.len() != 4 {
                    return Err(AiError::InvalidArguments(
                        "'fill' must have 4 numbers [r,g,b,a]".into(),
                    ));
                }
                let mut rgba = [0.0f32; 4];
                for (i, item) in fill_arr.iter().enumerate() {
                    let v = item.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'fill' entries must be finite numbers".into())
                    })? as f32;
                    if !v.is_finite() {
                        return Err(AiError::InvalidArguments(
                            "'fill' entries must be finite numbers".into(),
                        ));
                    }
                    rgba[i] = v.clamp(0.0, 1.0);
                }
                if vert_count > 65_536 {
                    return Err(AiError::InvalidArguments(
                        "mesh exceeds 65536 vertex color update limit".into(),
                    ));
                }
                updates.reserve(vert_count);
                for vid in 0..vert_count {
                    updates.push((vid, rgba));
                }
            }
            if let Some(arr) = args.get("updates").and_then(Value::as_array) {
                if arr.len() > 65_536 {
                    return Err(AiError::InvalidArguments(
                        "'updates' exceeds maximum of 65536 entries".into(),
                    ));
                }
                for item in arr {
                    let raw_vid = item
                        .get("vertex_id")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| AiError::InvalidArguments("missing 'vertex_id'".into()))?;
                    let vid = usize::try_from(raw_vid)
                        .map_err(|_| AiError::InvalidArguments("vertex_id overflow".into()))?;
                    let rgba_arr = item
                        .get("rgba")
                        .and_then(Value::as_array)
                        .ok_or_else(|| AiError::InvalidArguments("missing 'rgba'".into()))?;
                    if rgba_arr.len() != 4 {
                        return Err(AiError::InvalidArguments(
                            "'rgba' must have 4 numbers".into(),
                        ));
                    }
                    let mut rgba = [0.0f32; 4];
                    for (i, c) in rgba_arr.iter().enumerate() {
                        let v = c.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'rgba' entries must be finite numbers".into(),
                            )
                        })? as f32;
                        if !v.is_finite() {
                            return Err(AiError::InvalidArguments(
                                "'rgba' entries must be finite numbers".into(),
                            ));
                        }
                        rgba[i] = v.clamp(0.0, 1.0);
                    }
                    updates.push((vid, rgba));
                }
            }
            let clear = args.get("clear").and_then(Value::as_bool).unwrap_or(false);
            if clear && updates.is_empty() {
                history.execute(scene, Command::ClearMeshVertexColors { node_id })?;
                return Ok(
                    json!({ "ok": true, "node_id": node_id.0, "cleared": true, "updated_vertices": 0 }),
                );
            }
            if updates.is_empty() {
                return Err(AiError::InvalidArguments(
                    "mesh_set_vertex_colors requires 'clear: true', 'fill', or non-empty 'updates'"
                        .into(),
                ));
            }
            let updated_count = updates.len();
            if clear {
                history.execute(
                    scene,
                    Command::Transaction(vec![
                        Command::ClearMeshVertexColors { node_id },
                        Command::SetMeshVertexColors { node_id, updates },
                    ]),
                )?;
            } else {
                history.execute(scene, Command::SetMeshVertexColors { node_id, updates })?;
            }
            Ok(json!({ "ok": true, "node_id": node_id.0, "updated_vertices": updated_count }))
        }
        "mesh_set_proxy_normals" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let clear = args.get("clear").and_then(Value::as_bool).unwrap_or(false);
            let mut normals = Vec::new();
            if let Some(arr) = args.get("normals").and_then(Value::as_array) {
                if arr.len() > 65_536 {
                    return Err(AiError::InvalidArguments(
                        "'normals' exceeds maximum of 65536 entries".into(),
                    ));
                }
                for item in arr {
                    let raw_vid = item
                        .get("vertex_id")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| AiError::InvalidArguments("missing 'vertex_id'".into()))?;
                    let vid = usize::try_from(raw_vid)
                        .map_err(|_| AiError::InvalidArguments("vertex_id overflow".into()))?;
                    let n = parse_opt_vec3(item, "normal")?.ok_or_else(|| {
                        AiError::InvalidArguments("missing 'normal' [x,y,z]".into())
                    })?;
                    normals.push((vid, n));
                }
            }
            if !clear && normals.is_empty() {
                return Err(AiError::InvalidArguments(
                    "mesh_set_proxy_normals requires 'clear: true' or non-empty 'normals'".into(),
                ));
            }
            let count = normals.len();
            history.execute(
                scene,
                Command::SetMeshProxyNormals {
                    node_id,
                    normals,
                    clear,
                },
            )?;
            Ok(
                json!({ "ok": true, "node_id": node_id.0, "updated_normals": count, "cleared": clear }),
            )
        }
        "mesh_set_crease_edges" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let arr = args
                .get("edges")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'edges' array".into()))?;
            if arr.len() > 65_536 {
                return Err(AiError::InvalidArguments(
                    "'edges' exceeds maximum of 65536 entries".into(),
                ));
            }
            let mut edges = Vec::with_capacity(arr.len());
            for item in arr {
                let pair = item.as_array().ok_or_else(|| {
                    AiError::InvalidArguments("each edge must be [v0, v1]".into())
                })?;
                if pair.len() != 2 {
                    return Err(AiError::InvalidArguments(
                        "each edge must have 2 vertex indices".into(),
                    ));
                }
                let raw_a = pair[0]
                    .as_u64()
                    .ok_or_else(|| AiError::InvalidArguments("edge vertex must be int".into()))?;
                let raw_b = pair[1]
                    .as_u64()
                    .ok_or_else(|| AiError::InvalidArguments("edge vertex must be int".into()))?;
                let a = usize::try_from(raw_a)
                    .map_err(|_| AiError::InvalidArguments("edge vertex overflow".into()))?;
                let b = usize::try_from(raw_b)
                    .map_err(|_| AiError::InvalidArguments("edge vertex overflow".into()))?;
                edges.push((a, b));
            }
            let count = edges.len();
            history.execute(scene, Command::SetMeshCreaseEdges { node_id, edges })?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "crease_edge_count": count }))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
