use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use tessel_ai::LiveMcpServerHandle;
use tessel_core::{HistoryStack, SceneState};

use crate::mcp_render_worker::McpRenderJob;
use crate::tabs::TabSession;

use super::camera_mcp::{
    apply_live_screenshot_preview_default, handle_camera_tool_call_with_aspect,
    parse_camera_snap_from, select_camera_target,
};
use super::state::StudioState;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct McpPollOutcome {
    pub(super) request_redraw: bool,
}

#[derive(Clone, Copy)]
struct McpPollContext {
    now: Instant,
    viewport_size: (u32, u32),
    viewport_aspect: f32,
    pixels_per_point: f32,
}

fn timeout_reply(payload: &serde_json::Value) -> serde_json::Value {
    let req_id = payload
        .get("id")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let raw_tool_name = payload
        .get("params")
        .and_then(|p| p.get("name").or_else(|| p.get("uri")))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("mcp");
    let tool_name: String = raw_tool_name
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let tool_name = if tool_name.is_empty() {
        "mcp".to_string()
    } else {
        tool_name
    };
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "error": {
            "code": -32001,
            "message": format!("MCP request '{tool_name}' timed out before studio dispatch"),
            "data": {
                "ok": false,
                "code": "TIMEOUT",
                "tool": tool_name,
                "hint": "Retry shortly or reduce scene/render complexity."
            }
        }
    })
}

fn mcp_tool_result_reply(
    req_id: serde_json::Value,
    res: Result<serde_json::Value, tessel_ai::AiError>,
) -> serde_json::Value {
    let result = match res {
        Ok(val) => serde_json::json!({
            "content": [{ "type": "text", "text": val.to_string() }],
            "isError": false
        }),
        Err(err) => serde_json::json!({
            "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
            "isError": true
        }),
    };
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "result": result,
    })
}

fn validate_live_intercept(
    payload: &serde_json::Value,
    req_id: &serde_json::Value,
    call_name: &str,
    tool_modes: &[tessel_ai::ToolMode],
) -> Option<serde_json::Value> {
    if let Err(err) = tessel_ai::check_tool_mode_allowed(call_name, tool_modes) {
        return Some(serde_json::json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                "isError": true
            }
        }));
    }
    let raw_args = payload.get("params").and_then(|p| p.get("arguments"));
    if !matches!(
        raw_args,
        None | Some(serde_json::Value::Null) | Some(serde_json::Value::Object(_))
    ) {
        return Some(serde_json::json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32602, "message": "Invalid params: 'arguments' must be a JSON object" }
        }));
    }
    None
}

impl StudioState {
    pub(super) fn poll_live_mcp(
        &mut self,
        now: Instant,
        viewport_size: (u32, u32),
        pixels_per_point: f32,
        mut dispatch_render: impl FnMut(McpRenderJob),
    ) -> McpPollOutcome {
        const MAX_MCP_REQS_PER_POLL: usize = 8;
        let mut outcome = McpPollOutcome::default();
        if self.mcp.server.is_none() {
            return outcome;
        }
        let poll_ctx = McpPollContext {
            now,
            viewport_size,
            viewport_aspect: viewport_size.0.max(1) as f32 / viewport_size.1.max(1) as f32,
            pixels_per_point,
        };
        let mut processed = 0usize;
        while processed < MAX_MCP_REQS_PER_POLL {
            let Some(req) = self.mcp.server.as_ref().and_then(|h| h.rx.try_recv().ok()) else {
                break;
            };
            processed += 1;
            if req.cancelled.load(Ordering::Acquire) {
                continue;
            }
            if Instant::now() >= req.deadline {
                let _ = req.reply_tx.send(Some(timeout_reply(&req.payload)));
                continue;
            }
            self.process_single_mcp_request(req, poll_ctx, &mut dispatch_render, &mut outcome);
        }
        outcome
    }

