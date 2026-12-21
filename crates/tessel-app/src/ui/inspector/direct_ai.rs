use std::path::Path;
use std::sync::{mpsc, OnceLock};

use egui::RichText;
use tessel_ai::direct::{tool_call_requires_confirmation, DirectAiResponse, PlannedToolCall};
use tessel_ai::{AiProviderKind, DirectAiConfig};
use tessel_core::{HistoryStack, SceneState};

use crate::ui::icons::{self, ToolIcon};
use crate::ui::theme::tokens;

static DIRECT_AI_RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();

fn direct_ai_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    match DIRECT_AI_RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("tessel-direct-ai")
            .enable_all()
            .build()
            .map_err(|e| format!("async runtime error: {e}"))
    }) {
        Ok(rt) => Ok(rt),
        Err(e) => Err(e.clone()),
    }
}

#[derive(Default)]
pub struct DirectAiUiState {
    pub config: DirectAiConfig,
    pub prompt: String,
    pub pending: Option<mpsc::Receiver<Result<DirectAiResponse, String>>>,
    pub cancel_handle: Option<tokio::task::AbortHandle>,
    pub origin_tab_id: Option<crate::tabs::TabId>,
    pub pending_confirm_calls: Vec<PlannedToolCall>,
    pub last_result: Option<Result<String, String>>,
    pub last_saved_path: Option<std::path::PathBuf>,
    pub last_opened_path: Option<std::path::PathBuf>,
}

pub(super) fn project_tool_io_kind(
    name: &str,
    arguments: &serde_json::Value,
) -> Option<&'static str> {
    match name {
        "project_save" => Some("save"),
        "project_open" => Some("open"),
        "project" => {
            let action = arguments
                .get("action")
                .and_then(|v| v.as_str())
                .or_else(|| {
                    arguments
                        .get("args")
                        .and_then(|a| a.get("action"))
                        .and_then(|v| v.as_str())
                })?
                .trim()
                .to_ascii_lowercase();
            match action.as_str() {
                "save" => Some("save"),
                "open" => Some("open"),
                _ => None,
            }
        }
        _ => None,
    }
}

impl DirectAiUiState {
    pub(super) fn record_project_tool_paths(
        &mut self,
        call: &PlannedToolCall,
        val: &serde_json::Value,
    ) {
        match project_tool_io_kind(&call.name, &call.arguments) {
            Some("save") => {
                if let Some(p) = val.get("output_path").and_then(|v| v.as_str()) {
                    self.last_saved_path = Some(std::path::PathBuf::from(p));
                }
            }
            Some("open") => {
                if let Some(p) = val.get("path").and_then(|v| v.as_str()) {
                    self.last_opened_path = Some(std::path::PathBuf::from(p));
                }
            }
            _ => {}
        }
    }

    /// Cancels any in-flight or pending confirmation Direct AI task bound to `closed_tab_id` (`F-06`).
    pub fn cancel_if_bound_to_tab(&mut self, closed_tab_id: crate::tabs::TabId) {
        if self.origin_tab_id == Some(closed_tab_id) {
            if let Some(handle) = self.cancel_handle.take() {
                handle.abort();
            }
            self.pending = None;
            self.pending_confirm_calls.clear();
            self.origin_tab_id = None;
        }
    }

    pub fn poll_response_for_tab(
        &mut self,
        active_tab_id: crate::tabs::TabId,
        scene: &mut SceneState,
        history: &mut HistoryStack,
        allowed_export_dir: &Path,
    ) {
        if self.origin_tab_id.is_some_and(|id| id != active_tab_id) {
            return;
        }
        self.poll_response(scene, history, allowed_export_dir);
    }

