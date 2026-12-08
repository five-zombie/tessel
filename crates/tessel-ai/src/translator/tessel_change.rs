use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

use serde_json::{json, Value};
use tessel_core::{
    CoreError, GroupPath, HistoryStack, NodeId, SceneState, TesselChangeBudget,
    DEFAULT_EXECUTION_DEADLINE_MS, DEFAULT_TESSEL_CHANGE_MAX_TARGETS,
    HARD_MAX_TESSEL_CHANGE_TARGETS, MAX_GPU_REBUILD_REFS_PER_FRAME,
};

use super::execute_tool_call_with_context_and_group;
use super::guards::{
    enforce_type_file_guard, enforce_view_renderer_guard, sync_render_refs_after_tool,
    validate_dry_run_disk_write,
};
use super::helpers::{
    is_disk_write_tool, parse_opt_bool, parse_opt_usize, resolve_batch_refs,
    resolve_optional_single_node_id,
};
use super::scene::collect_scoped_batch_warnings;
use crate::error::AiError;
use crate::tools::ToolMode;

const MAX_TESSEL_CHANGE_TOTAL_TARGETS: usize = 4_096;
const MAX_EXECUTION_DEADLINE_MS: u64 = 30_000;

fn parse_tessel_change_budget(args: &Value) -> Result<(usize, TesselChangeBudget), AiError> {
    let cursor = parse_opt_usize(args, "cursor", 0)?;
    let max_targets = parse_opt_usize(args, "max_targets", DEFAULT_TESSEL_CHANGE_MAX_TARGETS)?;
    if max_targets == 0 || max_targets > HARD_MAX_TESSEL_CHANGE_TARGETS {
        return Err(AiError::InvalidArguments(format!(
            "'max_targets' must be an integer in 1..={HARD_MAX_TESSEL_CHANGE_TARGETS}"
        )));
    }
    let gpu_rebuild_budget =
        parse_opt_usize(args, "gpu_rebuild_budget", MAX_GPU_REBUILD_REFS_PER_FRAME)?;
    if gpu_rebuild_budget == 0 || gpu_rebuild_budget > MAX_GPU_REBUILD_REFS_PER_FRAME {
        return Err(AiError::InvalidArguments(format!(
            "'gpu_rebuild_budget' must be an integer in 1..={MAX_GPU_REBUILD_REFS_PER_FRAME}"
        )));
    }
    let execution_deadline_ms = match args.get("execution_deadline_ms") {
        None | Some(Value::Null) => DEFAULT_EXECUTION_DEADLINE_MS,
        Some(v) => {
            let ms = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "'execution_deadline_ms' must be an integer in 1..={MAX_EXECUTION_DEADLINE_MS}"
                ))
            })?;
            if ms == 0 || ms > MAX_EXECUTION_DEADLINE_MS {
                return Err(AiError::InvalidArguments(format!(
                    "'execution_deadline_ms' must be in 1..={MAX_EXECUTION_DEADLINE_MS}"
                )));
            }
            ms
        }
    };
    let dry_run = parse_opt_bool(args, "dry_run")?;
    let budget = TesselChangeBudget {
        max_targets,
        gpu_rebuild_budget,
        execution_deadline_ms,
        dry_run,
    }
    .validated()?;
    Ok((cursor, budget))
}

fn validate_sub_workspace_id(
    sub_args: &Value,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
) -> Result<(), AiError> {
    if let Some(sub_ws_val) = sub_args.get("workspace_id").filter(|v| !v.is_null()) {
        let sub_ws = sub_ws_val
            .as_str()
            .ok_or_else(|| AiError::InvalidArguments("'workspace_id' must be a string".into()))?;
        let trimmed = sub_ws.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return Err(AiError::InvalidArguments(
                "'workspace_id' must be a non-empty string without control characters".into(),
            ));
        }
        let matches = match active_workspace {
            Some(ws) => {
                crate::mcp::workspace::constant_time_eq(trimmed.as_bytes(), ws.id.as_bytes())
            }
            None => false,
        };
        if !matches {
            return Err(AiError::WorkspaceMismatch);
        }
    }
    Ok(())
}