    fn process_single_mcp_request(
        &mut self,
        req: tessel_ai::LiveMcpRequest,
        poll_ctx: McpPollContext,
        dispatch_render: &mut impl FnMut(McpRenderJob),
        outcome: &mut McpPollOutcome,
    ) {
        let method = req
            .payload
            .get("method")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string();
        if method.starts_with("notifications/") {
            let _ = req.reply_tx.send(None);
            return;
        }
        let is_tools_call = method == "tools/call";
        let call_name = if is_tools_call {
            req.payload
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string()
        } else {
            String::new()
        };
        let req_id = req
            .payload
            .get("id")
            .cloned()
            .unwrap_or(serde_json::Value::Null);

        let active_ws_entry =
            match tessel_ai::extract_body_workspace_id(&req.payload).and_then(|body_ws| {
                tessel_ai::resolve_workspace(
                    req.workspace_id.as_deref(),
                    body_ws.as_deref(),
                    &self.settings.workspaces,
                )
            }) {
                Ok(ws_opt) => ws_opt.cloned(),
                Err(err) => {
                    tessel_ai::mcp::log_workspace_auth_failure(&err);
                    let err_reply = if is_tools_call {
                        mcp_tool_result_reply(req_id, Err(err))
                    } else {
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "error": {
                                "code": -32002,
                                "message": err.to_string(),
                                "data": err.to_structured_json()
                            }
                        })
                    };
                    let _ = req.reply_tx.send(Some(err_reply));
                    return;
                }
            };

        if let Some(resp) = self.try_handle_stateless_mcp(
            &req,
            &method,
            is_tools_call,
            &call_name,
            active_ws_entry.as_ref(),
        ) {
            let _ = req.reply_tx.send(resp);
            return;
        }

        let is_live_camera =
            call_name.starts_with("camera_") && call_name != "camera_list_bookmarks";
        let is_render_tool = matches!(
            call_name.as_str(),
            "viewport_screenshot"
                | "viewport_screenshot_grid"
                | "viewport_render_bookmarks"
                | "viewport_render_queue"
                | "viewport_render_turntable_gif"
        );
        let is_workspace_gui_load = call_name == "workspace_load_to_gui";
        let is_live_intercept = is_live_camera
            || call_name == "viewport_set_preview"
            || call_name == "viewport_screenshot_read_chunk"
            || is_render_tool
            || is_workspace_gui_load;

        if is_live_intercept {
            if let Some(err_reply) = validate_live_intercept(
                &req.payload,
                &req_id,
                &call_name,
                &self.dialogs.mcp_dialog.tool_modes,
            ) {
                let _ = req.reply_tx.send(Some(err_reply));
                return;
            }
        }

        if is_workspace_gui_load {
            let reply = self.handle_workspace_load_to_gui(
                &req.payload,
                req_id,
                active_ws_entry.as_ref(),
                outcome,
            );
            let _ = req.reply_tx.send(Some(reply));
            return;
        }

        let effective_export_dir = active_ws_entry
            .as_ref()
            .map(|w| w.root_dir.clone())
            .unwrap_or_else(|| self.dialogs.export_dialog.output_dir.clone());
        let target_ws_id = active_ws_entry.as_ref().map(|w| w.id.as_str());
        let (target_tab, is_active_tab, created_new_tab) = match self
            .tabs
            .resolve_mcp_target_tab_mut(target_ws_id)
        {
            Ok(triple) => triple,
            Err(msg) => {
                let err_reply = if is_tools_call {
                    mcp_tool_result_reply(req_id, Err(tessel_ai::AiError::InvalidArguments(msg)))
                } else {
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": { "code": -32003, "message": msg }
                    })
                };
                let _ = req.reply_tx.send(Some(err_reply));
                return;
            }
        };
        if created_new_tab {
            outcome.request_redraw = true;
        }

        let wants_preview = method == "resources/read"
            && req
                .payload
                .get("params")
                .and_then(|p| p.get("uri"))
                .and_then(|u| u.as_str())
                == Some("tessel://viewport/preview");
        if wants_preview && is_active_tab {
            if self.mcp.debouncer.flush() {
                outcome.request_redraw = true;
            }
            dispatch_render(McpRenderJob::PreviewResource {
                req_id,
                scene: Box::new(target_tab.scene.clone()),
                camera_3d: target_tab.camera_3d_target.unwrap_or(target_tab.camera_3d),
                camera_2d: target_tab.camera_2d,
                width: poll_ctx.viewport_size.0.max(16),
                height: poll_ctx.viewport_size.1.max(16),
                pixels_per_point: poll_ctx.pixels_per_point,
                render_preview: target_tab.render_preview,
                light_azimuth: target_tab.display_light_azimuth,
                light_elevation: target_tab.display_light_elevation,
                reply_tx: req.reply_tx,
                cancelled: req.cancelled,
                deadline: req.deadline,
            });
            return;
        }

        if is_live_camera {
            let reply = handle_live_camera_mcp(
                &req.payload,
                req_id,
                &call_name,
                target_tab,
                is_active_tab,
                poll_ctx.viewport_aspect,
                outcome,
            );
            let _ = req.reply_tx.send(Some(reply));
            return;
        }
        if call_name == "viewport_set_preview" {
            let reply = handle_viewport_set_preview(
                &req.payload,
                req_id,
                target_tab,
                is_active_tab,
                outcome,
            );
            let _ = req.reply_tx.send(Some(reply));
            return;
        }
        if call_name == "viewport_screenshot_read_chunk" {
            handle_live_chunk_read(req, req_id, target_tab, target_ws_id, dispatch_render);
            return;
        }
        if is_render_tool {
            if is_active_tab && self.mcp.debouncer.flush() {
                outcome.request_redraw = true;
            }
            dispatch_live_render_tool(
                req,
                req_id,
                &call_name,
                target_tab,
                effective_export_dir,
                active_ws_entry,
                dispatch_render,
            );
            if is_active_tab {
                outcome.request_redraw = true;
            }
            return;
        }

        let resp = self.dispatch_scene_mcp_tool(
            &req,
            &call_name,
            is_active_tab,
            active_ws_entry.as_ref(),
            poll_ctx.now,
            dispatch_render,
            outcome,
        );
        let _ = req.reply_tx.send(resp);
    }

    fn try_handle_stateless_mcp(
        &mut self,
        req: &tessel_ai::LiveMcpRequest,
        method: &str,
        is_tools_call: bool,
        call_name: &str,
        active_ws_entry: Option<&tessel_io::WorkspaceEntry>,
    ) -> Option<Option<serde_json::Value>> {
        let read_uri = if method == "resources/read" {
            req.payload
                .get("params")
                .and_then(|p| p.get("uri"))
                .and_then(serde_json::Value::as_str)
        } else {
            None
        };
        let is_tools_schema_resource = read_uri
            .is_some_and(|uri| uri == "tessel://tools" || uri.starts_with("tessel://tools/"));
        let is_tier_aware_stateless = method == "tools/list" || is_tools_schema_resource;
        let is_stateless = matches!(
            method,
            "initialize" | "tools/list" | "resources/list" | "prompts/list" | "prompts/get"
        ) || (!is_tools_call && method != "resources/read")
            || (method == "resources/read"
                && (read_uri == Some("tessel://recipes/scene_batch") || is_tools_schema_resource))
            || (is_tools_call
                && matches!(
                    call_name,
                    "workspace_verify"
                        | "workspace_mkdir"
                        | "workspace_move_file"
                        | "workspace_list_files"
                ));
        if !is_stateless {
            return None;
        }
        let target_ws_id = active_ws_entry.map(|w| w.id.as_str());
        let dispatch_opts = tessel_ai::McpDispatchOptions {
            preview_png: None,
            tool_modes: &self.dialogs.mcp_dialog.tool_modes,
            workspaces: &self.settings.workspaces,
            header_workspace_id: req.workspace_id.as_deref(),
            is_background_tab: false,
            change_sessions: None,
            progress_tx: req.progress_tx.as_ref(),
            session_mode: tessel_ai::McpSessionMode::LiveGui,
        };
        let resp = if is_tier_aware_stateless {
            if let Some(tab) = self.tabs.find_mcp_target_tab_mut(target_ws_id) {
                tessel_ai::dispatch_mcp_message_with_options(
                    &req.payload,
                    &mut tab.scene,
                    &mut tab.history,
                    &self.dialogs.export_dialog.output_dir,
                    dispatch_opts,
                )
            } else {
                let mut dummy_scene = SceneState::new();
                let mut dummy_history = HistoryStack::new();
                tessel_ai::dispatch_mcp_message_with_options(
                    &req.payload,
                    &mut dummy_scene,
                    &mut dummy_history,
                    &self.dialogs.export_dialog.output_dir,
                    dispatch_opts,
                )
            }
        } else {
            let mut dummy_scene = SceneState::new();
            let mut dummy_history = HistoryStack::new();
            tessel_ai::dispatch_mcp_message_with_options(
                &req.payload,
                &mut dummy_scene,
                &mut dummy_history,
                &self.dialogs.export_dialog.output_dir,
                dispatch_opts,
            )
        };
        Some(resp)
    }

    fn handle_workspace_load_to_gui(
        &mut self,
        payload: &serde_json::Value,
        req_id: serde_json::Value,
        active_ws_entry: Option<&tessel_io::WorkspaceEntry>,
        outcome: &mut McpPollOutcome,
    ) -> serde_json::Value {
        let args = payload
            .get("params")
            .and_then(|p| p.get("arguments"))
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let load_res = (|| -> Result<serde_json::Value, tessel_ai::AiError> {
            let ws = active_ws_entry.ok_or(tessel_ai::AiError::WorkspaceRequired)?;
            let raw_path = args
                .get("path")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    tessel_ai::AiError::InvalidArguments("missing string 'path'".into())
                })?;
            let new_tab = match args.get("new_tab") {
                None | Some(serde_json::Value::Null) => false,
                Some(serde_json::Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(tessel_ai::AiError::InvalidArguments(
                        "'new_tab' must be a boolean".into(),
                    ));
                }
            };
            let resolved = tessel_ai::validate_workspace_load_path(ws, raw_path)?;
            let loaded = tessel_io::load_tessel_project(&resolved)?;
            let node_count = loaded.nodes.len();
            let has_rig = loaded.character_rig.is_some();
            self.finalize_active_tab_interactions(None);
            let tab_id = self
                .tabs
                .load_workspace_file_to_gui(&ws.id, resolved.clone(), loaded, new_tab)
                .map_err(tessel_ai::AiError::InvalidArguments)?;
            self.dialogs.quick_start.open = false;
            self.reset_transient_ui_state();
            self.dialogs.new_project_kind = self.tabs.active().inferred_project_kind();
            outcome.request_redraw = true;
            let rel_path = tessel_ai::mcp::workspace::rel_display(&ws.root_dir, &resolved);
            tracing::info!(
                action = "workspace_load_to_gui",
                workspace_name = %ws.name,
                tab_id = tab_id.0,
                "Loaded workspace project into GUI tab"
            );
            Ok(serde_json::json!({
                "ok": true,
                "tab_id": tab_id.0,
                "workspace_name": ws.name,
                "path": rel_path,
                "node_count": node_count,
                "has_character_rig": has_rig
            }))
        })();
        if let Err(err) = &load_res {
            tessel_ai::mcp::log_workspace_auth_failure(err);
        }
        mcp_tool_result_reply(req_id, load_res)
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_scene_mcp_tool(
        &mut self,
        req: &tessel_ai::LiveMcpRequest,
        call_name: &str,
        is_active_tab: bool,
        active_ws_entry: Option<&tessel_io::WorkspaceEntry>,
        now: Instant,
        dispatch_render: &mut impl FnMut(McpRenderJob),
        outcome: &mut McpPollOutcome,
    ) -> Option<serde_json::Value> {
        let effective_export_dir = active_ws_entry
            .map(|w| w.root_dir.clone())
            .unwrap_or_else(|| self.dialogs.export_dialog.output_dir.clone());
        let target_ws_id = active_ws_entry.map(|w| w.id.as_str());
        let prev_walkthrough_snap = if is_active_tab {
            self.sync_active_gui_walkthrough_to_session();
            self.snapshot_active_walkthrough_session()
        } else {
            None
        };
        let (target_tab, _, _) = self.tabs.resolve_mcp_target_tab_mut(target_ws_id).ok()?;
        let prev_uid = target_tab.scene.scene_uid();
        let prev_rev = target_tab.scene.revision;
        let prev_dirty = target_tab.scene.dirty_viewport;
        let prev_vr = target_tab.scene.view_renderer;
        let prev_tab_dirty = target_tab.is_dirty();
        let chunk_store = Arc::clone(&target_tab.mcp_chunk_store);
        let progress_tx = req.progress_tx.clone();
        let cancelled = Arc::clone(&req.cancelled);
        let deadline = req.deadline;
        let mut render_hook = |tool_name: &str,
                               tool_args: &serde_json::Value,
                               scene_ref: &SceneState,
                               export_dir: &std::path::Path,
                               ws_opt: Option<&tessel_io::WorkspaceEntry>|
         -> Result<serde_json::Value, tessel_ai::AiError> {
            let (oneshot_tx, oneshot_rx) = std::sync::mpsc::channel();
            dispatch_render(McpRenderJob::OffscreenRender {
                req_id: serde_json::json!(0),
                tool_name: tool_name.to_string(),
                scene: Box::new(scene_ref.clone()),
                export_dir: export_dir.to_path_buf(),
                args: tool_args.clone(),
                chunk_store: Arc::clone(&chunk_store),
                active_ws: ws_opt.cloned(),
                base_cam: None,
                reply_tx: oneshot_tx,
                progress_tx: progress_tx.clone(),
                cancelled: Arc::clone(&cancelled),
                deadline,
            });
            let wait = deadline.saturating_duration_since(Instant::now());
            match oneshot_rx.recv_timeout(wait) {
                Ok(Some(reply)) => {
                    if let Some(err_obj) = reply.get("error") {
                        let msg = err_obj
                            .get("message")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("live MCP render worker error");
                        return Err(tessel_ai::AiError::RendererUnavailable(msg.to_string()));
                    }
                    let res = reply.get("result").unwrap_or(&serde_json::Value::Null);
                    let is_err = res
                        .get("isError")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    if !is_err
                        && matches!(
                            tool_name,
                            "viewport_screenshot"
                                | "viewport_screenshot_grid"
                                | "viewport_render_bookmarks"
                                | "viewport_render_queue"
                        )
                    {
                        return Ok(res
                            .get("content")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!([])));
                    }
                    let text = res
                        .get("content")
                        .and_then(serde_json::Value::as_array)
                        .and_then(|arr| arr.first())
                        .and_then(|item| item.get("text"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("{}");
                    let parsed: serde_json::Value = serde_json::from_str(text)
                        .unwrap_or_else(|_| serde_json::json!({ "ok": !is_err, "text": text }));
                    if is_err {
                        let msg = parsed
                            .get("error")
                            .or_else(|| parsed.get("message"))
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or(text);
                        Err(tessel_ai::AiError::InvalidArguments(msg.to_string()))
                    } else {
                        Ok(parsed)
                    }
                }
                Ok(None) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    Err(tessel_ai::AiError::RendererUnavailable(
                        "live MCP offscreen render worker is unavailable".into(),
                    ))
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    Err(tessel_ai::AiError::Timeout {
                        tool: tool_name.to_string(),
                        timeout_secs: wait.as_secs(),
                        hint: "Reduce turntable frames or resolution and retry.".into(),
                    })
                }
            }
        };
        let resp = tessel_ai::dispatch_mcp_message_with_walkthrough(
            &req.payload,
            &mut target_tab.scene,
            &mut target_tab.history,
            &self.dialogs.export_dialog.output_dir,
            tessel_ai::McpDispatchOptions {
                preview_png: None,
                tool_modes: &self.dialogs.mcp_dialog.tool_modes,
                workspaces: &self.settings.workspaces,
                header_workspace_id: req.workspace_id.as_deref(),
                is_background_tab: !is_active_tab,
                change_sessions: Some(target_tab.mcp_change_sessions.as_ref()),
                progress_tx: req.progress_tx.as_ref(),
                session_mode: tessel_ai::McpSessionMode::LiveGui,
            },
            Some(target_tab.mcp_walkthrough_sessions.as_ref()),
            Some(&mut render_hook),
        );
        let tool_succeeded = resp
            .as_ref()
            .and_then(|r| r.get("result"))
            .and_then(|r| r.get("isError"))
            .and_then(serde_json::Value::as_bool)
            == Some(false);
        let scene_replaced = target_tab.scene.scene_uid() != prev_uid;
        if scene_replaced {
            target_tab.sync_after_external_scene_replace();
        }
        if tool_succeeded && matches!(call_name, "project_save" | "project_open") {
            if let Some(fname) = req
                .payload
                .get("params")
                .and_then(|p| p.get("arguments"))
                .and_then(|a| a.get("filename"))
                .and_then(serde_json::Value::as_str)
            {
                if let Ok(resolved) = tessel_io::resolve_sandbox_file_path(
                    &effective_export_dir,
                    fname,
                    active_ws_entry.is_some(),
                ) {
                    let rev = target_tab.scene.revision;
                    if call_name == "project_save" {
                        target_tab.finish_save(resolved, rev);
                    } else {
                        target_tab.finish_open(resolved, rev);
                    }
                    outcome.request_redraw = true;
                }
            }
        }
        let mutated = target_tab.scene.revision != prev_rev
            || scene_replaced
            || (!prev_dirty && target_tab.scene.dirty_viewport);
        let next_project_kind = target_tab.inferred_project_kind();
        if target_tab.is_dirty() != prev_tab_dirty {
            outcome.request_redraw = true;
        }
        if scene_replaced && is_active_tab {
            self.reset_transient_ui_state();
            self.dialogs.new_project_kind = next_project_kind;
            self.dialogs.quick_start.has_recovery =
                self.tabs.active().project_files.has_recovery_snapshot();
        } else if tool_succeeded
            && is_active_tab
            && self.sync_active_mcp_walkthrough_to_gui(call_name, prev_vr, prev_walkthrough_snap)
        {
            outcome.request_redraw = true;
        }
        if mutated && is_active_tab && self.mcp.debouncer.record_mutation(now) {
            outcome.request_redraw = true;
        }
        resp
    }

    pub(super) fn toggle_live_mcp(&mut self) {
        if let Some(handle) = self.mcp.server.take() {
            self.mcp.debouncer.flush();
            handle.stop();
            tracing::info!("Live MCP HTTP server stopped");
        } else {
            match LiveMcpServerHandle::start_with_token(38421, self.mcp.token.clone()) {
                Ok(handle) => {
                    tracing::info!(
                        "Live MCP HTTP server listening on http://127.0.0.1:{}/mcp",
                        handle.port
                    );
                    self.mcp.server = Some(handle);
                }
                Err(err) => {
                    tracing::error!("Failed to start live MCP server: {err}");
                }
            }
        }
    }
}