    pub fn poll_response(
        &mut self,
        scene: &mut SceneState,
        history: &mut HistoryStack,
        allowed_export_dir: &Path,
    ) {
        let received = match self.pending.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(res)) => res,
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                Err("Direct AI worker disconnected unexpectedly".into())
            }
            _ => return,
        };
        let result = received;
        self.pending = None;
        self.cancel_handle = None;

        match result {
            Ok(resp) => {
                let mut summary_lines = Vec::new();
                self.pending_confirm_calls.clear();
                for (idx, call) in resp.tool_calls.iter().enumerate() {
                    if tool_call_requires_confirmation(call) {
                        for remaining in &resp.tool_calls[idx..] {
                            self.pending_confirm_calls.push(remaining.clone());
                            summary_lines.push(format!("[CONFIRM REQUIRED] {}", remaining.name));
                        }
                        break;
                    }
                    match tessel_ai::translator::execute_tool_call(
                        &call.name,
                        &call.arguments,
                        scene,
                        history,
                        allowed_export_dir,
                    ) {
                        Ok(val) => {
                            self.record_project_tool_paths(call, &val);
                            summary_lines.push(format!("[OK] {}", call.name));
                        }
                        Err(err) => summary_lines.push(format!("[ERR] {}: {err}", call.name)),
                    }
                }
                if self.pending_confirm_calls.is_empty() {
                    self.origin_tab_id = None;
                }
                let mut combined = String::new();
                if !summary_lines.is_empty() {
                    combined.push_str(&summary_lines.join("\n"));
                    if !resp.reply.trim().is_empty() {
                        combined.push_str("\n\n");
                    }
                }
                combined.push_str(resp.reply.trim());
                if combined.is_empty() {
                    combined = "AI completed with no text output.".into();
                }
                self.last_result = Some(Ok(combined));
            }
            Err(err) => {
                self.origin_tab_id = None;
                self.last_result = Some(Err(err));
            }
        }
    }

    pub fn approve_pending_confirm_calls(
        &mut self,
        scene: &mut SceneState,
        history: &mut HistoryStack,
        allowed_export_dir: &Path,
    ) {
        let calls = std::mem::take(&mut self.pending_confirm_calls);
        self.origin_tab_id = None;
        let mut lines = Vec::new();
        for call in &calls {
            match tessel_ai::translator::execute_tool_call(
                &call.name,
                &call.arguments,
                scene,
                history,
                allowed_export_dir,
            ) {
                Ok(val) => {
                    self.record_project_tool_paths(call, &val);
                    lines.push(format!("[APPROVED OK] {}", call.name));
                }
                Err(err) => lines.push(format!("[APPROVED ERR] {}: {err}", call.name)),
            }
        }
        if !lines.is_empty() {
            self.last_result = Some(Ok(lines.join("\n")));
        }
    }
}

pub(super) fn apply_provider_selection(
    ai_state: &mut DirectAiUiState,
    settings: &crate::settings::AppSettings,
    provider: AiProviderKind,
) {
    let profile = settings.profile_for(provider);
    ai_state.config.provider = provider;
    ai_state.config.model = profile.model;
    ai_state.config.base_url = profile.base_url;
    ai_state.config.api_key = crate::settings::load_api_key_from_keyring(provider);
}