fn target_replaces_whole_scene(item: &Value) -> bool {
    let Some(name) = item.get("name").and_then(Value::as_str) else {
        return false;
    };
    match name {
        "project_new" | "project_open" => true,
        "project_convert_legacy" => item
            .get("arguments")
            .and_then(|a| a.get("open_after"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        _ => false,
    }
}

fn parse_target_group_path(item: &Value) -> Result<Option<GroupPath>, AiError> {
    match item.get("group_path") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => Ok(Some(GroupPath::new(raw.trim())?)),
        Some(_) => Err(AiError::InvalidArguments(
            "'group_path' must be a string".into(),
        )),
    }
}

/// Executes the paginated, deadline-bounded, group-aware `tessel_change` MCP tool (`MF6`, `§4.3`).
pub(super) fn execute_tessel_change(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    tool_modes: &[ToolMode],
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
) -> Result<Value, AiError> {
    let targets = args
        .get("targets")
        .and_then(Value::as_array)
        .ok_or_else(|| AiError::InvalidArguments("missing 'targets' array".into()))?;
    if targets.is_empty() {
        return Err(AiError::InvalidArguments(
            "'targets' must contain at least 1 entry".into(),
        ));
    }
    if targets.len() > MAX_TESSEL_CHANGE_TOTAL_TARGETS {
        return Err(AiError::InvalidArguments(format!(
            "'targets' exceeds maximum length of {MAX_TESSEL_CHANGE_TOTAL_TARGETS}"
        )));
    }

    let (cursor, budget) = parse_tessel_change_budget(args)?;
    let continue_on_error = parse_opt_bool(args, "continue_on_error")?;
    let compact = parse_opt_bool(args, "compact")?;
    let total_targets = targets.len();

    if cursor >= total_targets {
        return Ok(json!({
            "ok": true,
            "dry_run": budget.dry_run,
            "cursor": cursor,
            "next_cursor": Value::Null,
            "total_targets": total_targets,
            "applied_count": 0,
            "succeeded": 0,
            "failed": 0,
            "timed_out": false,
            "gpu_budget_reached": false,
            "affected_groups": [],
            "dirty_ref_count": 0,
            "gpu_rebuild_budget": budget.gpu_rebuild_budget,
            "max_targets": budget.max_targets,
            "execution_deadline_ms": budget.execution_deadline_ms,
        }));
    }

    let end_cap = cursor.saturating_add(budget.max_targets).min(total_targets);

    // Dry-run preflight: validates View Renderer lock, tool modes, workspace/sandbox paths, and
    // `type_file` contracts without mutating `scene`, `history`, or disk (`§4.3`, `SEC-10`).
    if budget.dry_run {
        let mut affected_groups: BTreeSet<String> = BTreeSet::new();
        let mut locked = scene.view_renderer.active;
        let mut planned_count = 0usize;
        let mut gpu_budget_reached = false;
        let mut next_idx = cursor;

        for (offset, item) in targets[cursor..end_cap].iter().enumerate() {
            let abs_idx = cursor + offset;
            let sub_name = item.get("name").and_then(Value::as_str).ok_or_else(|| {
                AiError::InvalidArguments(format!("targets[{abs_idx}] missing 'name'"))
            })?;
            if matches!(
                sub_name,
                "tessel_change" | "scene_batch" | "workspace_load_to_gui"
            ) {
                return Err(AiError::InvalidArguments(format!(
                    "'{sub_name}' cannot be invoked inside tessel_change"
                )));
            }
            crate::mcp::check_tool_mode_allowed(sub_name, tool_modes)?;
            let explicit_group = parse_target_group_path(item)?;
            let sub_args = match item.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v @ Value::Object(_)) => v.clone(),
                Some(_) => {
                    return Err(AiError::InvalidArguments(format!(
                        "targets[{abs_idx}] 'arguments' must be a JSON object"
                    )));
                }
            };
            validate_sub_workspace_id(&sub_args, active_workspace)?;
            if sub_name == "viewport_set_view_renderer" {
                if let Some(a) = sub_args.get("active").and_then(Value::as_bool) {
                    locked = a;
                }
            } else if locked && !super::guards::is_allowed_in_view_renderer(sub_name, &sub_args) {
                return Err(AiError::Core(CoreError::ViewRendererReadOnly));
            }
            if is_disk_write_tool(sub_name) {
                validate_dry_run_disk_write(
                    sub_name,
                    &sub_args,
                    allowed_export_dir,
                    active_workspace,
                )?;
            }
            let inferred_group =
                enforce_type_file_guard(sub_name, &sub_args, scene, explicit_group.as_ref())?;
            let group_key = explicit_group
                .as_ref()
                .or(inferred_group.as_ref())
                .map(|g| g.as_str().to_string());
            if let Some(gk) = &group_key {
                if !affected_groups.contains(gk)
                    && affected_groups.len() >= budget.gpu_rebuild_budget
                {
                    gpu_budget_reached = true;
                    break;
                }
                affected_groups.insert(gk.clone());
            }
            planned_count += 1;
            next_idx = abs_idx + 1;
        }

        let affected_list: Vec<String> = affected_groups.into_iter().collect();
        return Ok(json!({
            "ok": true,
            "dry_run": true,
            "cursor": cursor,
            "next_cursor": (next_idx < total_targets).then_some(next_idx),
            "total_targets": total_targets,
            "planned_count": planned_count,
            "applied_count": 0,
            "gpu_budget_reached": gpu_budget_reached,
            "affected_group_count": affected_list.len(),
            "affected_groups": affected_list,
            "gpu_rebuild_budget": budget.gpu_rebuild_budget,
            "max_targets": budget.max_targets,
            "execution_deadline_ms": budget.execution_deadline_ms,
        }));
    }

    let initial_node_ids: BTreeSet<NodeId> = scene.nodes.keys().copied().collect();
    let atomic_mode = !continue_on_error;
    let needs_snapshot_fallback = atomic_mode
        && targets[cursor..end_cap]
            .iter()
            .any(target_replaces_whole_scene);
    let rollback_snapshot = needs_snapshot_fallback.then(|| (scene.clone(), history.clone()));
    let using_delta_journal = atomic_mode && !needs_snapshot_fallback;

    if using_delta_journal {
        history.begin_rollback_batch(scene)?;
    } else {
        history.begin_diff_batch(scene);
    }

    let started = Instant::now();
    let mut results: Vec<Value> = Vec::with_capacity(end_cap - cursor);
    let mut errors: Vec<Value> = Vec::new();
    let mut touched_groups: BTreeSet<GroupPath> = BTreeSet::new();
    let mut touched_nodes: BTreeSet<NodeId> = BTreeSet::new();
    let mut disk_side_effects: Vec<String> = Vec::new();
    let mut succeeded = 0usize;
    let mut next_idx = cursor;
    let mut timed_out = false;
    let mut gpu_budget_reached = false;
    let mut page_err: Option<AiError> = None;

    let abort_or_record = |abs_idx: usize,
                           sub_name: &str,
                           err: AiError,
                           preserve: bool,
                           disk_side_effects: &[String],
                           results: &mut Vec<Value>,
                           errors: &mut Vec<Value>|
     -> Result<(), AiError> {
        if continue_on_error {
            let err_msg = err.to_string();
            errors.push(json!({
                "index": abs_idx,
                "name": sub_name,
                "code": err.structured_code(),
                "error": err_msg,
            }));
            results.push(json!({
                "ok": false,
                "code": err.structured_code(),
                "error": err.to_string(),
            }));
            Ok(())
        } else if preserve {
            Err(err)
        } else {
            let note = if disk_side_effects.is_empty() {
                String::new()
            } else {
                format!(
                    "; note: in-memory page rolled back, but prior disk-write calls already committed files: [{}]",
                    disk_side_effects.join(", ")
                )
            };
            Err(AiError::InvalidArguments(format!(
                "tessel_change aborted at targets[{abs_idx}] ({sub_name}): {err}{note}"
            )))
        }
    };

    for (offset, item) in targets[cursor..end_cap].iter().enumerate() {
        let abs_idx = cursor + offset;
        if offset > 0 && started.elapsed().as_millis() as u64 >= budget.execution_deadline_ms {
            timed_out = true;
            break;
        }

        let Some(sub_name) = item.get("name").and_then(Value::as_str) else {
            if let Err(e) = abort_or_record(
                abs_idx,
                "<missing>",
                AiError::InvalidArguments(format!("targets[{abs_idx}] missing 'name'")),
                false,
                &disk_side_effects,
                &mut results,
                &mut errors,
            ) {
                page_err = Some(e);
                break;
            }
            next_idx = abs_idx + 1;
            continue;
        };

        if matches!(
            sub_name,
            "tessel_change" | "scene_batch" | "workspace_load_to_gui"
        ) {
            if let Err(e) = abort_or_record(
                abs_idx,
                sub_name,
                AiError::InvalidArguments(format!(
                    "'{sub_name}' cannot be invoked inside tessel_change"
                )),
                false,
                &disk_side_effects,
                &mut results,
                &mut errors,
            ) {
                page_err = Some(e);
                break;
            }
            next_idx = abs_idx + 1;
            continue;
        }

        if let Err(mode_err) = crate::mcp::check_tool_mode_allowed(sub_name, tool_modes) {
            if let Err(e) = abort_or_record(
                abs_idx,
                sub_name,
                mode_err,
                false,
                &disk_side_effects,
                &mut results,
                &mut errors,
            ) {
                page_err = Some(e);
                break;
            }
            next_idx = abs_idx + 1;
            continue;
        }

        let explicit_group = match parse_target_group_path(item) {
            Ok(gp) => gp,
            Err(gp_err) => {
                if let Err(e) = abort_or_record(
                    abs_idx,
                    sub_name,
                    gp_err,
                    true,
                    &disk_side_effects,
                    &mut results,
                    &mut errors,
                ) {
                    page_err = Some(e);
                    break;
                }
                next_idx = abs_idx + 1;
                continue;
            }
        };

        let raw_args = match item.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(v @ Value::Object(_)) => v.clone(),
            Some(_) => {
                if let Err(e) = abort_or_record(
                    abs_idx,
                    sub_name,
                    AiError::InvalidArguments(format!(
                        "targets[{abs_idx}] 'arguments' must be a JSON object"
                    )),
                    false,
                    &disk_side_effects,
                    &mut results,
                    &mut errors,
                ) {
                    page_err = Some(e);
                    break;
                }
                next_idx = abs_idx + 1;
                continue;
            }
        };

        let sub_args = match resolve_batch_refs(&raw_args, &results) {
            Ok(v) => v,
            Err(ref_err) => {
                if let Err(e) = abort_or_record(
                    abs_idx,
                    sub_name,
                    ref_err,
                    false,
                    &disk_side_effects,
                    &mut results,
                    &mut errors,
                ) {
                    page_err = Some(e);
                    break;
                }
                next_idx = abs_idx + 1;
                continue;
            }
        };

        if let Err(ws_err) = validate_sub_workspace_id(&sub_args, active_workspace) {
            if let Err(e) = abort_or_record(
                abs_idx,
                sub_name,
                ws_err,
                true,
                &disk_side_effects,
                &mut results,
                &mut errors,
            ) {
                page_err = Some(e);
                break;
            }
            next_idx = abs_idx + 1;
            continue;
        }

        // Enforce View Renderer & type_file before touching GPU budget or executing.
        if let Err(vr_err) = enforce_view_renderer_guard(sub_name, &sub_args, scene) {
            if let Err(e) = abort_or_record(
                abs_idx,
                sub_name,
                vr_err,
                true,
                &disk_side_effects,
                &mut results,
                &mut errors,
            ) {
                page_err = Some(e);
                break;
            }
            next_idx = abs_idx + 1;
            continue;
        }

        let target_group =
            match enforce_type_file_guard(sub_name, &sub_args, scene, explicit_group.as_ref()) {
                Ok(gp) => gp,
                Err(tf_err) => {
                    if let Err(e) = abort_or_record(
                        abs_idx,
                        sub_name,
                        tf_err,
                        true,
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        page_err = Some(e);
                        break;
                    }
                    next_idx = abs_idx + 1;
                    continue;
                }
            };

        // Respect `gpu_rebuild_budget` (<= 32 distinct RenderRefEntry groups touched per page).
        if let Some(gp) = explicit_group.as_ref().or(target_group.as_ref()) {
            if !touched_groups.contains(gp) && touched_groups.len() >= budget.gpu_rebuild_budget {
                gpu_budget_reached = true;
                break;
            }
        }

        let before_step_ids: BTreeSet<NodeId> = scene.nodes.keys().copied().collect();
        let target_node_hint =
            resolve_optional_single_node_id(&sub_args, "node_id", "node_name", scene)
                .ok()
                .flatten();

        match execute_tool_call_with_context_and_group(
            sub_name,
            &sub_args,
            scene,
            history,
            allowed_export_dir,
            tool_modes,
            active_workspace,
            explicit_group.as_ref(),
        ) {
            Ok(val) => {
                if is_disk_write_tool(sub_name) {
                    let target_path = val
                        .get("path")
                        .or_else(|| val.get("output_path"))
                        .and_then(Value::as_str)
                        .unwrap_or(sub_name);
                    disk_side_effects.push(format!("{sub_name}({target_path})"));
                }
                for &nid in scene.nodes.keys() {
                    if !before_step_ids.contains(&nid) {
                        touched_nodes.insert(nid);
                    }
                }
                if let Some(nid) = target_node_hint {
                    touched_nodes.insert(nid);
                }
                if let Some(id_val) = val.get("node_id").and_then(Value::as_u64) {
                    touched_nodes.insert(NodeId(id_val));
                }
                let synced_groups = sync_render_refs_after_tool(
                    sub_name,
                    scene,
                    &before_step_ids,
                    explicit_group.as_ref().or(target_group.as_ref()),
                    target_node_hint,
                );
                for gp in synced_groups {
                    touched_groups.insert(gp);
                }
                if let Some(gp) = explicit_group.or(target_group) {
                    touched_groups.insert(gp);
                }
                results.push(val);
                succeeded += 1;
                next_idx = abs_idx + 1;
            }
            Err(err) => {
                let preserve = matches!(
                    err,
                    AiError::WorkspaceRequired
                        | AiError::WorkspaceNotFound
                        | AiError::WorkspaceMismatch
                        | AiError::Core(CoreError::ViewRendererReadOnly)
                        | AiError::Core(CoreError::GroupTypeMismatch { .. })
                        | AiError::Core(CoreError::InvalidGroupTypeFile(_))
                        | AiError::Core(CoreError::InvalidGroupPath(_))
                        | AiError::Core(CoreError::RenderRefNotFound(_))
                        | AiError::Core(CoreError::StudioHierarchyViolation(_))
                        | AiError::Io(tessel_io::IoError::WorkspaceAccessDenied(_))
                        | AiError::Io(tessel_io::IoError::ExportPathDenied(_))
                        | AiError::Io(tessel_io::IoError::UnsupportedNestedStudioImport(_))
                        | AiError::Io(tessel_io::IoError::LegacyFormatRequiresConverter { .. })
                );
                if let Err(e) = abort_or_record(
                    abs_idx,
                    sub_name,
                    err,
                    preserve,
                    &disk_side_effects,
                    &mut results,
                    &mut errors,
                ) {
                    page_err = Some(e);
                    break;
                }
                next_idx = abs_idx + 1;
            }
        }
    }

    if let Some(err) = page_err {
        if using_delta_journal {
            let _ = history.rollback_batch(scene);
        } else {
            history.end_diff_batch(scene);
            if let Some((prev_scene, prev_history)) = rollback_snapshot {
                *scene = prev_scene;
                *history = prev_history;
            }
        }
        return Err(err);
    }

    if using_delta_journal {
        history.commit_rollback_batch(scene)?;
    } else {
        history.end_diff_batch(scene);
    }

    let created_node_ids: Vec<u64> = scene
        .nodes
        .keys()
        .filter(|id| !initial_node_ids.contains(id))
        .map(|id| id.0)
        .collect();
    let affected_group_list: Vec<String> = touched_groups
        .iter()
        .map(|g| g.as_str().to_string())
        .collect();
    let dirty_ref_count = touched_groups
        .iter()
        .filter(|gp| scene.render_refs.get(*gp).is_some_and(|e| e.dirty))
        .count();
    let warnings = collect_scoped_batch_warnings(scene, &touched_nodes);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let ok = errors.is_empty();
    let partial = !errors.is_empty() && succeeded > 0;

    let mut response = json!({
        "ok": ok,
        "dry_run": false,
        "cursor": cursor,
        "next_cursor": (next_idx < total_targets).then_some(next_idx),
        "total_targets": total_targets,
        "applied_count": results.len(),
        "succeeded": succeeded,
        "failed": errors.len(),
        "timed_out": timed_out,
        "gpu_budget_reached": gpu_budget_reached,
        "elapsed_ms": elapsed_ms,
        "affected_groups": affected_group_list,
        "dirty_ref_count": dirty_ref_count,
        "gpu_rebuild_budget": budget.gpu_rebuild_budget,
        "max_targets": budget.max_targets,
        "execution_deadline_ms": budget.execution_deadline_ms,
        "created_node_ids": created_node_ids,
        "warnings": warnings,
    });
    if !compact {
        response["results"] = json!(results);
    }
    if continue_on_error {
        response["partial"] = json!(partial);
        response["errors"] = json!(errors);
    }
    Ok(response)
}