fn handle_live_camera_mcp(
    payload: &serde_json::Value,
    req_id: serde_json::Value,
    call_name: &str,
    target_tab: &mut TabSession,
    is_active_tab: bool,
    viewport_aspect: f32,
    outcome: &mut McpPollOutcome,
) -> serde_json::Value {
    let args = payload
        .get("params")
        .and_then(|p| p.get("arguments"))
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let mut vp_goal = target_tab.camera_3d_target.unwrap_or(target_tab.camera_3d);
    let mut sc_goal = target_tab
        .showcase_camera_target
        .unwrap_or(target_tab.showcase_camera);
    let res = handle_camera_tool_call_with_aspect(
        call_name,
        &args,
        &target_tab.scene,
        &mut vp_goal,
        &mut sc_goal,
        viewport_aspect,
    );
    if res.is_ok() && call_name != "camera_get" {
        let target_is_scene = if call_name == "camera_snap" {
            parse_camera_snap_from(&args).is_ok_and(|from| from == "viewport")
        } else {
            select_camera_target(&args).unwrap_or(false)
        };
        if target_is_scene {
            target_tab.showcase_camera_target = Some(sc_goal);
        } else {
            target_tab.camera_3d_target = Some(vp_goal);
        }
        if is_active_tab {
            outcome.request_redraw = true;
        }
    }
    mcp_tool_result_reply(req_id, res)
}

