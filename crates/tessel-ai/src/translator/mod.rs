mod causal;
mod character;
mod character_gait;
pub mod dispatch;
mod dynamics;
mod guards;
mod helpers;
mod mesh;
mod mesh_csg_uv;
mod mesh_deform_curve;
mod mesh_sculpt_sdf;
mod mesh_topology;
mod pixel;
mod project;
mod scene;
mod scene_anim;
mod spatial;
mod spatial_geometry;
mod tessel_change;
#[cfg(test)]
mod tests;
mod voxel;
pub(crate) mod walkthrough;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{mpsc, Mutex};

use serde_json::{json, Value};
use tessel_core::{GroupPath, HistoryStack, NodeId, SceneState};

use crate::change_session_store::TesselChangeSessionStore;
use crate::error::AiError;
use crate::mcp::McpProgressUpdate;
use crate::walkthrough_session::WalkthroughSessionStore;

/// Object-safe renderer callback type passed from MCP servers (`McpServer` headless or live GUI
/// HTTP worker) so composite batch calls (`scene_batch`, `tessel_change`) can execute
/// GPU-backed viewport render tools like `viewport_render_turntable_gif` cleanly.
pub type ViewportRenderFn<'f> = dyn FnMut(
        &str,
        &Value,
        &SceneState,
        &Path,
        Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError>
    + 'f;

/// Optional runtime services passed from MCP dispatch into translator handlers (`AR5`, `MG-01`).
#[derive(Default)]
pub(crate) struct TranslatorRuntime<'a, 'r, 'f> {
    pub change_sessions: Option<&'a Mutex<TesselChangeSessionStore>>,
    pub walkthrough_sessions: Option<&'a Mutex<WalkthroughSessionStore>>,
    pub progress_tx: Option<&'a mpsc::SyncSender<McpProgressUpdate>>,
    pub grouped_call_ctx: Option<(&'a str, &'a str)>,
    pub viewport_render: Option<&'r mut ViewportRenderFn<'f>>,
    pub session_mode: crate::mcp::McpSessionMode,
}

pub use dispatch::resolve_grouped_tool_call;
pub(crate) use helpers::canonical_export_dir_string;
pub use helpers::glob_match;

/// Tools that natively handle `node_name` / glob patterns directly (e.g. bulk operations or filters).
fn handles_node_name_natively(name: &str) -> bool {
    matches!(
        name,
        "scene_inspect"
            | "scene_list_nodes"
            | "scene_set_node_transform"
            | "set_node_transform"
            | "scene_delete_node"
            | "scene_set_node_visibility"
            | "scene_set_node_locked"
            | "scene_set_parent"
            | "scene_raycast"
            | "scene_snap_to_surface"
            | "scene_ground_node"
            | "scene_align_to_node"
            | "scene_check_overlaps"
            | "scene_measure_distance"
            | "scene_check_collision"
            | "scene_resolve_collision"
            | "scene_measure_angle"
            | "scene_align_angle"
            | "scene_measure_corners"
            | "scene_sweep_collision"
            | "scene_measure_geometry"
            | "scene_set_node_tint"
            | "scene_set_node_shading"
            | "scene_causal_trace"
            | "scene_causal_impact"
            | "project_prefab_save"
    )
}

/// Resolves `node_name` into `node_id` centrally so all single-node tools across
/// scene/mesh/voxel/pixel/character seamlessly accept `node_name` (exact or unique glob).
fn maybe_resolve_node_name_arg(
    tool_name: &str,
    args: &Value,
    scene: &SceneState,
) -> Result<Option<Value>, AiError> {
    if handles_node_name_natively(tool_name) {
        return Ok(None);
    }
    let Some(obj) = args.as_object() else {
        return Ok(None);
    };
    if !obj.get("node_name").is_some_and(|v| !v.is_null()) {
        return Ok(None);
    }
    let resolved = helpers::resolve_optional_single_node_id(args, "node_id", "node_name", scene)?;
    if let Some(id) = resolved {
        let mut patched = obj.clone();
        patched.insert("node_id".into(), json!(id.0));
        return Ok(Some(Value::Object(patched)));
    }
    Ok(None)
}

/// Translates an AI / MCP tool invocation into deterministic `Command` executions on `SceneState`.
pub fn execute_tool_call(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
) -> Result<Value, AiError> {
    execute_tool_call_with_modes(name, args, scene, history, allowed_export_dir, &[])
}

/// Translates an AI / MCP tool invocation with active `tool_modes` enforcement propagated into
/// composite tools such as `scene_batch`.
pub fn execute_tool_call_with_modes(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    tool_modes: &[crate::tools::ToolMode],
) -> Result<Value, AiError> {
    execute_tool_call_with_context(
        name,
        args,
        scene,
        history,
        allowed_export_dir,
        tool_modes,
        None,
    )
}

