use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tessel_core::{
    CoreError, GlobalChangeNode, GroupPath, HistoryStack, NodeId, SceneState, TesselChangeBudget,
    DEFAULT_EXECUTION_DEADLINE_MS, DEFAULT_TESSEL_CHANGE_MAX_TARGETS,
    HARD_MAX_TESSEL_CHANGE_TARGETS, MAX_GPU_REBUILD_REFS_PER_FRAME,
};

use super::guards::{
    enforce_locked_guard, enforce_type_file_guard, enforce_view_renderer_guard,
    post_validate_studio_invariants, sync_render_refs_after_tool, validate_dry_run_disk_write,
};
use super::helpers::{
    is_disk_write_tool, parse_opt_bool, parse_opt_usize, resolve_batch_refs,
    resolve_optional_single_node_id,
};
use super::scene::collect_scoped_batch_warnings;
use crate::change_session_store::{TesselChangeSessionStore, MAX_TESSEL_CHANGE_SESSION_TARGETS};
use crate::error::AiError;
use crate::tools::ToolMode;

const MAX_TESSEL_CHANGE_TOTAL_TARGETS: usize = 4_096;
const MAX_EXECUTION_DEADLINE_MS: u64 = 30_000;
const MAX_HISTORY_UNDO_STEPS: usize = 50;
const DEFAULT_HISTORY_INSPECT_LIMIT: usize = 50;
const MAX_HISTORY_INSPECT_LIMIT: usize = 200;

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn lock_session_store(
    store: &Mutex<TesselChangeSessionStore>,
) -> std::sync::MutexGuard<'_, TesselChangeSessionStore> {
    match store.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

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

/// Returns `true` when a batch/`tessel_change` item (legacy or grouped) can replace the whole
/// `SceneState` & `HistoryStack`, requiring a full rollback snapshot instead of `DeltaJournal` (`D20-01`).
pub(super) fn target_replaces_whole_scene(item: &Value) -> bool {
    let Some(raw_name) = item.get("name").and_then(Value::as_str) else {
        return false;
    };
    let raw_args = item.get("arguments").unwrap_or(&Value::Null);
    let resolved = super::dispatch::resolve_grouped_tool_call(raw_name, raw_args);
    let (eff_name, eff_args): (&str, &Value) = match &resolved {
        Ok(Some((legacy_name, legacy_args))) => (*legacy_name, legacy_args),
        Ok(None) | Err(_) => (raw_name, raw_args),
    };
    match eff_name {
        "project_new" | "project_open" => true,
        "project_convert_legacy" => eff_args
            .get("open_after")
            .is_some_and(|v| !v.is_null() && v != &Value::Bool(false)),
        _ => false,
    }
}

fn parse_target_group_path(item: &Value) -> Result<Option<GroupPath>, AiError> {
    let raw_val = item.get("group_path").filter(|v| !v.is_null()).or_else(|| {
        item.get("arguments")
            .and_then(|a| a.get("group_path"))
            .filter(|v| !v.is_null())
    });
    match raw_val {
        None => Ok(None),
        Some(Value::String(raw)) => Ok(Some(GroupPath::new(raw.trim())?)),
        Some(_) => Err(AiError::InvalidArguments(
            "'group_path' must be a string".into(),
        )),
    }
}