fn handle_viewport_set_preview(
    payload: &serde_json::Value,
    req_id: serde_json::Value,
    target_tab: &mut TabSession,
    is_active_tab: bool,
    outcome: &mut McpPollOutcome,
) -> serde_json::Value {
    let preview = payload
        .get("params")
        .and_then(|p| p.get("arguments"))
        .and_then(|a| a.get("preview"))
        .and_then(serde_json::Value::as_bool);
    let res = match preview {
        Some(p) => {
            target_tab.render_preview = p;
            target_tab.scene.dirty_viewport = true;
            if is_active_tab {
                outcome.request_redraw = true;
            }
            Ok(serde_json::json!({ "ok": true, "preview": p }))
        }
        None => Err(tessel_ai::AiError::InvalidArguments(
            "missing boolean 'preview'".into(),
        )),
    };
    mcp_tool_result_reply(req_id, res)
}

fn handle_live_chunk_read(
    req: tessel_ai::LiveMcpRequest,
    req_id: serde_json::Value,
    target_tab: &TabSession,
    target_ws_id: Option<&str>,
    dispatch_render: &mut impl FnMut(McpRenderJob),
) {
    let args = req
        .payload
        .get("params")
        .and_then(|p| p.get("arguments"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let locked = match target_tab.mcp_chunk_store.try_lock() {
        Ok(guard) => Some(guard),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    };
    if let Some(mut store) = locked {
        let res = store.execute_read_chunk_for_owner(&args, target_ws_id);
        let _ = req.reply_tx.send(Some(mcp_tool_result_reply(req_id, res)));
    } else {
        dispatch_render(McpRenderJob::ReadChunk {
            req_id,
            args,
            chunk_store: Arc::clone(&target_tab.mcp_chunk_store),
            owner_ws_id: target_ws_id.map(str::to_string),
            reply_tx: req.reply_tx,
            cancelled: req.cancelled,
            deadline: req.deadline,
        });
    }
}

fn dispatch_live_render_tool(
    req: tessel_ai::LiveMcpRequest,
    req_id: serde_json::Value,
    call_name: &str,
    target_tab: &TabSession,
    export_dir: std::path::PathBuf,
    active_ws: Option<tessel_io::WorkspaceEntry>,
    dispatch_render: &mut impl FnMut(McpRenderJob),
) {
    let mut args = req
        .payload
        .get("params")
        .and_then(|p| p.get("arguments"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    if call_name == "viewport_screenshot" {
        apply_live_screenshot_preview_default(&mut args, target_tab.render_preview);
        match tessel_ai::headless::parse_screenshot_args(&args) {
            Ok(parsed) => {
                let base_cam = (!parsed.has_camera_override)
                    .then(|| target_tab.camera_3d_target.unwrap_or(target_tab.camera_3d));
                dispatch_render(McpRenderJob::OffscreenRender {
                    req_id,
                    tool_name: call_name.to_string(),
                    scene: Box::new(target_tab.scene.clone()),
                    export_dir,
                    args,
                    chunk_store: Arc::clone(&target_tab.mcp_chunk_store),
                    active_ws,
                    base_cam,
                    reply_tx: req.reply_tx,
                    progress_tx: req.progress_tx,
                    cancelled: req.cancelled,
                    deadline: req.deadline,
                });
            }
            Err(err) => {
                let _ = req
                    .reply_tx
                    .send(Some(mcp_tool_result_reply(req_id, Err(err))));
            }
        }
    } else {
        dispatch_render(McpRenderJob::OffscreenRender {
            req_id,
            tool_name: call_name.to_string(),
            scene: Box::new(target_tab.scene.clone()),
            export_dir,
            args,
            chunk_store: Arc::clone(&target_tab.mcp_chunk_store),
            active_ws,
            base_cam: None,
            reply_tx: req.reply_tx,
            progress_tx: req.progress_tx,
            cancelled: req.cancelled,
            deadline: req.deadline,
        });
    }
}