/// Translates an AI / MCP tool invocation with active `tool_modes` and optional authorized
/// workspace context (`W2`).
pub fn execute_tool_call_with_context(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    tool_modes: &[crate::tools::ToolMode],
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
) -> Result<Value, AiError> {
    execute_tool_call_with_context_and_group(
        name,
        args,
        scene,
        history,
        allowed_export_dir,
        tool_modes,
        active_workspace,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_tool_call_with_context_and_group(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    tool_modes: &[crate::tools::ToolMode],
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    explicit_group_path: Option<&GroupPath>,
) -> Result<Value, AiError> {
    execute_tool_call_with_runtime(
        name,
        args,
        scene,
        history,
        allowed_export_dir,
        tool_modes,
        active_workspace,
        explicit_group_path,
        TranslatorRuntime::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_tool_call_with_runtime(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    tool_modes: &[crate::tools::ToolMode],
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    explicit_group_path: Option<&GroupPath>,
    runtime: TranslatorRuntime<'_, '_, '_>,
) -> Result<Value, AiError> {
    let effective_dir = active_workspace
        .map(|ws| ws.root_dir.as_path())
        .unwrap_or(allowed_export_dir);
    // Layer-2 Progressive Disclosure: handle `<group>(action="describe", ...)` before node_name
    // resolution or mutating guards (read-only, always permitted in View Renderer mode) (`GS3`).
    if dispatch::is_describe_action_call(name, args) {
        return execute_describe_action(name, args, scene);
    }
    let grouped_call_ctx: Option<(&str, String)> = if dispatch::is_grouped_tool_name(name) {
        dispatch::extract_grouped_action(args)
            .or_else(|| (name == "tessel_change").then(|| "apply".to_string()))
            .map(|a| (name, a))
    } else {
        runtime.grouped_call_ctx.map(|(g, a)| (g, a.to_string()))
    };
    // Resolve action-dispatched grouped domain tools to their canonical legacy handler name and
    // normalized arguments BEFORE node_name resolution and centralized View Renderer / type_file guards.
    let grouped_buf = dispatch::resolve_grouped_tool_call(name, args)?;
    let legacy_norm_buf = if grouped_buf.is_none() {
        dispatch::normalize_legacy_tool_args(name, args)
    } else {
        None
    };
    let (name, args) = match grouped_buf.as_ref() {
        Some((legacy_name, legacy_args)) => (*legacy_name, legacy_args),
        None => (name, legacy_norm_buf.as_ref().unwrap_or(args)),
    };
    let resolved_buf = maybe_resolve_node_name_arg(name, args, scene)?;
    let args = resolved_buf.as_ref().unwrap_or(args);

    // DT2 (#21): Resolve optional direct `group_path` on creation tools (`pixel`, `voxel`,
    // `mesh_create`, `scene_lighting(add_light)` / `add_decal`) in `.tesselstudio` workspaces.
    let direct_group_path_buf: Option<GroupPath> =
        if crate::tools::supports_direct_group_path_arg(name) {
            match args.get("group_path") {
                None | Some(Value::Null) => None,
                Some(Value::String(raw)) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        return Err(AiError::InvalidArguments(
                            "'group_path' must be a non-empty GroupPath string".into(),
                        ));
                    }
                    let parsed = GroupPath::new(trimmed)?;
                    if let Some(ext) = explicit_group_path {
                        if ext != &parsed {
                            return Err(AiError::InvalidArguments(format!(
                                "conflicting 'group_path': '{}' vs '{}'",
                                ext.as_str(),
                                parsed.as_str()
                            )));
                        }
                    }
                    Some(parsed)
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'group_path' must be a string".into(),
                    ));
                }
            }
        } else {
            None
        };
    let effective_explicit_group_path = explicit_group_path.or(direct_group_path_buf.as_ref());

    // Centralized Studio Invariant Gate pre-checks (TS1): View Renderer lock, locked nodes/groups,
    // and group `type_file` contracts.
    guards::enforce_view_renderer_guard(name, args, scene)?;
    guards::enforce_locked_guard(name, args, scene, effective_explicit_group_path)?;
    let target_group =
        guards::enforce_type_file_guard(name, args, scene, effective_explicit_group_path)?;

    let should_sync_refs = !scene.render_refs.is_empty()
        && !guards::is_allowed_in_view_renderer(name, args)
        && !matches!(
            name,
            "project_import_module"
                | "project_link_module"
                | "project_reload_linked_modules"
                | "project_localize_module"
                | "project_new"
                | "project_open"
                | "project_convert_legacy"
                | "scene_create_studio_group"
                | "scene_set_group_type_file"
                | "scene_set_group_locked"
                | "scene_set_group_load_state"
                | "viewport_solo_group"
                | "viewport_set_section_plane"
                | "tessel_change"
                | "scene_batch"
        );
    let before_ids: BTreeSet<NodeId> = if should_sync_refs {
        scene.nodes.keys().copied().collect()
    } else {
        BTreeSet::new()
    };
    let touched_node_hint = if should_sync_refs {
        args.get("node_id")
            .or_else(|| args.get("target_node_id"))
            .and_then(Value::as_u64)
            .map(NodeId)
    } else {
        None
    };

    let should_mirror_direct_history = !history.is_in_diff_batch()
        && !matches!(
            name,
            "tessel_change"
                | "scene_batch"
                | "tessel_change_history"
                | "project_undo"
                | "project_redo"
                | "history_undo"
                | "history_redo"
                | "project_new"
                | "project_open"
                | "project_restore"
                | "project_convert_legacy"
        );
    let use_atomic_mutation_gate = should_mirror_direct_history
        && !history.is_in_rollback_batch()
        && !name.starts_with("workspace_")
        && (!guards::is_allowed_in_view_renderer(name, args) || name == "project_checkpoint");
    let seq_before = history.execute_seq();
    if use_atomic_mutation_gate {
        history.begin_rollback_batch(scene)?;
    }

    let result = if name == "tessel_change" {
        tessel_change::execute_tessel_change(
            args,
            scene,
            history,
            effective_dir,
            tool_modes,
            active_workspace,
            runtime.change_sessions,
            runtime.walkthrough_sessions,
            runtime.session_mode,
            runtime.viewport_render,
        )
    } else if name == "tessel_change_history" {
        tessel_change::execute_tessel_change_history(args, scene, history)
    } else if name.starts_with("workspace_") {
        crate::mcp::workspace::execute_workspace_tool(name, args, active_workspace)
    } else if matches!(
        name,
        "scene_raycast"
            | "scene_snap_to_surface"
            | "scene_ground_node"
            | "scene_align_to_node"
            | "scene_check_overlaps"
    ) {
        spatial::execute(name, args, scene, history, effective_dir)
    } else if spatial_geometry::is_spatial_geometry_tool(name) {
        spatial_geometry::execute(name, args, scene, history)
    } else if name.starts_with("voxel_") {
        voxel::execute(
            name,
            args,
            scene,
            history,
            effective_dir,
            active_workspace,
            target_group.as_ref(),
        )
    } else if name.starts_with("pixel_") {
        pixel::execute(
            name,
            args,
            scene,
            history,
            effective_dir,
            active_workspace,
            target_group.as_ref(),
        )
    } else if name.starts_with("mesh_") {
        mesh::execute(
            name,
            args,
            scene,
            history,
            effective_dir,
            active_workspace,
            target_group.as_ref(),
        )
    } else if scene_anim::is_scene_anim_tool(name) {
        scene_anim::execute(name, args, scene, history)
    } else if name.starts_with("character_") {
        character::execute(
            name,
            args,
            scene,
            history,
            effective_dir,
            active_workspace,
            target_group.as_ref(),
        )
    } else if name.starts_with("project_") {
        project::execute(
            name,
            args,
            scene,
            history,
            effective_dir,
            active_workspace,
            runtime.progress_tx,
            target_group.as_ref().or(explicit_group_path),
        )
    } else if name == "scene_causal_trace" {
        causal::execute_causal_trace(args, scene)
    } else if name == "scene_causal_impact" {
        causal::execute_causal_impact(args, scene, history)
    } else if name == "scene_apply_three_point_lighting" {
        mesh_deform_curve::execute_apply_three_point_lighting(
            args,
            scene,
            history,
            target_group.as_ref(),
        )
    } else if name == "scene_snap_modular_socket" {
        dynamics::execute_snap_modular_socket(args, scene, history)
    } else if name == "scene_evaluate_environment_dynamics" {
        dynamics::execute_evaluate_environment_dynamics(args)
    } else if walkthrough::is_walkthrough_tool(name) {
        walkthrough::execute(
            name,
            args,
            scene,
            effective_dir,
            active_workspace,
            runtime.walkthrough_sessions,
            runtime.viewport_render,
        )
    } else if name.starts_with("scene_")
        || name.starts_with("palette_")
        || name.starts_with("history_")
        || name == "viewport_set_shading_mode"
        || name == "viewport_set_grid"
        || name == "viewport_set_background"
        || name == "viewport_set_view_renderer"
        || name == "viewport_solo_group"
        || name == "viewport_set_section_plane"
        || name == "set_node_transform"
        || name == "camera_list_bookmarks"
    {
        scene::execute(
            name,
            args,
            scene,
            history,
            effective_dir,
            tool_modes,
            active_workspace,
            target_group.as_ref(),
            runtime.walkthrough_sessions,
            runtime.session_mode,
            runtime.viewport_render,
        )
    } else {
        match name {
            other if other.starts_with("camera_") => Err(AiError::InvalidArguments(
                "camera tools need the live GUI viewport (HTTP bridge); this headless session has no camera".into(),
            )),
            "viewport_set_preview" => Err(AiError::InvalidArguments(
                "viewport_set_preview needs the live GUI viewport (HTTP bridge)".into(),
            )),
            "viewport_render_turntable_gif" => {
                if let Some(hook) = runtime.viewport_render {
                    hook(name, args, scene, effective_dir, active_workspace)
                } else {
                    Err(AiError::InvalidArguments(
                        "viewport rendering tools are served by the MCP server itself (needs its own GPU); the Direct AI path has no renderer".into(),
                    ))
                }
            }
            "viewport_render_queue" => {
                if args.get("dry_run").and_then(Value::as_bool) == Some(true) {
                    crate::headless::plan_render_queue_dry_run_json(
                        scene,
                        effective_dir,
                        args,
                        active_workspace,
                    )
                } else if let Some(hook) = runtime.viewport_render {
                    hook(name, args, scene, effective_dir, active_workspace)
                } else {
                    Err(AiError::InvalidArguments(
                        "viewport_render_queue requires the MCP server GPU renderer (or pass dry_run=true to plan the queue headlessly)".into(),
                    ))
                }
            }
            "viewport_screenshot"
            | "viewport_screenshot_grid"
            | "viewport_render_bookmarks"
            | "viewport_screenshot_read_chunk" => Err(AiError::InvalidArguments(
                "viewport rendering tools are served by the MCP server itself (needs its own GPU); the Direct AI path has no renderer".into(),
            )),
            other => Err(AiError::UnknownTool(other.to_string())),
        }
    };

    let mut synced_groups = Vec::new();
    let result = match result {
        Ok(mut val) => {
            if let (Some(gp), Some(obj)) = (
                direct_group_path_buf.as_ref().or_else(|| {
                    (scene.is_studio_workspace()
                        && crate::tools::supports_direct_group_path_arg(name))
                    .then_some(())
                    .and(target_group.as_ref())
                }),
                val.as_object_mut(),
            ) {
                obj.entry("group_path".to_string())
                    .or_insert_with(|| json!(gp.as_str()));
            }
            if should_sync_refs {
                synced_groups = guards::sync_render_refs_after_tool(
                    name,
                    scene,
                    &before_ids,
                    target_group.as_ref(),
                    touched_node_hint,
                );
            }
            if use_atomic_mutation_gate {
                if let Err(inv_err) = guards::post_validate_studio_invariants(scene) {
                    let _ = history.rollback_batch(scene);
                    Err(inv_err)
                } else {
                    let seq_after = history.execute_seq();
                    if seq_after > seq_before {
                        history.coalesce_undo_since_seq(seq_before);
                    }
                    history.commit_rollback_batch(scene)?;
                    if seq_after > seq_before {
                        let inferred_group = target_group
                            .clone()
                            .or_else(|| synced_groups.first().cloned())
                            .or_else(|| {
                                let nid = val
                                    .get("node_id")
                                    .and_then(Value::as_u64)
                                    .map(NodeId)
                                    .or(touched_node_hint)?;
                                scene.group_path_for_node(nid).cloned()
                            });
                        let ts_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_millis() as u64);
                        history.record_undo_since_seq_to_tessel_change(
                            seq_before,
                            seq_after,
                            inferred_group,
                            ts_ms,
                        );
                    }
                    Ok(val)
                }
            } else {
                if should_mirror_direct_history && !history.is_in_diff_batch() {
                    let seq_after = history.execute_seq();
                    if seq_after > seq_before {
                        history.coalesce_undo_since_seq(seq_before);
                        let inferred_group = target_group
                            .clone()
                            .or_else(|| synced_groups.first().cloned())
                            .or_else(|| {
                                let nid = val
                                    .get("node_id")
                                    .and_then(Value::as_u64)
                                    .map(NodeId)
                                    .or(touched_node_hint)?;
                                scene.group_path_for_node(nid).cloned()
                            });
                        let ts_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_millis() as u64);
                        history.record_undo_since_seq_to_tessel_change(
                            seq_before,
                            seq_after,
                            inferred_group,
                            ts_ms,
                        );
                    }
                }
                Ok(val)
            }
        }
        Err(err) => {
            if use_atomic_mutation_gate {
                let _ = history.rollback_batch(scene);
            }
            Err(err)
        }
    };

    // GS4: Self-healing validation errors attach the compact action signature and describe pointer.
    match result {
        Err(AiError::InvalidArguments(msg)) => {
            if let Some((group, action)) = grouped_call_ctx {
                if !msg.contains("action=\"describe\"") {
                    if let Some(sig) = crate::tools::schema_registry::compact_action_signature(
                        group,
                        &action,
                        scene.standalone_asset_type_file_lock(),
                    ) {
                        return Err(AiError::InvalidArguments(format!(
                            "{msg} | Schema: {sig} | Call {group}(action=\"describe\", target_action=\"{action}\") for full JSON schema."
                        )));
                    }
                }
            }
            Err(AiError::InvalidArguments(msg))
        }
        other => other,
    }
}

