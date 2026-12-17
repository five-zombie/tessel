#![allow(unused_imports, unused_variables)]

use std::path::Path;

use serde_json::{json, Value};
use tessel_core::voxel::ops as voxel_ops;
use tessel_core::{
    apply_primitive_anchor, bake_mesh_maps, generate_smart_material_texture, AppMode, BakeMapKind,
    BakeParams, BoneId, Command, FrameIndex, HistoryStack, Keyframe, LayerId, NodeId, PaletteEntry,
    PaletteIndex, PixelCoord, PixelEdit, PrimitiveAnchor, PrimitiveKind, Rgba8, SceneState,
    SmartMaterialParams, VoxelCoord,
};
use tessel_io::{
    export_mesh_texture_png_bytes, export_scene_to_dir, export_sprite_sheet_bytes,
    import_mesh_from_path, import_mesh_texture_from_path, load_tessel_project,
    resolve_safe_export_path, save_tessel_project_atomic, ExportFormat, ExportPreset,
};

use super::helpers::*;
use super::{execute_tool_call, palette_summary_json, scene_summary_json};
use crate::error::AiError;

pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    target_group: Option<&tessel_core::GroupPath>,
) -> Result<Value, AiError> {
    match name {
        "voxel_create_volume" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Voxel Volume")
                .to_string();
            super::guards::execute_node_creation(
                history,
                scene,
                Command::CreateVoxelVolume { name: name.clone() },
                target_group,
                None,
            )?;
            let node_id = scene.selected_node.map_or(0, |n| n.0);
            Ok(json!({ "ok": true, "node_id": node_id, "name": name }))
        }
        "voxel_inspect" => {
            let node_id = find_voxel_node(args, scene)?;
            let vol = scene
                .voxel_volumes
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("voxel volume not found".into()))?;
            let bounds = vol.bounds();
            let span = voxel_ops::volume_span(vol);
            let exceeds_vox_limit =
                span.is_some_and(|s| s.iter().any(|&d| d > tessel_core::VOX_MAX_DIM));
            let exceeds_greedy_limit =
                span.is_some_and(|s| s.iter().any(|&d| d > tessel_core::GREEDY_MESH_MAX_SPAN));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "voxel_count": vol.voxel_count(),
                "chunk_count": vol.chunks().len(),
                "used_palette_colors": voxel_ops::volume_used_palette_count(vol),
                "bounds_min": bounds.map(|(mn, _)| [mn.x, mn.y, mn.z]),
                "bounds_max": bounds.map(|(_, mx)| [mx.x, mx.y, mx.z]),
                "span": span,
                "exceeds_vox_limit": exceeds_vox_limit,
                "exceeds_greedy_limit": exceeds_greedy_limit,
            }))
        }
        "voxel_read_voxels" => {
            let node_id = find_voxel_node(args, scene)?;
            let vol = scene
                .voxel_volumes
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("voxel volume not found".into()))?;
            let min = if args.get("min").is_some_and(|v| !v.is_null()) {
                Some(parse_ivec3(args, "min")?)
            } else {
                None
            };
            let max = if args.get("max").is_some_and(|v| !v.is_null()) {
                Some(parse_ivec3(args, "max")?)
            } else {
                None
            };
            let limit = parse_voxel_limit(args, 4096)?;
            let (voxels, truncated) = voxel_ops::read_voxels_in_region(vol, min, max, limit);
            let items: Vec<Value> = voxels
                .into_iter()
                .map(|(c, color)| {
                    json!({
                        "x": c.x,
                        "y": c.y,
                        "z": c.z,
                        "palette_index": color.get()
                    })
                })
                .collect();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "count": items.len(),
                "truncated": truncated,
                "voxels": items,
            }))
        }
        "voxel_sample_slice" => {
            let node_id = find_voxel_node(args, scene)?;
            let vol = scene
                .voxel_volumes
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("voxel volume not found".into()))?;
            let axis = parse_voxel_axis(args, true)?;
            let slice_raw = args
                .get("slice")
                .and_then(Value::as_i64)
                .ok_or_else(|| AiError::InvalidArguments("missing integer 'slice'".into()))?;
            let slice = i32::try_from(slice_raw).map_err(|_| AiError::OutOfBounds)?;
            let u_range = parse_opt_i32_pair(args, "u_range")?;
            let v_range = parse_opt_i32_pair(args, "v_range")?;
            let limit = parse_voxel_limit(args, 4096)?;
            let (cells, truncated) =
                voxel_ops::sample_voxel_slice(vol, axis, slice, u_range, v_range, limit);
            let (u_label, v_label) = match axis {
                tessel_core::VoxelAxis::X => ("y", "z"),
                tessel_core::VoxelAxis::Y => ("x", "z"),
                tessel_core::VoxelAxis::Z => ("x", "y"),
            };
            let items: Vec<Value> = cells
                .into_iter()
                .map(|cell| {
                    json!({
                        "u": cell.u,
                        "v": cell.v,
                        "palette_index": cell.color.get()
                    })
                })
                .collect();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "axis": axis.as_str(),
                "slice": slice,
                "u_axis": u_label,
                "v_axis": v_label,
                "count": items.len(),
                "truncated": truncated,
                "cells": items,
            }))
        }
        "voxel_export" => {
            let node_id = find_voxel_node(args, scene)?;
            let vol = scene
                .voxel_volumes
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("voxel volume not found".into()))?;
            let raw_filename = args
                .get("filename")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing 'filename'".into()))?;
            let filename = if raw_filename.to_ascii_lowercase().ends_with(".vox") {
                raw_filename.to_string()
            } else {
                format!("{raw_filename}.vox")
            };
            let bytes = tessel_io::export_vox_bytes(vol, &scene.palette)?;
            let is_ws = active_workspace.is_some();
            let target =
                tessel_io::resolve_sandbox_file_path(allowed_export_dir, &filename, is_ws)?;
            tessel_io::write_sandbox_bytes_atomic(allowed_export_dir, &target, &bytes, is_ws)?;
            let out_path = match active_workspace {
                Some(ws) => crate::mcp::workspace::rel_display(&ws.root_dir, &target),
                None => target.display().to_string(),
            };
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "output_path": out_path,
                "file_size_bytes": bytes.len(),
                "voxel_count": vol.voxel_count(),
            }))
        }
        "voxel_import" => {
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'filename'".into()))?;
            let path = tessel_io::resolve_sandbox_file_path(
                allowed_export_dir,
                filename,
                active_workspace.is_some(),
            )?;
            let meta = std::fs::metadata(&path).map_err(tessel_io::IoError::from)?;
            if !meta.is_file() {
                return Err(AiError::InvalidArguments(
                    "VOX import path must be a regular file".into(),
                ));
            }
            if meta.len() > 64 * 1024 * 1024 {
                return Err(AiError::InvalidArguments(
                    "VOX file exceeds 64 MiB safety limit".into(),
                ));
            }
            let bytes = std::fs::read(&path).map_err(tessel_io::IoError::from)?;
            let (vol, vox_palette) = tessel_io::import_vox_bytes(&bytes)?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .unwrap_or_else(|| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Imported Voxel")
                        .to_string()
                });
            let count = vol.voxel_count();
            let mut used_indices = std::collections::BTreeSet::new();
            for (_, color) in vol.iter_voxels() {
                used_indices.insert(color);
            }
            let mut palette_cmds = Vec::with_capacity(used_indices.len());
            for idx in used_indices {
                if let Some(entry) = vox_palette.get(idx) {
                    palette_cmds.push(Command::SetPaletteEntry {
                        index: idx,
                        entry: entry.clone(),
                    });
                }
            }
            let palette_applied = palette_cmds.len();
            super::guards::execute_node_creation(
                history,
                scene,
                Command::ImportVoxelVolume {
                    name: name.clone(),
                    volume: Box::new(vol),
                },
                target_group,
                None,
            )?;
            let node_id = scene
                .selected_node
                .ok_or_else(|| AiError::InvalidArguments("failed to create voxel volume".into()))?;
            if !palette_cmds.is_empty() {
                history.execute(scene, Command::Transaction(palette_cmds))?;
            }
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "name": name,
                "voxels_imported": count,
                "palette_entries_applied": palette_applied
            }))
        }
        "voxel_set_voxels" => {
            let raw = args
                .get("voxels")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'voxels' array".into()))?;
            if raw.is_empty() || raw.len() > MAX_BATCH_VOXELS {
                return Err(AiError::BatchLimitExceeded);
            }
            let sym = parse_symmetry_3d(args)?;
            let mut edits = Vec::with_capacity(raw.len());
            for (i, item) in raw.iter().enumerate() {
                let x_raw = item
                    .get("x")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| AiError::InvalidArguments(format!("voxels[{i}].x missing")))?;
                let y_raw = item
                    .get("y")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| AiError::InvalidArguments(format!("voxels[{i}].y missing")))?;
                let z_raw = item
                    .get("z")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| AiError::InvalidArguments(format!("voxels[{i}].z missing")))?;
                let x = i32::try_from(x_raw).map_err(|_| AiError::OutOfBounds)?;
                let y = i32::try_from(y_raw).map_err(|_| AiError::OutOfBounds)?;
                let z = i32::try_from(z_raw).map_err(|_| AiError::OutOfBounds)?;
                let coord = VoxelCoord::new(x, y, z);
                check_coord(coord)?;
                let color = parse_opt_palette_index(item, None)?;
                for mc in voxel_ops::expand_symmetry_3d(coord, sym) {
                    check_coord(mc)?;
                    if edits.len() >= MAX_BATCH_VOXELS {
                        return Err(AiError::BatchLimitExceeded);
                    }
                    edits.push(tessel_core::VoxelEdit { coord: mc, color });
                }
            }
            let node_id = resolve_voxel_node(args, scene, history)?;
            let modified = edits.len();
            history.execute(scene, Command::SetVoxels { node_id, edits })?;
            let total = scene
                .voxel_volumes
                .get(&node_id)
                .map_or(0, |v| v.voxel_count());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "voxels_modified": modified,
                "total_voxels": total
            }))
        }
        "voxel_fill_box" => {
            let min = parse_ivec3(args, "min")?;
            let max = parse_ivec3(args, "max")?;
            let dx = (max.x - min.x).unsigned_abs() as usize + 1;
            let dy = (max.y - min.y).unsigned_abs() as usize + 1;
            let dz = (max.z - min.z).unsigned_abs() as usize + 1;
            let count = dx.saturating_mul(dy).saturating_mul(dz);
            if count > MAX_BATCH_VOXELS {
                return Err(AiError::BatchLimitExceeded);
            }
            let color = parse_opt_palette_index(args, Some(4))?;
            let hollow = args.get("hollow").and_then(Value::as_bool).unwrap_or(false);
            let sym = parse_symmetry_3d(args)?;
            let node_id = resolve_voxel_node(args, scene, history)?;
            if sym.x || sym.y || sym.z {
                let base_edits = voxel_ops::box_fill_edits(min, max, color, hollow);
                let mut edits = Vec::with_capacity(base_edits.len());
                for e in base_edits {
                    for mc in voxel_ops::expand_symmetry_3d(e.coord, sym) {
                        check_coord(mc)?;
                        if edits.len() >= MAX_BATCH_VOXELS {
                            return Err(AiError::BatchLimitExceeded);
                        }
                        edits.push(tessel_core::VoxelEdit { coord: mc, color });
                    }
                }
                history.execute(scene, Command::SetVoxels { node_id, edits })?;
            } else {
                history.execute(
                    scene,
                    Command::FillVoxelBox {
                        node_id,
                        min,
                        max,
                        color,
                        hollow,
                    },
                )?;
            }
            let total = scene
                .voxel_volumes
                .get(&node_id)
                .map_or(0, |v| v.voxel_count());
            Ok(json!({ "ok": true, "node_id": node_id.0, "total_voxels": total }))
        }
        "voxel_fill_ellipsoid" => {
            let center = parse_ivec3(args, "center")?;
            let radii_arr = args
                .get("radii")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'radii'".into()))?;
            if radii_arr.len() != 3 {
                return Err(AiError::InvalidArguments(
                    "'radii' must have 3 numbers".into(),
                ));
            }
            let mut radii = [1.0f32; 3];
            for (i, item) in radii_arr.iter().enumerate() {
                let v = item.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'radii[{i}]' must be a number"))
                })? as f32;
                if !v.is_finite() || v <= 0.0 {
                    return Err(AiError::InvalidArguments(format!(
                        "'radii[{i}]' must be finite and > 0"
                    )));
                }
                radii[i] = v;
            }
            // Reject oversized ellipsoids BEFORE allocating the full voxel edit buffer.
            let bx = (radii[0].ceil() as u64).saturating_mul(2).saturating_add(1);
            let by = (radii[1].ceil() as u64).saturating_mul(2).saturating_add(1);
            let bz = (radii[2].ceil() as u64).saturating_mul(2).saturating_add(1);
            if bx.saturating_mul(by).saturating_mul(bz) > (MAX_BATCH_VOXELS as u64) * 2 {
                return Err(AiError::BatchLimitExceeded);
            }
            let color = parse_opt_palette_index(args, Some(4))?;
            let sym = parse_symmetry_3d(args)?;
            let base_edits = voxel_ops::ellipsoid_fill_edits(center, radii, color);
            let edits = if sym.x || sym.y || sym.z {
                let mut expanded = Vec::with_capacity(base_edits.len());
                for e in base_edits {
                    for mc in voxel_ops::expand_symmetry_3d(e.coord, sym) {
                        check_coord(mc)?;
                        if expanded.len() >= MAX_BATCH_VOXELS {
                            return Err(AiError::BatchLimitExceeded);
                        }
                        expanded.push(tessel_core::VoxelEdit { coord: mc, color });
                    }
                }
                expanded
            } else {
                if base_edits.len() > MAX_BATCH_VOXELS {
                    return Err(AiError::BatchLimitExceeded);
                }
                for e in &base_edits {
                    check_coord(e.coord)?;
                }
                base_edits
            };
            let node_id = resolve_voxel_node(args, scene, history)?;
            let modified = edits.len();
            history.execute(scene, Command::SetVoxels { node_id, edits })?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "voxels_modified": modified }))
        }
        "voxel_fill_cylinder" => {
            let center = parse_ivec3(args, "center")?;
            let axis = parse_voxel_axis(args, false)?;
            let radius = args
                .get("radius")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing numeric 'radius'".into()))?
                as f32;
            if !radius.is_finite() || radius <= 0.0 || radius > 128.0 {
                return Err(AiError::InvalidArguments(
                    "'radius' must be finite and in (0, 128]".into(),
                ));
            }
            let height_raw = args
                .get("height")
                .and_then(Value::as_i64)
                .ok_or_else(|| AiError::InvalidArguments("missing integer 'height'".into()))?;
            if !(1..=256).contains(&height_raw) {
                return Err(AiError::InvalidArguments(
                    "'height' must be in 1..=256".into(),
                ));
            }
            let height = height_raw as i32;
            let color = parse_opt_palette_index(args, Some(4))?;
            let hollow = args.get("hollow").and_then(Value::as_bool).unwrap_or(false);
            let sym = parse_symmetry_3d(args)?;
            let base_edits =
                voxel_ops::cylinder_fill_edits(center, axis, radius, height, color, hollow);
            let edits = expand_and_validate_voxel_edits(base_edits, sym)?;
            let node_id = resolve_voxel_node(args, scene, history)?;
            let modified = edits.len();
            history.execute(scene, Command::SetVoxels { node_id, edits })?;
            let total = scene
                .voxel_volumes
                .get(&node_id)
                .map_or(0, |v| v.voxel_count());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "voxels_modified": modified,
                "total_voxels": total
            }))
        }
        "voxel_draw_line" => {
            let start = parse_ivec3(args, "start")?;
            let end = parse_ivec3(args, "end")?;
            let radius_raw = args
                .get("radius")
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'radius' must be an integer 0..=8".into())
                    })
                })
                .transpose()?
                .unwrap_or(0);
            if radius_raw > 8 {
                return Err(AiError::InvalidArguments(
                    "'radius' must be in 0..=8".into(),
                ));
            }
            let color = parse_opt_palette_index(args, Some(4))?;
            let sym = parse_symmetry_3d(args)?;
            let base_edits = voxel_ops::draw_line_3d_edits(start, end, color, radius_raw as u8);
            let edits = expand_and_validate_voxel_edits(base_edits, sym)?;
            let node_id = resolve_voxel_node(args, scene, history)?;
            let modified = edits.len();
            history.execute(scene, Command::SetVoxels { node_id, edits })?;
            let total = scene
                .voxel_volumes
                .get(&node_id)
                .map_or(0, |v| v.voxel_count());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "voxels_modified": modified,
                "total_voxels": total
            }))
        }
        "voxel_flood_fill" => {
            let node_id = find_voxel_node(args, scene)?;
            let seed = parse_ivec3(args, "seed")?;
            let replacement = parse_opt_palette_index(args, Some(4))?;
            let limit = parse_voxel_limit(args, MAX_BATCH_VOXELS)?;
            let edits = {
                let vol = scene
                    .voxel_volumes
                    .get(&node_id)
                    .ok_or_else(|| AiError::InvalidArguments("voxel volume not found".into()))?;
                voxel_ops::flood_fill_3d_edits(vol, seed, replacement, limit)
            };
            for e in &edits {
                check_coord(e.coord)?;
            }
            let modified = edits.len();
            if !edits.is_empty() {
                history.execute(scene, Command::SetVoxels { node_id, edits })?;
            }
            let total = scene
                .voxel_volumes
                .get(&node_id)
                .map_or(0, |v| v.voxel_count());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "voxels_modified": modified,
                "total_voxels": total
            }))
        }
        "voxel_replace_color" => {
            let node_id = find_voxel_node(args, scene)?;
            let from_raw = args
                .get("from_palette_index")
                .and_then(Value::as_u64)
                .ok_or_else(|| {
                    AiError::InvalidArguments(
                        "missing integer 'from_palette_index' (1..=255)".into(),
                    )
                })?;
            let from = u8::try_from(from_raw)
                .ok()
                .and_then(|v| PaletteIndex::new(v).ok())
                .ok_or_else(|| {
                    AiError::InvalidArguments("'from_palette_index' must be in 1..=255".into())
                })?;
            let to = match args.get("to_palette_index") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'to_palette_index' must be an integer 1..=255 or null".into(),
                        )
                    })?;
                    let idx = u8::try_from(raw)
                        .ok()
                        .and_then(|n| PaletteIndex::new(n).ok())
                        .ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'to_palette_index' must be in 1..=255".into(),
                            )
                        })?;
                    Some(idx)
                }
            };
            let edits = {
                let vol = scene
                    .voxel_volumes
                    .get(&node_id)
                    .ok_or_else(|| AiError::InvalidArguments("voxel volume not found".into()))?;
                voxel_ops::replace_color_edits(vol, from, to, MAX_BATCH_VOXELS)
            };
            let modified = edits.len();
            if !edits.is_empty() {
                history.execute(scene, Command::SetVoxels { node_id, edits })?;
            }
            let total = scene
                .voxel_volumes
                .get(&node_id)
                .map_or(0, |v| v.voxel_count());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "voxels_modified": modified,
                "total_voxels": total
            }))
        }
        "voxel_hollow" => {
            let node_id = find_voxel_node(args, scene)?;
            let thickness_raw = args
                .get("thickness")
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'thickness' must be an integer 1..=8".into())
                    })
                })
                .transpose()?
                .unwrap_or(1);
            if !(1..=8).contains(&thickness_raw) {
                return Err(AiError::InvalidArguments(
                    "'thickness' must be in 1..=8".into(),
                ));
            }
            let edits = {
                let vol = scene
                    .voxel_volumes
                    .get(&node_id)
                    .ok_or_else(|| AiError::InvalidArguments("voxel volume not found".into()))?;
                voxel_ops::hollow_volume_edits(vol, thickness_raw as u32, MAX_BATCH_VOXELS)
            };
            let removed = edits.len();
            if !edits.is_empty() {
                history.execute(scene, Command::SetVoxels { node_id, edits })?;
            }
            let total = scene
                .voxel_volumes
                .get(&node_id)
                .map_or(0, |v| v.voxel_count());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "voxels_removed": removed,
                "total_voxels": total
            }))
        }
        "voxel_mirror_volume" => {
            let node_id = find_voxel_node(args, scene)?;
            let axis = parse_voxel_axis(args, true)?;
            let copy = args.get("copy").and_then(Value::as_bool).unwrap_or(false);
            let pivot = match args.get("pivot").filter(|v| !v.is_null()) {
                None => None,
                Some(v) => {
                    let raw = v.as_i64().ok_or_else(|| {
                        AiError::InvalidArguments("'pivot' must be an integer".into())
                    })?;
                    Some(i32::try_from(raw).map_err(|_| AiError::OutOfBounds)?)
                }
            };
            let edits = {
                let vol = scene
                    .voxel_volumes
                    .get(&node_id)
                    .ok_or_else(|| AiError::InvalidArguments("voxel volume not found".into()))?;
                voxel_ops::mirror_volume_edits(vol, axis, copy, pivot, MAX_BATCH_VOXELS)
            };
            for e in &edits {
                check_coord(e.coord)?;
            }
            let modified = edits.len();
            if !edits.is_empty() {
                history.execute(scene, Command::SetVoxels { node_id, edits })?;
            }
            let total = scene
                .voxel_volumes
                .get(&node_id)
                .map_or(0, |v| v.voxel_count());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "axis": axis.as_str(),
                "copy": copy,
                "voxels_modified": modified,
                "total_voxels": total
            }))
        }
        "voxel_rotate_90" => {
            let node_id = find_voxel_node(args, scene)?;
            let axis = parse_voxel_axis(args, true)?;
            let steps_raw = args
                .get("steps")
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_i64().ok_or_else(|| {
                        AiError::InvalidArguments("'steps' must be an integer".into())
                    })
                })
                .transpose()?
                .unwrap_or(1);
            let steps = i32::try_from(steps_raw).map_err(|_| AiError::OutOfBounds)?;
            let edits = {
                let vol = scene
                    .voxel_volumes
                    .get(&node_id)
                    .ok_or_else(|| AiError::InvalidArguments("voxel volume not found".into()))?;
                voxel_ops::rotate_volume_90_edits(vol, axis, steps, MAX_BATCH_VOXELS)
            };
            for e in &edits {
                check_coord(e.coord)?;
            }
            let modified = edits.len();
            if !edits.is_empty() {
                history.execute(scene, Command::SetVoxels { node_id, edits })?;
            }
            let total = scene
                .voxel_volumes
                .get(&node_id)
                .map_or(0, |v| v.voxel_count());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "axis": axis.as_str(),
                "steps": steps.rem_euclid(4),
                "voxels_modified": modified,
                "total_voxels": total
            }))
        }
        "voxel_convert_to_lowpoly" => {
            let voxel_node_id = find_voxel_node(args, scene)?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Converted LowPoly")
                .to_string();
            let mode_arg = args
                .get("mode")
                .filter(|v| !v.is_null())
                .or_else(|| args.get("method").filter(|v| !v.is_null()));
            let mode = match mode_arg {
                None => tessel_core::VoxelRemeshMode::Greedy,
                Some(v) => {
                    let s = v.as_str().ok_or_else(|| {
                        AiError::InvalidArguments("'mode'/'method' must be a string".into())
                    })?;
                    tessel_core::VoxelRemeshMode::parse(s).ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "unsupported remesh 'mode'/'method' '{s}'; expected greedy|dual_contouring|laplacian"
                        ))
                    })?
                }
            };
            let smooth_iterations = match args.get("smooth_iterations").filter(|v| !v.is_null()) {
                None => None,
                Some(v) => {
                    let it = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'smooth_iterations' must be a non-negative integer".into(),
                        )
                    })?;
                    if it > u64::from(tessel_core::MAX_VOXEL_REMESH_SMOOTH_ITERATIONS) {
                        return Err(AiError::InvalidArguments(format!(
                            "'smooth_iterations' must be in 0..={}",
                            tessel_core::MAX_VOXEL_REMESH_SMOOTH_ITERATIONS
                        )));
                    }
                    Some(it as u32)
                }
            };
            let smooth_strength = match args.get("smooth_strength").filter(|v| !v.is_null()) {
                None => 0.5_f32,
                Some(v) => {
                    let s = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'smooth_strength' must be a number".into())
                    })? as f32;
                    if !s.is_finite() || !(0.0..=1.0).contains(&s) {
                        return Err(AiError::InvalidArguments(
                            "'smooth_strength' must be a finite number in 0.0..=1.0".into(),
                        ));
                    }
                    s
                }
            };
            let preserve_volume = match args.get("preserve_volume").filter(|v| !v.is_null()) {
                None => true,
                Some(v) => v.as_bool().ok_or_else(|| {
                    AiError::InvalidArguments("'preserve_volume' must be a boolean".into())
                })?,
            };
            let smooth_shading = match args.get("smooth_shading").filter(|v| !v.is_null()) {
                None => None,
                Some(v) => Some(v.as_bool().ok_or_else(|| {
                    AiError::InvalidArguments("'smooth_shading' must be a boolean".into())
                })?),
            };
            let auto_smooth_angle_deg = match args
                .get("auto_smooth_angle_deg")
                .filter(|v| !v.is_null())
            {
                None => None,
                Some(v) => {
                    let deg = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'auto_smooth_angle_deg' must be a number".into())
                    })? as f32;
                    if !deg.is_finite() || !(0.0..=180.0).contains(&deg) {
                        return Err(AiError::InvalidArguments(
                            "'auto_smooth_angle_deg' must be a finite number in 0.0..=180.0".into(),
                        ));
                    }
                    Some(deg)
                }
            };
            let max_triangles = super::mesh_d2::parse_opt_max_triangles(args)?;
            let sharp_features =
                super::helpers::parse_opt_bool_default(args, "sharp_features", false)?;
            let qef_threshold =
                super::scene::read_opt_bounded_f32(args, "qef_threshold", 1e-4, 1.0)?
                    .unwrap_or(0.1);
            let remesh = tessel_core::VoxelRemeshParams {
                mode,
                smooth_iterations,
                smooth_strength,
                preserve_volume,
                smooth_shading,
                auto_smooth_angle_deg,
                max_triangles,
                sharp_features,
                qef_threshold,
            };
            let guard_report = {
                let vol = scene.voxel_volumes.get(&voxel_node_id).ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "voxel volume not found for node_id {}",
                        voxel_node_id.0
                    ))
                })?;
                tessel_core::evaluate_voxel_remesh_guard(vol, &remesh, max_triangles)
                    .into_result()?
            };
            let eff_iters = remesh.effective_smooth_iterations();
            super::guards::execute_studio_conversion(
                history,
                scene,
                Command::ConvertVoxelToLowPoly {
                    voxel_node_id,
                    name,
                    remesh,
                },
                target_group,
                "converted_lowpoly",
                tessel_core::GroupTypeFile::LowPoly,
            )?;
            let new_id = scene.selected_node;
            let (vertices, faces, triangles, out_smooth) = new_id
                .and_then(|nid| scene.lowpoly_meshes.get(&nid))
                .map(|m| {
                    (
                        m.vertices.len(),
                        m.faces.len(),
                        m.triangle_count(),
                        m.smooth_shading,
                    )
                })
                .unwrap_or((0, 0, 0, false));
            let mut resp = json!({
                "ok": true,
                "new_node_id": new_id.map(|n| n.0),
                "mode": mode.as_str(),
                "smooth_iterations": eff_iters,
                "smooth_shading": out_smooth,
                "vertices": vertices,
                "faces": faces,
                "triangles": triangles,
                "polyguard": super::mesh_d2::polyguard_summary_json(&guard_report)
            });
            if !guard_report.warnings.is_empty() {
                resp["warnings"] = json!(guard_report.warnings);
            }
            Ok(resp)
        }
        "voxel_split_by_rig" => {
            let node_id = find_voxel_node(args, scene)?;
            let hide_source = super::helpers::parse_opt_bool_default(args, "hide_source", true)?;
            let mut regions = Vec::new();
            if let Some(arr) = args.get("regions").and_then(Value::as_array) {
                for item in arr {
                    let bid = item
                        .get("bone_id")
                        .and_then(Value::as_u64)
                        .and_then(|v| u32::try_from(v).ok())
                        .map(tessel_core::BoneId)
                        .ok_or_else(|| {
                            AiError::InvalidArguments("region missing valid 'bone_id'".into())
                        })?;
                    let min = parse_ivec3(
                        item.get("min").ok_or_else(|| {
                            AiError::InvalidArguments("region missing 'min'".into())
                        })?,
                        "region.min",
                    )?;
                    let max = parse_ivec3(
                        item.get("max").ok_or_else(|| {
                            AiError::InvalidArguments("region missing 'max'".into())
                        })?,
                        "region.max",
                    )?;
                    regions.push(tessel_core::VoxelBoneRegion {
                        bone_id: bid,
                        min,
                        max,
                    });
                }
            }
            let before_ids: std::collections::BTreeSet<NodeId> =
                scene.nodes.keys().copied().collect();
            history.execute(
                scene,
                Command::SplitVoxelVolumeByRig {
                    node_id,
                    regions,
                    hide_source,
                },
            )?;
            let created: Vec<Value> = scene
                .nodes
                .iter()
                .filter(|(id, _)| !before_ids.contains(id))
                .map(|(id, n)| {
                    let bound = scene
                        .character_rig
                        .as_ref()
                        .and_then(|r| r.bindings.iter().find(|b| b.node_id == *id))
                        .map(|b| b.bone_id.0);
                    let count = scene.voxel_volumes.get(id).map_or(0, |v| v.voxel_count());
                    json!({
                        "node_id": id.0,
                        "name": n.name,
                        "bone_id": bound,
                        "voxel_count": count
                    })
                })
                .collect();
            Ok(json!({
                "ok": true,
                "source_node_id": node_id.0,
                "hide_source": hide_source,
                "created_parts": created
            }))
        }
        "voxel_flipbook_add_frame" => {
            let node_id = find_voxel_node(args, scene)?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let duplicate_current =
                super::helpers::parse_opt_bool_default(args, "duplicate_current", false)?;
            history.execute(
                scene,
                Command::AddVoxelFlipbookFrame {
                    node_id,
                    name,
                    duplicate_current,
                },
            )?;
            let (frame_count, active_frame) = scene
                .voxel_flipbooks
                .get(&node_id)
                .map_or((1, 0), |fb| (fb.frames.len(), fb.active_frame));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame_count": frame_count,
                "active_frame": active_frame
            }))
        }
        "voxel_flipbook_set_frame" => {
            let node_id = find_voxel_node(args, scene)?;
            let frame_index = args
                .get("frame_index")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing integer 'frame_index'".into()))?
                as usize;
            history.execute(
                scene,
                Command::SetVoxelFlipbookFrame {
                    node_id,
                    frame_index,
                },
            )?;
            let voxel_count = scene
                .voxel_volumes
                .get(&node_id)
                .map_or(0, |v| v.voxel_count());
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "active_frame": frame_index,
                "voxel_count": voxel_count
            }))
        }
        "voxel_flipbook_set_fps" => {
            let node_id = find_voxel_node(args, scene)?;
            let fps = args
                .get("fps")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .ok_or_else(|| AiError::InvalidArguments("missing numeric 'fps'".into()))?;
            let looping = super::helpers::parse_opt_bool_default(args, "looping", true)?;
            history.execute(
                scene,
                Command::SetVoxelFlipbookFps {
                    node_id,
                    fps,
                    looping,
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "fps": fps,
                "looping": looping
            }))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

