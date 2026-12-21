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
        "mesh_set_vertex_weights" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let ids_arr = args
                .get("vertex_ids")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'vertex_ids'".into()))?;
            if ids_arr.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'vertex_ids' must not be empty".into(),
                ));
            }
            if ids_arr.len() > MAX_VERTEX_EDIT_BATCH {
                return Err(AiError::InvalidArguments(format!(
                    "'vertex_ids' exceeds maximum of {MAX_VERTEX_EDIT_BATCH}"
                )));
            }
            let mut vertex_ids = Vec::with_capacity(ids_arr.len());
            for id in ids_arr {
                vertex_ids.push(id.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'vertex_ids' must be integers".into())
                })? as usize);
            }
            let parse_quad = |key: &str, ints: bool| -> Result<[f32; 4], AiError> {
                let arr = args
                    .get(key)
                    .and_then(Value::as_array)
                    .ok_or_else(|| AiError::InvalidArguments(format!("missing '{key}'")))?;
                if arr.len() != 4 {
                    return Err(AiError::InvalidArguments(format!(
                        "'{key}' must have exactly 4 numbers"
                    )));
                }
                let mut out = [0.0f32; 4];
                for (i, v) in arr.iter().enumerate() {
                    let n = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!("'{key}[{i}]' must be number"))
                    })? as f32;
                    if !n.is_finite() || n < 0.0 {
                        return Err(AiError::InvalidArguments(format!(
                            "'{key}[{i}]' must be a finite non-negative number"
                        )));
                    }
                    if ints && n.fract() != 0.0 {
                        return Err(AiError::InvalidArguments(format!(
                            "'{key}[{i}]' must be an integer"
                        )));
                    }
                    out[i] = n;
                }
                Ok(out)
            };
            let joints_f = parse_quad("joints", true)?;
            let weights = parse_quad("weights", false)?;
            let mut joints = [0u16; 4];
            for (i, j) in joints_f.iter().enumerate() {
                joints[i] = u16::try_from(*j as u64).map_err(|_| {
                    AiError::InvalidArguments(format!("'joints[{i}]' overflows u16"))
                })?;
            }
            history.execute(
                scene,
                Command::SetMeshVertexWeights {
                    node_id,
                    vertex_ids: vertex_ids.clone(),
                    joints,
                    weights,
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "painted": vertex_ids.len() }))
        }
        "mesh_clear_vertex_weights" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let vertex_ids = match args.get("vertex_ids") {
                None => None,
                Some(arr) => {
                    let arr = arr.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'vertex_ids' must be an array".into())
                    })?;
                    let mut ids = Vec::with_capacity(arr.len());
                    for id in arr {
                        ids.push(id.as_u64().ok_or_else(|| {
                            AiError::InvalidArguments("'vertex_ids' must be integers".into())
                        })? as usize);
                    }
                    Some(ids)
                }
            };
            history.execute(
                scene,
                Command::ClearMeshVertexWeights {
                    node_id,
                    vertex_ids,
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0 }))
        }
        "mesh_morph_delta" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?;
            if name.is_empty() {
                return Err(AiError::InvalidArguments("'name' must not be empty".into()));
            }
            let vertex_ids: Vec<usize> =
                if let Some(ids_arr) = args.get("vertex_ids").and_then(Value::as_array) {
                    if ids_arr.is_empty() {
                        return Err(AiError::InvalidArguments(
                            "'vertex_ids' must not be empty".into(),
                        ));
                    }
                    let mut out = Vec::with_capacity(ids_arr.len());
                    for id in ids_arr {
                        out.push(id.as_u64().ok_or_else(|| {
                            AiError::InvalidArguments("'vertex_ids' must be integers".into())
                        })? as usize);
                    }
                    out
                } else if let (Some(bmin), Some(bmax)) = (
                    parse_opt_vec3(args, "bounds_min")?,
                    parse_opt_vec3(args, "bounds_max")?,
                ) {
                    let lo = bmin.min(bmax);
                    let hi = bmin.max(bmax);
                    let mesh = scene
                        .lowpoly_meshes
                        .get(&node_id)
                        .ok_or_else(|| AiError::InvalidArguments("mesh node not found".into()))?;
                    let matched: Vec<usize> = mesh
                        .vertices
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| {
                            v.x >= lo.x
                                && v.x <= hi.x
                                && v.y >= lo.y
                                && v.y <= hi.y
                                && v.z >= lo.z
                                && v.z <= hi.z
                        })
                        .map(|(i, _)| i)
                        .collect();
                    if matched.is_empty() {
                        return Err(AiError::InvalidArguments(
                            "no vertices matched bounds_min..=bounds_max".into(),
                        ));
                    }
                    matched
                } else {
                    return Err(AiError::InvalidArguments(
                        "missing 'vertex_ids' or ('bounds_min' + 'bounds_max')".into(),
                    ));
                };
            let affected_vertices = vertex_ids.len();
            let d_arr = args
                .get("delta")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'delta'".into()))?;
            if d_arr.len() != 3 {
                return Err(AiError::InvalidArguments(
                    "'delta' must have 3 numbers".into(),
                ));
            }
            let delta = glam::Vec3::new(
                d_arr[0].as_f64().unwrap_or(0.0) as f32,
                d_arr[1].as_f64().unwrap_or(0.0) as f32,
                d_arr[2].as_f64().unwrap_or(0.0) as f32,
            );
            if !delta.is_finite() {
                return Err(AiError::InvalidArguments("'delta' must be finite".into()));
            }
            history.execute(
                scene,
                Command::AddMorphDelta {
                    node_id,
                    name: name.to_string(),
                    vertex_ids,
                    delta,
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "morph": name,
                "affected_vertices": affected_vertices
            }))
        }
        "mesh_morph_clear" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let name = args.get("name").and_then(Value::as_str).map(str::to_string);
            history.execute(scene, Command::ClearMorphs { node_id, name })?;
            Ok(json!({ "ok": true, "node_id": node_id.0 }))
        }
        "mesh_morph_set_deltas" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                .to_string();
            let replace = args
                .get("replace")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let parse_pairs = |key: &str| -> Result<Vec<(usize, glam::Vec3)>, AiError> {
                let mut out = Vec::new();
                if let Some(arr) = args.get(key).and_then(Value::as_array) {
                    if arr.len() > MAX_VERTEX_EDIT_BATCH {
                        return Err(AiError::InvalidArguments(format!(
                            "'{key}' exceeds maximum of {MAX_VERTEX_EDIT_BATCH}"
                        )));
                    }
                    for item in arr {
                        let vi = item
                            .get("vertex")
                            .and_then(Value::as_u64)
                            .and_then(|n| usize::try_from(n).ok())
                            .ok_or_else(|| {
                                AiError::InvalidArguments(format!("invalid {key}.vertex"))
                            })?;
                        let d = parse_opt_vec3(item, "delta")?.ok_or_else(|| {
                            AiError::InvalidArguments(format!("invalid {key}.delta"))
                        })?;
                        out.push((vi, d));
                    }
                }
                Ok(out)
            };
            let position_deltas = parse_pairs("position_deltas")?;
            let normal_deltas = parse_pairs("normal_deltas")?;
            let pos_count = position_deltas.len();
            let nrm_count = normal_deltas.len();
            history.execute(
                scene,
                Command::SetMorphTargetDeltas {
                    node_id,
                    name: name.clone(),
                    position_deltas,
                    normal_deltas,
                    replace,
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "target": name,
                "position_deltas": pos_count,
                "normal_deltas": nrm_count
            }))
        }
        "mesh_morph_set_weight" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                .to_string();
            let weight = args
                .get("weight")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'weight'".into()))?
                as f32;
            history.execute(
                scene,
                Command::SetMorphDefaultWeight {
                    node_id,
                    name: name.clone(),
                    weight,
                },
            )?;
            Ok(
                json!({ "ok": true, "node_id": node_id.0, "target": name, "weight": weight.clamp(0.0, 1.0) }),
            )
        }
        "mesh_proxy_cage_deform" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let divisions = if let Some(arr) = args.get("divisions").and_then(Value::as_array) {
                if arr.len() != 3 {
                    return Err(AiError::InvalidArguments(
                        "divisions must have 3 integers in 2..=6".into(),
                    ));
                }
                let mut out = [2usize; 3];
                for (i, item) in arr.iter().enumerate() {
                    let v = item.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "divisions[{i}] must be an integer in 2..=6"
                        ))
                    })? as usize;
                    if !(2..=6).contains(&v) {
                        return Err(AiError::InvalidArguments(format!(
                            "divisions[{i}] must be in 2..=6, got {v}"
                        )));
                    }
                    out[i] = v;
                }
                out
            } else {
                [2, 2, 2]
            };
            let arr = args
                .get("control_deltas")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'control_deltas'".into()))?;
            let mut control_deltas = Vec::with_capacity(arr.len());
            for item in arr {
                let idx = item.get("index").and_then(Value::as_u64).ok_or_else(|| {
                    AiError::InvalidArguments("missing control_deltas.index".into())
                })? as usize;
                let d = parse_opt_vec3(item, "delta")?.ok_or_else(|| {
                    AiError::InvalidArguments("missing control_deltas.delta".into())
                })?;
                control_deltas.push((idx, d));
            }
            let floor_y = crate::translator::helpers::parse_opt_f32_opt(args, "floor_y")?;
            let bake_as_morph = parse_opt_str(args, "bake_as_morph")?.map(ToOwned::to_owned);
            history.execute(
                scene,
                Command::ApplyProxyCageDeform {
                    node_id,
                    divisions,
                    control_deltas,
                    floor_y,
                    bake_as_morph: bake_as_morph.clone(),
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "baked_morph": bake_as_morph }))
        }
        "mesh_bake_vat" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no low-poly mesh found".into()))?;
            let stem = args
                .get("stem")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'stem'".into()))?;
            let clip_index = parse_opt_usize(args, "clip_index", 0)?;
            let fps = parse_opt_f32_finite(args, "fps", 15.0)?;
            if !(1.0..=120.0).contains(&fps) {
                return Err(AiError::InvalidArguments(
                    "'fps' must be in 1.0..=120.0".into(),
                ));
            }
            let max_frames = parse_opt_usize(args, "max_frames", 120)?;
            if !(1..=512).contains(&max_frames) {
                return Err(AiError::InvalidArguments(
                    "'max_frames' must be in 1..=512".into(),
                ));
            }
            let mut report = tessel_io::export_vat_bundle_in_sandbox(
                scene,
                &tessel_core::VatBakeParams {
                    node_id,
                    clip_index,
                    fps,
                    max_frames,
                },
                allowed_export_dir,
                stem,
                is_ws,
            )?;
            if let Some(ws) = active_workspace {
                report.position_png_path = crate::mcp::workspace::rel_display(
                    &ws.root_dir,
                    std::path::Path::new(&report.position_png_path),
                );
                report.normal_png_path = crate::mcp::workspace::rel_display(
                    &ws.root_dir,
                    std::path::Path::new(&report.normal_png_path),
                );
                report.metadata_json_path = crate::mcp::workspace::rel_display(
                    &ws.root_dir,
                    std::path::Path::new(&report.metadata_json_path),
                );
            }
            Ok(json!({ "ok": true, "report": report }))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