pub(crate) fn execute_describe_action(
    group: &str,
    args: &Value,
    scene: &SceneState,
) -> Result<Value, AiError> {
    let flat = match args {
        Value::Object(m) => dispatch::flatten_grouped_args(m)?,
        _ => serde_json::Map::new(),
    };
    let compact = match flat.get("compact") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'compact' must be a boolean".into(),
            ));
        }
    };
    let tier = match flat.get("tier").or_else(|| flat.get("type_file")) {
        None | Some(Value::Null) => scene.standalone_asset_type_file_lock(),
        Some(Value::String(s)) => Some(tessel_core::GroupTypeFile::parse(s)?),
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'tier' must be a valid GroupTypeFile string".into(),
            ));
        }
    };

    if let Some(actions_val) = flat.get("actions").filter(|v| !v.is_null()) {
        let arr = actions_val.as_array().ok_or_else(|| {
            AiError::InvalidArguments("'actions' must be an array of action name strings".into())
        })?;
        let mut names = Vec::with_capacity(arr.len());
        for item in arr {
            let s = item.as_str().ok_or_else(|| {
                AiError::InvalidArguments("'actions' entries must be strings".into())
            })?;
            names.push(s.to_string());
        }
        return crate::tools::schema_registry::describe_actions_batch_with_options(
            group, &names, tier, compact,
        );
    }

    if let Some(target_val) = flat.get("target_action").filter(|v| !v.is_null()) {
        let target = target_val
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AiError::InvalidArguments("'target_action' must be a non-empty string".into())
            })?;
        return crate::tools::schema_registry::describe_action_with_options(
            group, target, tier, compact,
        );
    }

    crate::tools::schema_registry::describe_group_with_options(group, tier, compact)
}