pub(super) fn show_direct_ai_section(
    ui: &mut egui::Ui,
    active_tab_id: crate::tabs::TabId,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    ai_state: &mut DirectAiUiState,
    allowed_export_dir: &Path,
    settings: &crate::settings::AppSettings,
) {
    ui.add_space(2.0);

    egui::ScrollArea::horizontal()
        .id_salt("direct_ai_providers")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for provider in AiProviderKind::ALL {
                    if ui
                        .selectable_label(ai_state.config.provider == provider, provider.label())
                        .clicked()
                    {
                        apply_provider_selection(ai_state, settings, provider);
                    }
                }
            });
        });

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Model")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.text_edit_singleline(&mut ai_state.config.model);
    });
    if ai_state.config.provider != AiProviderKind::Ollama {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Key")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::TextEdit::singleline(&mut ai_state.config.api_key).password(true));
            if icons::hud_icon_button(ui, ToolIcon::Save, "Save API key", false) {
                if let Err(err) = crate::settings::save_api_key_to_keyring(
                    ai_state.config.provider,
                    &ai_state.config.api_key,
                ) {
                    ai_state.last_result = Some(Err(format!("Keyring error: {err}")));
                }
            }
        });
    }

    ui.add_space(4.0);
    ui.add(
        egui::TextEdit::multiline(&mut ai_state.prompt)
            .desired_rows(3)
            .hint_text("Describe an asset or edit..."),
    );

    ui.add_space(4.0);
    let busy = ai_state.pending.is_some();
    let can_send = !busy && !ai_state.prompt.trim().is_empty();
    ui.horizontal(|ui| {
        if icons::hud_icon_button_enabled(ui, ToolIcon::Send, "Send Prompt", false, can_send) {
            ai_state.pending_confirm_calls.clear();
            match direct_ai_runtime() {
                Ok(rt) => {
                    let (tx, rx) = mpsc::channel();
                    let config = ai_state.config.clone();
                    let scene_clone = scene.clone();
                    let prompt = ai_state.prompt.clone();
                    let handle = rt.spawn(async move {
                        let res = tessel_ai::direct::send_prompt(&config, &scene_clone, &prompt)
                            .await
                            .map_err(|e| e.to_string());
                        let _ = tx.send(res);
                    });
                    ai_state.cancel_handle = Some(handle.abort_handle());
                    ai_state.origin_tab_id = Some(active_tab_id);
                    ai_state.pending = Some(rx);
                }
                Err(err) => {
                    ai_state.last_result = Some(Err(err));
                }
            }
        }
        if busy && icons::hud_icon_button(ui, ToolIcon::Close, "Cancel", false) {
            if let Some(handle) = ai_state.cancel_handle.take() {
                handle.abort();
            }
            ai_state.pending = None;
            ai_state.origin_tab_id = None;
            ai_state.last_result = Some(Err("Direct AI request cancelled".into()));
        }
    });

    if !ai_state.pending_confirm_calls.is_empty() {
        ui.add_space(4.0);
        let names: Vec<String> = ai_state
            .pending_confirm_calls
            .iter()
            .map(|c| {
                let arg_str = c.arguments.to_string();
                let preview: String = arg_str.chars().take(48).collect();
                format!("{}({preview})", c.name)
            })
            .collect();
        ui.label(
            RichText::new(format!(
                "Confirm destructive/file tool(s): {}",
                names.join(", ")
            ))
            .size(11.0)
            .color(tokens::ERROR),
        );
        let wrong_tab = ai_state.origin_tab_id.is_some_and(|id| id != active_tab_id);
        if wrong_tab {
            ui.label(
                RichText::new("Switch back to the originating tab to approve or reject.")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        }
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!wrong_tab, |ui| {
                if ui.small_button("Approve").clicked() {
                    ai_state.approve_pending_confirm_calls(scene, history, allowed_export_dir);
                }
            });
            if ui.small_button("Reject").clicked() {
                ai_state.pending_confirm_calls.clear();
                ai_state.origin_tab_id = None;
                ai_state.last_result =
                    Some(Ok("Rejected pending destructive/file tool calls.".into()));
            }
        });
    }

    ui.add_space(4.0);
    if busy {
        ui.label(
            RichText::new("Waiting for provider response...")
                .size(11.0)
                .color(tokens::PRIMARY),
        );
    } else if let Some(result) = &ai_state.last_result {
        match result {
            Ok(reply) => {
                ui.label(RichText::new(reply).size(11.5).color(tokens::ON_SURFACE));
            }
            Err(err) => {
                ui.label(RichText::new(err).size(11.0).color(tokens::ERROR));
            }
        }
    } else {
        ui.label(
            RichText::new("Enter a prompt to collaborate with Direct AI, or run `tessel mcp` for external agents.")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    }
}
