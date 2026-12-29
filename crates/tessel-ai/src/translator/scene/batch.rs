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
    mut viewport_render: Option<&mut crate::translator::ViewportRenderFn<'_>>,
) -> Result<Value, AiError> {
    let SceneTranslateCtx {
        scene,
        history,
        allowed_export_dir,
        tool_modes,
        active_workspace,
        target_group,
        walkthrough_sessions,
        session_mode,
    } = ctx;
    let scene = &mut **scene;
    let history = &mut **history;
    let allowed_export_dir: &Path = allowed_export_dir;
    let tool_modes: &[ToolMode] = tool_modes;
    let active_workspace = *active_workspace;
    let target_group = *target_group;
    let walkthrough_sessions = *walkthrough_sessions;
    let session_mode = *session_mode;
    match name {
        "scene_batch" => {
            const MAX_BATCH_CALLS: usize = 512;
            let calls = args
                .get("calls")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'calls' array".into()))?;
            if calls.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'calls' must contain at least 1 tool call".into(),
                ));
            }
            if calls.len() > MAX_BATCH_CALLS {
                return Err(AiError::BatchLimitExceeded);
            }
            let continue_on_error = parse_opt_bool(args, "continue_on_error")?;
            let compact = parse_opt_bool(args, "compact")?;
            let dry_run = parse_opt_bool(args, "dry_run")?;
            let include_overlapping_bounds = parse_opt_bool(args, "include_overlapping_bounds")?;

            let initial_node_ids: std::collections::BTreeSet<NodeId> =
                scene.nodes.keys().copied().collect();
            let nodes_before = scene.nodes.len();
            let triangles_before = total_scene_triangles(scene);

            // Zero-clone Delta-Journal rollback (`B1`) for normal atomic batches; falls back to
            // snapshot only if the batch contains wholesale scene replacement calls (`project_new`/`project_open`).
            // `dry_run` executes on an isolated scene clone with a fresh empty history (never cloning 256 undo deltas).
            let mut dry_scene_buf = dry_run.then(|| scene.clone());
            let mut dry_history_buf = dry_run.then(HistoryStack::new);
            let replaces_whole_scene = calls
                .iter()
                .any(crate::translator::tessel_change::target_replaces_whole_scene);
            let atomic_mode = !dry_run && !continue_on_error;
            let using_delta_journal = atomic_mode && !replaces_whole_scene;
            let rollback_snapshot =
                (atomic_mode && replaces_whole_scene).then(|| (scene.clone(), history.clone()));

            let (work_scene, work_history): (&mut SceneState, &mut HistoryStack) =
                match (dry_scene_buf.as_mut(), dry_history_buf.as_mut()) {
                    (Some(s), Some(h)) => (s, h),
                    _ => (scene, history),
                };

            if using_delta_journal {
                work_history.begin_rollback_batch(work_scene)?;
            } else {
                work_history.begin_diff_batch(work_scene);
            }
            let mut results = Vec::with_capacity(calls.len());
            let mut errors: Vec<Value> = Vec::new();
            let mut succeeded = 0usize;
            let mut disk_side_effects: Vec<String> = Vec::new();
            let mut pending_history_turns: Vec<(u64, u64, Option<tessel_core::GroupPath>)> =
                Vec::new();

            let abort_or_record = |idx: usize,
                                   sub_name: &str,
                                   err_msg: String,
                                   disk_side_effects: &[String],
                                   results: &mut Vec<Value>,
                                   errors: &mut Vec<Value>|
             -> Result<(), AiError> {
                if continue_on_error {
                    errors.push(json!({
                        "index": idx,
                        "name": sub_name,
                        "error": err_msg
                    }));
                    results.push(json!({
                        "ok": false,
                        "error": err_msg
                    }));
                    Ok(())
                } else {
                    let note = if disk_side_effects.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "; note: in-memory scene was rolled back, but prior disk-write calls already committed files: [{}]",
                            disk_side_effects.join(", ")
                        )
                    };
                    Err(AiError::InvalidArguments(format!(
                        "batch aborted at calls[{idx}] ({sub_name}): {err_msg}{note}"
                    )))
                }
            };

            let mut batch_err: Option<AiError> = None;
            for (idx, item) in calls.iter().enumerate() {
                let (sub_name_owned, raw_args) = match extract_batch_call_spec(item, idx, "calls") {
                    Ok(pair) => pair,
                    Err(spec_err) => {
                        if let Err(e) = abort_or_record(
                            idx,
                            "<missing>",
                            spec_err.to_string(),
                            &disk_side_effects,
                            &mut results,
                            &mut errors,
                        ) {
                            batch_err = Some(e);
                            break;
                        }
                        continue;
                    }
                };
                let sub_name = sub_name_owned.as_str();
                if matches!(sub_name, "scene_batch" | "tessel_change") {
                    if let Err(e) = abort_or_record(
                        idx,
                        sub_name,
                        format!("nested '{sub_name}' is not allowed"),
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        batch_err = Some(e);
                        break;
                    }
                    continue;
                }
                if sub_name == "workspace_load_to_gui" {
                    if let Err(e) = abort_or_record(
                        idx,
                        sub_name,
                        "workspace_load_to_gui cannot be invoked inside scene_batch; call it directly".into(),
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        batch_err = Some(e);
                        break;
                    }
                    continue;
                }
                if let Err(mode_err) = crate::mcp::check_tool_mode_allowed(sub_name, tool_modes) {
                    if let Err(e) = abort_or_record(
                        idx,
                        sub_name,
                        mode_err.to_string(),
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        batch_err = Some(e);
                        break;
                    }
                    continue;
                }
                let sub_args = match resolve_batch_refs(&raw_args, &results) {
                    Ok(v) => v,
                    Err(err) => {
                        if let Err(e) = abort_or_record(
                            idx,
                            sub_name,
                            err.to_string(),
                            &disk_side_effects,
                            &mut results,
                            &mut errors,
                        ) {
                            batch_err = Some(e);
                            break;
                        }
                        continue;
                    }
                };
                let sub_grouped_ctx: Option<(&'static str, String)> =
                    crate::translator::dispatch::grouped_tool_static_name(sub_name).and_then(|g| {
                        crate::translator::dispatch::extract_grouped_action(&sub_args)
                            .map(|a| (g, a))
                    });
                let (sub_name, sub_args) =
                    match crate::translator::dispatch::resolve_grouped_tool_call(
                        sub_name, &sub_args,
                    ) {
                        Ok(Some((legacy_name, legacy_args))) => (legacy_name, legacy_args),
                        Ok(None) => {
                            let norm = crate::translator::dispatch::normalize_legacy_tool_args(
                                sub_name, &sub_args,
                            )
                            .unwrap_or(sub_args);
                            (sub_name, norm)
                        }
                        Err(err) => {
                            if let Err(e) = abort_or_record(
                                idx,
                                sub_name,
                                err.to_string(),
                                &disk_side_effects,
                                &mut results,
                                &mut errors,
                            ) {
                                batch_err = Some(e);
                                break;
                            }
                            continue;
                        }
                    };
                if matches!(sub_name, "scene_batch" | "tessel_change") {
                    if let Err(e) = abort_or_record(
                        idx,
                        sub_name,
                        format!("nested '{sub_name}' is not allowed"),
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        batch_err = Some(e);
                        break;
                    }
                    continue;
                }
                if sub_name == "workspace_load_to_gui" {
                    if let Err(e) = abort_or_record(
                        idx,
                        sub_name,
                        "workspace_load_to_gui cannot be invoked inside scene_batch; call it directly".into(),
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        batch_err = Some(e);
                        break;
                    }
                    continue;
                }
                if let Some(sub_ws_val) = sub_args.get("workspace_id").filter(|v| !v.is_null()) {
                    let sub_ws_err: Option<AiError> = match sub_ws_val.as_str() {
                        Some(sub_ws) => {
                            let trimmed = sub_ws.trim();
                            if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
                                Some(AiError::InvalidArguments(
                                    "'workspace_id' must be a non-empty string without control characters".into(),
                                ))
                            } else {
                                let matches = match active_workspace {
                                    Some(ws) => crate::mcp::workspace::constant_time_eq(
                                        trimmed.as_bytes(),
                                        ws.id.as_bytes(),
                                    ),
                                    None => false,
                                };
                                (!matches).then_some(AiError::WorkspaceMismatch)
                            }
                        }
                        None => Some(AiError::InvalidArguments(
                            "'workspace_id' must be a string".into(),
                        )),
                    };
                    if let Some(ws_err) = sub_ws_err {
                        if continue_on_error {
                            let _ = abort_or_record(
                                idx,
                                sub_name,
                                ws_err.to_string(),
                                &disk_side_effects,
                                &mut results,
                                &mut errors,
                            );
                        } else {
                            batch_err = Some(ws_err);
                            break;
                        }
                        continue;
                    }
                }
                if dry_run && is_disk_write_tool(sub_name) {
                    // Validate workspace auth & sandbox paths even during dry_run so security denials are never bypassed (SEC-10).
                    let dry_check = crate::translator::guards::validate_dry_run_disk_write(
                        sub_name,
                        &sub_args,
                        allowed_export_dir,
                        active_workspace,
                    );
                    if let Err(err) = dry_check {
                        if continue_on_error {
                            let _ = abort_or_record(
                                idx,
                                sub_name,
                                err.to_string(),
                                &disk_side_effects,
                                &mut results,
                                &mut errors,
                            );
                        } else {
                            batch_err = Some(err);
                            break;
                        }
                        continue;
                    }
                    results.push(json!({
                        "ok": true,
                        "dry_run_skipped": true,
                        "tool": sub_name
                    }));
                    succeeded += 1;
                    continue;
                }
                let seq_before = work_history.execute_seq();
                let explicit_group = item
                    .get("group_path")
                    .and_then(Value::as_str)
                    .or_else(|| sub_args.get("group_path").and_then(Value::as_str))
                    .and_then(|s| tessel_core::GroupPath::new(s.trim()).ok());
                let target_node_hint =
                    resolve_optional_single_node_id(&sub_args, "node_id", "node_name", work_scene)
                        .ok()
                        .flatten();
                match crate::translator::execute_tool_call_with_runtime(
                    sub_name,
                    &sub_args,
                    work_scene,
                    work_history,
                    allowed_export_dir,
                    tool_modes,
                    active_workspace,
                    explicit_group.as_ref(),
                    crate::translator::TranslatorRuntime {
                        walkthrough_sessions,
                        grouped_call_ctx: sub_grouped_ctx.as_ref().map(|(g, a)| (*g, a.as_str())),
                        viewport_render: viewport_render.as_deref_mut(),
                        session_mode,
                        ..Default::default()
                    },
                ) {
                    Ok(val) => {
                        if !dry_run {
                            work_history.coalesce_undo_since_seq(seq_before);
                            let seq_after = work_history.execute_seq();
                            if seq_after > seq_before {
                                let inferred_group = explicit_group.or_else(|| {
                                    let nid = val
                                        .get("node_id")
                                        .and_then(Value::as_u64)
                                        .map(NodeId)
                                        .or(target_node_hint)?;
                                    work_scene.group_path_for_node(nid).cloned()
                                });
                                pending_history_turns.push((seq_before, seq_after, inferred_group));
                            }
                        }
                        if !dry_run && is_disk_write_tool(sub_name) {
                            if sub_name == "mesh_bake_maps" {
                                if let Some(files) = val.get("files").and_then(Value::as_object) {
                                    for p in files.values().filter_map(Value::as_str) {
                                        disk_side_effects.push(format!("{sub_name}({p})"));
                                    }
                                }
                            } else {
                                let target = val
                                    .get("path")
                                    .or_else(|| val.get("output_path"))
                                    .and_then(Value::as_str)
                                    .unwrap_or(sub_name);
                                disk_side_effects.push(format!("{sub_name}({target})"));
                            }
                        }
                        results.push(val);
                        succeeded += 1;
                    }
                    Err(err) => {
                        let preserve_variant = matches!(
                            err,
                            AiError::WorkspaceRequired
                                | AiError::WorkspaceNotFound
                                | AiError::WorkspaceMismatch
                                | AiError::Core(tessel_core::CoreError::ViewRendererReadOnly)
                                | AiError::Core(tessel_core::CoreError::LockedNodeOrGroup(_))
                                | AiError::Core(tessel_core::CoreError::GroupTypeMismatch { .. })
                                | AiError::Core(tessel_core::CoreError::InvalidGroupTypeFile(_))
                                | AiError::Core(tessel_core::CoreError::InvalidGroupPath(_))
                                | AiError::Core(tessel_core::CoreError::RenderRefNotFound(_))
                                | AiError::Core(tessel_core::CoreError::StudioHierarchyViolation(
                                    _
                                ),)
                                | AiError::Core(tessel_core::CoreError::HierarchyCycle { .. })
                                | AiError::Io(tessel_io::IoError::WorkspaceAccessDenied(_))
                                | AiError::Io(tessel_io::IoError::ExportPathDenied(_))
                                | AiError::Io(tessel_io::IoError::UnsupportedNestedStudioImport(_))
                                | AiError::Io(
                                    tessel_io::IoError::LegacyFormatRequiresConverter { .. }
                                )
                        );
                        if !continue_on_error && preserve_variant {
                            batch_err = Some(err);
                            break;
                        }
                        if let Err(e) = abort_or_record(
                            idx,
                            sub_name,
                            err.to_string(),
                            &disk_side_effects,
                            &mut results,
                            &mut errors,
                        ) {
                            batch_err = Some(e);
                            break;
                        }
                    }
                }
            }

            if batch_err.is_none() && !dry_run {
                if let Err(inv_err) =
                    crate::translator::guards::post_validate_studio_invariants(work_scene)
                {
                    batch_err = Some(inv_err);
                }
            }
            if let Some(err) = batch_err {
                if using_delta_journal {
                    let _ = work_history.rollback_batch(work_scene);
                } else {
                    work_history.end_diff_batch(work_scene);
                    if let Some((prev_scene, prev_history)) = rollback_snapshot {
                        *scene = prev_scene;
                        *history = prev_history;
                    }
                }
                return Err(err);
            }
            if using_delta_journal {
                work_history.commit_rollback_batch(work_scene)?;
            } else {
                work_history.end_diff_batch(work_scene);
            }
            if !dry_run && !pending_history_turns.is_empty() {
                let ts_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                for (start_seq, end_seq, gp) in pending_history_turns {
                    work_history
                        .record_undo_since_seq_to_tessel_change(start_seq, end_seq, gp, ts_ms);
                }
            }

            let created_node_ids: Vec<u64> = work_scene
                .nodes
                .keys()
                .filter(|id| !initial_node_ids.contains(id))
                .map(|id| id.0)
                .collect();
            let nodes_after = work_scene.nodes.len();
            let triangles_after = total_scene_triangles(work_scene);
            let (warnings, overlapping_bounds) = collect_scene_batch_warnings(work_scene);

            let ok = errors.is_empty();
            let partial = !errors.is_empty() && succeeded > 0;
            let mut response = json!({
                "ok": ok,
                "count": results.len(),
                "warnings": warnings
            });
            if include_overlapping_bounds {
                response["overlapping_bounds"] = json!(overlapping_bounds);
            }
            if compact {
                response["succeeded"] = json!(succeeded);
                response["failed"] = json!(errors.len());
                response["created_node_ids"] = json!(created_node_ids);
            } else {
                response["results"] = json!(results);
            }
            if continue_on_error {
                response["succeeded"] = json!(succeeded);
                response["failed"] = json!(errors.len());
                response["partial"] = json!(partial);
                response["errors"] = json!(errors);
            }
            if dry_run {
                response["dry_run"] = json!(true);
                response["nodes_before"] = json!(nodes_before);
                response["nodes_after"] = json!(nodes_after);
                response["triangles_before"] = json!(triangles_before);
                response["triangles_after"] = json!(triangles_after);
                response["estimated_triangle_delta"] =
                    json!(triangles_after as i64 - triangles_before as i64);
                response["created_node_ids"] = json!(created_node_ids);
            }
            Ok(response)
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