/// Filtering, scoping, pagination, and verbosity options for `scene_inspect` / `scene_summary_json_with_options` (`B8`).
#[derive(Debug, Clone)]
pub struct SceneInspectOptions<'a> {
    /// `None` = all nodes, `Some(None)` = root-level nodes only, `Some(Some(pid))` = direct children of `pid`.
    pub parent_filter: Option<Option<tessel_core::NodeId>>,
    /// Optional exact name or glob pattern (`*`, `?`) to filter returned nodes.
    pub name_glob: Option<&'a str>,
    /// Optional modular `studio/ref` [`GroupPath`] to scope inspection to a single group (`B8`).
    pub group_path: Option<&'a GroupPath>,
    /// Optional maximum number of nodes to return in this page (`1..=500`, `B8`).
    pub limit: Option<usize>,
    /// 0-based pagination offset into the filtered node list (`B8`).
    pub offset: usize,
    /// When `false`, skips per-node `world_bounds` computation and relies on O(1) `studio/ref` `world_aabb` (`B8`).
    pub include_bounds: bool,
    /// Include `studio/ref` group summaries (`None` defaults to `true` when `scene.render_refs` is non-empty).
    pub include_groups: Option<bool>,
    /// When `true`, returns compact per-node summaries and omits verbose scene environment/lighting blocks.
    pub summary_only: bool,
    /// Active MCP session host mode (`live_gui` vs `headless`) (`ER3`, `#11`).
    pub session_mode: crate::mcp::McpSessionMode,
    /// Optional active walkthrough capsule telemetry summary (`WT2`, `#34`).
    pub walkthrough_summary: Option<Value>,
}

