#![allow(unused_imports, unused_variables)]

use std::path::Path;

use serde_json::{json, Value};
use tessel_core::{
    AppMode, Command, HistoryStack, NodeId, PaletteEntry, PaletteIndex, Rgba8, SceneState,
};

use super::SceneTranslateCtx;
use crate::error::AiError;
use crate::tools::ToolMode;
use crate::translator::helpers::*;
use crate::translator::{
    palette_summary_json, scene_summary_json_with_options, SceneInspectOptions,
};

pub(super) fn execute(
    name: &str,
    args: &Value,
    ctx: &mut SceneTranslateCtx<'_>,
) -> Result<Value, AiError> {
    let SceneTranslateCtx {
        scene,
        history,
        allowed_export_dir,
        tool_modes,
        active_workspace,
        target_group,
        ..
    } = ctx;
    let scene = &mut **scene;
    let history = &mut **history;
    let allowed_export_dir: &Path = allowed_export_dir;
    let tool_modes: &[ToolMode] = tool_modes;
    let active_workspace = *active_workspace;
    let target_group = *target_group;
    match name {
        "scene_scatter" => {
            let node_id = match args.get("node_id") {
                None | Some(Value::Null) => scene
                    .active_lowpoly_node()
                    .or(scene.selected_node)
                    .ok_or_else(|| AiError::InvalidArguments("no source node found".into()))?,
                Some(v) => NodeId(v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'node_id' must be a non-negative integer".into())
                })?),
            };
            let source_node = scene
                .nodes
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments(format!("node {} not found", node_id.0)))?
                .clone();

            let count = args
                .get("count")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing integer 'count'".into()))?
                as usize;
            if !(1..=tessel_core::MAX_SCATTER_COUNT).contains(&count) {
                return Err(AiError::InvalidArguments(format!(
                    "'count' must be in 1..={}",
                    tessel_core::MAX_SCATTER_COUNT
                )));
            }

            let has_curve = args.get("curve_points").is_some_and(|v| !v.is_null());
            let has_area = args.get("area_min").is_some_and(|v| !v.is_null())
                || args.get("area_max").is_some_and(|v| !v.is_null());
            let has_radius = args.get("radius").is_some_and(|v| !v.is_null());
            if usize::from(has_curve) + usize::from(has_area) + usize::from(has_radius) > 1 {
                return Err(AiError::InvalidArguments(
                    "specify only one scatter region: 'radius', 'area_min'+'area_max', or 'curve_points'"
                        .into(),
                ));
            }

            let region = if has_curve {
                let arr = args
                    .get("curve_points")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'curve_points' must be an array of [x, y, z]".into(),
                        )
                    })?;
                if arr.len() < 2 || arr.len() > 256 {
                    return Err(AiError::InvalidArguments(
                        "'curve_points' must contain 2..=256 points".into(),
                    ));
                }
                let mut points = Vec::with_capacity(arr.len());
                for (i, item) in arr.iter().enumerate() {
                    let pt = item.as_array().ok_or_else(|| {
                        AiError::InvalidArguments(format!("'curve_points[{i}]' must be [x, y, z]"))
                    })?;
                    if pt.len() != 3 {
                        return Err(AiError::InvalidArguments(format!(
                            "'curve_points[{i}]' must have 3 numbers"
                        )));
                    }
                    let x = pt[0].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'curve_points[{i}][0]' must be a number"
                        ))
                    })? as f32;
                    let y = pt[1].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'curve_points[{i}][1]' must be a number"
                        ))
                    })? as f32;
                    let z = pt[2].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'curve_points[{i}][2]' must be a number"
                        ))
                    })? as f32;
                    let v = glam::Vec3::new(x, y, z);
                    if !v.is_finite() {
                        return Err(AiError::InvalidArguments(format!(
                            "'curve_points[{i}]' must be finite"
                        )));
                    }
                    points.push(v);
                }
                let width = parse_opt_f32_finite(args, "curve_width", 0.0)?;
                if width < 0.0 {
                    return Err(AiError::InvalidArguments(
                        "'curve_width' must be >= 0.0".into(),
                    ));
                }
                tessel_core::ScatterRegion::Curve { points, width }
            } else if has_area {
                let min = parse_opt_vec3(args, "area_min")?.ok_or_else(|| {
                    AiError::InvalidArguments(
                        "both 'area_min' and 'area_max' are required for box area scatter".into(),
                    )
                })?;
                let max = parse_opt_vec3(args, "area_max")?.ok_or_else(|| {
                    AiError::InvalidArguments(
                        "both 'area_min' and 'area_max' are required for box area scatter".into(),
                    )
                })?;
                if min.x > max.x || min.y > max.y || min.z > max.z {
                    return Err(AiError::InvalidArguments(
                        "'area_min' components must be <= 'area_max'".into(),
                    ));
                }
                tessel_core::ScatterRegion::BoxArea { min, max }
            } else {
                let radius = args.get("radius").and_then(Value::as_f64).ok_or_else(|| {
                    AiError::InvalidArguments(
                        "missing 'radius' (or provide 'area_min'+'area_max' or 'curve_points')"
                            .into(),
                    )
                })? as f32;
                if !radius.is_finite() || radius <= 1e-5 {
                    return Err(AiError::InvalidArguments(
                        "'radius' must be finite and > 0".into(),
                    ));
                }
                let center = parse_opt_vec3(args, "center")?.unwrap_or(glam::Vec3::ZERO);
                tessel_core::ScatterRegion::Disc { center, radius }
            };

            let min_spacing = parse_opt_f32_finite(args, "min_spacing", 0.0)?;
            if min_spacing < 0.0 {
                return Err(AiError::InvalidArguments(
                    "'min_spacing' must be >= 0.0".into(),
                ));
            }
            let random_rotation = parse_opt_bool_default(args, "random_rotation", true)?;
            let rotation_jitter_deg =
                parse_opt_vec3(args, "rotation_jitter_deg")?.unwrap_or(glam::Vec3::ZERO);
            if rotation_jitter_deg.x < 0.0
                || rotation_jitter_deg.y < 0.0
                || rotation_jitter_deg.z < 0.0
            {
                return Err(AiError::InvalidArguments(
                    "'rotation_jitter_deg' components must be >= 0.0".into(),
                ));
            }
            let scale_jitter = parse_opt_f32_finite(args, "scale_jitter", 0.0)?;
            if !(0.0..=0.95).contains(&scale_jitter) {
                return Err(AiError::InvalidArguments(
                    "'scale_jitter' must be in 0.0..=0.95".into(),
                ));
            }
            let seed = match args.get("seed") {
                None | Some(Value::Null) => 42u64,
                Some(v) => v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'seed' must be a non-negative integer".into())
                })?,
            };
            let snap_to_surface = parse_opt_bool_default(args, "snap_to_surface", false)?;
            let surface_node_id = match args.get("surface_node_id") {
                None | Some(Value::Null) => None,
                Some(v) => Some(NodeId(v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'surface_node_id' must be an integer".into())
                })?)),
            };
            let align_to_normal = parse_opt_bool_default(args, "align_to_normal", false)?;

            let default_mode = if scene.lowpoly_meshes.contains_key(&node_id) {
                "instances"
            } else {
                "nodes"
            };
            let mode = args
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or(default_mode);
            if !matches!(mode, "instances" | "nodes") {
                return Err(AiError::InvalidArguments(format!(
                    "unsupported 'mode' '{mode}'; expected 'instances' or 'nodes'"
                )));
            }
            if mode == "instances" && !scene.lowpoly_meshes.contains_key(&node_id) {
                return Err(AiError::InvalidArguments(
                    "'instances' mode requires a PolyMesh source node; use mode='nodes' for other node kinds"
                        .into(),
                ));
            }

            let color_tint_jitter =
                read_opt_bounded_f32(args, "color_tint_jitter", 0.0, 1.0)?.unwrap_or(0.0);
            let params = tessel_core::ScatterParams {
                region,
                count,
                min_spacing,
                random_rotation,
                rotation_jitter_deg,
                scale_jitter,
                seed,
                snap_to_surface,
                surface_node_id,
                align_to_normal,
                color_tint_jitter,
            };
            let scatter = tessel_core::generate_scatter_transforms(scene, node_id, &params)?;
            if scatter.transforms.is_empty() {
                return Err(AiError::InvalidArguments(
                    "scatter placed 0 copies (check min_spacing, region size, or snap_to_surface)"
                        .into(),
                ));
            }

            // Convert world-space scatter transforms to the source node's parent space.
            let parent_inv = match source_node.parent {
                Some(pid) => {
                    let wt = scene.cached_world_matrices();
                    if let Some(pmat) = wt.get(pid).filter(|m| m.determinant().abs() > 1e-8) {
                        pmat.inverse()
                    } else {
                        glam::Mat4::IDENTITY
                    }
                }
                None => glam::Mat4::IDENTITY,
            };
            let local_transforms: Vec<tessel_core::Transform> = scatter
                .transforms
                .iter()
                .map(|tr| {
                    if source_node.parent.is_none() {
                        *tr
                    } else {
                        let wmat = glam::Mat4::from_scale_rotation_translation(
                            tr.scale,
                            tessel_core::safe_quat_normalize(tr.rotation),
                            tr.translation,
                        );
                        let (scale, rot, translation) =
                            tessel_core::safe_decompose_trs(parent_inv * wmat);
                        tessel_core::Transform {
                            translation,
                            rotation: tessel_core::safe_quat_normalize(rot),
                            scale,
                        }
                    }
                })
                .collect();

            let placed_count = local_transforms.len();
            if mode == "instances" {
                let keep_template_transform =
                    parse_opt_bool_default(args, "keep_template_transform", true)?;
                let (base_tr, inst_transforms, inst_tints, mutate_source) =
                    if keep_template_transform {
                        (
                            source_node.transform,
                            &local_transforms[..],
                            &scatter.color_tints[..],
                            false,
                        )
                    } else {
                        (
                            local_transforms[0],
                            &local_transforms[1..],
                            scatter.color_tints.get(1..).unwrap_or(&[]),
                            true,
                        )
                    };
                let base_mat = glam::Mat4::from_scale_rotation_translation(
                    base_tr.scale,
                    tessel_core::safe_quat_normalize(base_tr.rotation),
                    base_tr.translation,
                );
                let rel_instances =
                    tessel_core::compute_relative_instance_transforms(base_mat, inst_transforms)?;
                let extra = rel_instances.len();
                let mut tx_cmds = Vec::with_capacity(3);
                if mutate_source {
                    tx_cmds.push(Command::SetNodeTransform {
                        node_id,
                        transform: base_tr,
                    });
                }
                tx_cmds.push(Command::SetMeshInstances {
                    node_id,
                    transforms: rel_instances,
                });
                if color_tint_jitter > 1e-4 && !inst_tints.is_empty() {
                    tx_cmds.push(Command::SetMeshInstanceTints {
                        node_id,
                        tints: inst_tints.to_vec(),
                    });
                }
                history.execute(scene, Command::Transaction(tx_cmds))?;
                Ok(json!({
                    "ok": true,
                    "node_id": node_id.0,
                    "mode": "instances",
                    "keep_template_transform": keep_template_transform,
                    "requested_count": scatter.requested_count,
                    "placed_count": placed_count,
                    "extra_instances": extra,
                    "attempts": scatter.attempts,
                    "seed": seed
                }))
            } else {
                let prefix = args
                    .get("name_prefix")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&source_node.name);
                let start_id = scene.next_node_id();
                let mut cmds = Vec::with_capacity(placed_count * 2);
                let mut created_ids = Vec::with_capacity(placed_count);
                for (i, tr) in local_transforms.into_iter().enumerate() {
                    let predicted = NodeId(start_id + i as u64);
                    cmds.push(Command::DuplicateNode {
                        node_id,
                        name: Some(format!("{prefix}_{}", i + 1)),
                    });
                    cmds.push(Command::SetNodeTransform {
                        node_id: predicted,
                        transform: tr,
                    });
                    created_ids.push(predicted.0);
                }
                history.execute(scene, Command::Transaction(cmds))?;
                Ok(json!({
                    "ok": true,
                    "source_node_id": node_id.0,
                    "mode": "nodes",
                    "requested_count": scatter.requested_count,
                    "placed_count": placed_count,
                    "created_node_ids": created_ids,
                    "attempts": scatter.attempts,
                    "seed": seed
                }))
            }
        }
        "scene_add_reference_plane" => execute_scene_add_reference_plane(
            args,
            scene,
            history,
            allowed_export_dir,
            active_workspace,
        ),
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