pub(super) fn total_scene_triangles(scene: &SceneState) -> usize {
    scene
        .lowpoly_meshes
        .values()
        .map(|m| m.triangle_count())
        .sum()
}

const MAX_BATCH_WARNINGS: usize = 32;
const SCENE_WARN_EXTENT_METERS: f32 = 500.0;
const MAX_ZFIGHT_NODES: usize = 256;
const COPLANAR_EPS: f32 = 1e-3;
const OVERLAP_EPS: f32 = 1e-3;

/// Scans only `touched_nodes` (plus pairwise overlap within touched nodes) for lightweight
/// geometric hazards after a paginated `tessel_change`, avoiding O(N^2) full-scene scans (`F1`).
///
/// Separates true coplanar face-overlap `z_fighting` warnings from AABB proximity
/// `overlapping_bounds` info entries (`ER2`, `#11`).
pub(crate) fn collect_scoped_batch_warnings(
    scene: &SceneState,
    touched_nodes: &std::collections::BTreeSet<NodeId>,
) -> (Vec<Value>, Vec<Value>) {
    if touched_nodes.is_empty() {
        return (Vec::new(), Vec::new());
    }
    const MAX_WARNINGS: usize = MAX_BATCH_WARNINGS;

    let table = scene.cached_world_matrices();
    let mut warnings = Vec::new();
    let mut overlapping_bounds = Vec::new();
    let mut visible_bounds: Vec<(NodeId, &str, glam::Vec3, glam::Vec3)> = Vec::new();

    for &id in touched_nodes {
        if warnings.len() >= MAX_WARNINGS {
            return (warnings, overlapping_bounds);
        }
        let Some(node) = scene.nodes.get(&id) else {
            continue;
        };
        let s = node.transform.scale;
        if s.x < 0.0 || s.y < 0.0 || s.z < 0.0 {
            warnings.push(json!({
                "code": "negative_scale",
                "node_id": id.0,
                "name": node.name,
                "scale": s.to_array(),
                "message": "node has negative scale which can invert face normals or winding"
            }));
            if warnings.len() >= MAX_WARNINGS {
                return (warnings, overlapping_bounds);
            }
        }

        let wb = scene.node_world_bounds_with_table(id, table);
        let max_abs = if let Some((wmin, wmax)) = wb {
            wmin.abs().max(wmax.abs()).max_element()
        } else {
            table
                .matrix_or_identity(id)
                .transform_point3(glam::Vec3::ZERO)
                .abs()
                .max_element()
        };
        if !max_abs.is_finite() || max_abs > SCENE_WARN_EXTENT_METERS {
            let mut w = json!({
                "code": "out_of_bounds",
                "node_id": id.0,
                "name": node.name,
                "max_extent": if max_abs.is_finite() { json!(max_abs) } else { Value::Null },
                "message": format!("node extends beyond recommended ±{SCENE_WARN_EXTENT_METERS}m scene bounds")
            });
            if let Some((wmin, wmax)) = wb {
                w["world_bounds"] = json!({ "min": wmin.to_array(), "max": wmax.to_array() });
            }
            warnings.push(w);
            if warnings.len() >= MAX_WARNINGS {
                return (warnings, overlapping_bounds);
            }
        }

        if tessel_core::is_node_effectively_visible(scene, id)
            && matches!(
                node.kind,
                tessel_core::NodeKind::PolyMesh | tessel_core::NodeKind::VoxelVolume
            )
            && visible_bounds.len() < MAX_ZFIGHT_NODES
        {
            if let Some((wmin, wmax)) = wb {
                visible_bounds.push((id, node.name.as_str(), wmin, wmax));
            }
        }
    }

    collect_pairwise_zfight_and_bounds(
        scene,
        table,
        &visible_bounds,
        &mut warnings,
        &mut overlapping_bounds,
        MAX_WARNINGS,
    );

    (warnings, overlapping_bounds)
}