impl Default for SceneInspectOptions<'_> {
    fn default() -> Self {
        Self {
            parent_filter: None,
            name_glob: None,
            group_path: None,
            limit: None,
            offset: 0,
            include_bounds: true,
            include_groups: None,
            summary_only: false,
            session_mode: crate::mcp::McpSessionMode::Headless,
            walkthrough_summary: None,
        }
    }
}

pub fn scene_summary_json(scene: &SceneState) -> Value {
    scene_summary_json_with_options(scene, SceneInspectOptions::default())
}

fn render_ref_summary_json(scene: &SceneState, entry: &tessel_core::RenderRefEntry) -> Value {
    let eff_load = scene.effective_group_load_state(&entry.group_path);
    let mut obj = json!({
        "group_path": entry.group_path.as_str(),
        "type_file": entry.type_file.as_str(),
        "root_node_id": entry.root_node_id.map(|id| id.0),
        "member_count": entry.member_node_ids.len(),
        "zone_id": entry.zone_id,
        "connected_zones": entry.connected_zones,
        "world_aabb": {
            "min": entry.world_aabb[0],
            "max": entry.world_aabb[1],
        },
        "macro_landmark": entry.macro_landmark,
        "occluder_role": entry.occluder_role,
        "view_range_override": entry.view_range_override,
        "cast_shadow": entry.cast_shadow,
        "receive_shadow": entry.receive_shadow,
        "shadow_cull_distance_m": entry.shadow_cull_distance_m,
        "batching_mode": entry.batching_mode,
        "collision_profile": entry.collision_profile,
        "dirty": entry.dirty,
        "locked": entry.locked,
        "load_state": entry.load_state.as_str(),
        "effective_load_state": eff_load.as_str(),
        "has_evicted_payloads": scene.group_has_evicted_payloads(&entry.group_path),
    });
    if let Some(lm) = &entry.linked_module {
        obj["linked_module"] = json!({
            "source_path": lm.source_path,
            "source_hash": format!("{:016x}", lm.source_hash),
            "source_commit_seq": lm.source_commit_seq,
            "variant": lm.overrides.variant,
            "has_transform_override": lm.overrides.transform.is_some(),
            "visible_override": lm.overrides.visible,
            "has_material_override": lm.overrides.material_override.is_some(),
        });
    }
    obj
}