/// Executes the paginated, deadline-bounded, group-aware `tessel_change` MCP tool (`MF6`, `§4.3`, `AR5`).
///
/// Supports server-side paginated `session_token`s via `change_sessions` so clients submitting
/// thousands of targets do not need to re-send the `targets` array on subsequent pages.
#[allow(clippy::too_many_arguments)]
pub(super) fn execute_tessel_change(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    tool_modes: &[ToolMode],
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    change_sessions: Option<&Mutex<TesselChangeSessionStore>>,
    mut viewport_render: Option<&mut super::ViewportRenderFn<'_>>,
) -> Result<Value, AiError> {
    let owner_ws_id = active_workspace.map(|ws| ws.id.as_str());
    let raw_session_token = match args.get("session_token") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'session_token' must be a non-empty string".into(),
                ));
            }
            Some(trimmed.to_string())
        }
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'session_token' must be a string".into(),
            ));
        }
    };
    let has_targets_arg = args.get("targets").is_some_and(|v| !v.is_null());
    if raw_session_token.is_some() && has_targets_arg {
        return Err(AiError::InvalidArguments(
            "provide either 'targets' or 'session_token', not both".into(),
        ));
    }

    let persist_session_opt = match args.get("persist_session") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'persist_session' must be a boolean".into(),
            ));
        }
    };

    let (arc_targets_guard, session_default_cursor): (Option<Arc<Vec<Value>>>, Option<usize>) =
        if let Some(ref tok) = raw_session_token {
            let store_mtx = change_sessions.ok_or_else(|| {
                AiError::InvalidArguments(
                    "tessel_change 'session_token' is unavailable in stateless mode; pass 'targets' inline".into(),
                )
            })?;
            let (arc_targets, stored_cursor) =
                lock_session_store(store_mtx).get_session_for_owner(tok, owner_ws_id)?;
            (Some(arc_targets), Some(stored_cursor))
        } else {
            (None, None)
        };
    let targets: &[Value] = if let Some(ref arc_targets) = arc_targets_guard {
        arc_targets.as_slice()
    } else {
        let targets_arr = args
            .get("targets")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                AiError::InvalidArguments("missing 'targets' array (or 'session_token')".into())
            })?;
        if targets_arr.is_empty() {
            return Err(AiError::InvalidArguments(
                "'targets' must contain at least 1 entry".into(),
            ));
        }
        let max_allowed = if change_sessions.is_some() {
            MAX_TESSEL_CHANGE_SESSION_TARGETS
        } else {
            MAX_TESSEL_CHANGE_TOTAL_TARGETS
        };
        if targets_arr.len() > max_allowed {
            return Err(AiError::InvalidArguments(format!(
                "'targets' exceeds maximum length of {max_allowed}"
            )));
        }
        targets_arr.as_slice()
    };

    let (parsed_cursor, budget) = parse_tessel_change_budget(args)?;
    let cursor = if args.get("cursor").is_some_and(|v| !v.is_null()) {
        parsed_cursor
    } else {
        session_default_cursor.unwrap_or(parsed_cursor)
    };
    let continue_on_error = parse_opt_bool(args, "continue_on_error")?;
    let compact = parse_opt_bool(args, "compact")?;
    let total_targets = targets.len();

    if cursor >= total_targets {
        if let (Some(ref tok), Some(store_mtx)) = (&raw_session_token, change_sessions) {
            if !budget.dry_run {
                lock_session_store(store_mtx).advance_or_retire_for_owner(tok, owner_ws_id, None);
            }
        }
        return Ok(json!({
            "ok": true,
            "dry_run": budget.dry_run,
            "cursor": cursor,
            "next_cursor": Value::Null,
            "session_token": Value::Null,
            "session_completed": raw_session_token.is_some(),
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
            let (sub_name, sub_args) =
                match super::dispatch::resolve_grouped_tool_call(sub_name, &sub_args)? {
                    Some((legacy_name, legacy_args)) => (legacy_name, legacy_args),
                    None => {
                        let norm = super::dispatch::normalize_legacy_tool_args(sub_name, &sub_args)
                            .unwrap_or(sub_args);
                        (sub_name, norm)
                    }
                };
            if matches!(
                sub_name,
                "tessel_change" | "scene_batch" | "workspace_load_to_gui"
            ) {
                return Err(AiError::InvalidArguments(format!(
                    "'{sub_name}' cannot be invoked inside tessel_change"
                )));
            }
            validate_sub_workspace_id(&sub_args, active_workspace)?;
            if sub_name == "viewport_set_view_renderer" {
                if let Some(a) = sub_args.get("active").and_then(Value::as_bool) {
                    locked = a;
                }
            } else if locked && !super::guards::is_allowed_in_view_renderer(sub_name, &sub_args) {
                return Err(AiError::Core(CoreError::ViewRendererReadOnly));
            }
            enforce_locked_guard(sub_name, &sub_args, scene, explicit_group.as_ref())?;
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
        let next_cursor_opt = (next_idx < total_targets).then_some(next_idx);
        let mut dry_session_token: Option<String> = raw_session_token.clone();
        let mut dry_session_ttl: Option<u64> = None;
        if dry_session_token.is_none() && persist_session_opt == Some(true) {
            if let Some(store_mtx) = change_sessions {
                let mut store = lock_session_store(store_mtx);
                let tok = store.create_session_for_owner(targets.to_vec(), cursor, owner_ws_id)?;
                dry_session_ttl = Some(store.ttl_secs());
                dry_session_token = Some(tok);
            }
        }
        let mut out = json!({
            "ok": true,
            "dry_run": true,
            "cursor": cursor,
            "next_cursor": next_cursor_opt,
            "total_targets": total_targets,
            "planned_count": planned_count,
            "applied_count": 0,
            "gpu_budget_reached": gpu_budget_reached,
            "affected_group_count": affected_list.len(),
            "affected_groups": affected_list,
            "gpu_rebuild_budget": budget.gpu_rebuild_budget,
            "max_targets": budget.max_targets,
            "execution_deadline_ms": budget.execution_deadline_ms,
        });
        if let Some(tok) = dry_session_token {
            out["session_token"] = json!(tok);
            if let Some(ttl) = dry_session_ttl {
                out["session_expires_in_secs"] = json!(ttl);
            }
        }
        return Ok(out);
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
    let mut pending_history_turns: Vec<(u64, u64, Option<GroupPath>)> = Vec::new();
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

        let sub_grouped_ctx: Option<(&'static str, String)> =
            super::dispatch::grouped_tool_static_name(sub_name)
                .and_then(|g| super::dispatch::extract_grouped_action(&sub_args).map(|a| (g, a)));
        let (sub_name, sub_args) =
            match super::dispatch::resolve_grouped_tool_call(sub_name, &sub_args) {
                Ok(Some((legacy_name, legacy_args))) => (legacy_name, legacy_args),
                Ok(None) => {
                    let norm = super::dispatch::normalize_legacy_tool_args(sub_name, &sub_args)
                        .unwrap_or(sub_args);
                    (sub_name, norm)
                }
                Err(dispatch_err) => {
                    if let Err(e) = abort_or_record(
                        abs_idx,
                        sub_name,
                        dispatch_err,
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
        let seq_before = history.execute_seq();
        let target_node_hint =
            resolve_optional_single_node_id(&sub_args, "node_id", "node_name", scene)
                .ok()
                .flatten();

        match super::execute_tool_call_with_runtime(
            sub_name,
            &sub_args,
            scene,
            history,
            allowed_export_dir,
            tool_modes,
            active_workspace,
            explicit_group.as_ref(),
            super::TranslatorRuntime {
                grouped_call_ctx: sub_grouped_ctx.as_ref().map(|(g, a)| (*g, a.as_str())),
                viewport_render: viewport_render.as_deref_mut(),
                ..Default::default()
            },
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
                let history_group = explicit_group
                    .clone()
                    .or_else(|| target_group.clone())
                    .or_else(|| synced_groups.first().cloned());
                // Coalesce multi-command targets (e.g. CreateInStudioChildGroup + SetNodeTransform)
                // into 1 atomic undo step so both project(undo) and tessel_change(history, undo)
                // revert the entire target in steps=1 (#31, #12).
                history.coalesce_undo_since_seq(seq_before);
                let seq_after = history.execute_seq();
                if seq_after > seq_before {
                    pending_history_turns.push((seq_before, seq_after, history_group));
                }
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
                        | AiError::Core(CoreError::LockedNodeOrGroup(_))
                        | AiError::Core(CoreError::GroupTypeMismatch { .. })
                        | AiError::Core(CoreError::InvalidGroupTypeFile(_))
                        | AiError::Core(CoreError::InvalidGroupPath(_))
                        | AiError::Core(CoreError::RenderRefNotFound(_))
                        | AiError::Core(CoreError::StudioHierarchyViolation(_))
                        | AiError::Core(CoreError::HierarchyCycle { .. })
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

    if page_err.is_none() {
        if let Err(inv_err) = post_validate_studio_invariants(scene) {
            page_err = Some(inv_err);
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

    // Mirror committed page entries into per-group `TesselChangeHistory` (`AR5`, `#31`, `#12`).
    let ts_ms = now_epoch_ms();
    for (start_seq, end_seq, gp) in pending_history_turns {
        history.record_undo_since_seq_to_tessel_change(start_seq, end_seq, gp, ts_ms);
    }

    let next_cursor_opt = (next_idx < total_targets).then_some(next_idx);
    let mut active_session_token: Option<String> = None;
    let mut session_expires_in_secs: Option<u64> = None;
    let mut session_completed = false;
    if let Some(store_mtx) = change_sessions {
        let mut store = lock_session_store(store_mtx);
        if let Some(ref existing_tok) = raw_session_token {
            store.advance_or_retire_for_owner(existing_tok, owner_ws_id, next_cursor_opt);
            if next_cursor_opt.is_some() {
                active_session_token = Some(existing_tok.clone());
                session_expires_in_secs = Some(store.ttl_secs());
            } else {
                session_completed = true;
            }
        } else {
            let should_persist = persist_session_opt.unwrap_or(next_cursor_opt.is_some());
            if should_persist && next_cursor_opt.is_some() {
                let tok = store.create_session_for_owner(
                    targets.to_vec(),
                    next_cursor_opt.unwrap_or(total_targets),
                    owner_ws_id,
                )?;
                active_session_token = Some(tok);
                session_expires_in_secs = Some(store.ttl_secs());
            }
        }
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
        "next_cursor": next_cursor_opt,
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
    if let Some(tok) = active_session_token {
        response["session_token"] = json!(tok);
        if let Some(ttl) = session_expires_in_secs {
            response["session_expires_in_secs"] = json!(ttl);
        }
    } else if session_completed {
        response["session_token"] = Value::Null;
        response["session_completed"] = json!(true);
    }
    if !compact {
        response["results"] = json!(results);
    }
    if continue_on_error {
        response["partial"] = json!(partial);
        response["errors"] = json!(errors);
    }
    Ok(response)
}

/// Executes `tessel_change_history`: inspects or performs per-group / global undo & redo on the
/// two-tier [`tessel_core::TesselChangeHistory`] (`AR5`, `au-013`).
pub(super) fn execute_tessel_change_history(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let action = match args.get("action") {
        None | Some(Value::Null) => "inspect",
        Some(Value::String(s)) => s.trim(),
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'action' must be a string (inspect|undo|redo)".into(),
            ));
        }
    };
    let group_path = parse_target_group_path(args)?;

    match action {
        "inspect" => {
            let limit = parse_opt_usize(args, "limit", DEFAULT_HISTORY_INSPECT_LIMIT)?;
            if limit == 0 || limit > MAX_HISTORY_INSPECT_LIMIT {
                return Err(AiError::InvalidArguments(format!(
                    "'limit' must be an integer in 1..={MAX_HISTORY_INSPECT_LIMIT}"
                )));
            }
            let tc = history.tessel_change_history();
            let groups = tc.inspect_groups(group_path.as_ref(), limit);
            let total_blocks = tc.blocks().len();
            let skip_blocks = total_blocks.saturating_sub(limit);
            let blocks: Vec<Value> = tc
                .blocks()
                .iter()
                .enumerate()
                .skip(skip_blocks)
                .map(|(idx, blk)| match blk {
                    GlobalChangeNode::StudioGlobal {
                        change_id,
                        time_range_ms,
                        ..
                    } => json!({
                        "index": idx,
                        "kind": "studio_global",
                        "active": idx < tc.active_blocks(),
                        "change_id": change_id.0,
                        "time_range_ms": time_range_ms,
                    }),
                    GlobalChangeNode::SceneBurst {
                        group_path: gp,
                        change_ids,
                        active_len,
                        time_range_ms,
                    } => json!({
                        "index": idx,
                        "kind": "scene_burst",
                        "group_path": gp.as_str(),
                        "active": idx < tc.active_blocks() && *active_len > 0,
                        "active_len": active_len,
                        "total_len": change_ids.len(),
                        "time_range_ms": time_range_ms,
                    }),
                })
                .collect();
            Ok(json!({
                "ok": true,
                "action": "inspect",
                "group_path": group_path.as_ref().map(|g| g.as_str()),
                "active_blocks": tc.active_blocks(),
                "total_blocks": total_blocks,
                "active_turns": tc.active_turn_count(),
                "can_undo": tc.can_undo(),
                "can_redo": tc.can_redo(),
                "total_bytes": tc.total_bytes(),
                "max_bytes": tc.max_bytes(),
                "group_count": groups.len(),
                "groups": groups,
                "blocks": blocks,
            }))
        }
        "undo" | "redo" => {
            let steps = parse_opt_usize(args, "steps", 1)?;
            if steps == 0 || steps > MAX_HISTORY_UNDO_STEPS {
                return Err(AiError::InvalidArguments(format!(
                    "'steps' must be an integer in 1..={MAX_HISTORY_UNDO_STEPS}"
                )));
            }
            let is_undo = action == "undo";
            let mut applied_ids: Vec<u64> = Vec::with_capacity(steps);
            for _ in 0..steps {
                let res = if is_undo {
                    history.undo_tessel_change(scene, group_path.as_ref())
                } else {
                    history.redo_tessel_change(scene, group_path.as_ref())
                };
                match res {
                    Ok(cid) => applied_ids.push(cid.0),
                    Err(CoreError::EmptyHistory) if !applied_ids.is_empty() => break,
                    Err(e) => return Err(AiError::Core(e)),
                }
            }
            let tc = history.tessel_change_history();
            Ok(json!({
                "ok": true,
                "action": action,
                "group_path": group_path.as_ref().map(|g| g.as_str()),
                "steps_applied": applied_ids.len(),
                "change_ids": applied_ids,
                "active_turns": tc.active_turn_count(),
                "can_undo": tc.can_undo(),
                "can_redo": tc.can_redo(),
                "revision": scene.revision,
            }))
        }
        other => Err(AiError::InvalidArguments(format!(
            "unsupported tessel_change_history action '{other}'; expected inspect|undo|redo"
        ))),
    }
}