/// Scans the scene for lightweight geometric hazards after a `scene_batch`:
/// - `negative_scale`: any node with negative scale component
/// - `out_of_bounds`: any node extending beyond `±500m` recommended scene extent
/// - `z_fighting`: pairs of visible 3D nodes sharing true coplanar overlapping faces (plane distance + parallel normals + positive 2D overlap area)
/// - `overlapping_bounds` (optional info list): pairs whose AABBs overlap without coplanar z-fighting (`ER2`, `#11`)
pub(super) fn collect_scene_batch_warnings(scene: &SceneState) -> (Vec<Value>, Vec<Value>) {
    const MAX_WARNINGS: usize = MAX_BATCH_WARNINGS;

    let table = scene.cached_world_matrices();
    let mut warnings = Vec::new();
    let mut overlapping_bounds = Vec::new();
    let mut visible_bounds: Vec<(NodeId, &str, glam::Vec3, glam::Vec3)> = Vec::new();

    for (&id, node) in &scene.nodes {
        if warnings.len() >= MAX_WARNINGS {
            return (warnings, overlapping_bounds);
        }
        let s = node.transform.scale;
        if s.x < 0.0 || s.y < 0.0 || s.z < 0.0 {
            warnings.push(json!({
                "code": "negative_scale",
                "node_id": id.0,
                "name": node.name,
                "scale": s.to_array(),
                "message": "node has negative scale which can invert face normals or winding"
            }));
            if warnings.len() >= MAX_WARNINGS {
                return (warnings, overlapping_bounds);
            }
        }

        let wb = scene.node_world_bounds_with_table(id, table);
        let max_abs = if let Some((wmin, wmax)) = wb {
            wmin.abs().max(wmax.abs()).max_element()
        } else {
            table
                .matrix_or_identity(id)
                .transform_point3(glam::Vec3::ZERO)
                .abs()
                .max_element()
        };
        if !max_abs.is_finite() || max_abs > SCENE_WARN_EXTENT_METERS {
            let mut w = json!({
                "code": "out_of_bounds",
                "node_id": id.0,
                "name": node.name,
                "max_extent": if max_abs.is_finite() { json!(max_abs) } else { Value::Null },
                "message": format!("node extends beyond recommended ±{SCENE_WARN_EXTENT_METERS}m scene bounds")
            });
            if let Some((wmin, wmax)) = wb {
                w["world_bounds"] = json!({ "min": wmin.to_array(), "max": wmax.to_array() });
            }
            warnings.push(w);
            if warnings.len() >= MAX_WARNINGS {
                return (warnings, overlapping_bounds);
            }
        }

        if tessel_core::is_node_effectively_visible(scene, id)
            && matches!(
                node.kind,
                tessel_core::NodeKind::PolyMesh | tessel_core::NodeKind::VoxelVolume
            )
            && visible_bounds.len() < MAX_ZFIGHT_NODES
        {
            if let Some((wmin, wmax)) = wb {
                visible_bounds.push((id, node.name.as_str(), wmin, wmax));
            }
        }
    }

    collect_pairwise_zfight_and_bounds(
        scene,
        table,
        &visible_bounds,
        &mut warnings,
        &mut overlapping_bounds,
        MAX_WARNINGS,
    );

    (warnings, overlapping_bounds)
}