pub(super) fn execute_scene_add_reference_plane(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
) -> Result<Value, AiError> {
    let raw_name = parse_opt_str(args, "name")?
        .ok_or_else(|| AiError::InvalidArguments("missing string 'name'".into()))?;
    let name = raw_name.trim().to_string();
    if name.is_empty() {
        return Err(AiError::InvalidArguments("'name' cannot be empty".into()));
    }

    let raw_path = parse_opt_str(args, "path")?
        .ok_or_else(|| AiError::InvalidArguments("missing string 'path'".into()))?;
    if raw_path.trim().is_empty() {
        return Err(AiError::InvalidArguments("'path' cannot be empty".into()));
    }

    let is_ws = active_workspace.is_some();
    let resolved = tessel_io::resolve_sandbox_file_path(allowed_export_dir, raw_path, is_ws)?;
    let ext = resolved
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "tga" | "tif" | "tiff" | "exr"
    ) {
        return Err(AiError::InvalidArguments(
            "'path' must have a supported image extension (.png, .jpg, .jpeg, .webp, .tga, .tif, .tiff, .exr)".into(),
        ));
    }

    let meta = std::fs::symlink_metadata(&resolved).map_err(|_| {
        AiError::InvalidArguments(format!("reference image file not found: '{raw_path}'"))
    })?;
    if meta.file_type().is_symlink() {
        return Err(if is_ws {
            tessel_io::IoError::WorkspaceAccessDenied(
                "reference image path must not be a symlink".into(),
            )
            .into()
        } else {
            tessel_io::IoError::ExportPathDenied(
                "reference image path must not be a symlink".into(),
            )
            .into()
        });
    }
    if !meta.file_type().is_file() {
        return Err(AiError::InvalidArguments(
            "reference image 'path' must be a regular file".into(),
        ));
    }

    let canon_root = std::fs::canonicalize(allowed_export_dir).map_err(|_| {
        if is_ws {
            AiError::Io(tessel_io::IoError::WorkspaceAccessDenied(
                "workspace root directory cannot be canonicalized".into(),
            ))
        } else {
            AiError::Io(tessel_io::IoError::ExportPathDenied(
                "export root directory cannot be canonicalized".into(),
            ))
        }
    })?;
    let canon_file = std::fs::canonicalize(&resolved).map_err(|_| {
        AiError::InvalidArguments(format!(
            "reference image file cannot be canonicalized: '{raw_path}'"
        ))
    })?;
    if !canon_file.starts_with(&canon_root) {
        return Err(if is_ws {
            tessel_io::IoError::WorkspaceAccessDenied(
                "reference image path escapes workspace directory".into(),
            )
            .into()
        } else {
            tessel_io::IoError::ExportPathDenied(
                "reference image path escapes export directory".into(),
            )
            .into()
        });
    }

    let position = parse_opt_vec3(args, "position")?.map_or([0.0, 0.0, 0.0], |v| v.to_array());

    let size_arr = args.get("size").and_then(Value::as_array).ok_or_else(|| {
        AiError::InvalidArguments("missing array 'size' ([width, height])".into())
    })?;
    if size_arr.len() != 2 {
        return Err(AiError::InvalidArguments(
            "'size' must have exactly 2 positive finite numbers [width, height]".into(),
        ));
    }
    let mut size = [0.0f32; 2];
    for (i, item) in size_arr.iter().enumerate() {
        let v = item
            .as_f64()
            .ok_or_else(|| AiError::InvalidArguments(format!("'size[{i}]' must be a number")))?
            as f32;
        if !v.is_finite() || v <= 0.0 {
            return Err(AiError::InvalidArguments(format!(
                "'size[{i}]' must be finite and > 0.0"
            )));
        }
        size[i] = v;
    }

    let opacity = read_opt_bounded_f32(args, "opacity", 0.0, 1.0)?.unwrap_or(0.5);

    let rel_path = canon_file.strip_prefix(&canon_root).map_err(|_| {
        AiError::InvalidArguments("reference image path escapes sandbox root".into())
    })?;
    let mut rel_parts = Vec::new();
    for comp in rel_path.components() {
        match comp {
            std::path::Component::Normal(seg) => {
                rel_parts.push(seg.to_string_lossy().into_owned());
            }
            _ => {
                return Err(AiError::InvalidArguments(
                    "reference image path must be a normalized relative path".into(),
                ));
            }
        }
    }
    if rel_parts.is_empty() {
        return Err(AiError::InvalidArguments(
            "reference image path must point to a file".into(),
        ));
    }
    let normalized_rel = rel_parts.join("/");

    let plane = tessel_core::ReferenceImagePlane {
        name: name.clone(),
        path: normalized_rel.clone(),
        position,
        size,
        opacity,
    };
    history.execute(scene, Command::AddReferenceImagePlane { plane })?;

    Ok(json!({
        "ok": true,
        "index": scene.reference_planes.len().saturating_sub(1),
        "reference_plane_count": scene.reference_planes.len(),
        "name": name,
        "path": normalized_rel,
        "position": position,
        "size": size,
        "opacity": opacity
    }))
}