fn parse_voxel_axis(args: &Value, required: bool) -> Result<tessel_core::VoxelAxis, AiError> {
    match args.get("axis").filter(|v| !v.is_null()) {
        None if !required => Ok(tessel_core::VoxelAxis::Y),
        None => Err(AiError::InvalidArguments(
            "missing 'axis'; expected 'x', 'y', or 'z'".into(),
        )),
        Some(v) => {
            let s = v.as_str().ok_or_else(|| {
                AiError::InvalidArguments("'axis' must be a string ('x'|'y'|'z')".into())
            })?;
            tessel_core::VoxelAxis::parse(s).ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "unsupported axis '{s}'; expected 'x', 'y', or 'z'"
                ))
            })
        }
    }
}

fn parse_voxel_limit(args: &Value, default_limit: usize) -> Result<usize, AiError> {
    match args.get("limit").filter(|v| !v.is_null()) {
        None => Ok(default_limit),
        Some(v) => {
            let n = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments("'limit' must be a positive integer".into())
            })?;
            if n == 0 || n > MAX_BATCH_VOXELS as u64 {
                return Err(AiError::InvalidArguments(format!(
                    "'limit' must be in 1..={MAX_BATCH_VOXELS}"
                )));
            }
            Ok(n as usize)
        }
    }
}