pub fn scene_summary_json_with_options(scene: &SceneState, opts: SceneInspectOptions<'_>) -> Value {
    let total_nodes = scene.nodes.len();
    let group_entry = opts.group_path.and_then(|gp| scene.render_refs.get(gp));

    let filtered_refs: Vec<&tessel_core::SceneNode> = scene
        .nodes
        .values()
        .filter(|n| match (opts.group_path, group_entry) {
            (Some(_), Some(entry)) => {
                entry.member_node_ids.contains(&n.id) || entry.root_node_id == Some(n.id)
            }
            (Some(_), None) => false,
            (None, _) => true,
        })
        .filter(|n| match opts.parent_filter {
            None => true,
            Some(expected_parent) => n.parent == expected_parent,
        })
        .filter(|n| match opts.name_glob {
            None => true,
            Some(pat) => {
                if pat.contains('*') || pat.contains('?') {
                    glob_match(pat, &n.name)
                } else {
                    n.name == pat
                }
            }
        })
        .collect();

    let filtered_nodes = filtered_refs.len();
    let page_iter = filtered_refs.into_iter().skip(opts.offset);
    let page_refs: Vec<&tessel_core::SceneNode> = match opts.limit {
        Some(lim) => page_iter.take(lim).collect(),
        None => page_iter.collect(),
    };

    // Only build/access cached WorldMatrixTable when per-node world_bounds are requested (`B8`).
    let world_table = opts.include_bounds.then(|| scene.cached_world_matrices());

    let nodes: Vec<Value> = page_refs
        .into_iter()
        .map(|n| {
            let world_bounds = world_table.and_then(|table| {
                scene
                    .node_world_bounds_with_table(n.id, table)
                    .map(|(wmin, wmax)| {
                        json!({
                            "min": wmin.to_array(),
                            "max": wmax.to_array()
                        })
                    })
            });
            if opts.summary_only {
                let mut obj = json!({
                    "id": n.id.0,
                    "name": n.name,
                    "kind": format!("{:?}", n.kind),
                    "visible": n.visible,
                    "locked": scene.is_node_locked(n.id),
                    "parent": n.parent.map(|p| p.0),
                });
                if let Some(wb) = world_bounds {
                    obj["world_bounds"] = wb;
                }
                match n.kind {
                    tessel_core::NodeKind::VoxelVolume => {
                        obj["voxels"] = json!(scene
                            .voxel_volumes
                            .get(&n.id)
                            .map_or(0, |v| v.voxel_count()));
                    }
                    tessel_core::NodeKind::PolyMesh => {
                        obj["triangles"] = json!(scene
                            .lowpoly_meshes
                            .get(&n.id)
                            .map_or(0, |m| m.triangle_count()));
                    }
                    tessel_core::NodeKind::PixelCanvas => {
                        if let Some(c) = scene.pixel_canvases.get(&n.id) {
                            obj["width"] = json!(c.width);
                            obj["height"] = json!(c.height);
                            obj["active_frame"] = json!(c.active_frame);
                            obj["frames"] = json!(c.frames.len());
                        } else {
                            obj["frames"] = json!(0);
                        }
                    }
                    tessel_core::NodeKind::Light => {
                        if let Some(light) = scene.scene_lights.get(&n.id) {
                            obj["light_kind"] = json!(light.kind.as_str());
                            obj["intensity"] = json!(light.intensity);
                            obj["enabled"] = json!(light.enabled);
                        }
                    }
                    tessel_core::NodeKind::Decal => {
                        if let Some(decal) = scene.decals.get(&n.id) {
                            obj["preset"] = json!(decal.preset.as_str());
                            obj["opacity"] = json!(decal.opacity);
                            obj["blend_mode"] = json!(decal.blend_mode.as_str());
                            obj["enabled"] = json!(decal.enabled);
                        }
                    }
                    _ => {}
                }
                return obj;
            }
            let detail = match n.kind {
                tessel_core::NodeKind::VoxelVolume => {
                    let count = scene
                        .voxel_volumes
                        .get(&n.id)
                        .map_or(0, |v| v.voxel_count());
                    json!({ "voxels": count })
                }
                tessel_core::NodeKind::PolyMesh => {
                    if let Some(m) = scene.lowpoly_meshes.get(&n.id) {
                        if opts.include_bounds {
                            let (bmin, bmax) = m.bounds();
                            json!({
                                "triangles": m.triangle_count(),
                                "faces": m.faces.len(),
                                "bounds": { "min": bmin.to_array(), "max": bmax.to_array() }
                            })
                        } else {
                            json!({
                                "triangles": m.triangle_count(),
                                "faces": m.faces.len()
                            })
                        }
                    } else {
                        json!({ "triangles": 0, "faces": 0 })
                    }
                }
                tessel_core::NodeKind::PixelCanvas => {
                    if let Some(c) = scene.pixel_canvases.get(&n.id) {
                        json!({
                            "width": c.width,
                            "height": c.height,
                            "active_frame": c.active_frame,
                            "frames": c.frames.len()
                        })
                    } else {
                        json!({ "width": 0, "height": 0, "active_frame": 0, "frames": 0 })
                    }
                }
                tessel_core::NodeKind::Light => {
                    if let Some(light) = scene.scene_lights.get(&n.id) {
                        json!({
                            "light_kind": light.kind.as_str(),
                            "color": light.color,
                            "intensity": light.intensity,
                            "range": light.range,
                            "inner_cone_deg": light.inner_cone_deg,
                            "outer_cone_deg": light.outer_cone_deg,
                            "enabled": light.enabled
                        })
                    } else {
                        json!({})
                    }
                }
                tessel_core::NodeKind::Decal => {
                    if let Some(decal) = scene.decals.get(&n.id) {
                        json!({
                            "preset": decal.preset.as_str(),
                            "texture_id": decal.texture_id,
                            "box_extents": decal.box_extents,
                            "color": decal.color,
                            "opacity": decal.opacity,
                            "blend_mode": decal.blend_mode.as_str(),
                            "normal_fade": decal.normal_fade,
                            "seed": decal.seed,
                            "enabled": decal.enabled
                        })
                    } else {
                        json!({})
                    }
                }
                _ => json!({}),
            };
            let (skinned, rig_id) = if matches!(
                n.kind,
                tessel_core::NodeKind::VoxelVolume | tessel_core::NodeKind::PolyMesh
            ) {
                match scene.should_skin_node_with_active_rig(n.id) {
                    Some((rid, _)) => (Some(true), rid),
                    None if scene.character_rig.is_some() || !scene.scoped_rigs.is_empty() => {
                        (Some(false), None)
                    }
                    None => (None, None),
                }
            } else {
                (None, None)
            };
            let node_tf = scene.resolve_node_type_file(n.id);
            let mut obj = json!({
                "id": n.id.0,
                "name": n.name,
                "kind": n.kind.entity_label_for_tier(Some(node_tf)),
                "type_file": node_tf.as_str(),
                "visible": n.visible,
                "locked": scene.is_node_locked(n.id),
                "effectively_locked": scene.is_node_effectively_locked(n.id),
                "skinned": skinned,
                "parent": n.parent.map(|p| p.0),
                "position": n.transform.translation.to_array(),
                "scale": n.transform.scale.to_array(),
                "stats": detail
            });
            if let Some(rid) = rig_id {
                obj["rig_id"] = json!(rid);
            }
            if let Some(wb) = world_bounds {
                obj["world_bounds"] = wb;
            }
            obj
        })
        .collect();

    let returned_nodes = nodes.len();
    let has_more = opts.offset.saturating_add(returned_nodes) < filtered_nodes;
    let next_offset = has_more.then_some(opts.offset.saturating_add(returned_nodes));
    let include_groups = opts.include_groups.unwrap_or(!scene.render_refs.is_empty());
    let groups_json: Option<Vec<Value>> = include_groups.then(|| match opts.group_path {
        Some(gp) => scene
            .render_refs
            .get(gp)
            .map(|e| vec![render_ref_summary_json(scene, e)])
            .unwrap_or_default(),
        None => scene
            .render_refs
            .values()
            .map(|e| render_ref_summary_json(scene, e))
            .collect(),
    });
    let is_paginated_or_scoped =
        opts.limit.is_some() || opts.offset > 0 || opts.group_path.is_some();

    let active_tf = opts
        .group_path
        .and_then(|gp| scene.render_refs.get(gp))
        .map(|e| e.type_file)
        .unwrap_or_else(|| scene.active_type_file());
    let active_mode_label = scene.active_mode.label_for_tier(Some(active_tf));
    let workspace_kind = if scene.is_studio_workspace() {
        "tesselstudio"
    } else {
        "tessel"
    };

    if opts.summary_only {
        let mut out = json!({
            "session_mode": opts.session_mode.as_str(),
            "workspace_kind": workspace_kind,
            "active_mode": active_mode_label,
            "type_file": active_tf.as_str(),
            "max_triangles_per_mesh": active_tf.max_triangles_per_mesh(),
            "revision": scene.revision,
            "selected_node": scene.selected_node.map(|n| n.0),
            "view_renderer": scene.view_renderer,
            "total_nodes": total_nodes,
            "filtered_nodes": filtered_nodes,
            "returned_nodes": returned_nodes,
            "offset": opts.offset,
            "has_more": has_more,
            "next_offset": next_offset,
            "nodes": nodes
        });
        if let Some(lim) = opts.limit {
            out["limit"] = json!(lim);
        }
        if let Some(gp) = opts.group_path {
            out["group_path"] = json!(gp.as_str());
        }
        if let Some(groups) = groups_json {
            out["groups"] = json!(groups);
        }
        if let Some(wt) = opts.walkthrough_summary {
            out["walkthrough"] = wt;
        }
        sanitize_f32_json_value(&mut out);
        return out;
    }

    let animations: Vec<Value> = scene
        .character_rig
        .as_ref()
        .map(|rig| {
            rig.animations
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    json!({
                        "index": i,
                        "name": c.name,
                        "duration_secs": c.duration_secs,
                        "channels": c.channels.len()
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let mut out = json!({
        "session_mode": opts.session_mode.as_str(),
        "workspace_kind": workspace_kind,
        "active_mode": active_mode_label,
        "type_file": active_tf.as_str(),
        "max_triangles_per_mesh": active_tf.max_triangles_per_mesh(),
        "revision": scene.revision,
        "selected_node": scene.selected_node.map(|n| n.0),
        "shading_mode": scene.shading_mode,
        "draft_mode": scene.draft_mode,
        "view_renderer": scene.view_renderer,
        "solo_group": scene.solo_group.as_ref().map(|g| g.as_str()),
        "section_plane": scene.section_plane,
        "studio_render_config": scene.studio_render_config,
        "light_azimuth_deg": scene.light_azimuth.to_degrees(),
        "light_elevation_deg": scene.light_elevation.to_degrees(),
        "environment": scene.environment,
        "lighting": scene.lighting,
        "post_process": scene.post_process,
        "sumie": scene.sumie,
        "has_character_rig": scene.character_rig.is_some(),
        "animations": animations,
        "nodes": nodes
    });
    if is_paginated_or_scoped {
        out["total_nodes"] = json!(total_nodes);
        out["filtered_nodes"] = json!(filtered_nodes);
        out["returned_nodes"] = json!(returned_nodes);
        out["offset"] = json!(opts.offset);
        out["has_more"] = json!(has_more);
        out["next_offset"] = json!(next_offset);
        if let Some(lim) = opts.limit {
            out["limit"] = json!(lim);
        }
        if let Some(gp) = opts.group_path {
            out["group_path"] = json!(gp.as_str());
        }
    }
    if let Some(groups) = groups_json {
        out["groups"] = json!(groups);
    }
    if !scene.group_palettes.is_empty() {
        let gp_names: Vec<&str> = scene.group_palettes.keys().map(|g| g.as_str()).collect();
        out["group_palettes"] = json!(gp_names);
    }
    if !scene.studio_scenarios.is_empty() {
        let sc_names: Vec<&str> = scene
            .studio_scenarios
            .scenarios
            .keys()
            .map(String::as_str)
            .collect();
        out["studio_scenarios"] = json!({
            "active_scenario": scene.studio_scenarios.active_scenario,
            "scenarios": sc_names
        });
    }
    if !scene.scoped_rigs.is_empty() {
        let rigs: Vec<Value> = scene
            .scoped_rigs
            .values()
            .map(|sr| {
                json!({
                    "rig_id": sr.rig_id,
                    "group_path": sr.group_path.as_str(),
                    "bones": sr.rig.bones.len(),
                    "clips": sr.rig.animations.len(),
                    "playback_time": sr.rig.playback_time
                })
            })
            .collect();
        out["scoped_rigs"] = json!(rigs);
    }
    if !scene.master_sequencer.is_empty() {
        out["master_sequencer"] = json!({
            "playback_time": scene.master_sequencer.playback_time,
            "playing": scene.master_sequencer.playing,
            "duration_secs": scene.master_sequencer.duration_secs,
            "track_count": scene.master_sequencer.tracks.len()
        });
    }
    if let Some(wt) = opts.walkthrough_summary {
        out["walkthrough"] = wt;
    }
    sanitize_f32_json_value(&mut out);
    out
}

/// Replaces `f32 -> f64` binary-cast float noise (e.g. `0.11999999731779099` for `0.12_f32`)
/// with the shortest exact decimal representation of the originating `f32` (`0.12`), eliminating
/// JSON payload bloat while preserving exact `f32` roundtrip fidelity (`#12`).
pub(crate) fn sanitize_f32_json_value(val: &mut Value) {
    match val {
        Value::Number(num) => {
            if !num.is_i64() && !num.is_u64() {
                if let Some(f) = num.as_f64() {
                    if f.is_finite() {
                        let f32_val = f as f32;
                        if f64::from(f32_val) == f {
                            let clean = if f32_val == 0.0 {
                                0.0_f64
                            } else {
                                f32_val.to_string().parse::<f64>().unwrap_or(f)
                            };
                            if let Some(clean_num) = serde_json::Number::from_f64(clean) {
                                *num = clean_num;
                            }
                        }
                    }
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                sanitize_f32_json_value(item);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                sanitize_f32_json_value(item);
            }
        }
        _ => {}
    }
}

pub fn palette_summary_json(scene: &SceneState) -> Value {
    let colors: Vec<Value> = scene
        .palette
        .iter()
        .map(|(idx, e)| {
            json!({
                "index": idx.get(),
                "name": e.name,
                "hex": format!("#{:02X}{:02X}{:02X}", e.color.r, e.color.g, e.color.b),
                "alpha": e.color.a,
                "rgba": [e.color.r, e.color.g, e.color.b, e.color.a],
                "roughness": e.roughness,
                "metallic": e.metallic,
                "emissive": e.emissive,
                "transmission": e.transmission,
                "ior": e.ior,
                "thin_walled": e.thin_walled,
                "wrap_sss_strength": e.wrap_sss_strength,
                "sss_tint": e.sss_tint,
                "fresnel_fade_power": e.fresnel_fade_power,
                "dissolve_noise_scale": e.dissolve_noise_scale,
                "dissolve_threshold": e.dissolve_threshold,
                "dissolve_edge_width": e.dissolve_edge_width,
                "dissolve_edge_color": e.dissolve_edge_color,
                "dissolve_edge_intensity": e.dissolve_edge_intensity
            })
        })
        .collect();
    let mut out = json!({ "colors": colors });
    sanitize_f32_json_value(&mut out);
    out
}