pub(crate) fn read_opt_bounded_f32(
    args: &Value,
    key: &str,
    min: f32,
    max: f32,
) -> Result<Option<f32>, AiError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let n = v.as_f64().ok_or_else(|| {
                AiError::InvalidArguments(format!("'{key}' must be a finite number"))
            })? as f32;
            if !n.is_finite() || !(min..=max).contains(&n) {
                return Err(AiError::InvalidArguments(format!(
                    "'{key}' must be a finite number in {min}..={max}"
                )));
            }
            Ok(Some(n))
        }
    }
}

pub(crate) fn read_opt_rgb(
    args: &Value,
    key: &str,
    min: f32,
    max: f32,
) -> Result<Option<[f32; 3]>, AiError> {
    let Some(val) = args.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let arr = val.as_array().ok_or_else(|| {
        AiError::InvalidArguments(format!("'{key}' must be [r, g, b] in {min}..={max}"))
    })?;
    if arr.len() != 3 {
        return Err(AiError::InvalidArguments(format!(
            "'{key}' must have 3 numbers [r, g, b]"
        )));
    }
    let mut col = [0.0f32; 3];
    for (i, item) in arr.iter().enumerate() {
        let c = item.as_f64().ok_or_else(|| {
            AiError::InvalidArguments(format!("'{key}' entries must be finite numbers"))
        })? as f32;
        if !c.is_finite() || !(min..=max).contains(&c) {
            return Err(AiError::InvalidArguments(format!(
                "'{key}' entries must be in {min}..={max}"
            )));
        }
        col[i] = c;
    }
    Ok(Some(col))
}