fn parse_opt_i32_pair(args: &Value, key: &str) -> Result<Option<(i32, i32)>, AiError> {
    let Some(val) = args.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let arr = val
        .as_array()
        .ok_or_else(|| AiError::InvalidArguments(format!("'{key}' must be [min, max]")))?;
    if arr.len() != 2 {
        return Err(AiError::InvalidArguments(format!(
            "'{key}' must have exactly 2 integers"
        )));
    }
    let a_raw = arr[0]
        .as_i64()
        .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[0]' must be an integer")))?;
    let b_raw = arr[1]
        .as_i64()
        .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[1]' must be an integer")))?;
    let a = i32::try_from(a_raw).map_err(|_| AiError::OutOfBounds)?;
    let b = i32::try_from(b_raw).map_err(|_| AiError::OutOfBounds)?;
    Ok(Some((a, b)))
}

fn expand_and_validate_voxel_edits(
    base_edits: Vec<tessel_core::VoxelEdit>,
    sym: tessel_core::Symmetry3D,
) -> Result<Vec<tessel_core::VoxelEdit>, AiError> {
    if sym.x || sym.y || sym.z {
        let mut expanded = Vec::with_capacity(base_edits.len());
        let mut seen = std::collections::BTreeSet::new();
        for e in base_edits {
            for mc in voxel_ops::expand_symmetry_3d(e.coord, sym) {
                check_coord(mc)?;
                if seen.insert(mc) {
                    if expanded.len() >= MAX_BATCH_VOXELS {
                        return Err(AiError::BatchLimitExceeded);
                    }
                    expanded.push(tessel_core::VoxelEdit {
                        coord: mc,
                        color: e.color,
                    });
                }
            }
        }
        Ok(expanded)
    } else {
        if base_edits.len() > MAX_BATCH_VOXELS {
            return Err(AiError::BatchLimitExceeded);
        }
        for e in &base_edits {
            check_coord(e.coord)?;
        }
        Ok(base_edits)
    }
}
