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
        "mesh_fill_texture" => {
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
            let needs_uv = scene
                .lowpoly_meshes
                .get(&node_id)
                .is_some_and(|m| mesh_needs_auto_uvs(m));
            let mut cmds = Vec::with_capacity(2);
            if needs_uv {
                cmds.push(Command::ProjectMeshUvs {
                    node_id,
                    mode: tessel_core::mesh::UvProjection::Box,
                });
            }
            cmds.push(Command::FillMeshTexture { node_id, color });
            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "auto_unwrapped": needs_uv
            }))
        }
        "mesh_fill_smart_material" => {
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

            let resolve_opt_color = |field: &str| -> Result<Option<Rgba8>, AiError> {
                let raw = match args.get(field) {
                    None | Some(Value::Null) => return Ok(None),
                    Some(v) => v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(format!("'{field}' must be an integer 1..=255"))
                    })?,
                };
                let idx = u8::try_from(raw)
                    .ok()
                    .and_then(|v| PaletteIndex::new(v).ok())
                    .ok_or_else(|| AiError::InvalidArguments(format!("invalid '{field}'")))?;
                let color = scene.palette.get(idx).map(|e| e.color).ok_or_else(|| {
                    AiError::InvalidArguments(format!("palette index for '{field}' not defined"))
                })?;
                Ok(Some(color))
            };
            let parse_opt_f32_clamped = |field: &str,
                                         lo: f32,
                                         hi: f32|
             -> Result<Option<f32>, AiError> {
                match args.get(field) {
                    None | Some(Value::Null) => Ok(None),
                    Some(v) => {
                        let f = v.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(format!("'{field}' must be a finite number"))
                        })? as f32;
                        if !f.is_finite() {
                            return Err(AiError::InvalidArguments(format!(
                                "'{field}' must be a finite number"
                            )));
                        }
                        Ok(Some(f.clamp(lo, hi)))
                    }
                }
            };
            let parse_opt_u32_range =
                |field: &str, lo: u32, hi: u32| -> Result<Option<u32>, AiError> {
                    match args.get(field) {
                        None | Some(Value::Null) => Ok(None),
                        Some(v) => {
                            let n = v.as_u64().ok_or_else(|| {
                                AiError::InvalidArguments(format!(
                                    "'{field}' must be an integer in {lo}..={hi}"
                                ))
                            })?;
                            if !(u64::from(lo)..=u64::from(hi)).contains(&n) {
                                return Err(AiError::InvalidArguments(format!(
                                    "'{field}' must be in {lo}..={hi}"
                                )));
                            }
                            Ok(Some(n as u32))
                        }
                    }
                };
            let parse_opt_bool_strict = |field: &str| -> Result<Option<bool>, AiError> {
                match args.get(field) {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::Bool(b)) => Ok(Some(*b)),
                    Some(_) => Err(AiError::InvalidArguments(format!(
                        "'{field}' must be a boolean"
                    ))),
                }
            };

            let preset = match args.get("preset") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => {
                    let p = tessel_core::PbrMaterialPreset::parse(s).ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "unknown preset '{s}'; expected stone_weathered|terracotta|dark_iron|organic_matte|water"
                        ))
                    })?;
                    Some(p)
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'preset' must be a string".into(),
                    ));
                }
            };

            let base_color = if let Some(c) = resolve_opt_color("base_palette_index")? {
                c
            } else if let Some(p) = preset {
                p.base_color()
            } else {
                mesh.faces
                    .first()
                    .and_then(|f| scene.palette.get(f.material))
                    .map(|e| e.color)
                    .unwrap_or(Rgba8::rgb(180, 180, 185))
            };
            let mut params = SmartMaterialParams::from_base(base_color);
            if let Some(c) = resolve_opt_color("edge_palette_index")? {
                params.edge_wear_color = c;
            }
            if let Some(c) = resolve_opt_color("cavity_palette_index")? {
                params.cavity_dirt_color = c;
            }
            if let Some(v) = parse_opt_f32_clamped("edge_strength", 0.0, 1.0)? {
                params.edge_strength = v;
            }
            if let Some(v) = parse_opt_f32_clamped("edge_threshold", 0.5, 0.95)? {
                params.edge_threshold = v;
            }
            if let Some(v) = parse_opt_f32_clamped("cavity_strength", 0.0, 1.0)? {
                params.cavity_strength = v;
            }
            if let Some(v) = parse_opt_f32_clamped("cavity_threshold", 0.05, 1.0)? {
                params.cavity_threshold = v;
            }
            if let Some(v) = parse_opt_f32_clamped("ao_darken", 0.0, 1.0)? {
                params.ao_darken = v;
            }
            if let Some(v) = parse_opt_u32_range("resolution", 16, tessel_core::MAX_MESH_TEX_SIZE)?
            {
                params.resolution = v;
            }
            if let Some(v) = parse_opt_u32_range("samples", 4, 64)? {
                params.samples = v;
            }
            if let Some(v) = parse_opt_u32_range("dilation_px", 0, 16)? {
                params.dilation_px = v;
            }

            let explicit_noise_kind = match args.get("noise_kind") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => {
                    let nk = tessel_core::SmartMaterialNoiseKind::parse(s).ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "unknown noise_kind '{s}'; expected none|stone_grain|plaster|wood|organic_muscle"
                        ))
                    })?;
                    Some(nk)
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'noise_kind' must be a string".into(),
                    ));
                }
            };
            params.noise_kind = explicit_noise_kind
                .or_else(|| preset.map(tessel_core::PbrMaterialPreset::recommended_noise_kind))
                .unwrap_or(tessel_core::SmartMaterialNoiseKind::None);
            if let Some(v) = parse_opt_f32_clamped("noise_scale", 0.25, 128.0)? {
                params.noise_scale = v;
            }
            if let Some(v) = parse_opt_f32_clamped("noise_strength", 0.0, 1.0)? {
                params.noise_strength = v;
            }
            if let Some(v) = parse_opt_f32_clamped("bump_strength", 0.0, 4.0)? {
                params.bump_strength = v;
            } else if params.noise_kind != tessel_core::SmartMaterialNoiseKind::None {
                params.bump_strength = preset
                    .map(tessel_core::PbrMaterialPreset::recommended_bump_strength)
                    .filter(|&b| b > 0.0)
                    .unwrap_or(0.65);
            }
            params.triplanar = parse_opt_bool_strict("triplanar")?
                .unwrap_or(params.noise_kind != tessel_core::SmartMaterialNoiseKind::None);
            if let Some(v) = parse_opt_f32_clamped("triplanar_sharpness", 1.0, 16.0)? {
                params.triplanar_sharpness = v;
            }
            if let Some(v) = parse_opt_f32_clamped("roughness_variation", 0.0, 0.5)? {
                params.roughness_variation = v;
            }
            if let Some(v) = parse_opt_u32_range("seed", 0, u32::MAX)? {
                params.seed = v;
            }
            let attach_ao = parse_opt_bool_strict("attach_ao")?.unwrap_or(true);
            let attach_normal = parse_opt_bool_strict("attach_normal")?.unwrap_or(true);
            let enable_gpu_triplanar =
                parse_opt_bool_strict("enable_gpu_triplanar")?.unwrap_or(false);
            let gpu_triplanar_scale =
                parse_opt_f32_clamped("triplanar_scale", 0.05, 64.0)?.unwrap_or(1.0);
            let overwrite_layers = parse_opt_bool_strict("overwrite_layers")?.unwrap_or(false);
            let target_layer_id = parse_opt_u32_range("layer_id", 1, u32::MAX)?;
            if let Some(lid) = target_layer_id {
                if !mesh.paint_layers.iter().any(|l| l.id == lid) {
                    return Err(AiError::InvalidArguments(format!(
                        "paint layer {lid} not found on node {}",
                        node_id.0
                    )));
                }
            }
            let explicit_max = crate::translator::mesh_csg_uv::parse_opt_max_triangles(args)?;
            let max_triangles = crate::translator::mesh_csg_uv::effective_node_max_triangles(
                scene,
                node_id,
                explicit_max,
            );
            params.max_triangles = max_triangles;

            let guard_report = tessel_core::evaluate_texture_bake_guard(
                "mesh_fill_smart_material",
                mesh.triangle_count(),
                params.resolution,
                params.samples,
                1,
                max_triangles,
            )
            .into_result()?;

            let needs_uv = mesh_needs_auto_uvs(mesh);
            let had_layers = !mesh.paint_layers.is_empty();
            let projected_mesh = if needs_uv {
                Some(tessel_core::mesh::ops::project_uvs(
                    mesh,
                    tessel_core::mesh::UvProjection::Box,
                )?)
            } else {
                None
            };
            let bake_source = projected_mesh.as_ref().unwrap_or(mesh);
            let out = generate_smart_material_texture(bake_source, &params).map_err(|err| {
                if matches!(err, tessel_core::CoreError::PolycountGuardExceeded { .. }) {
                    return AiError::Core(err);
                }
                let tri_count = mesh.triangle_count();
                let cause = if tri_count == 0 {
                    "mesh has zero triangles (empty geometry)".to_string()
                } else {
                    err.to_string()
                };
                AiError::InvalidArguments(format!(
                    "mesh_fill_smart_material failed on node {}: {cause}",
                    node_id.0
                ))
            })?;
            let (w, h) = (out.albedo.width, out.albedo.height);
            let mut cmds = Vec::new();
            if needs_uv {
                cmds.push(Command::ProjectMeshUvs {
                    node_id,
                    mode: tessel_core::mesh::UvProjection::Box,
                });
            }
            if overwrite_layers && had_layers {
                cmds.push(Command::ClearMeshTexture {
                    node_id,
                    clear_color: true,
                    clear_normal: false,
                });
            } else if let Some(lid) = target_layer_id {
                cmds.push(Command::SetMeshPaintLayer {
                    node_id,
                    layer_id: lid,
                    name: None,
                    visible: None,
                    opacity: None,
                    set_active: true,
                });
            }
            cmds.push(Command::SetMeshTexture {
                node_id,
                texture: Some(out.albedo),
            });
            let mut ao_attached = false;
            if attach_ao {
                if let Some(ao_tex) = out.ao_map {
                    cmds.push(Command::SetMeshAoMap {
                        node_id,
                        ao_map: Some(ao_tex),
                    });
                    ao_attached = true;
                }
            }
            let mut normal_attached = false;
            if attach_normal {
                if let Some(norm_tex) = out.normal_map {
                    cmds.push(Command::SetMeshNormalMap {
                        node_id,
                        normal_map: Some(norm_tex),
                    });
                    normal_attached = true;
                }
            }
            let mut roughness_attached = false;
            if let Some(rough_tex) = out.roughness_map {
                cmds.push(Command::SetMeshRoughnessMap {
                    node_id,
                    roughness_map: Some(rough_tex),
                });
                roughness_attached = true;
            }
            if preset.is_some() || enable_gpu_triplanar {
                let mut mat = mesh.material;
                if let Some(p) = preset {
                    p.apply_to_mesh_material(&mut mat);
                }
                if enable_gpu_triplanar {
                    mat.triplanar_mapping = true;
                    mat.triplanar_scale = gpu_triplanar_scale;
                    mat.triplanar_sharpness = params.triplanar_sharpness;
                }
                cmds.push(Command::SetMeshMaterial {
                    node_id,
                    material: mat,
                });
            }
            execute_commands(history, scene, cmds)?;
            let (active_layer_id, layer_count) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| (m.active_paint_layer, m.paint_layers.len()))
                .unwrap_or((None, 0));

            let mut resp = json!({
                "ok": true,
                "node_id": node_id.0,
                "width": w,
                "height": h,
                "covered_texels": out.covered_texels,
                "ao_attached": ao_attached,
                "normal_attached": normal_attached,
                "roughness_attached": roughness_attached,
                "auto_unwrapped": needs_uv,
                "active_layer_id": active_layer_id,
                "layer_count": layer_count,
                "noise_kind": params.noise_kind.as_str(),
                "triplanar": params.triplanar,
                "gpu_triplanar": enable_gpu_triplanar,
                "suggested_roughness_offset": out.suggested_roughness_offset,
                "preset": preset.map(tessel_core::PbrMaterialPreset::as_str),
                "polyguard": crate::translator::mesh_csg_uv::polyguard_summary_json(&guard_report)
            });
            if !guard_report.warnings.is_empty() {
                resp["warnings"] = json!(guard_report.warnings);
            }
            Ok(resp)
        }
        "mesh_fill_pattern" => {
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
            let pattern_raw = args
                .get("pattern")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'pattern'".into()))?;
            let pattern =
                tessel_core::ProceduralPatternKind::parse(pattern_raw).ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "unknown pattern '{pattern_raw}'; expected brick|shingles|cobblestone|stripes"
                    ))
                })?;

            let parse_hex = |field: &str| -> Result<Option<Rgba8>, AiError> {
                match args.get(field) {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::String(raw)) => {
                        let hex = raw.trim().trim_start_matches('#');
                        if hex.len() != 6 && hex.len() != 8 {
                            return Err(AiError::InvalidArguments(format!(
                                "'{field}' must be '#RRGGBB' or '#RRGGBBAA'"
                            )));
                        }
                        let r = u8::from_str_radix(&hex[0..2], 16).map_err(|_| {
                            AiError::InvalidArguments(format!("invalid '{field}' red"))
                        })?;
                        let g = u8::from_str_radix(&hex[2..4], 16).map_err(|_| {
                            AiError::InvalidArguments(format!("invalid '{field}' green"))
                        })?;
                        let b = u8::from_str_radix(&hex[4..6], 16).map_err(|_| {
                            AiError::InvalidArguments(format!("invalid '{field}' blue"))
                        })?;
                        let a = if hex.len() == 8 {
                            u8::from_str_radix(&hex[6..8], 16).map_err(|_| {
                                AiError::InvalidArguments(format!("invalid '{field}' alpha"))
                            })?
                        } else {
                            255
                        };
                        Ok(Some(Rgba8::rgba(r, g, b, a)))
                    }
                    Some(_) => Err(AiError::InvalidArguments(format!(
                        "'{field}' must be a hex string"
                    ))),
                }
            };
            let parse_pal_color = |field: &str| -> Result<Option<Rgba8>, AiError> {
                match args.get(field) {
                    None | Some(Value::Null) => Ok(None),
                    Some(v) => {
                        let raw = v.as_u64().ok_or_else(|| {
                            AiError::InvalidArguments(format!(
                                "'{field}' must be an integer 1..=255"
                            ))
                        })?;
                        let idx = u8::try_from(raw)
                            .ok()
                            .and_then(|b| PaletteIndex::new(b).ok())
                            .ok_or_else(|| {
                                AiError::InvalidArguments(format!("invalid '{field}'"))
                            })?;
                        let c = scene.palette.get(idx).map(|e| e.color).ok_or_else(|| {
                            AiError::InvalidArguments(format!(
                                "palette index for '{field}' not defined"
                            ))
                        })?;
                        Ok(Some(c))
                    }
                }
            };
            let parse_opt_f32_bounded = |field: &str,
                                         lo: f32,
                                         hi: f32|
             -> Result<Option<f32>, AiError> {
                match args.get(field) {
                    None | Some(Value::Null) => Ok(None),
                    Some(v) => {
                        let f = v.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(format!("'{field}' must be a finite number"))
                        })? as f32;
                        if !f.is_finite() || !(lo..=hi).contains(&f) {
                            return Err(AiError::InvalidArguments(format!(
                                "'{field}' must be a finite number in {lo}..={hi}"
                            )));
                        }
                        Ok(Some(f))
                    }
                }
            };
            let parse_opt_bool_strict = |field: &str| -> Result<Option<bool>, AiError> {
                match args.get(field) {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::Bool(b)) => Ok(Some(*b)),
                    Some(_) => Err(AiError::InvalidArguments(format!(
                        "'{field}' must be a boolean"
                    ))),
                }
            };

            let primary = parse_hex("primary_hex")?
                .or(parse_pal_color("primary_palette_index")?)
                .unwrap_or_else(|| {
                    mesh.faces
                        .first()
                        .and_then(|f| scene.palette.get(f.material))
                        .map(|e| e.color)
                        .unwrap_or(Rgba8::rgb(172, 108, 84))
                });
            let mut params = tessel_core::PatternFillParams::from_primary(pattern, primary);
            if let Some(c) =
                parse_hex("secondary_hex")?.or(parse_pal_color("secondary_palette_index")?)
            {
                params.secondary_color = c;
            }
            if let Some(c) = parse_hex("mortar_hex")?.or(parse_pal_color("mortar_palette_index")?) {
                params.mortar_color = c;
            }
            if let Some(v) = parse_opt_f32_bounded("repeat_x", 1.0, 64.0)? {
                params.repeat_x = v;
            }
            if let Some(v) = parse_opt_f32_bounded("repeat_y", 1.0, 64.0)? {
                params.repeat_y = v;
            }
            if let Some(v) = parse_opt_f32_bounded("mortar_width", 0.0, 0.45)? {
                params.mortar_width = v;
            }
            if let Some(v) = parse_opt_f32_bounded("color_variation", 0.0, 1.0)? {
                params.color_variation = v;
            }
            if let Some(v) = parse_opt_f32_bounded("grain_strength", 0.0, 1.0)? {
                params.grain_strength = v;
            }
            if let Some(v) = parse_opt_f32_bounded("bump_strength", 0.0, 4.0)? {
                params.bump_strength = v;
            }
            if let Some(v) = parse_opt_f32_bounded("angle_deg", -360.0, 360.0)? {
                params.angle_deg = v;
            }
            if let Some(v) = parse_opt_f32_bounded("triplanar_sharpness", 1.0, 16.0)? {
                params.triplanar_sharpness = v;
            }
            match args.get("resolution") {
                None | Some(Value::Null) => {}
                Some(v) => {
                    let r = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'resolution' must be an integer 16..=4096".into(),
                        )
                    })?;
                    if !(16..=u64::from(tessel_core::MAX_MESH_TEX_SIZE)).contains(&r) {
                        return Err(AiError::InvalidArguments(
                            "'resolution' must be in 16..=4096".into(),
                        ));
                    }
                    params.resolution = r as u32;
                }
            }
            match args.get("seed") {
                None | Some(Value::Null) => {}
                Some(v) => {
                    let s = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'seed' must be a non-negative integer".into())
                    })?;
                    params.seed = (s % u64::from(u32::MAX)) as u32;
                }
            }
            match args.get("dilation_px") {
                None | Some(Value::Null) => {}
                Some(v) => {
                    let d = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'dilation_px' must be an integer 0..=16".into())
                    })?;
                    if d > 16 {
                        return Err(AiError::InvalidArguments(
                            "'dilation_px' must be in 0..=16".into(),
                        ));
                    }
                    params.dilation_px = d as u32;
                }
            }
            params.triplanar = parse_opt_bool_strict("triplanar")?.unwrap_or(false);
            let gpu_triplanar = parse_opt_bool_strict("gpu_triplanar")?.unwrap_or(false);
            let triplanar_scale =
                parse_opt_f32_bounded("triplanar_scale", 0.05, 64.0)?.unwrap_or(1.0);
            let attach_normal = parse_opt_bool_strict("attach_normal")?.unwrap_or(true);
            let explicit_max = crate::translator::mesh_csg_uv::parse_opt_max_triangles(args)?;
            let max_triangles = crate::translator::mesh_csg_uv::effective_node_max_triangles(
                scene,
                node_id,
                explicit_max,
            );
            let guard_report = tessel_core::evaluate_texture_bake_guard(
                "mesh_fill_pattern",
                mesh.triangle_count(),
                params.resolution,
                1,
                0,
                max_triangles,
            )
            .into_result()?;

            let needs_uv = mesh_needs_auto_uvs(mesh);
            let out = tessel_core::generate_pattern_texture(Some(mesh), &params)?;
            let (w, h) = (out.albedo.width, out.albedo.height);
            let mut cmds = Vec::new();
            if needs_uv {
                cmds.push(Command::ProjectMeshUvs {
                    node_id,
                    mode: tessel_core::mesh::UvProjection::Box,
                });
            }
            cmds.push(Command::SetMeshTexture {
                node_id,
                texture: Some(out.albedo),
            });
            let mut normal_attached = false;
            if attach_normal {
                if let Some(norm_tex) = out.normal_map {
                    cmds.push(Command::SetMeshNormalMap {
                        node_id,
                        normal_map: Some(norm_tex),
                    });
                    normal_attached = true;
                }
            }
            if gpu_triplanar {
                let mut mat = mesh.material;
                mat.triplanar_mapping = true;
                mat.triplanar_scale = triplanar_scale;
                mat.triplanar_sharpness = params.triplanar_sharpness;
                cmds.push(Command::SetMeshMaterial {
                    node_id,
                    material: mat,
                });
            }
            execute_commands(history, scene, cmds)?;
            let (active_layer_id, layer_count) = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| (m.active_paint_layer, m.paint_layers.len()))
                .unwrap_or((None, 0));

            let mut resp = json!({
                "ok": true,
                "node_id": node_id.0,
                "pattern": pattern.as_str(),
                "width": w,
                "height": h,
                "normal_attached": normal_attached,
                "auto_unwrapped": needs_uv,
                "active_layer_id": active_layer_id,
                "layer_count": layer_count,
                "triplanar": params.triplanar,
                "gpu_triplanar": gpu_triplanar,
                "polyguard": crate::translator::mesh_csg_uv::polyguard_summary_json(&guard_report)
            });
            if !guard_report.warnings.is_empty() {
                resp["warnings"] = json!(guard_report.warnings);
            }
            Ok(resp)
        }
        "mesh_load_texture" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'filename'".into()))?;
            let target = tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let tex = import_mesh_texture_from_path(&target)?;
            let (w, h) = (tex.width, tex.height);
            history.execute(
                scene,
                Command::SetMeshTexture {
                    node_id,
                    texture: Some(tex),
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "width": w, "height": h }))
        }
        "mesh_load_normal_map" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'filename'".into()))?;
            let target = tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let tex = import_mesh_texture_from_path(&target)?;
            let (w, h) = (tex.width, tex.height);
            history.execute(
                scene,
                Command::SetMeshNormalMap {
                    node_id,
                    normal_map: Some(tex),
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "width": w, "height": h }))
        }
        "mesh_set_npr_slot" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let slot_str = args
                .get("slot")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'slot'".into()))?;
            let slot = match slot_str.to_ascii_lowercase().as_str() {
                "matcap" => tessel_core::NprTextureSlot::MatCap,
                "face_sdf" => tessel_core::NprTextureSlot::FaceSdf,
                "hatching_ramp" => tessel_core::NprTextureSlot::HatchingRamp,
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unknown NPR slot '{other}', expected matcap|face_sdf|hatching_ramp"
                    )))
                }
            };
            let clear = args.get("clear").and_then(Value::as_bool).unwrap_or(false);
            let mut loaded_dims: Option<(u32, u32)> = None;
            if clear {
                history.execute(
                    scene,
                    Command::SetMeshNprSlot {
                        node_id,
                        slot,
                        texture: None,
                    },
                )?;
            } else if let Some(filename) = args.get("filename").and_then(Value::as_str) {
                let target =
                    tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
                let tex = import_mesh_texture_from_path(&target)?;
                loaded_dims = Some((tex.width, tex.height));
                history.execute(
                    scene,
                    Command::SetMeshNprSlot {
                        node_id,
                        slot,
                        texture: Some(tex),
                    },
                )?;
            }
            let mut mat = scene
                .lowpoly_meshes
                .get(&node_id)
                .ok_or(tessel_core::CoreError::LowPolyMeshNotFound(node_id))?
                .material;
            let mut mat_changed = false;
            if let Some(val) = args.get("matcap_strength").filter(|v| !v.is_null()) {
                let v = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'matcap_strength' must be a finite number".into())
                })? as f32;
                if !v.is_finite() {
                    return Err(AiError::InvalidArguments(
                        "'matcap_strength' must be finite".into(),
                    ));
                }
                mat.matcap_strength = v.clamp(0.0, 1.0);
                mat_changed = true;
            }
            if let Some(val) = args.get("hatching_scale").filter(|v| !v.is_null()) {
                let v = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'hatching_scale' must be a finite number".into())
                })? as f32;
                if !v.is_finite() {
                    return Err(AiError::InvalidArguments(
                        "'hatching_scale' must be finite".into(),
                    ));
                }
                mat.hatching_scale = v.clamp(0.1, 64.0);
                mat_changed = true;
            }
            if let Some(val) = args.get("face_sdf_light_override").filter(|v| !v.is_null()) {
                let arr = val.as_array().ok_or_else(|| {
                    AiError::InvalidArguments("'face_sdf_light_override' must be [x, y, z]".into())
                })?;
                if arr.len() != 3 {
                    return Err(AiError::InvalidArguments(
                        "'face_sdf_light_override' must be [x, y, z]".into(),
                    ));
                }
                let x = arr[0].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("face_sdf_light_override[0] must be number".into())
                })? as f32;
                let y = arr[1].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("face_sdf_light_override[1] must be number".into())
                })? as f32;
                let z = arr[2].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("face_sdf_light_override[2] must be number".into())
                })? as f32;
                if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                    return Err(AiError::InvalidArguments(
                        "'face_sdf_light_override' must be finite".into(),
                    ));
                }
                mat.face_sdf_light_override = Some([x, y, z]);
                mat_changed = true;
            }
            if mat_changed {
                history.execute(
                    scene,
                    Command::SetMeshMaterial {
                        node_id,
                        material: mat,
                    },
                )?;
            }
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "slot": slot_str,
                "cleared": clear,
                "width": loaded_dims.map(|d| d.0),
                "height": loaded_dims.map(|d| d.1),
                "matcap_strength": mat.matcap_strength,
                "hatching_scale": mat.hatching_scale,
                "face_sdf_light_override": mat.face_sdf_light_override
            }))
        }
        "mesh_clear_texture" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let target = args
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or("color");
            let (clear_color, clear_normal, clear_ao, clear_lightmap, clear_roughness) =
                match target {
                    "color" => (true, false, false, false, false),
                    "normal" => (false, true, false, false, false),
                    "ao" => (false, false, true, false, false),
                    "lightmap" => (false, false, false, true, false),
                    "roughness" => (false, false, false, false, true),
                    "both" => (true, true, false, false, false),
                    "all" => (true, true, true, true, true),
                    _ => {
                        return Err(AiError::InvalidArguments(
                            "target must be 'color', 'normal', 'ao', 'lightmap', 'roughness', 'both', or 'all'".into(),
                        ));
                    }
                };
            let mut cmds = Vec::new();
            if clear_color || clear_normal {
                cmds.push(Command::ClearMeshTexture {
                    node_id,
                    clear_color,
                    clear_normal,
                });
            }
            if clear_ao {
                cmds.push(Command::SetMeshAoMap {
                    node_id,
                    ao_map: None,
                });
            }
            if clear_lightmap {
                cmds.push(Command::SetMeshLightmap {
                    node_id,
                    lightmap: None,
                });
            }
            if clear_roughness {
                cmds.push(Command::SetMeshRoughnessMap {
                    node_id,
                    roughness_map: None,
                });
            }
            execute_commands(history, scene, cmds)?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "cleared": target }))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