fn collect_pairwise_zfight_and_bounds(
    scene: &SceneState,
    table: &tessel_core::WorldMatrixTable,
    visible_bounds: &[(NodeId, &str, glam::Vec3, glam::Vec3)],
    warnings: &mut Vec<Value>,
    overlapping_bounds: &mut Vec<Value>,
    max_warnings: usize,
) {
    for i in 0..visible_bounds.len() {
        let (id_a, name_a, a_min, a_max) = visible_bounds[i];
        for &(id_b, name_b, b_min, b_max) in &visible_bounds[(i + 1)..] {
            if warnings.len() >= max_warnings && overlapping_bounds.len() >= max_warnings {
                return;
            }
            let aabb_close = a_min.x <= b_max.x + COPLANAR_EPS
                && b_min.x <= a_max.x + COPLANAR_EPS
                && a_min.y <= b_max.y + COPLANAR_EPS
                && b_min.y <= a_max.y + COPLANAR_EPS
                && a_min.z <= b_max.z + COPLANAR_EPS
                && b_min.z <= a_max.z + COPLANAR_EPS;
            if !aabb_close {
                continue;
            }
            if let Some(hit) =
                tessel_core::detect_coplanar_z_fighting_pair(scene, id_a, id_b, table, COPLANAR_EPS)
            {
                if warnings.len() < max_warnings {
                    warnings.push(json!({
                        "code": "z_fighting",
                        "node_ids": [id_a.0, id_b.0],
                        "names": [name_a, name_b],
                        "coplanar_face_pairs": hit.coplanar_face_pairs,
                        "plane_distance": hit.min_plane_distance,
                        "normal_dot": hit.max_normal_dot,
                        "overlap_area": hit.max_overlap_area,
                        "message": "nodes share coplanar overlapping faces that may cause z-fighting"
                    }));
                }
            } else if overlapping_bounds.len() < max_warnings
                && has_overlapping_bounds(a_min, a_max, b_min, b_max, OVERLAP_EPS)
            {
                let pen = (a_max.min(b_max) - a_min.max(b_min)).max(glam::Vec3::ZERO);
                overlapping_bounds.push(json!({
                    "code": "overlapping_bounds",
                    "severity": "info",
                    "node_ids": [id_a.0, id_b.0],
                    "names": [name_a, name_b],
                    "overlap_extents": pen.to_array(),
                    "message": "nodes have overlapping or touching world AABBs without coplanar face z-fighting"
                }));
            }
        }
    }
}

fn has_overlapping_bounds(
    a_min: glam::Vec3,
    a_max: glam::Vec3,
    b_min: glam::Vec3,
    b_max: glam::Vec3,
    overlap_eps: f32,
) -> bool {
    let overlap = a_max.min(b_max) - a_min.max(b_min);
    overlap.x > overlap_eps && overlap.y > overlap_eps && overlap.z > overlap_eps
}
