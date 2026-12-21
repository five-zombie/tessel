use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{mpsc, OnceLock};

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use tessel_ai::direct::{tool_call_requires_confirmation, DirectAiResponse, PlannedToolCall};
use tessel_ai::{AiProviderKind, DirectAiConfig};
use tessel_core::{
    AppMode, BoneId, CameraBookmark, CollisionHull, Command, EnvironmentSettings, FrameIndex,
    HistoryStack, Keyframe, LightingSettings, LookDevPreset, NodeId, PaletteEntry, PaletteIndex,
    PostProcessSettings, Rgba8, SceneState, SumieSettings, ViewportShadingMode,
};

use super::icons::{self, ToolIcon};
use super::theme::tokens;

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

fn project_tool_io_kind(name: &str, arguments: &serde_json::Value) -> Option<&'static str> {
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
    fn record_project_tool_paths(&mut self, call: &PlannedToolCall, val: &serde_json::Value) {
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingOutlinerDelete {
    title: String,
    message: String,
    node_ids: Vec<NodeId>,
    clear_checked_groups: bool,
}

/// Per-project inline rename, tree collapse, and delete-confirmation state for the Scene Outliner
/// (owned by `StudioState` so it clears cleanly on project switch/load).
#[derive(Debug, Default)]
pub struct OutlinerRenameState {
    pub active: Option<(NodeId, String)>,
    pub request_focus: bool,
    pub collapsed_nodes: BTreeSet<NodeId>,
    pub checked_groups: BTreeSet<NodeId>,
    pub last_checked_group: Option<NodeId>,
    pub group_move_delta: [f32; 3],
    pending_delete: Option<PendingOutlinerDelete>,
    row_cache: OutlinerRowCache,
}

impl OutlinerRenameState {
    pub fn clear(&mut self) {
        self.clear_rename();
        self.collapsed_nodes.clear();
        self.checked_groups.clear();
        self.last_checked_group = None;
        self.group_move_delta = [0.0, 0.0, 0.0];
        self.pending_delete = None;
        self.row_cache.clear();
    }

    fn clear_rename(&mut self) {
        self.active = None;
        self.request_focus = false;
    }
}

#[derive(Debug, Default)]
struct OutlinerRowCache {
    key: Option<(u64, u64, u64)>,
    rows: std::sync::Arc<Vec<OutlinerRow>>,
}

impl OutlinerRowCache {
    fn clear(&mut self) {
        self.key = None;
        self.rows = std::sync::Arc::default();
    }

    fn get_or_build(
        &mut self,
        scene: &SceneState,
        collapsed: &BTreeSet<NodeId>,
    ) -> std::sync::Arc<Vec<OutlinerRow>> {
        let collapsed_hash = hash_collapsed_nodes(collapsed);
        let key = (scene.scene_uid(), scene.revision, collapsed_hash);
        if self.key != Some(key) {
            self.rows = std::sync::Arc::new(build_outliner_tree_rows(scene, collapsed));
            self.key = Some(key);
        }
        std::sync::Arc::clone(&self.rows)
    }
}

fn hash_collapsed_nodes(collapsed: &BTreeSet<NodeId>) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for id in collapsed {
        for byte in id.0.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// Mutable camera references passed from `StudioState` into the right sidebar inspector.
pub struct InspectorCameraRefs<'a> {
    pub camera_3d: &'a mut tessel_render::OrbitCamera,
    pub camera_3d_target: &'a mut Option<tessel_render::OrbitCamera>,
    pub showcase_camera: &'a mut tessel_render::OrbitCamera,
    pub showcase_camera_target: &'a mut Option<tessel_render::OrbitCamera>,
}

fn show_inspector_group<R>(
    ui: &mut egui::Ui,
    id: &str,
    title: &str,
    default_open: bool,
    add_body: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    egui::CollapsingHeader::new(
        RichText::new(title)
            .strong()
            .size(12.5)
            .color(tokens::ON_SURFACE),
    )
    .id_salt(id)
    .default_open(default_open)
    .show(ui, add_body)
    .body_returned
}

/// Stores the active reference-plane sandbox root directory for the current frame (`DP-01`).
pub fn set_active_reference_plane_root(ctx: &egui::Context, root: Option<&Path>) {
    let key = egui::Id::new("tessel_active_reference_plane_root");
    ctx.data_mut(|d| {
        d.insert_temp(key, root.map(Path::to_path_buf));
    });
}

fn get_active_reference_plane_root(ctx: &egui::Context) -> Option<std::path::PathBuf> {
    ctx.data(|d| {
        d.get_temp::<Option<std::path::PathBuf>>(egui::Id::new(
            "tessel_active_reference_plane_root",
        ))
    })
    .flatten()
}

#[allow(clippy::too_many_arguments)]
pub fn show_inspector(
    ctx: &egui::Context,
    active_tab_id: crate::tabs::TabId,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    ai_state: &mut DirectAiUiState,
    allowed_export_dir: &Path,
    settings: &crate::settings::AppSettings,
    cameras: InspectorCameraRefs<'_>,
    show_viewport_gizmo: &mut bool,
    gizmo_mode: &mut tessel_render::TransformGizmoMode,
    free_view: &mut bool,
    render_preview: &mut bool,
    interaction_tool: &mut super::viewport::ViewportInteractionTool,
    outliner_rename: &mut OutlinerRenameState,
    ui_vis: &mut crate::settings::UiVisibilitySettings,
) -> super::RigIoRequests {
    let view_locked = scene.is_view_renderer_locked();
    if !view_locked {
        ai_state.poll_response_for_tab(active_tab_id, scene, history, allowed_export_dir);
    }
    super::inspector_mesh_bake::set_active_export_dir(ctx, allowed_export_dir);
    let mut rig_io = super::RigIoRequests::default();

    let frame = Frame::NONE
        .fill(tokens::SURFACE_LOW)
        .inner_margin(Margin::same(10))
        .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT));

    egui::SidePanel::right("tessel_inspector")
        .default_width(304.0)
        .width_range(268.0..=480.0)
        .resizable(true)
        .frame(frame)
        .show(ctx, |ui| {
            if view_locked {
                Frame::NONE
                    .fill(tokens::SURFACE_HIGH)
                    .stroke(Stroke::new(1.0_f32, tokens::PRIMARY))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("View Renderer · Read-Only Lock")
                                .strong()
                                .size(11.0)
                                .color(tokens::PRIMARY),
                        );
                        ui.label(
                            RichText::new("Exit View Renderer (Esc) to edit scene properties.")
                                .size(10.0)
                                .color(tokens::ON_SURFACE_VARIANT),
                        );
                    });
                ui.add_space(6.0);
            }
            ui.horizontal(|ui| {
                for tab in crate::settings::InspectorTab::ALL {
                    let active = ui_vis.active_inspector_tab == tab;
                    if ui
                        .selectable_label(
                            active,
                            RichText::new(tab.label()).strong().size(11.5).color(if active {
                                tokens::PRIMARY
                            } else {
                                tokens::ON_SURFACE_VARIANT
                            }),
                        )
                        .clicked()
                    {
                        ui_vis.active_inspector_tab = tab;
                    }
                }
            });
            ui.separator();
            ui.add_space(4.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                let is_studio_workspace = super::active_tab_is_studio_workspace(ctx);
                ui.add_enabled_ui(!view_locked, |ui| match ui_vis.active_inspector_tab {
                    crate::settings::InspectorTab::Scene => {
                        if is_studio_workspace {
                            show_inspector_group(
                                ui,
                                "inspector_group_studio_assembly",
                                "Studio Assembly & Groups",
                                true,
                                |ui| {
                                    super::studio_panel::show_studio_assembly_inspector_section(
                                        ui, scene, history,
                                    );
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        } else if scene.active_mode == AppMode::LowPoly {
                            show_inspector_group(
                                ui,
                                "inspector_group_asset_poly_tier",
                                "Asset Poly Tier",
                                true,
                                |ui| {
                                    super::studio_panel::show_asset_poly_tier_section(
                                        ui, scene, history,
                                    );
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        }
                        if ui_vis.panel_outliner {
                            show_inspector_group(
                                ui,
                                "inspector_group_outliner",
                                "Scene Outliner",
                                true,
                                |ui| {
                                    show_outliner_section(ui, scene, history, outliner_rename);
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        }
                        if !is_studio_workspace && scene.active_mode == AppMode::LowPoly {
                            show_inspector_group(
                                ui,
                                "inspector_group_array_scatter",
                                "Array & Scatter",
                                false,
                                |ui| {
                                    show_array_and_scatter_section(ui, scene, history);
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        }
                        show_inspector_group(
                            ui,
                            "inspector_group_scene_budget",
                            "Scene Budget",
                            false,
                            |ui| {
                                show_scene_budget_section(ui, scene);
                            },
                        );
                    }
                    crate::settings::InspectorTab::Properties => {
                        if ui_vis.panel_transform_material
                            && (is_studio_workspace || scene.active_mode != AppMode::Pixel)
                        {
                            show_inspector_group(
                                ui,
                                "inspector_group_transform",
                                "Transform & Material",
                                true,
                                |ui| {
                                    show_transform_section(
                                        ui,
                                        scene,
                                        history,
                                        show_viewport_gizmo,
                                        gizmo_mode,
                                        free_view,
                                        render_preview,
                                        interaction_tool,
                                    );
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        }
                        if !is_studio_workspace && ui_vis.panel_palette {
                            show_inspector_group(
                                ui,
                                "inspector_group_palette",
                                "Palette",
                                true,
                                |ui| {
                                    show_palette_section(ui, scene, history);
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        }
                        if !is_studio_workspace && scene.active_mode == AppMode::Pixel {
                            show_inspector_group(
                                ui,
                                "inspector_group_pixel_layers",
                                "Pixel Layers",
                                true,
                                |ui| {
                                    show_pixel_layers_section(ui, scene, history);
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                            show_inspector_group(
                                ui,
                                "inspector_group_pixel_onion_skin",
                                "Onion Skin",
                                false,
                                |ui| {
                                    super::inspector_mesh_bake::show_pixel_onion_skin_section(
                                        ui, scene, history,
                                    );
                                },
                            );
                        } else if !is_studio_workspace && scene.active_mode == AppMode::Character {
                            if let Some(io) = show_inspector_group(
                                ui,
                                "inspector_group_character_rig",
                                "Character Rig",
                                true,
                                |ui| show_character_rig_section(ui, scene, history),
                            ) {
                                rig_io = io;
                            }
                            if scene.character_rig.is_some() {
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                                show_inspector_group(
                                    ui,
                                    "inspector_group_s5_rigging_solvers",
                                    "Rigging & Solvers",
                                    false,
                                    |ui| {
                                        super::inspector_rig::show_rigging_and_solvers_section(
                                            ui, scene, history,
                                        );
                                    },
                                );
                            }
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                            show_inspector_group(
                                ui,
                                "inspector_group_s5_cloth_secondary",
                                "Cloth & Secondary Motion",
                                false,
                                |ui| {
                                    super::inspector_rig::show_cloth_and_secondary_section(
                                        ui, scene, history,
                                    );
                                },
                            );
                        } else if !is_studio_workspace && scene.active_mode == AppMode::LowPoly {
                            show_inspector_group(
                                ui,
                                "inspector_group_procedural_mesh",
                                "Procedural Mesh",
                                false,
                                |ui| {
                                    super::inspector_mesh_bake::show_procedural_mesh_section(
                                        ui, scene, history,
                                    );
                                },
                            );
                            if let Some(lp_id) = scene.active_lowpoly_node() {
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                                show_inspector_group(
                                    ui,
                                    "inspector_group_mesh_deformers",
                                    "Deformers & Pipeline",
                                    false,
                                    |ui| {
                                        super::inspector_mesh_bake::show_mesh_deformers_and_pipeline_section(
                                            ui, scene, history, lp_id,
                                        );
                                    },
                                );
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                                show_inspector_group(
                                    ui,
                                    "inspector_group_paint_bake",
                                    "Paint Layers & Bake Maps",
                                    false,
                                    |ui| {
                                        super::inspector_mesh_bake::show_paint_layers_and_bake_section(
                                            ui, scene, history, lp_id,
                                        );
                                    },
                                );
                            }
                        } else if !is_studio_workspace && scene.active_mode == AppMode::Voxel {
                            show_inspector_group(
                                ui,
                                "inspector_group_voxel_volume",
                                "Voxel Volume",
                                true,
                                |ui| {
                                    show_voxel_volume_section(ui, scene, history);
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                            show_inspector_group(
                                ui,
                                "inspector_group_voxel_convert",
                                "Convert to Low-Poly",
                                false,
                                |ui| {
                                    show_voxel_convert_to_lowpoly_section(ui, scene, history);
                                },
                            );
                        }
                    }
                    crate::settings::InspectorTab::World => {
                        if scene.active_mode != AppMode::Pixel {
                            if scene.shading_mode == ViewportShadingMode::NprSumie {
                                show_inspector_group(
                                    ui,
                                    "inspector_group_sumie_style",
                                    "Sumi-e Style",
                                    true,
                                    |ui| {
                                        show_sumie_style_section(ui, scene, history);
                                    },
                                );
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                            }
                            if ui_vis.panel_camera {
                                show_inspector_group(
                                    ui,
                                    "inspector_group_camera",
                                    "Camera",
                                    false,
                                    |ui| {
                                        show_camera_section(ui, scene, history, cameras);
                                    },
                                );
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                            }
                            if ui_vis.panel_lighting {
                                show_inspector_group(
                                    ui,
                                    "inspector_group_lighting_atmosphere",
                                    "Lighting & Atmosphere",
                                    false,
                                    |ui| {
                                        show_lighting_and_atmosphere_section(ui, scene, history);
                                    },
                                );
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                            }
                        }
                        if ui_vis.panel_environment_grid {
                            show_inspector_group(
                                ui,
                                "inspector_group_environment_grid",
                                "Environment & Grid",
                                true,
                                |ui| {
                                    show_environment_and_grid_section(ui, scene, history);
                                },
                            );
                        }
                        if scene.active_mode != AppMode::Pixel {
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                            show_inspector_group(
                                ui,
                                "inspector_group_reference_planes",
                                "Reference Planes",
                                false,
                                |ui| {
                                    show_reference_planes_section(
                                        ui,
                                        scene,
                                        history,
                                        allowed_export_dir,
                                    );
                                },
                            );
                        }
                    }
                    crate::settings::InspectorTab::Ai => {
                        if ui_vis.panel_direct_ai {
                            show_inspector_group(
                                ui,
                                "inspector_group_direct_ai",
                                "Direct AI",
                                true,
                                |ui| {
                                    show_direct_ai_section(
                                        ui,
                                        active_tab_id,
                                        scene,
                                        history,
                                        ai_state,
                                        allowed_export_dir,
                                        settings,
                                    );
                                },
                            );
                        }
                    }
                });
            });
        });
    rig_io
}

fn show_palette_section(ui: &mut egui::Ui, scene: &mut SceneState, history: &mut HistoryStack) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Palette")
                .strong()
                .size(13.0)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icons::hud_icon_button(ui, ToolIcon::Add, "+ Color", false) {
                let next_raw = (1u8..=255).find(|&raw| {
                    PaletteIndex::new(raw)
                        .ok()
                        .is_some_and(|idx| scene.palette.get(idx).is_none())
                });
                if let Some(raw) = next_raw {
                    if let Ok(idx) = PaletteIndex::new(raw) {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetPaletteEntry {
                                index: idx,
                                entry: PaletteEntry::matte(
                                    format!("Custom {raw}"),
                                    Rgba8::rgb(180, 180, 190),
                                ),
                            },
                        );
                        scene.active_color = idx;
                    }
                }
            }
        });
    });
    ui.add_space(4.0);

    let entries: Vec<_> = scene
        .palette
        .iter()
        .map(|(idx, entry)| (*idx, entry.name.clone(), entry.color))
        .collect();

    // Compute column count from available width (24px cell + 6px gap = 30px per column,
    // leaving 12px slack for the vertical scrollbar) clamped to 5..=14 so resizing the
    // right sidebar reflows palette swatches smoothly without layout feedback.
    let cols = (((ui.available_width() - 12.0).max(150.0) + 6.0) / 30.0)
        .floor()
        .clamp(5.0, 14.0) as usize;
    egui::Grid::new("palette_swatches")
        .num_columns(cols)
        .min_col_width(24.0)
        .spacing(egui::vec2(6.0, 6.0))
        .show(ui, |ui| {
            for (i, (idx, name, rgba)) in entries.into_iter().enumerate() {
                let selected = scene.active_color == idx;
                let fill = Color32::from_rgba_unmultiplied(rgba.r, rgba.g, rgba.b, rgba.a);
                let stroke = if selected {
                    Stroke::new(2.0_f32, tokens::PRIMARY)
                } else {
                    Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT)
                };
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                ui.painter().rect(
                    rect,
                    CornerRadius::same(4),
                    fill,
                    stroke,
                    egui::StrokeKind::Inside,
                );
                if resp
                    .on_hover_text(format!("#{}: {}", idx.get(), name))
                    .clicked()
                {
                    scene.active_color = idx;
                }
                if (i + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });

    if let Some(active_entry) = scene.palette.get(scene.active_color).cloned() {
        ui.add_space(6.0);
        let mut srgba = Color32::from_rgba_unmultiplied(
            active_entry.color.r,
            active_entry.color.g,
            active_entry.color.b,
            active_entry.color.a,
        );
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "Edit #{}: {}",
                    scene.active_color.get(),
                    active_entry.name
                ))
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
            );
            if ui.color_edit_button_srgba(&mut srgba).changed() {
                let mut updated = active_entry.clone();
                updated.color = Rgba8::rgba(srgba.r(), srgba.g(), srgba.b(), srgba.a());
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetPaletteEntry {
                        index: scene.active_color,
                        entry: updated,
                    },
                );
            }
        });
        if scene.active_mode != AppMode::Pixel {
            ui.add_space(4.0);
            egui::CollapsingHeader::new(
                RichText::new("Palette Material")
                    .size(11.5)
                    .color(tokens::ON_SURFACE),
            )
            .id_salt("palette_material_header")
            .default_open(false)
            .show(ui, |ui| {
                let active_idx = scene.active_color;
                if let Some(mut updated) = scene.palette.get(active_idx).cloned() {
                    let mut changed = false;
                    let mut dragging = false;
                    let mut drag_stopped = false;
                    for r in [
                        ui.add(
                            egui::Slider::new(&mut updated.roughness, 0.05..=1.0).text("Roughness"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.metallic, 0.0..=1.0).text("Metallic"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.emissive, 0.0..=20.0).text("Emissive"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.transmission, 0.0..=1.0)
                                .text("Transmission"),
                        ),
                        ui.add(egui::Slider::new(&mut updated.ior, 1.0..=2.5).text("IOR")),
                        ui.add(
                            egui::Slider::new(&mut updated.wrap_sss_strength, 0.0..=1.0)
                                .text("Wrap / SSS"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.fresnel_fade_power, 0.0..=8.0)
                                .text("Fresnel Fade"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.dissolve_threshold, 0.0..=1.0)
                                .text("Dissolve"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.dissolve_noise_scale, 0.5..=64.0)
                                .text("Dissolve Scale"),
                        ),
                    ] {
                        changed |= r.changed();
                        dragging |= r.dragged();
                        drag_stopped |= r.drag_stopped();
                    }
                    if changed || drag_stopped {
                        super::commit_debounced_command(
                            ui.ctx(),
                            egui::Id::new(("palette_material_debounce", active_idx)),
                            history,
                            scene,
                            changed,
                            dragging,
                            drag_stopped,
                            |s| {
                                s.palette.get(active_idx).cloned().map(|entry| {
                                    Command::SetPaletteEntry {
                                        index: active_idx,
                                        entry,
                                    }
                                })
                            },
                            Command::SetPaletteEntry {
                                index: active_idx,
                                entry: updated,
                            },
                        );
                    }
                }
            });
        }
    }
}

fn show_pixel_layers_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Pixel Layers")
                .strong()
                .size(13.0)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(node_id) = scene.active_pixel_node() {
                if icons::hud_icon_button(ui, ToolIcon::Add, "+ Layer", false) {
                    let frame_idx = scene
                        .pixel_canvases
                        .get(&node_id)
                        .map(|c| c.active_frame)
                        .unwrap_or(0);
                    let layer_num = scene
                        .pixel_canvases
                        .get(&node_id)
                        .and_then(|c| c.frames.get(frame_idx))
                        .map(|f| f.layers.len() + 1)
                        .unwrap_or(1);
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::AddPixelLayer {
                            node_id,
                            frame: FrameIndex(frame_idx),
                            name: format!("Layer {layer_num}"),
                        },
                    );
                }
            }
        });
    });
    ui.add_space(4.0);

    let Some(node_id) = scene.active_pixel_node() else {
        ui.label(
            RichText::new("No pixel canvas yet. Create one below.")
                .size(11.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add_space(4.0);
        let size_id = egui::Id::new("new_canvas_size");
        let (mut w, mut h) = ui
            .ctx()
            .data_mut(|data| data.get_temp::<(u32, u32)>(size_id).unwrap_or((32, 32)));
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("W")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut w)
                    .range(1..=tessel_core::MAX_PIXEL_CANVAS_DIM)
                    .prefix("")
                    .suffix("px"),
            );
            ui.label(
                RichText::new("H")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut h)
                    .range(1..=tessel_core::MAX_PIXEL_CANVAS_DIM)
                    .prefix("")
                    .suffix("px"),
            );
        });
        ui.ctx().data_mut(|data| data.insert_temp(size_id, (w, h)));
        ui.add_space(4.0);
        let create_btn = egui::Button::new(
            RichText::new(format!("+ New Canvas ({w}×{h})"))
                .size(12.0)
                .color(tokens::ON_PRIMARY),
        )
        .fill(tokens::PRIMARY_CONTAINER)
        .corner_radius(egui::CornerRadius::same(4))
        .min_size(egui::vec2(ui.available_width(), 28.0));
        if ui.add(create_btn).clicked() {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::CreatePixelCanvas {
                    name: format!("Sprite {w}x{h}"),
                    width: w,
                    height: h,
                },
            );
        }
        return;
    };

    if let Some((cur_w, cur_h)) = scene
        .pixel_canvases
        .get(&node_id)
        .map(|c| (c.width, c.height))
    {
        let draft_id = egui::Id::new(("pixel_resize_draft", scene.scene_uid(), node_id));
        let (last_w, last_h, mut draft_w, mut draft_h) = ui.ctx().data_mut(|data| {
            data.get_temp::<(u32, u32, u32, u32)>(draft_id)
                .unwrap_or((cur_w, cur_h, cur_w, cur_h))
        });
        if (last_w, last_h) != (cur_w, cur_h) {
            draft_w = cur_w;
            draft_h = cur_h;
        }
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("W")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut draft_w)
                    .range(1..=tessel_core::MAX_PIXEL_CANVAS_DIM)
                    .suffix("px"),
            );
            ui.label(
                RichText::new("H")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut draft_h)
                    .range(1..=tessel_core::MAX_PIXEL_CANVAS_DIM)
                    .suffix("px"),
            );
            let changed = (draft_w, draft_h) != (cur_w, cur_h);
            let resize_btn =
                egui::Button::new(RichText::new("Resize").size(11.0).color(if changed {
                    tokens::ON_PRIMARY
                } else {
                    tokens::ON_SURFACE_VARIANT
                }))
                .fill(if changed {
                    tokens::PRIMARY_CONTAINER
                } else {
                    tokens::SURFACE_CONTAINER
                })
                .corner_radius(egui::CornerRadius::same(4));
            if ui.add_enabled(changed, resize_btn).clicked() {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::ResizePixelCanvas {
                        node_id,
                        width: draft_w,
                        height: draft_h,
                    },
                );
            }
        });
        ui.ctx()
            .data_mut(|data| data.insert_temp(draft_id, (cur_w, cur_h, draft_w, draft_h)));
        ui.add_space(4.0);
    }

    let snapshot = scene.pixel_canvases.get(&node_id).and_then(|c| {
        c.current_frame().map(|f| {
            (
                c.active_frame,
                f.active_layer,
                f.layers
                    .iter()
                    .enumerate()
                    .map(|(idx, l)| (idx, l.id, l.name.clone(), l.visible, l.opacity))
                    .collect::<Vec<_>>(),
            )
        })
    });

    if let Some((active_frame, active_layer, layers)) = snapshot {
        let layer_count = layers.len();
        if let Some((_, active_layer_id, _, _, active_opacity)) = layers.get(active_layer) {
            let mut opacity = active_opacity.clamp(0.0, 1.0);
            let active_layer_id = *active_layer_id;
            let op_resp = ui
                .add(
                    egui::Slider::new(&mut opacity, 0.0..=1.0)
                        .fixed_decimals(2)
                        .text("Opacity"),
                )
                .on_hover_text("Active layer opacity (0.0..=1.0)");
            if op_resp.changed() || op_resp.drag_stopped() {
                super::commit_debounced_command(
                    ui.ctx(),
                    egui::Id::new((
                        "pixel_layer_opacity_debounce",
                        node_id,
                        active_frame,
                        active_layer_id,
                    )),
                    history,
                    scene,
                    op_resp.changed(),
                    op_resp.dragged(),
                    op_resp.drag_stopped(),
                    |s| {
                        s.pixel_canvases
                            .get(&node_id)
                            .and_then(|c| c.frame(FrameIndex(active_frame)))
                            .and_then(|f| f.layer(active_layer_id))
                            .map(|l| Command::SetPixelLayerOpacity {
                                node_id,
                                frame: FrameIndex(active_frame),
                                layer_id: active_layer_id,
                                opacity: l.opacity,
                            })
                    },
                    Command::SetPixelLayerOpacity {
                        node_id,
                        frame: FrameIndex(active_frame),
                        layer_id: active_layer_id,
                        opacity,
                    },
                );
            }
            ui.add_space(4.0);
        }

        let rename_state_id = egui::Id::new(("pixel_layer_rename", scene.scene_uid(), node_id));
        let mut rename_state = ui
            .ctx()
            .data_mut(|d| {
                d.get_temp::<Option<(usize, tessel_core::LayerId, String)>>(rename_state_id)
            })
            .flatten();
        if rename_state.as_ref().is_some_and(|(rf, rlid, _)| {
            *rf != active_frame || !layers.iter().any(|(_, id, _, _, _)| id == rlid)
        }) {
            rename_state = None;
        }

        for (idx, layer_id, name, visible, _opacity) in layers.into_iter().rev() {
            ui.push_id(("pixel_layer_row", active_frame, layer_id), |ui| {
                ui.horizontal(|ui| {
                    let (vis_icon, vis_tip) = if visible {
                        (ToolIcon::EyeOpen, "Hide layer")
                    } else {
                        (ToolIcon::EyeClosed, "Show layer")
                    };
                    if icons::hud_icon_button(ui, vis_icon, vis_tip, false) {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetPixelLayerVisible {
                                node_id,
                                frame: FrameIndex(active_frame),
                                layer_id,
                                visible: !visible,
                            },
                        );
                    }

                    let is_renaming = rename_state
                        .as_ref()
                        .is_some_and(|(_, rlid, _)| *rlid == layer_id);
                    if is_renaming {
                        if let Some((_, _, ref mut draft)) = rename_state {
                            let edit_resp = ui.add(
                                egui::TextEdit::singleline(draft)
                                    .desired_width(92.0)
                                    .char_limit(64),
                            );
                            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                            if esc {
                                rename_state = None;
                            } else if enter || edit_resp.lost_focus() {
                                let trimmed = draft.trim().to_string();
                                if !trimmed.is_empty() && trimmed != name {
                                    super::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::RenamePixelLayer {
                                            node_id,
                                            frame: FrameIndex(active_frame),
                                            layer_id,
                                            name: trimmed,
                                        },
                                    );
                                }
                                rename_state = None;
                            }
                        }
                    } else {
                        let selected = idx == active_layer;
                        let lbl_resp = ui.selectable_label(selected, &name);
                        if lbl_resp.double_clicked() {
                            rename_state = Some((active_frame, layer_id, name.clone()));
                        } else if lbl_resp.clicked() && !selected {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::SetActivePixelLayer {
                                    node_id,
                                    frame: FrameIndex(active_frame),
                                    layer_index: idx,
                                },
                            );
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(layer_count > 1, |ui| {
                            if ui
                                .small_button("×")
                                .on_hover_text("Delete layer (undoable)")
                                .clicked()
                            {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::DeletePixelLayer {
                                        node_id,
                                        frame: FrameIndex(active_frame),
                                        layer_id,
                                    },
                                );
                            }
                        });
                        ui.add_enabled_ui(idx > 0, |ui| {
                            if ui
                                .small_button("M")
                                .on_hover_text("Merge layer down into layer below (undoable)")
                                .clicked()
                            {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::MergePixelLayerDown {
                                        node_id,
                                        frame: FrameIndex(active_frame),
                                        layer_id,
                                    },
                                );
                            }
                        });
                        ui.add_enabled_ui(idx > 0, |ui| {
                            if ui
                                .small_button("v")
                                .on_hover_text("Move layer down")
                                .clicked()
                            {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::ReorderPixelLayer {
                                        node_id,
                                        frame: FrameIndex(active_frame),
                                        from_index: idx,
                                        to_index: idx - 1,
                                    },
                                );
                            }
                        });
                        ui.add_enabled_ui(idx + 1 < layer_count, |ui| {
                            if ui
                                .small_button("^")
                                .on_hover_text("Move layer up")
                                .clicked()
                            {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::ReorderPixelLayer {
                                        node_id,
                                        frame: FrameIndex(active_frame),
                                        from_index: idx,
                                        to_index: idx + 1,
                                    },
                                );
                            }
                        });
                        if ui.small_button("R").on_hover_text("Rename layer").clicked() {
                            rename_state = Some((active_frame, layer_id, name.clone()));
                        }
                    });
                });
            });
        }
        ui.ctx()
            .data_mut(|d| d.insert_temp(rename_state_id, rename_state));
    }
}

#[derive(Clone)]
struct BoneRowSnapshot {
    id: BoneId,
    name: String,
    rest_pos: glam::Vec3,
    rest_rot: glam::Quat,
    pose_rot: glam::Quat,
}

#[derive(Clone)]
struct RigTargetSnapshot {
    id: NodeId,
    name: String,
    kind: tessel_core::NodeKind,
    active_in_rig: bool,
    bound_bone: Option<BoneId>,
    voxel_smooth: bool,
}

fn next_bone_name(rig: &tessel_core::CharacterRig, base: &str) -> String {
    if !rig.bones.iter().any(|b| b.name == base) {
        return base.to_string();
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{base} {idx}");
        if !rig.bones.iter().any(|b| b.name == candidate) {
            return candidate;
        }
        idx = idx.saturating_add(1);
    }
}

fn is_bone_or_descendant(
    rig: &tessel_core::CharacterRig,
    candidate_id: BoneId,
    bone_id: BoneId,
) -> bool {
    let mut curr = Some(candidate_id);
    let mut visited = BTreeSet::new();
    let max_hops = rig.bones.len().saturating_add(1);
    for _ in 0..max_hops {
        let Some(id) = curr else {
            return false;
        };
        if id == bone_id || !visited.insert(id) {
            return true;
        }
        curr = rig.bone(id).and_then(|b| b.parent);
    }
    curr.is_some()
}

fn valid_bone_parent_candidates(
    rig: &tessel_core::CharacterRig,
    bone_id: BoneId,
) -> Vec<(BoneId, String)> {
    rig.bones
        .iter()
        .filter(|b| !is_bone_or_descendant(rig, b.id, bone_id))
        .map(|b| (b.id, b.name.clone()))
        .collect()
}

fn rename_bone_if_changed(
    scene: &mut SceneState,
    history: &mut HistoryStack,
    bone_id: BoneId,
    draft: &str,
) -> Result<bool, String> {
    let trimmed = draft.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    if scene
        .character_rig
        .as_ref()
        .and_then(|r| r.bone(bone_id))
        .is_some_and(|b| b.name == trimmed)
    {
        return Ok(false);
    }
    history
        .execute(
            scene,
            Command::RenameBone {
                bone_id,
                name: trimmed.to_string(),
            },
        )
        .map(|()| true)
        .map_err(|e| e.to_string())
}

fn rig_builder_button(
    ui: &mut egui::Ui,
    label: &str,
    tooltip: &str,
    enabled: bool,
    danger: bool,
) -> bool {
    let ink = if danger && enabled {
        tokens::ERROR
    } else if enabled {
        tokens::ON_SURFACE
    } else {
        tokens::ON_SURFACE_VARIANT
    };
    let btn = egui::Button::new(RichText::new(label).size(11.5).color(ink))
        .fill(tokens::SURFACE_HIGH)
        .corner_radius(CornerRadius::same(4));
    ui.add_enabled(enabled, btn)
        .on_hover_text(tooltip)
        .clicked()
}

fn show_character_rig_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> super::RigIoRequests {
    let mut rig_io = super::RigIoRequests::default();
    ui.add_space(2.0);

    let Some(rig) = &scene.character_rig else {
        ui.label(
            RichText::new("No rig applied yet.")
                .size(11.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if rig_builder_button(ui, "Apply Biped", "Apply Biped Skeleton", true, false) {
                super::clear_rig_status(ui.ctx());
                super::exec_history(ui.ctx(), history, scene, Command::ApplyBipedRig);
            }
            if rig_builder_button(
                ui,
                "New Empty Rig",
                "Create an empty custom character rig",
                true,
                false,
            ) {
                super::clear_rig_status(ui.ctx());
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetCharacterRig {
                        rig: Some(tessel_core::CharacterRig::default()),
                    },
                );
            }
            if rig_builder_button(
                ui,
                "Import Rig",
                "Import rig template (.tesselrig.json / .glb)",
                true,
                false,
            ) {
                rig_io.import_rig = true;
            }
        });
        if let Some(status) = super::rig_status(ui.ctx()) {
            ui.add_space(4.0);
            ui.label(RichText::new(status).size(10.5).color(tokens::PRIMARY));
        }
        return rig_io;
    };

    let bones: Vec<BoneRowSnapshot> = rig
        .bones
        .iter()
        .map(|b| BoneRowSnapshot {
            id: b.id,
            name: b.name.clone(),
            rest_pos: b.rest_local.translation,
            rest_rot: b.rest_local.rotation,
            pose_rot: b.pose_local.rotation,
        })
        .collect();
    let next_root_name = next_bone_name(rig, "Root");
    let next_child_name = next_bone_name(rig, "Bone");
    let active_bone = scene
        .selected_bone
        .and_then(|bid| bones.iter().find(|b| b.id == bid))
        .or_else(|| bones.first())
        .cloned();
    let active_clip = rig.active_animation;
    let has_clips = !rig.animations.is_empty();
    let playback_time = rig.active_clip_time();
    let current_binding = scene.selected_node.and_then(|nid| {
        rig.bindings
            .iter()
            .find(|b| b.node_id == nid)
            .map(|b| b.bone_id)
    });
    let current_mask = scene
        .selected_node
        .and_then(|nid| rig.node_bone_masks.get(&nid).cloned());
    let rig_targets_cache_id = egui::Id::new("inspector_rig_targets_cache_v2");
    let rig_targets_key = (scene.scene_uid(), scene.revision);
    let rig_targets: std::sync::Arc<Vec<RigTargetSnapshot>> = ui
        .ctx()
        .data(|d| {
            d.get_temp::<((u64, u64), std::sync::Arc<Vec<RigTargetSnapshot>>)>(rig_targets_cache_id)
                .and_then(|(cached_key, cached_targets)| {
                    (cached_key == rig_targets_key).then_some(cached_targets)
                })
        })
        .unwrap_or_else(|| {
            let built = std::sync::Arc::new(
                scene
                    .nodes
                    .values()
                    .filter(|n| {
                        matches!(
                            n.kind,
                            tessel_core::NodeKind::VoxelVolume | tessel_core::NodeKind::LowPolyMesh
                        )
                    })
                    .map(|n| {
                        let bound_bone = rig
                            .bindings
                            .iter()
                            .find(|b| b.node_id == n.id)
                            .map(|b| b.bone_id);
                        RigTargetSnapshot {
                            id: n.id,
                            name: n.name.clone(),
                            kind: n.kind,
                            active_in_rig: rig.should_skin_node_with_kind(n.id, n.kind),
                            bound_bone,
                            voxel_smooth: rig.is_voxel_smooth_skinned(n.id),
                        }
                    })
                    .collect::<Vec<_>>(),
            );
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    rig_targets_cache_id,
                    (rig_targets_key, std::sync::Arc::clone(&built)),
                );
            });
            built
        });

    ui.horizontal_wrapped(|ui| {
        if rig_builder_button(
            ui,
            "New Empty Rig",
            "Replace rig with an empty custom rig",
            true,
            false,
        ) {
            super::clear_rig_status(ui.ctx());
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SetCharacterRig {
                    rig: Some(tessel_core::CharacterRig::default()),
                },
            );
        }
        if rig_builder_button(
            ui,
            "Import Rig",
            "Import rig template (.tesselrig.json / .glb)",
            true,
            false,
        ) {
            rig_io.import_rig = true;
        }
        if rig_builder_button(
            ui,
            "Export Rig",
            "Export rig template (.tesselrig.json)",
            true,
            false,
        ) {
            rig_io.export_rig = true;
        }
    });
    if let Some(status) = super::rig_status(ui.ctx()) {
        ui.add_space(4.0);
        ui.label(RichText::new(status).size(10.5).color(tokens::PRIMARY));
    }
    ui.add_space(6.0);

    ui.label(
        RichText::new("Rig Target Objects")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    if rig_targets.is_empty() {
        ui.label(
            RichText::new("No 3D objects in scene.")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    } else {
        let poly_targets: Vec<&RigTargetSnapshot> = rig_targets
            .iter()
            .filter(|t| t.kind == tessel_core::NodeKind::LowPolyMesh)
            .collect();
        let voxel_targets: Vec<&RigTargetSnapshot> = rig_targets
            .iter()
            .filter(|t| t.kind == tessel_core::NodeKind::VoxelVolume)
            .collect();
        egui::ScrollArea::vertical()
            .id_salt("rig_targets_scroll")
            .max_height(180.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if !poly_targets.is_empty() {
                    ui.label(
                        RichText::new("Poly Meshes (Smooth Skinning)")
                            .size(10.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    for target in &poly_targets {
                        let target_id = target.id;
                        let mut is_skinned = target.active_in_rig;
                        ui.push_id(("poly_target", target_id), |ui| {
                            ui.horizontal(|ui| {
                                if ui
                                    .checkbox(&mut is_skinned, &target.name)
                                    .on_hover_text(
                                        "Include this Poly mesh in character rig skinning deformation",
                                    )
                                    .changed()
                                {
                                    super::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::SetNodeRigSkinned {
                                            node_id: target_id,
                                            skinned: is_skinned,
                                        },
                                    );
                                }
                                if let Some(bid) = target.bound_bone {
                                    let bname = bones
                                        .iter()
                                        .find(|b| b.id == bid)
                                        .map(|b| b.name.as_str())
                                        .unwrap_or("Bone");
                                    ui.label(
                                        RichText::new(format!("[Rigid: {bname}]"))
                                            .size(9.5)
                                            .color(tokens::PRIMARY),
                                    );
                                }
                            });
                        });
                    }
                }
                if !voxel_targets.is_empty() {
                    if !poly_targets.is_empty() {
                        ui.add_space(4.0);
                    }
                    ui.label(
                        RichText::new("Voxel Volumes (Rigid Segment Default)")
                            .size(10.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    for target in &voxel_targets {
                        let target_id = target.id;
                        let mut smooth_opt_in = target.voxel_smooth;
                        let status_tag = if let Some(bid) = target.bound_bone {
                            let bname = bones
                                .iter()
                                .find(|b| b.id == bid)
                                .map(|b| b.name.as_str())
                                .unwrap_or("Bone");
                            format!("Rigid -> {bname}")
                        } else if smooth_opt_in {
                            "Smooth Opt-In".to_string()
                        } else {
                            "Static (Bind Bone)".to_string()
                        };
                        ui.push_id(("voxel_target", target_id), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                let selected = scene.selected_node == Some(target_id);
                                if ui
                                    .selectable_label(selected, &target.name)
                                    .on_hover_text(
                                        "Select voxel volume to assign rigid bone or auto-split",
                                    )
                                    .clicked()
                                {
                                    scene.selected_node = Some(target_id);
                                }
                                ui.label(
                                    RichText::new(format!("[{status_tag}]"))
                                        .size(9.5)
                                        .color(if target.bound_bone.is_some() {
                                            tokens::PRIMARY
                                        } else {
                                            tokens::ON_SURFACE_VARIANT
                                        }),
                                );
                                if ui
                                    .checkbox(&mut smooth_opt_in, "Smooth")
                                    .on_hover_text(
                                        "Opt-in smooth vertex skinning (may distort voxel cubes; custom weights & morphs require Poly conversion)",
                                    )
                                    .changed()
                                {
                                    super::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::SetNodeRigSkinned {
                                            node_id: target_id,
                                            skinned: smooth_opt_in,
                                        },
                                    );
                                }
                            });
                        });
                    }
                }
            });
    }
    ui.add_space(6.0);

    if let Some(selected_id) = scene.selected_node {
        if let Some((node_name, node_kind)) = scene
            .nodes
            .get(&selected_id)
            .map(|node| (node.name.clone(), node.kind))
        {
            if node_kind == tessel_core::NodeKind::VoxelVolume {
                let mut voxel_smooth = scene
                    .character_rig
                    .as_ref()
                    .is_some_and(|r| r.is_voxel_smooth_skinned(selected_id));
                ui.label(
                    RichText::new(format!("Voxel Rig ('{node_name}'): Rigid Segment Binding"))
                        .strong()
                        .size(11.0)
                        .color(tokens::ON_SURFACE),
                );
                if !bones.is_empty() {
                    ui.label(
                        RichText::new("Rigid Bind to Bone (default — keeps cubes crisp):")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .selectable_label(current_binding.is_none(), "None (Static)")
                            .clicked()
                        {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::BindNodeToBone {
                                    node_id: selected_id,
                                    bone_id: None,
                                },
                            );
                        }
                        for bone in &bones {
                            if ui
                                .selectable_label(current_binding == Some(bone.id), &bone.name)
                                .clicked()
                            {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::BindNodeToBone {
                                        node_id: selected_id,
                                        bone_id: Some(bone.id),
                                    },
                                );
                            }
                        }
                    });
                    ui.add_space(4.0);
                    let hide_src_id =
                        egui::Id::new(("dp4_split_voxel_hide_src", scene.scene_uid(), selected_id));
                    let mut hide_source = ui
                        .ctx()
                        .data(|d| d.get_temp::<bool>(hide_src_id))
                        .unwrap_or(true);
                    let regions_id =
                        egui::Id::new(("dp4_split_voxel_regions", scene.scene_uid(), selected_id));
                    let mut regions = ui
                        .ctx()
                        .data(|d| d.get_temp::<Vec<tessel_core::VoxelBoneRegion>>(regions_id))
                        .unwrap_or_default();
                    regions.retain(|r| bones.iter().any(|b| b.id == r.bone_id));
                    let non_empty = scene
                        .voxel_volumes
                        .get(&selected_id)
                        .is_some_and(|v| !v.is_empty());
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                non_empty,
                                egui::Button::new("Auto-Split to Rigid Bone Parts").small(),
                            )
                            .on_hover_text(
                                "Partition this VoxelVolume into rigid child VoxelVolume parts using explicit bone regions (if any) plus nearest-bone fallback",
                            )
                            .clicked()
                        {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::SplitVoxelVolumeByRig {
                                    node_id: selected_id,
                                    regions: regions.clone(),
                                    hide_source,
                                },
                            );
                        }
                        if ui
                            .add_enabled(
                                !bones.is_empty(),
                                egui::Button::new("+ Region").small(),
                            )
                            .on_hover_text(
                                "Add an explicit voxel-space AABB bone region override for splitting",
                            )
                            .clicked()
                        {
                            if let Some(first_bone) = bones.first() {
                                let (min, max) = scene
                                    .voxel_volumes
                                    .get(&selected_id)
                                    .and_then(|v| v.bounds())
                                    .unwrap_or((
                                        tessel_core::VoxelCoord::new(0, 0, 0),
                                        tessel_core::VoxelCoord::new(4, 4, 4),
                                    ));
                                regions.push(tessel_core::VoxelBoneRegion {
                                    bone_id: first_bone.id,
                                    min,
                                    max,
                                });
                            }
                        }
                        ui.checkbox(&mut hide_source, "Hide original");
                    });
                    if !regions.is_empty() {
                        let mut remove_idx: Option<usize> = None;
                        for (idx, reg) in regions.iter_mut().enumerate() {
                            ui.push_id(("voxel_bone_region_row", selected_id, idx), |ui| {
                                let bone_lbl = bones
                                    .iter()
                                    .find(|b| b.id == reg.bone_id)
                                    .map(|b| b.name.as_str())
                                    .unwrap_or("Bone");
                                ui.horizontal_wrapped(|ui| {
                                    egui::ComboBox::from_id_salt((
                                        "voxel_bone_region_combo",
                                        selected_id,
                                        idx,
                                    ))
                                    .width(96.0)
                                    .selected_text(bone_lbl)
                                    .show_ui(ui, |ui| {
                                        for bone in &bones {
                                            ui.selectable_value(
                                                &mut reg.bone_id,
                                                bone.id,
                                                &bone.name,
                                            );
                                        }
                                    });
                                    if ui
                                        .small_button("×")
                                        .on_hover_text("Remove bone region override")
                                        .clicked()
                                    {
                                        remove_idx = Some(idx);
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("Min")
                                            .size(9.5)
                                            .color(tokens::ON_SURFACE_VARIANT),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.min.x)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("X "),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.min.y)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("Y "),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.min.z)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("Z "),
                                    );
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("Max")
                                            .size(9.5)
                                            .color(tokens::ON_SURFACE_VARIANT),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.max.x)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("X "),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.max.y)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("Y "),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.max.z)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("Z "),
                                    );
                                });
                            });
                        }
                        if let Some(idx) = remove_idx {
                            if idx < regions.len() {
                                regions.remove(idx);
                            }
                        }
                    }
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(hide_src_id, hide_source);
                        d.insert_temp(regions_id, regions);
                    });
                }
                ui.add_space(4.0);
                if ui
                    .checkbox(&mut voxel_smooth, "Opt-in Smooth Vertex Skinning")
                    .on_hover_text(
                        "Explicitly enable smooth multi-bone vertex skinning on this VoxelVolume (may stretch/distort cubes)",
                    )
                    .changed()
                {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetNodeRigSkinned {
                            node_id: selected_id,
                            skinned: voxel_smooth,
                        },
                    );
                }
                ui.label(
                    RichText::new(
                        "Note: Voxel volumes use rigid segments by default and do not support custom vertex weights or morph targets.",
                    )
                    .size(9.5)
                    .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.add_space(6.0);
            } else if node_kind == tessel_core::NodeKind::LowPolyMesh {
                let selected_skinned = scene
                    .character_rig
                    .as_ref()
                    .is_some_and(|r| r.should_skin_node_with_kind(selected_id, node_kind));
                let node_tier = scene
                    .render_ref_for_node(selected_id)
                    .map(|r| r.type_file)
                    .unwrap_or_else(|| scene.single_asset_type_file());
                let allows_adv_weights =
                    !node_tier.is_poly() || node_tier.allows_advanced_weight_paint();
                let max_inf = if node_tier.is_poly() {
                    node_tier.max_skin_influences().max(1)
                } else {
                    4
                };
                let mut skinned_toggle = selected_skinned;
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .checkbox(&mut skinned_toggle, "Skinned by Rig")
                        .on_hover_text(
                            "Toggle whether the selected Poly mesh is deformed by this rig",
                        )
                        .changed()
                    {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetNodeRigSkinned {
                                node_id: selected_id,
                                skinned: skinned_toggle,
                            },
                        );
                    }
                    let tier_tag = if allows_adv_weights {
                        format!("Smooth {max_inf}-Bone")
                    } else {
                        format!("Low-Poly Hard {max_inf}-Bone")
                    };
                    ui.label(
                        RichText::new(format!("[{tier_tag}]"))
                            .size(9.5)
                            .color(tokens::PRIMARY),
                    );
                });
                if !selected_skinned {
                    ui.label(
                        RichText::new("Excluded from rig deformation.")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.add_space(6.0);
                } else if !bones.is_empty() {
                    ui.label(
                        RichText::new(format!("Bind '{node_name}' to Bone (Rigid):"))
                            .size(11.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .selectable_label(current_binding.is_none(), "None (Auto/Weights)")
                            .clicked()
                        {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::BindNodeToBone {
                                    node_id: selected_id,
                                    bone_id: None,
                                },
                            );
                        }
                        for bone in &bones {
                            if ui
                                .selectable_label(current_binding == Some(bone.id), &bone.name)
                                .clicked()
                            {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::BindNodeToBone {
                                        node_id: selected_id,
                                        bone_id: Some(bone.id),
                                    },
                                );
                            }
                        }
                    });
                    ui.add_space(4.0);

                    let painted_count = scene
                        .lowpoly_meshes
                        .get(&selected_id)
                        .map_or(0, |m| m.skin_weights.len());
                    ui.label(
                        RichText::new(format!(
                            "Weight Paint Utilities ({painted_count} painted verts):"
                        ))
                        .size(10.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                painted_count > 0,
                                egui::Button::new(format!("Normalize ({max_inf}B)")).small(),
                            )
                            .on_hover_text(format!(
                                "Normalize painted weights and cap to {max_inf} bone influences per vertex"
                            ))
                            .clicked()
                        {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::ProcessMeshSkinWeights {
                                    node_id: selected_id,
                                    op: tessel_core::MeshWeightOp::Normalize {
                                        max_influences: max_inf,
                                    },
                                },
                            );
                        }
                        if ui
                            .add_enabled(
                                painted_count > 0 && allows_adv_weights,
                                egui::Button::new("Smooth").small(),
                            )
                            .on_hover_text(if allows_adv_weights {
                                "Smooth painted weights across neighboring vertices"
                            } else {
                                "Smooth weight blending requires Low-Mid-Poly or higher tier"
                            })
                            .clicked()
                        {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::ProcessMeshSkinWeights {
                                    node_id: selected_id,
                                    op: tessel_core::MeshWeightOp::Smooth {
                                        iterations: 2,
                                        factor: 0.45,
                                        max_influences: max_inf,
                                    },
                                },
                            );
                        }
                        if ui
                            .add_enabled(
                                painted_count > 0 && allows_adv_weights,
                                egui::Button::new("Mirror L→R").small(),
                            )
                            .on_hover_text(if allows_adv_weights {
                                "Mirror painted vertex weights from +X (Left) to -X (Right) swapping Left/Right bones"
                            } else {
                                "Mirror X weights requires Low-Mid-Poly or higher tier"
                            })
                            .clicked()
                        {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::ProcessMeshSkinWeights {
                                    node_id: selected_id,
                                    op: tessel_core::MeshWeightOp::MirrorX {
                                        left_to_right: true,
                                    },
                                },
                            );
                        }
                        if ui
                            .add_enabled(
                                painted_count > 0 && allows_adv_weights,
                                egui::Button::new("Mirror R→L").small(),
                            )
                            .on_hover_text(if allows_adv_weights {
                                "Mirror painted vertex weights from -X (Right) to +X (Left) swapping Right/Left bones"
                            } else {
                                "Mirror X weights requires Low-Mid-Poly or higher tier"
                            })
                            .clicked()
                        {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::ProcessMeshSkinWeights {
                                    node_id: selected_id,
                                    op: tessel_core::MeshWeightOp::MirrorX {
                                        left_to_right: false,
                                    },
                                },
                            );
                        }
                    });
                    if !allows_adv_weights {
                        ui.label(
                            RichText::new(
                                "Low-Poly tier uses Rigid Bone Binding / Hard 1–2 Bone skinning. Upgrade to Low-Mid-Poly+ for 4-bone Smooth & Mirror X weights.",
                            )
                            .size(9.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                        );
                    }
                    ui.add_space(6.0);

                    ui.label(
                        RichText::new(format!("Bone Mask ('{node_name}'):"))
                            .size(11.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui.selectable_label(current_mask.is_none(), "All").clicked() {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::SetNodeBoneMask {
                                    node_id: selected_id,
                                    bone_ids: None,
                                },
                            );
                        }
                        for bone in &bones {
                            let in_mask = current_mask
                                .as_ref()
                                .is_some_and(|list| list.contains(&bone.id));
                            if ui.selectable_label(in_mask, &bone.name).clicked() {
                                let next_mask =
                                    toggle_bone_in_mask(current_mask.as_deref(), bone.id);
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::SetNodeBoneMask {
                                        node_id: selected_id,
                                        bone_ids: next_mask,
                                    },
                                );
                            }
                        }
                    });
                    ui.add_space(6.0);
                }
            }
        }
    }

    if !bones.is_empty() {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Pose Editor (Degrees)")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::hud_icon_button(
                    ui,
                    ToolIcon::Reset,
                    "Reset all bones to rest pose",
                    false,
                ) {
                    super::exec_history(ui.ctx(), history, scene, Command::ResetCharacterPose);
                }
                if icons::text_icon_button(ui, "Floor", "Clamp rig to floor (y=0)", false) {
                    if let Some(rig_ref) = &scene.character_rig {
                        let mut clamped = rig_ref.clone();
                        let bounds = tessel_core::SkinnedBoundsCache::from_scene(scene, rig_ref);
                        match clamped.clamp_sub_skeleton_to_floor_with_bounds(
                            "",
                            0.0,
                            bounds.as_ref(),
                        ) {
                            None => {
                                super::push_ui_error(
                                    ui.ctx(),
                                    "Floor clamp found no bones to adjust.",
                                );
                            }
                            Some((root_id, _, _)) => {
                                if let Some(root) = clamped.bone(root_id) {
                                    super::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::SetBoneTranslation {
                                            bone_id: root_id,
                                            translation: root.pose_local.translation,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            for bone in &bones {
                ui.push_id(bone.id, |ui| {
                    let selected = active_bone.as_ref().is_some_and(|ab| ab.id == bone.id);
                    if ui.selectable_label(selected, &bone.name).clicked() {
                        scene.selected_bone = Some(bone.id);
                    }
                });
            }
        });
        ui.add_space(6.0);
    }

    ui.label(
        RichText::new("Bone Builder")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        if rig_builder_button(
            ui,
            "+ Root Bone",
            "Add a new root bone to the rig",
            true,
            false,
        ) {
            let prev_len = scene.character_rig.as_ref().map_or(0, |r| r.bones.len());
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddBone {
                    name: next_root_name,
                    parent: None,
                    position: glam::Vec3::new(0.0, 0.8, 0.0),
                },
            );
            if scene
                .character_rig
                .as_ref()
                .is_some_and(|r| r.bones.len() > prev_len)
            {
                scene.selected_bone = scene
                    .character_rig
                    .as_ref()
                    .and_then(|r| r.bones.last().map(|b| b.id));
            }
        }
        if rig_builder_button(
            ui,
            "+ Child Bone",
            "Add a child bone under the selected bone",
            active_bone.is_some(),
            false,
        ) {
            if let Some(ref parent_bone) = active_bone {
                let prev_len = scene.character_rig.as_ref().map_or(0, |r| r.bones.len());
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::AddBone {
                        name: next_child_name,
                        parent: Some(parent_bone.id),
                        position: glam::Vec3::new(0.0, 0.25, 0.0),
                    },
                );
                if scene
                    .character_rig
                    .as_ref()
                    .is_some_and(|r| r.bones.len() > prev_len)
                {
                    scene.selected_bone = scene
                        .character_rig
                        .as_ref()
                        .and_then(|r| r.bones.last().map(|b| b.id));
                }
            }
        }
        if rig_builder_button(
            ui,
            "Delete",
            "Remove the selected bone and its descendants",
            active_bone.is_some(),
            true,
        ) {
            if let Some(ref target_bone) = active_bone {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::RemoveBone {
                        bone_id: target_bone.id,
                    },
                );
                scene.selected_bone = scene
                    .character_rig
                    .as_ref()
                    .and_then(|r| r.bones.first().map(|b| b.id));
            }
        }
    });

    if bones.is_empty() {
        ui.add_space(4.0);
        ui.label(
            RichText::new("No bones yet. Click + Root Bone to add one.")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    } else if let Some(ref bone) = active_bone {
        ui.add_space(4.0);
        let draft_id = egui::Id::new(("bone_builder_rename_draft", scene.scene_uid()));
        let mut draft =
            ui.ctx()
                .data_mut(|d| match d.get_temp::<(BoneId, String, String)>(draft_id) {
                    Some((cached_id, seen_name, cached_draft))
                        if cached_id == bone.id && seen_name == bone.name =>
                    {
                        cached_draft
                    }
                    _ => bone.name.clone(),
                });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Name")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            let edit = ui.add(
                egui::TextEdit::singleline(&mut draft)
                    .desired_width(118.0)
                    .hint_text("Bone name"),
            );
            let apply_clicked = ui.small_button("Apply").clicked();
            let enter_pressed = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let escape_pressed = edit.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
            if escape_pressed {
                draft = bone.name.clone();
            } else if apply_clicked || enter_pressed || edit.lost_focus() {
                if let Err(err) = rename_bone_if_changed(scene, history, bone.id, &draft) {
                    super::push_ui_error(ui.ctx(), err);
                }
                if let Some(updated_name) = scene
                    .character_rig
                    .as_ref()
                    .and_then(|r| r.bone(bone.id))
                    .map(|b| b.name.clone())
                {
                    draft = updated_name;
                }
            }
        });
        let latest_name = scene
            .character_rig
            .as_ref()
            .and_then(|r| r.bone(bone.id))
            .map_or_else(|| bone.name.clone(), |b| b.name.clone());
        ui.ctx()
            .data_mut(|d| d.insert_temp(draft_id, (bone.id, latest_name, draft)));

        let current_parent = scene
            .character_rig
            .as_ref()
            .and_then(|r| r.bone(bone.id))
            .and_then(|b| b.parent);
        let current_parent_label = current_parent
            .and_then(|pid| bones.iter().find(|b| b.id == pid).map(|b| b.name.as_str()))
            .unwrap_or("None (Root)")
            .to_string();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Parent")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            egui::ComboBox::from_id_salt(("bone_parent_selector", bone.id))
                .width(ui.available_width().max(96.0))
                .selected_text(current_parent_label)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(current_parent.is_none(), "None (Root)")
                        .clicked()
                        && current_parent.is_some()
                    {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::ReparentBone {
                                bone_id: bone.id,
                                parent: None,
                            },
                        );
                    }
                    let parent_candidates = scene
                        .character_rig
                        .as_ref()
                        .map(|r| valid_bone_parent_candidates(r, bone.id))
                        .unwrap_or_default();
                    for (cand_id, cand_name) in &parent_candidates {
                        ui.push_id(*cand_id, |ui| {
                            if ui
                                .selectable_label(current_parent == Some(*cand_id), cand_name)
                                .clicked()
                                && current_parent != Some(*cand_id)
                            {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::ReparentBone {
                                        bone_id: bone.id,
                                        parent: Some(*cand_id),
                                    },
                                );
                            }
                        });
                    }
                });
        });

        let mut rest_pos = scene
            .character_rig
            .as_ref()
            .and_then(|r| r.bone(bone.id))
            .map_or(bone.rest_pos, |b| b.rest_local.translation);
        let mut rest_changed = false;
        let mut rest_dragging = false;
        let mut rest_drag_stopped = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Rest Pos")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            for (prefix, val) in [
                ("X ", &mut rest_pos.x),
                ("Y ", &mut rest_pos.y),
                ("Z ", &mut rest_pos.z),
            ] {
                let resp = ui.add(
                    egui::DragValue::new(val)
                        .speed(0.02)
                        .prefix(prefix)
                        .fixed_decimals(2),
                );
                rest_changed |= resp.changed();
                rest_dragging |= resp.dragged();
                rest_drag_stopped |= resp.drag_stopped();
            }
        });
        if rest_changed || rest_drag_stopped {
            let bone_id = bone.id;
            super::commit_debounced_command(
                ui.ctx(),
                egui::Id::new(("bone_rest_pos_debounce", bone_id)),
                history,
                scene,
                rest_changed,
                rest_dragging,
                rest_drag_stopped,
                |s| {
                    s.character_rig
                        .as_ref()
                        .and_then(|r| r.bone(bone_id))
                        .map(|b| Command::SetBoneRestPosition {
                            bone_id,
                            position: b.rest_local.translation,
                        })
                },
                Command::SetBoneRestPosition {
                    bone_id,
                    position: rest_pos,
                },
            );
        }
    }
    ui.add_space(6.0);

    if let Some(bone) = active_bone {
        ui.add_space(4.0);

        let bone_id = bone.id;
        let name = bone.name;
        let rest_rot = bone.rest_rot;
        let pose_rot = bone.pose_rot;
        let delta_rot = rest_rot.inverse() * pose_rot;
        let (rx, ry, rz) = delta_rot.to_euler(glam::EulerRot::XYZ);
        let mut rx_deg = rx.to_degrees();
        let mut ry_deg = ry.to_degrees();
        let mut rz_deg = rz.to_degrees();

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Bone: {name}"))
                    .strong()
                    .size(11.5)
                    .color(tokens::PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(has_clips, |ui| {
                    if icons::hud_icon_button(ui, ToolIcon::Keyframe, "Key", false) {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetAnimationKeyframe {
                                clip_index: active_clip,
                                bone_id,
                                keyframe: Keyframe::rotation_only(playback_time, delta_rot),
                            },
                        );
                    }
                });
                if icons::hud_icon_button(ui, ToolIcon::Reset, "Reset bone pose", false) {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetBoneRotation {
                            bone_id,
                            rotation: rest_rot,
                        },
                    );
                }
            });
        });

        let mut changed = false;
        let mut dragging = false;
        let mut drag_stopped = false;
        for resp in [
            ui.add(egui::Slider::new(&mut rx_deg, -180.0..=180.0).text("Pitch")),
            ui.add(egui::Slider::new(&mut ry_deg, -180.0..=180.0).text("Yaw")),
            ui.add(egui::Slider::new(&mut rz_deg, -180.0..=180.0).text("Roll")),
        ] {
            changed |= resp.changed();
            dragging |= resp.dragged();
            drag_stopped |= resp.drag_stopped();
        }
        if changed || drag_stopped {
            let next_delta = glam::Quat::from_euler(
                glam::EulerRot::XYZ,
                rx_deg.to_radians(),
                ry_deg.to_radians(),
                rz_deg.to_radians(),
            );
            super::commit_debounced_command(
                ui.ctx(),
                egui::Id::new(("bone_pose_debounce", bone_id)),
                history,
                scene,
                changed,
                dragging,
                drag_stopped,
                |s| {
                    s.character_rig
                        .as_ref()
                        .and_then(|r| r.bone(bone_id))
                        .map(|b| Command::SetBoneRotation {
                            bone_id,
                            rotation: b.pose_local.rotation,
                        })
                },
                Command::SetBoneRotation {
                    bone_id,
                    rotation: rest_rot * next_delta,
                },
            );
        }

        ui.add_space(6.0);
        ui.label(
            RichText::new("Stick Gizmo (Octahedral)")
                .strong()
                .size(12.0)
                .color(tokens::ON_SURFACE),
        );
        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut scene.stick_gizmo.enabled, "Octahedral")
                .changed()
            {
                scene.dirty_viewport = true;
            }
            ui.checkbox(&mut scene.stick_gizmo.mirror_lr, "Mirror L/R");
        });
        ui.horizontal_wrapped(|ui| {
            for (mode, lbl) in [
                (tessel_core::StickGizmoMode::Roll, "Roll"),
                (tessel_core::StickGizmoMode::Pitch, "Pitch"),
                (tessel_core::StickGizmoMode::Yaw, "Yaw"),
                (tessel_core::StickGizmoMode::Twist, "Twist"),
                (tessel_core::StickGizmoMode::RollTwist, "R+T"),
            ] {
                if ui
                    .selectable_label(scene.stick_gizmo.mode == mode, lbl)
                    .clicked()
                {
                    scene.stick_gizmo.mode = mode;
                    scene.dirty_viewport = true;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Snap:")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            for (snap, lbl) in [(0.0f32, "Off"), (5.0, "5°"), (15.0, "15°"), (45.0, "45°")] {
                if ui
                    .selectable_label((scene.stick_gizmo.snap_deg - snap).abs() < 1e-3, lbl)
                    .clicked()
                {
                    scene.stick_gizmo.snap_deg = snap;
                }
            }
        });
        ui.horizontal(|ui| {
            let step = if scene.stick_gizmo.snap_deg > 0.0 {
                scene.stick_gizmo.snap_deg
            } else {
                15.0
            };
            for (lbl, delta_deg) in [
                (&format!("-{step:.0}°"), -step),
                (&format!("+{step:.0}°"), step),
            ] {
                if ui.small_button(lbl).clicked() {
                    let params = tessel_core::StickGizmoParams {
                        bone_id,
                        mode: scene.stick_gizmo.mode,
                        angle_deg: delta_deg,
                        chain_len: scene.stick_gizmo.twist_chain_len,
                        snap_deg: scene.stick_gizmo.snap_deg,
                        mirror_lr: scene.stick_gizmo.mirror_lr,
                        axis_lock: scene.stick_gizmo.axis_lock,
                    };
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::ApplyStickGizmoPose { params },
                    );
                }
            }
        });
    }

    rig_io
}

fn toggle_bone_in_mask(current: Option<&[BoneId]>, bone_id: BoneId) -> Option<Vec<BoneId>> {
    let mut next = current.map(ToOwned::to_owned).unwrap_or_default();
    if let Some(pos) = next.iter().position(|b| *b == bone_id) {
        next.remove(pos);
    } else {
        next.push(bone_id);
    }
    if next.is_empty() {
        None
    } else {
        Some(next)
    }
}

fn rename_node_if_changed(
    scene: &mut SceneState,
    history: &mut HistoryStack,
    node_id: NodeId,
    draft: &str,
) -> bool {
    let trimmed = draft.trim();
    if trimmed.is_empty() {
        return false;
    }
    if scene.nodes.get(&node_id).is_some_and(|n| n.name == trimmed) {
        return false;
    }
    history
        .execute(
            scene,
            Command::RenameNode {
                node_id,
                name: trimmed.to_string(),
            },
        )
        .is_ok()
}

const MAX_OUTLINER_DEPTH: usize = 16;
const OUTLINER_SLOT_PX: f32 = 20.0;
const MAX_OUTLINER_INDENT_PX: f32 = 120.0;
const OUTLINER_SCROLL_RIGHT_PAD_PX: f32 = 14.0;

#[derive(Debug, Clone, PartialEq, Eq)]
struct OutlinerRow {
    id: NodeId,
    name: String,
    kind: tessel_core::NodeKind,
    visible: bool,
    depth: usize,
    has_children: bool,
    collapsed: bool,
}

struct OutlinerTreeBuilder<'a> {
    scene: &'a SceneState,
    children_by_parent: BTreeMap<NodeId, Vec<NodeId>>,
    collapsed: &'a BTreeSet<NodeId>,
    visited: BTreeSet<NodeId>,
    rows: Vec<OutlinerRow>,
}

impl OutlinerTreeBuilder<'_> {
    fn visit(&mut self, node_id: NodeId, depth: usize, emit: bool) {
        if !self.visited.insert(node_id) {
            return;
        }
        let Some(node) = self.scene.nodes.get(&node_id) else {
            return;
        };
        let children = self
            .children_by_parent
            .get(&node_id)
            .cloned()
            .unwrap_or_default();
        let has_children = children.iter().any(|cid| !self.visited.contains(cid));
        let collapsed = has_children && self.collapsed.contains(&node_id);

        if emit {
            self.rows.push(OutlinerRow {
                id: node.id,
                name: node.name.clone(),
                kind: node.kind,
                visible: node.visible,
                depth,
                has_children,
                collapsed,
            });
        }

        if depth >= MAX_OUTLINER_DEPTH {
            return;
        }

        let emit_children = emit && !collapsed;
        for child_id in children {
            self.visit(child_id, depth + 1, emit_children);
        }
    }
}

fn build_outliner_tree_rows(scene: &SceneState, collapsed: &BTreeSet<NodeId>) -> Vec<OutlinerRow> {
    let mut children_by_parent: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    let mut roots: Vec<NodeId> = Vec::new();

    for (&id, node) in &scene.nodes {
        match node.parent {
            Some(pid) if pid != id && scene.nodes.contains_key(&pid) => {
                children_by_parent.entry(pid).or_default().push(id);
            }
            _ => roots.push(id),
        }
    }

    let mut builder = OutlinerTreeBuilder {
        scene,
        children_by_parent,
        collapsed,
        visited: BTreeSet::new(),
        rows: Vec::with_capacity(scene.nodes.len()),
    };

    for root_id in roots {
        builder.visit(root_id, 0, true);
    }

    // Fallback pass: surface any remaining unvisited nodes (closed parent cycles or chains beyond
    // MAX_OUTLINER_DEPTH) safely at root depth without dropping any node.
    for &id in scene.nodes.keys() {
        if !builder.visited.contains(&id) {
            builder.visit(id, 0, true);
        }
    }

    builder.rows
}

fn is_node_or_descendant(scene: &SceneState, candidate_id: NodeId, node_id: NodeId) -> bool {
    let mut curr = Some(candidate_id);
    let mut visited = BTreeSet::new();
    for _ in 0..MAX_OUTLINER_DEPTH {
        let Some(id) = curr else {
            return false;
        };
        if id == node_id || !visited.insert(id) {
            return true;
        }
        curr = scene.nodes.get(&id).and_then(|n| n.parent);
    }
    curr.is_some()
}

fn valid_parent_candidates(scene: &SceneState, node_id: NodeId) -> Vec<(NodeId, String)> {
    scene
        .nodes
        .iter()
        .filter(|(&cand_id, _)| !is_node_or_descendant(scene, cand_id, node_id))
        .map(|(&cand_id, node)| (cand_id, node.name.clone()))
        .collect()
}

fn outliner_text_button(ui: &mut egui::Ui, label: &str, tooltip: &str) -> bool {
    let btn = egui::Button::new(
        RichText::new(label)
            .size(11.0)
            .color(tokens::ON_SURFACE_VARIANT),
    )
    .min_size(egui::vec2(48.0, 20.0))
    .fill(egui::Color32::TRANSPARENT)
    .corner_radius(CornerRadius::same(3));
    ui.add(btn).on_hover_text(tooltip).clicked()
}

fn create_outliner_group_command(scene: &SceneState) -> Command {
    let parent = scene.selected_node.filter(|id| {
        scene
            .nodes
            .get(id)
            .is_some_and(|n| n.kind == tessel_core::NodeKind::Group)
    });
    Command::CreateGroupNode {
        name: next_outliner_node_name(scene, "Group"),
        transform: tessel_core::Transform::default(),
        parent,
    }
}

fn create_outliner_light_command(scene: &SceneState, kind: tessel_core::SceneLightKind) -> Command {
    let parent = scene.selected_node.filter(|id| {
        scene
            .nodes
            .get(id)
            .is_some_and(|n| n.kind == tessel_core::NodeKind::Group)
    });
    let (base_name, pos, aim_target) = match kind {
        tessel_core::SceneLightKind::Point => ("Point Light", glam::Vec3::new(1.5, 2.5, 1.5), None),
        tessel_core::SceneLightKind::Spot => (
            "Spot Light",
            glam::Vec3::new(0.0, 3.5, 2.5),
            Some(glam::Vec3::new(0.0, 0.5, 0.0)),
        ),
        tessel_core::SceneLightKind::Rim => (
            "Rim Light",
            glam::Vec3::new(-2.5, 2.0, -2.5),
            Some(glam::Vec3::new(0.0, 0.8, 0.0)),
        ),
    };
    let rotation = aim_target
        .and_then(|target| tessel_core::quat_from_light_direction(target - pos).ok())
        .unwrap_or(glam::Quat::IDENTITY);
    Command::AddLightNode {
        name: next_outliner_node_name(scene, base_name),
        light: tessel_core::SceneLight::default_for_kind(kind),
        transform: tessel_core::Transform {
            translation: pos,
            rotation,
            scale: glam::Vec3::ONE,
        },
        parent,
    }
}

fn outliner_icon_button(
    ui: &mut egui::Ui,
    icon: ToolIcon,
    tooltip: &str,
    active: bool,
    danger: bool,
) -> bool {
    let ink = if danger {
        tokens::ERROR
    } else if active {
        tokens::PRIMARY
    } else {
        tokens::ON_SURFACE_VARIANT
    };
    let fill = if active {
        tokens::SURFACE_HIGHEST
    } else {
        egui::Color32::TRANSPARENT
    };
    let btn = egui::Button::new(RichText::new(icon.glyph()).size(13.0).color(ink))
        .min_size(egui::vec2(22.0, 20.0))
        .fill(fill)
        .corner_radius(CornerRadius::same(3));
    ui.add(btn).on_hover_text(tooltip).clicked()
}

fn next_outliner_node_name(scene: &SceneState, base: &str) -> String {
    if !scene.nodes.values().any(|n| n.name == base) {
        return base.to_string();
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{base} {idx}");
        if !scene.nodes.values().any(|n| n.name == candidate) {
            return candidate;
        }
        idx = idx.saturating_add(1);
    }
}

fn next_rig_bone_name(rig: &tessel_core::CharacterRig, base: &str) -> String {
    let mut idx = rig.bones.len().saturating_add(1);
    loop {
        let candidate = format!("{base}_{idx}");
        if !rig.bones.iter().any(|b| b.name == candidate) {
            return candidate;
        }
        idx = idx.saturating_add(1);
    }
}

fn next_rig_socket_name(rig: &tessel_core::CharacterRig, base: &str) -> String {
    let mut idx = rig.sockets.len().saturating_add(1);
    loop {
        let candidate = format!("{base}_{idx}");
        if !rig.sockets.iter().any(|s| s.name == candidate) {
            return candidate;
        }
        idx = idx.saturating_add(1);
    }
}

fn outliner_add_tooltip(scene: &SceneState) -> &'static str {
    match scene.active_mode {
        AppMode::Pixel => "Add Pixel Canvas",
        AppMode::Voxel => "Add Voxel Volume",
        AppMode::LowPoly => "Add Low-Poly Mesh",
        AppMode::Character => {
            if scene.character_rig.is_some() {
                "Add Child Bone to Active Rig"
            } else {
                "Apply Humanoid Rig (19 Bones)"
            }
        }
    }
}

fn create_studio_outliner_node_command(
    scene: &SceneState,
    child_group_path: &tessel_core::GroupPath,
) -> Option<Command> {
    let tf = scene.render_refs.get(child_group_path)?.type_file;
    let inner = match tf {
        tessel_core::GroupTypeFile::Pixel => Command::CreatePixelCanvas {
            name: next_outliner_node_name(scene, "Sprite 32x32"),
            width: 32,
            height: 32,
        },
        tessel_core::GroupTypeFile::Voxel => Command::CreateVoxelVolume {
            name: next_outliner_node_name(scene, "Voxel Volume"),
        },
        tessel_core::GroupTypeFile::LowPoly
        | tessel_core::GroupTypeFile::LowMidPoly
        | tessel_core::GroupTypeFile::MidPoly
        | tessel_core::GroupTypeFile::MidHighPoly => Command::CreatePrimitiveMesh {
            name: next_outliner_node_name(scene, "Mesh"),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 0.8,
            material: scene.active_color,
        },
    };
    Some(Command::CreateInStudioChildGroup {
        child_group_path: child_group_path.clone(),
        parent_node: None,
        command: Box::new(inner),
    })
}

fn create_studio_outliner_light_command(
    scene: &SceneState,
    child_group_path: &tessel_core::GroupPath,
    kind: tessel_core::SceneLightKind,
) -> Option<Command> {
    let tf = scene.render_refs.get(child_group_path)?.type_file;
    if !tf.allows_node_kind(tessel_core::NodeKind::Light) {
        return None;
    }
    let inner = create_outliner_light_command(scene, kind);
    Some(Command::CreateInStudioChildGroup {
        child_group_path: child_group_path.clone(),
        parent_node: None,
        command: Box::new(inner),
    })
}

fn create_outliner_node_command(scene: &SceneState) -> Command {
    match scene.active_mode {
        AppMode::Pixel => Command::CreatePixelCanvas {
            name: next_outliner_node_name(scene, "Sprite 32x32"),
            width: 32,
            height: 32,
        },
        AppMode::Voxel => Command::CreateVoxelVolume {
            name: next_outliner_node_name(scene, "Voxel Volume"),
        },
        AppMode::LowPoly => Command::CreatePrimitiveMesh {
            name: next_outliner_node_name(scene, "Mesh"),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 0.8,
            material: scene.active_color,
        },
        AppMode::Character => {
            if let Some(rig) = scene.character_rig.as_ref() {
                let parent = scene
                    .selected_bone
                    .filter(|bid| rig.bone(*bid).is_some())
                    .or_else(|| rig.bones.first().map(|b| b.id));
                Command::AddBone {
                    name: next_rig_bone_name(rig, "Bone"),
                    parent,
                    position: glam::Vec3::new(0.0, 0.25, 0.0),
                }
            } else {
                Command::ApplyHumanoidRig
            }
        }
    }
}

fn collect_group_subtree_ids(scene: &SceneState, roots: &[NodeId]) -> Vec<NodeId> {
    let mut children_by_parent: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for (&id, node) in &scene.nodes {
        if let Some(pid) = node.parent {
            if pid != id && scene.nodes.contains_key(&pid) {
                children_by_parent.entry(pid).or_default().push(id);
            }
        }
    }
    let mut ordered = Vec::new();
    let mut visited = BTreeSet::new();
    let mut stack: Vec<(NodeId, usize)> = roots.iter().rev().map(|&id| (id, 0)).collect();
    while let Some((id, depth)) = stack.pop() {
        if !visited.insert(id) || !scene.nodes.contains_key(&id) {
            continue;
        }
        ordered.push(id);
        if depth < MAX_OUTLINER_DEPTH {
            if let Some(children) = children_by_parent.get(&id) {
                for &cid in children.iter().rev() {
                    if !visited.contains(&cid) {
                        stack.push((cid, depth + 1));
                    }
                }
            }
        }
    }
    ordered
}

fn apply_group_checkbox_toggle(
    rows: &[OutlinerRow],
    outliner_rename: &mut OutlinerRenameState,
    clicked_id: NodeId,
    new_checked: bool,
    shift_held: bool,
) {
    if shift_held {
        if let Some(anchor_id) = outliner_rename.last_checked_group {
            if let (Some(a_idx), Some(b_idx)) = (
                rows.iter().position(|r| r.id == anchor_id),
                rows.iter().position(|r| r.id == clicked_id),
            ) {
                let (lo, hi) = if a_idx <= b_idx {
                    (a_idx, b_idx)
                } else {
                    (b_idx, a_idx)
                };
                for row in &rows[lo..=hi] {
                    if row.kind == tessel_core::NodeKind::Group {
                        if new_checked {
                            outliner_rename.checked_groups.insert(row.id);
                        } else {
                            outliner_rename.checked_groups.remove(&row.id);
                        }
                    }
                }
                outliner_rename.last_checked_group = Some(clicked_id);
                return;
            }
        }
    }
    if new_checked {
        outliner_rename.checked_groups.insert(clicked_id);
    } else {
        outliner_rename.checked_groups.remove(&clicked_id);
    }
    outliner_rename.last_checked_group = Some(clicked_id);
}

fn top_most_checked_groups(scene: &SceneState, checked: &BTreeSet<NodeId>) -> Vec<NodeId> {
    checked
        .iter()
        .copied()
        .filter(|&id| {
            let mut curr = scene.nodes.get(&id).and_then(|n| n.parent);
            let mut visited = BTreeSet::new();
            for _ in 0..MAX_OUTLINER_DEPTH {
                let Some(pid) = curr else {
                    return true;
                };
                if !visited.insert(pid) {
                    return true;
                }
                if checked.contains(&pid) {
                    return false;
                }
                curr = scene.nodes.get(&pid).and_then(|n| n.parent);
            }
            true
        })
        .collect()
}

fn outliner_row_label_and_tooltip(
    scene: &SceneState,
    row: &OutlinerRow,
    is_studio: bool,
) -> (String, String) {
    let group_path = scene.group_path_for_node(row.id);
    if is_studio {
        if row.kind == tessel_core::NodeKind::Group {
            if let Some(gp) = group_path {
                if gp.is_studio_main_group() {
                    return (
                        format!("{} [Main Group]", row.name),
                        format!("{} — Main Group ({})", row.name, gp.as_str()),
                    );
                }
                if gp.is_studio_direct_child_group() {
                    return (
                        format!("{} [Child Group]", row.name),
                        format!("{} — Child Group ({})", row.name, gp.as_str()),
                    );
                }
                return (
                    format!("{} [Group]", row.name),
                    format!("{} — Group ({})", row.name, gp.as_str()),
                );
            }
            return (
                format!("{} [Group]", row.name),
                format!("{} — Group", row.name),
            );
        }
        let label = if row.kind == tessel_core::NodeKind::Light {
            let kind_label = scene
                .scene_lights
                .get(&row.id)
                .map(|l| l.kind.label())
                .unwrap_or("Point");
            format!("{} ({kind_label} Light)", row.name)
        } else {
            format!("{} ({:?})", row.name, row.kind)
        };
        let tooltip = match group_path {
            Some(gp) => format!("{label} — {}", gp.as_str()),
            None => label.clone(),
        };
        return (label, tooltip);
    }

    let label = if row.kind == tessel_core::NodeKind::Light {
        let kind_label = scene
            .scene_lights
            .get(&row.id)
            .map(|l| l.kind.label())
            .unwrap_or("Point");
        format!("{} ({kind_label} Light)", row.name)
    } else {
        format!("{} ({:?})", row.name, row.kind)
    };
    (label.clone(), label)
}

fn show_checked_groups_bulk_bar(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    outliner_rename: &mut OutlinerRenameState,
) {
    let checked_ids: Vec<NodeId> = outliner_rename.checked_groups.iter().copied().collect();
    if checked_ids.is_empty() {
        return;
    }
    let top_groups = top_most_checked_groups(scene, &outliner_rename.checked_groups);
    let subtree_ids = collect_group_subtree_ids(scene, &top_groups);
    let any_visible = subtree_ids
        .iter()
        .any(|id| scene.nodes.get(id).is_some_and(|n| n.visible));

    Frame::NONE
        .fill(tokens::SURFACE_HIGH)
        .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 5))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Checked Groups ({})", checked_ids.len()))
                        .strong()
                        .size(10.5)
                        .color(tokens::PRIMARY),
                );
                if outliner_text_button(ui, "Select", "Select first checked group") {
                    if let Some(&first_id) = top_groups.first().or_else(|| checked_ids.first()) {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SelectNode(Some(first_id)),
                        );
                    }
                }
                let (vis_label, vis_tip) = if any_visible {
                    ("Hide", "Hide all checked groups and their objects")
                } else {
                    ("Show", "Show all checked groups and their objects")
                };
                if outliner_text_button(ui, vis_label, vis_tip) {
                    let cmds: Vec<Command> = subtree_ids
                        .iter()
                        .map(|&node_id| Command::SetNodeVisibility {
                            node_id,
                            visible: !any_visible,
                        })
                        .collect();
                    if !cmds.is_empty() {
                        super::exec_history(ui.ctx(), history, scene, Command::Transaction(cmds));
                    }
                }
                if outliner_text_button(
                    ui,
                    "Delete",
                    "Delete checked groups and all their children",
                ) && !subtree_ids.is_empty()
                {
                    outliner_rename.pending_delete = Some(PendingOutlinerDelete {
                        title: "Confirm Delete".to_string(),
                        message: format!(
                            "Are you sure you want to delete {} checked group(s) ({} total item(s))?",
                            checked_ids.len(),
                            subtree_ids.len()
                        ),
                        node_ids: subtree_ids.clone(),
                        clear_checked_groups: true,
                    });
                }
                if outliner_text_button(ui, "Clear", "Clear group checkboxes") {
                    outliner_rename.checked_groups.clear();
                    outliner_rename.last_checked_group = None;
                }
            });
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Move Δ")
                        .size(10.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                for (idx, prefix) in [(0, "X "), (1, "Y "), (2, "Z ")] {
                    ui.add(
                        egui::DragValue::new(&mut outliner_rename.group_move_delta[idx])
                            .speed(0.1)
                            .fixed_decimals(2)
                            .prefix(prefix),
                    );
                }
                if outliner_text_button(
                    ui,
                    "Move",
                    "Translate checked groups atomically via Command::Transaction",
                ) {
                    let delta = glam::Vec3::from_array(outliner_rename.group_move_delta);
                    if delta.length_squared() > 0.0 {
                        let cmds: Vec<Command> = top_groups
                            .iter()
                            .filter_map(|&node_id| {
                                scene.nodes.get(&node_id).map(|n| {
                                    let mut tx = n.transform;
                                    tx.translation += delta;
                                    Command::SetNodeTransform {
                                        node_id,
                                        transform: tx,
                                    }
                                })
                            })
                            .collect();
                        if !cmds.is_empty() {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::Transaction(cmds),
                            );
                        }
                    }
                }
            });
        });
    ui.add_space(4.0);
}

fn show_outliner_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    outliner_rename: &mut OutlinerRenameState,
) {
    let is_studio_workspace =
        super::active_tab_is_studio_workspace(ui.ctx()) || scene.is_studio_workspace();
    outliner_rename
        .collapsed_nodes
        .retain(|id| scene.nodes.contains_key(id));
    outliner_rename.checked_groups.retain(|id| {
        scene
            .nodes
            .get(id)
            .is_some_and(|n| n.kind == tessel_core::NodeKind::Group)
    });
    if outliner_rename.last_checked_group.is_some_and(|id| {
        !scene
            .nodes
            .get(&id)
            .is_some_and(|n| n.kind == tessel_core::NodeKind::Group)
    }) {
        outliner_rename.last_checked_group = None;
    }

    // Drop stale rename or delete-confirmation state if target nodes were deleted externally.
    if outliner_rename
        .active
        .as_ref()
        .is_some_and(|(rid, _)| !scene.nodes.contains_key(rid))
    {
        outliner_rename.clear_rename();
    }
    if outliner_rename
        .pending_delete
        .as_ref()
        .is_some_and(|pd| !pd.node_ids.iter().any(|nid| scene.nodes.contains_key(nid)))
    {
        outliner_rename.pending_delete = None;
    }

    let header_width = ui.available_width().max(96.0);
    let add_tooltip = outliner_add_tooltip(scene);
    let active_studio_child = is_studio_workspace
        .then(|| {
            scene
                .selected_node
                .and_then(|nid| tessel_core::resolve_studio_child_group_for_node(scene, nid))
        })
        .flatten();
    let active_studio_main = is_studio_workspace
        .then(|| super::studio_panel::resolve_active_studio_main_group(ui.ctx(), scene))
        .flatten();

    ui.allocate_ui_with_layout(
        egui::vec2(header_width, 22.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            if is_studio_workspace {
                let can_add_obj = active_studio_child.is_some();
                let obj_tip = match &active_studio_child {
                    Some(cgp) => format!("Add object inside Child Group '{}'", cgp.as_str()),
                    None => "Select a Child Group first (Main Group -> Child Group -> Object)"
                        .to_string(),
                };
                ui.add_enabled_ui(can_add_obj, |ui| {
                    if outliner_icon_button(ui, ToolIcon::Add, &obj_tip, false, false) {
                        if let Some(ref cgp) = active_studio_child {
                            if let Some(add_cmd) = create_studio_outliner_node_command(scene, cgp) {
                                super::exec_history(ui.ctx(), history, scene, add_cmd);
                            }
                        }
                    }
                });
                let at_light_cap = scene.scene_lights.len() >= tessel_core::MAX_SCENE_LIGHT_NODES;
                let light_allowed = active_studio_child.as_ref().is_some_and(|cgp| {
                    scene
                        .render_refs
                        .get(cgp)
                        .is_some_and(|e| e.type_file.allows_node_kind(tessel_core::NodeKind::Light))
                });
                let light_tip = if at_light_cap {
                    "Light limit (64) reached"
                } else if light_allowed {
                    "Add Point Light inside selected Child Group"
                } else {
                    "Select a non-Pixel Child Group to add a Point Light"
                };
                ui.add_enabled_ui(!at_light_cap && light_allowed, |ui| {
                    if outliner_text_button(ui, "+ Light", light_tip) {
                        if let Some(ref cgp) = active_studio_child {
                            if let Some(light_cmd) = create_studio_outliner_light_command(
                                scene,
                                cgp,
                                tessel_core::SceneLightKind::Point,
                            ) {
                                super::exec_history(ui.ctx(), history, scene, light_cmd);
                            }
                        }
                    }
                });
                let child_tip = if active_studio_main.is_some() {
                    "Add Child Group under selected Main Group"
                } else {
                    "Create or select a Main Group first"
                };
                ui.add_enabled_ui(active_studio_main.is_some(), |ui| {
                    if outliner_text_button(ui, "+ Child", child_tip) {
                        if let Some(ref mgp) = active_studio_main {
                            super::studio_panel::create_studio_group(
                                ui.ctx(),
                                scene,
                                history,
                                Some(mgp),
                            );
                        }
                    }
                });
                if outliner_text_button(ui, "+ Main", "Add Main Group (group-scenes/<name>)") {
                    super::studio_panel::create_studio_group(ui.ctx(), scene, history, None);
                }
            } else {
                if outliner_icon_button(ui, ToolIcon::Add, add_tooltip, false, false) {
                    let add_cmd = create_outliner_node_command(scene);
                    super::exec_history(ui.ctx(), history, scene, add_cmd);
                }
                if scene.active_mode == AppMode::Character {
                    if let Some(rig) = scene.character_rig.as_ref() {
                        if let Some(bone_id) = scene
                            .selected_bone
                            .filter(|bid| rig.bone(*bid).is_some())
                            .or_else(|| rig.bones.first().map(|b| b.id))
                        {
                            if outliner_text_button(
                                ui,
                                "+ Socket",
                                "Add Rig Socket on selected bone",
                            ) {
                                let sock_name = next_rig_socket_name(rig, "Socket");
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::UpsertRigSocket {
                                        socket: tessel_core::RigSocket {
                                            name: sock_name,
                                            bone_id,
                                            local_offset: tessel_core::Transform::default(),
                                        },
                                    },
                                );
                            }
                        }
                    }
                }
                if scene.active_mode != AppMode::Pixel {
                    let at_light_cap =
                        scene.scene_lights.len() >= tessel_core::MAX_SCENE_LIGHT_NODES;
                    let tip = if at_light_cap {
                        "Light limit (64) reached"
                    } else {
                        "Add Point Light"
                    };
                    ui.add_enabled_ui(!at_light_cap, |ui| {
                        if outliner_text_button(ui, "+ Light", tip) {
                            let light_cmd = create_outliner_light_command(
                                scene,
                                tessel_core::SceneLightKind::Point,
                            );
                            super::exec_history(ui.ctx(), history, scene, light_cmd);
                        }
                    });
                }
                if scene.active_mode != AppMode::Pixel
                    && outliner_text_button(ui, "+ Group", "Add Group")
                {
                    let group_cmd = create_outliner_group_command(scene);
                    super::exec_history(ui.ctx(), history, scene, group_cmd);
                }
            }
            let title_width = ui.available_width().max(24.0);
            ui.allocate_ui_with_layout(
                egui::vec2(title_width, 22.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.label(
                        RichText::new("Scene Outliner")
                            .strong()
                            .size(13.0)
                            .color(tokens::ON_SURFACE),
                    );
                },
            );
        },
    );
    ui.add_space(4.0);

    ui.label(
        RichText::new(if is_studio_workspace {
            "TesselStudio · Main Group → Child Group → Object"
        } else {
            "Tessel · Group → Item / Ungrouped"
        })
        .size(10.0)
        .color(tokens::ON_SURFACE_VARIANT),
    );
    ui.add_space(3.0);

    show_checked_groups_bulk_bar(ui, scene, history, outliner_rename);

    if !super::active_tab_is_virtual_studio(ui.ctx()) {
        let sel_node = scene
            .selected_node
            .filter(|id| scene.nodes.contains_key(id));
        let target_label = sel_node
            .and_then(|nid| {
                scene
                    .group_path_for_node(nid)
                    .map(|gp| gp.to_string())
                    .or_else(|| scene.nodes.get(&nid).map(|n| n.name.clone()))
            })
            .unwrap_or_else(|| "Select a node".into());
        ui.horizontal(|ui| {
            let can_isolate = sel_node.is_some() && !scene.is_view_renderer_locked();
            let btn = egui::Button::new(
                RichText::new("Edit in Virtual Studio")
                    .strong()
                    .size(10.5)
                    .color(if can_isolate {
                        tokens::ON_PRIMARY
                    } else {
                        tokens::ON_SURFACE_VARIANT
                    }),
            )
            .fill(if can_isolate {
                tokens::PRIMARY_CONTAINER
            } else {
                tokens::SURFACE_HIGH
            })
            .corner_radius(CornerRadius::same(4));
            if ui
                .add_enabled(can_isolate, btn)
                .on_hover_text(format!(
                    "Isolate '{target_label}' in a 3-stage Virtual Studio tab (Modeling -> Color -> Texturing)"
                ))
                .clicked()
            {
                if let Some(nid) = sel_node {
                    super::request_open_virtual_studio(ui.ctx(), nid);
                }
            }
        });
        ui.add_space(4.0);
    }

    if scene.nodes.is_empty() {
        outliner_rename.clear();
        ui.label(
            RichText::new("Scene is empty.")
                .size(11.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    }

    let rows = outliner_rename
        .row_cache
        .get_or_build(scene, &outliner_rename.collapsed_nodes);
    let has_any_expandable = rows.iter().any(|r| r.has_children);
    egui::ScrollArea::vertical()
        .id_salt("outliner_tree_scroll")
        .max_height(280.0)
        .auto_shrink([false, true])
        .show_rows(ui, 28.0, rows.len(), |ui, row_range| {
            for row in &rows[row_range] {
                let id = row.id;
                let selected = scene.selected_node == Some(id);
                let is_renaming = outliner_rename
                    .active
                    .as_ref()
                    .is_some_and(|(rid, _)| *rid == id);
                // Reserve right clearance so the vertical scrollbar never overlaps action icons or Save.
                let row_width = (ui.available_width() - OUTLINER_SCROLL_RIGHT_PAD_PX).max(96.0);
                ui.push_id(id, |ui| {
                    if is_renaming {
                        ui.allocate_ui_with_layout(
                            egui::vec2(row_width, 28.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                Frame::NONE
                                    .fill(tokens::SURFACE)
                                    .stroke(Stroke::new(1.0_f32, tokens::PRIMARY))
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin {
                                        left: 6,
                                        right: 4,
                                        top: 3,
                                        bottom: 3,
                                    })
                                    .show(ui, |ui| {
                                        let inner_w = (row_width - 12.0).max(48.0);
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(inner_w, 18.0),
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.x = 4.0;
                                                ui.spacing_mut().button_padding =
                                                    egui::vec2(3.0, 1.0);
                                                let mut commit_rename = false;
                                                let save_btn = egui::Button::new(
                                                    RichText::new(ToolIcon::Save.glyph())
                                                        .size(11.5)
                                                        .color(tokens::ON_PRIMARY),
                                                )
                                                .min_size(egui::vec2(18.0, 16.0))
                                                .fill(tokens::PRIMARY_CONTAINER)
                                                .corner_radius(CornerRadius::same(3));
                                                if ui
                                                    .add(save_btn)
                                                    .on_hover_text(
                                                        "Save node name (Enter) · Esc to cancel",
                                                    )
                                                    .clicked()
                                                {
                                                    commit_rename = true;
                                                }
                                                if let Some((_, ref mut draft)) =
                                                    outliner_rename.active
                                                {
                                                    let edit_width = ui.available_width().max(24.0);
                                                    let resp = ui.add(
                                                        egui::TextEdit::singleline(draft)
                                                            .frame(false)
                                                            .desired_width(edit_width)
                                                            .hint_text("Node name"),
                                                    );
                                                    if outliner_rename.request_focus {
                                                        resp.request_focus();
                                                        outliner_rename.request_focus = false;
                                                    }
                                                    let enter = ui.input(|i| {
                                                        i.key_pressed(egui::Key::Enter)
                                                    }) && (resp.has_focus()
                                                        || resp.lost_focus());
                                                    let escape = ui.input(|i| {
                                                        i.key_pressed(egui::Key::Escape)
                                                    });
                                                    if escape {
                                                        outliner_rename.clear_rename();
                                                    } else if commit_rename || enter {
                                                        let committed = draft.clone();
                                                        rename_node_if_changed(
                                                            scene, history, id, &committed,
                                                        );
                                                        outliner_rename.clear_rename();
                                                    }
                                                }
                                            },
                                        );
                                    });
                            },
                        );
                        return;
                    }
                    ui.allocate_ui_with_layout(
                        egui::vec2(row_width, 28.0),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            // Allocate compact right-aligned action buttons first inside a fixed 28px row
                            // so long node names never overlap icons and vertical padding stays tight.
                            let is_studio_group_anchor = is_studio_workspace
                                && (tessel_core::is_node_studio_main_group_root(scene, id)
                                    .is_some()
                                    || tessel_core::is_node_studio_child_group_root(scene, id)
                                        .is_some());
                            if outliner_icon_button(ui, ToolIcon::Close, "Delete node", false, true)
                            {
                                let subtree = if is_studio_group_anchor {
                                    collect_group_subtree_ids(scene, &[id])
                                } else {
                                    vec![id]
                                };
                                let child_count = subtree.len().saturating_sub(1);
                                let message = if child_count > 0 {
                                    format!(
                                        "Are you sure you want to delete '{}' and its {} child item(s)?",
                                        row.name, child_count
                                    )
                                } else {
                                    format!("Are you sure you want to delete '{}'?", row.name)
                                };
                                outliner_rename.pending_delete = Some(PendingOutlinerDelete {
                                    title: "Confirm Delete".to_string(),
                                    message,
                                    node_ids: subtree,
                                    clear_checked_groups: false,
                                });
                            }
                            let (vis_icon, vis_tip) = if row.visible {
                                (ToolIcon::EyeOpen, "Hide node")
                            } else {
                                (ToolIcon::EyeClosed, "Show node")
                            };
                            if outliner_icon_button(ui, vis_icon, vis_tip, !row.visible, false) {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::SetNodeVisibility {
                                        node_id: id,
                                        visible: !row.visible,
                                    },
                                );
                            }

                            ui.add_space(4.0);
                            let text_width = ui.available_width().max(24.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(text_width, 22.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_max_width(text_width);
                                    // Zero inter-slot spacing + compact label padding keeps every
                                    // toggle, checkbox, and text column snapped to an exact 20px grid:
                                    // MainGroup:  [-] [ ] Text
                                    // ChildGroup:     [-] [ ] Text
                                    // Object:             |   Text
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.spacing_mut().button_padding = egui::vec2(4.0, 2.0);
                                    let strip_rect = ui.max_rect();
                                    let guide_steps = (row.depth)
                                        .min((MAX_OUTLINER_INDENT_PX / OUTLINER_SLOT_PX) as usize);
                                    let indent = guide_steps as f32 * OUTLINER_SLOT_PX;
                                    if indent > 0.0 {
                                        let _ = ui.allocate_exact_size(
                                            egui::vec2(indent, 20.0),
                                            egui::Sense::hover(),
                                        );
                                        if has_any_expandable {
                                            let guide_color =
                                                tokens::OUTLINE_VARIANT.gamma_multiply(0.55);
                                            for d in 0..guide_steps {
                                                let gx = strip_rect.min.x
                                                    + d as f32 * OUTLINER_SLOT_PX
                                                    + OUTLINER_SLOT_PX * 0.5;
                                                ui.painter().line_segment(
                                                    [
                                                        egui::pos2(gx, strip_rect.min.y - 1.0),
                                                        egui::pos2(gx, strip_rect.max.y + 1.0),
                                                    ],
                                                    egui::Stroke::new(1.0_f32, guide_color),
                                                );
                                            }
                                        }
                                    }
                                    if has_any_expandable {
                                        let (toggle_rect, _) = ui.allocate_exact_size(
                                            egui::vec2(OUTLINER_SLOT_PX, 20.0),
                                            egui::Sense::hover(),
                                        );
                                        if row.has_children {
                                            let (icon, tip) = if row.collapsed {
                                                (ToolIcon::Add, "Expand children")
                                            } else {
                                                (ToolIcon::Remove, "Collapse children")
                                            };
                                            let toggle_btn = egui::Button::new(
                                                RichText::new(icon.glyph())
                                                    .size(11.0)
                                                    .color(tokens::ON_SURFACE_VARIANT),
                                            )
                                            .frame(false)
                                            .min_size(egui::vec2(OUTLINER_SLOT_PX, 18.0));
                                            if ui
                                                .put(toggle_rect, toggle_btn)
                                                .on_hover_text(tip)
                                                .clicked()
                                            {
                                                if row.collapsed {
                                                    outliner_rename.collapsed_nodes.remove(&id);
                                                } else {
                                                    outliner_rename.collapsed_nodes.insert(id);
                                                }
                                            }
                                        }
                                    }
                                    if row.kind == tessel_core::NodeKind::Group {
                                        let (cb_rect, _) = ui.allocate_exact_size(
                                            egui::vec2(OUTLINER_SLOT_PX, 20.0),
                                            egui::Sense::hover(),
                                        );
                                        let mut is_checked =
                                            outliner_rename.checked_groups.contains(&id);
                                        let cb_resp = ui
                                            .put(
                                                cb_rect,
                                                egui::Checkbox::without_text(&mut is_checked),
                                            )
                                            .on_hover_text(
                                                "Check group for bulk Select / Move / Hide / Delete (Shift+Click for range)",
                                            );
                                        if cb_resp.changed() {
                                            let shift_held = ui.ctx().input(|i| i.modifiers.shift);
                                            apply_group_checkbox_toggle(
                                                &rows,
                                                outliner_rename,
                                                id,
                                                is_checked,
                                                shift_held,
                                            );
                                        }
                                    }
                                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                                    let (label_text, tooltip_text) = outliner_row_label_and_tooltip(
                                        scene,
                                        row,
                                        is_studio_workspace,
                                    );
                                    let text = if row.visible {
                                        RichText::new(&label_text)
                                    } else {
                                        RichText::new(&label_text)
                                            .color(tokens::ON_SURFACE_VARIANT)
                                    };
                                    let resp = ui
                                        .selectable_label(selected, text)
                                        .on_hover_text(format!(
                                            "{tooltip_text}
Double-click to rename"
                                        ));
                                    if resp.double_clicked() {
                                        if let Some((prev_id, prev_draft)) =
                                            outliner_rename.active.take()
                                        {
                                            rename_node_if_changed(
                                                scene,
                                                history,
                                                prev_id,
                                                &prev_draft,
                                            );
                                        }
                                        outliner_rename.active = Some((id, row.name.clone()));
                                        outliner_rename.request_focus = true;
                                    } else if resp.clicked() && !selected {
                                        super::exec_history(
                                            ui.ctx(),
                                            history,
                                            scene,
                                            Command::SelectNode(Some(id)),
                                        );
                                    }
                                },
                            );
                        },
                    );
                });
            }
        });

    show_outliner_delete_confirm_modal(ui.ctx(), scene, history, outliner_rename);
}

fn show_outliner_delete_confirm_modal(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    outliner_rename: &mut OutlinerRenameState,
) {
    let Some(pending) = outliner_rename.pending_delete.clone() else {
        return;
    };

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        outliner_rename.pending_delete = None;
        return;
    }

    let mut confirm = false;
    let mut cancel = false;
    let mut open = true;

    egui::Window::new(&pending.title)
        .id(egui::Id::new("outliner_delete_confirm_modal"))
        .open(&mut open)
        .collapsible(false)
        .auto_sized()
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.set_width(320.0);
            ui.label(
                RichText::new(&pending.message)
                    .size(12.0)
                    .color(tokens::ON_SURFACE),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("This action can be undone with Ctrl+Z.")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            ui.allocate_ui_with_layout(
                egui::vec2(320.0, 26.0),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let del_btn = egui::Button::new(
                        RichText::new("Confirm Delete")
                            .strong()
                            .size(11.5)
                            .color(tokens::SURFACE),
                    )
                    .fill(tokens::ERROR)
                    .corner_radius(CornerRadius::same(4));
                    if ui.add(del_btn).clicked() {
                        confirm = true;
                    }
                    let cancel_btn = egui::Button::new(
                        RichText::new("Cancel").size(11.5).color(tokens::ON_SURFACE),
                    )
                    .fill(tokens::SURFACE_HIGH)
                    .corner_radius(CornerRadius::same(4));
                    if ui.add(cancel_btn).clicked() {
                        cancel = true;
                    }
                },
            );
        });

    if confirm {
        let live_ids: Vec<NodeId> = pending
            .node_ids
            .into_iter()
            .filter(|nid| scene.nodes.contains_key(nid))
            .collect();
        if let Some((rid, _)) = &outliner_rename.active {
            if live_ids.contains(rid) {
                outliner_rename.clear_rename();
            }
        }
        if !live_ids.is_empty() {
            let cmd = if live_ids.len() == 1 {
                Command::DeleteNode(live_ids[0])
            } else {
                Command::Transaction(
                    live_ids
                        .into_iter()
                        .rev()
                        .map(Command::DeleteNode)
                        .collect(),
                )
            };
            super::exec_history(ctx, history, scene, cmd);
        }
        if pending.clear_checked_groups {
            outliner_rename.checked_groups.clear();
            outliner_rename.last_checked_group = None;
        }
        outliner_rename.pending_delete = None;
    } else if cancel || !open {
        outliner_rename.pending_delete = None;
    }
}

#[allow(clippy::too_many_arguments)]
fn show_transform_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    show_viewport_gizmo: &mut bool,
    gizmo_mode: &mut tessel_render::TransformGizmoMode,
    free_view: &mut bool,
    render_preview: &mut bool,
    interaction_tool: &mut super::viewport::ViewportInteractionTool,
) {
    if let Some(node_id) = scene.selected_node {
        if let Some((node_name, mut tx)) = scene
            .nodes
            .get(&node_id)
            .map(|n| (n.name.clone(), n.transform))
        {
            let (mut rx, mut ry, mut rz) = tx.rotation.to_euler(glam::EulerRot::XYZ);
            let mut rx_deg = rx.to_degrees();
            let mut ry_deg = ry.to_degrees();
            let mut rz_deg = rz.to_degrees();

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Transform ({node_name})"))
                        .strong()
                        .size(12.5)
                        .color(tokens::ON_SURFACE),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icons::hud_icon_button(ui, ToolIcon::Reset, "Reset transform", false) {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetNodeTransform {
                                node_id,
                                transform: tessel_core::Transform::default(),
                            },
                        );
                    }
                });
            });
            let is_studio_ws =
                super::active_tab_is_studio_workspace(ui.ctx()) || scene.is_studio_workspace();
            let is_studio_anchor = is_studio_ws
                && (tessel_core::is_node_studio_main_group_root(scene, node_id).is_some()
                    || tessel_core::is_node_studio_child_group_root(scene, node_id).is_some());
            let current_parent = scene.nodes.get(&node_id).and_then(|n| n.parent);
            let current_parent_label = current_parent
                .and_then(|pid| scene.nodes.get(&pid).map(|n| n.name.as_str()))
                .unwrap_or("None (Root)")
                .to_string();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Parent")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.add_enabled_ui(!is_studio_anchor, |ui| {
                    let combo_resp =
                        egui::ComboBox::from_id_salt(("node_parent_selector", node_id))
                            .width(ui.available_width().max(96.0))
                            .selected_text(current_parent_label)
                            .show_ui(ui, |ui| {
                                if !is_studio_ws
                                    && ui
                                        .selectable_label(current_parent.is_none(), "None (Root)")
                                        .clicked()
                                    && current_parent.is_some()
                                {
                                    super::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::SetNodeParent {
                                            node_id,
                                            parent: None,
                                        },
                                    );
                                }
                                let parent_candidates = if is_studio_ws {
                                    tessel_core::valid_studio_parent_candidates(scene, node_id)
                                } else {
                                    valid_parent_candidates(scene, node_id)
                                };
                                for (cand_id, cand_name) in &parent_candidates {
                                    ui.push_id(*cand_id, |ui| {
                                        if ui
                                            .selectable_label(
                                                current_parent == Some(*cand_id),
                                                cand_name,
                                            )
                                            .clicked()
                                            && current_parent != Some(*cand_id)
                                        {
                                            super::exec_history(
                                                ui.ctx(),
                                                history,
                                                scene,
                                                Command::SetNodeParent {
                                                    node_id,
                                                    parent: Some(*cand_id),
                                                },
                                            );
                                        }
                                    });
                                }
                            });
                    if is_studio_anchor {
                        combo_resp.response.on_disabled_hover_text(
                            "Studio Main/Child Group anchors preserve strict MainGroup -> ChildGroup -> Object hierarchy",
                        );
                    }
                });
            });
            if scene.active_mode != AppMode::Pixel {
                let mut gizmo_active = super::viewport::is_transform_gizmo_enabled(
                    scene,
                    *interaction_tool,
                    *free_view,
                    *render_preview,
                    *show_viewport_gizmo,
                );
                if ui
                    .checkbox(&mut gizmo_active, "Viewport Gizmo")
                    .on_hover_text(
                        "Show interactive Move / Rotate / Scale gizmo in the 3D viewport",
                    )
                    .changed()
                {
                    if gizmo_active {
                        super::viewport::activate_transform_gizmo(
                            scene,
                            show_viewport_gizmo,
                            free_view,
                            render_preview,
                            interaction_tool,
                        );
                    } else {
                        *show_viewport_gizmo = false;
                    }
                }
                if gizmo_active {
                    ui.horizontal(|ui| {
                        for (mode, label) in [
                            (tessel_render::TransformGizmoMode::Move, "Move"),
                            (tessel_render::TransformGizmoMode::Rotate, "Rotate"),
                            (tessel_render::TransformGizmoMode::Scale, "Scale"),
                        ] {
                            if ui.radio_value(gizmo_mode, mode, label).clicked() {
                                super::viewport::activate_transform_gizmo(
                                    scene,
                                    show_viewport_gizmo,
                                    free_view,
                                    render_preview,
                                    interaction_tool,
                                );
                            }
                        }
                    });
                }
                if scene.active_mode != AppMode::Character {
                    let kind_opt = scene.nodes.get(&node_id).map(|n| n.kind);
                    if kind_opt == Some(tessel_core::NodeKind::LowPolyMesh) {
                        if let Some(mut skinned) = scene.character_rig.as_ref().map(|r| {
                            r.should_skin_node_with_kind(
                                node_id,
                                tessel_core::NodeKind::LowPolyMesh,
                            )
                        }) {
                            if ui
                                .checkbox(&mut skinned, "Skinned by Rig")
                                .on_hover_text(
                                    "Toggle whether this Poly mesh is deformed by the active character rig",
                                )
                                .changed()
                            {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::SetNodeRigSkinned { node_id, skinned },
                                );
                            }
                        }
                    } else if kind_opt == Some(tessel_core::NodeKind::VoxelVolume) {
                        if let Some((rigid_bone_name, mut voxel_smooth)) =
                            scene.character_rig.as_ref().map(|r| {
                                let bname = r
                                    .bindings
                                    .iter()
                                    .find(|b| b.node_id == node_id)
                                    .and_then(|b| r.bone(b.bone_id))
                                    .map(|b| b.name.clone());
                                (bname, r.is_voxel_smooth_skinned(node_id))
                            })
                        {
                            let status = match rigid_bone_name {
                                Some(bn) => format!("Voxel Rig: Rigid -> {bn}"),
                                None if voxel_smooth => "Voxel Rig: Smooth Opt-In".to_string(),
                                None => "Voxel Rig: Static (Rigid Default)".to_string(),
                            };
                            ui.label(
                                RichText::new(status)
                                    .size(10.5)
                                    .color(tokens::ON_SURFACE_VARIANT),
                            );
                            if ui
                                .checkbox(&mut voxel_smooth, "Opt-in Smooth Voxel Skinning")
                                .on_hover_text(
                                    "Voxel volumes default to Rigid Segment Binding so cubes stay blocky; smooth vertex skinning is opt-in and does not support custom weights or morphs",
                                )
                                .changed()
                            {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::SetNodeRigSkinned {
                                        node_id,
                                        skinned: voxel_smooth,
                                    },
                                );
                            }
                        }
                    }
                }
            }

            let mut changed = false;
            let mut dragging = false;
            let mut drag_stopped = false;
            let mut track = |r: egui::Response| {
                changed |= r.changed();
                dragging |= r.dragged();
                drag_stopped |= r.drag_stopped();
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Pos")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.translation.x)
                            .speed(0.05)
                            .prefix("X "),
                    ),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.translation.y)
                            .speed(0.05)
                            .prefix("Y "),
                    ),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.translation.z)
                            .speed(0.05)
                            .prefix("Z "),
                    ),
                );
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Rot")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                track(ui.add(egui::DragValue::new(&mut rx_deg).speed(1.0).prefix("X ")));
                track(ui.add(egui::DragValue::new(&mut ry_deg).speed(1.0).prefix("Y ")));
                track(ui.add(egui::DragValue::new(&mut rz_deg).speed(1.0).prefix("Z ")));
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Scale")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.scale.x)
                            .speed(0.02)
                            .range(0.005..=100.0)
                            .prefix("X "),
                    ),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.scale.y)
                            .speed(0.02)
                            .range(0.005..=100.0)
                            .prefix("Y "),
                    ),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.scale.z)
                            .speed(0.02)
                            .range(0.005..=100.0)
                            .prefix("Z "),
                    ),
                );
            });

            if changed || drag_stopped {
                rx = rx_deg.to_radians();
                ry = ry_deg.to_radians();
                rz = rz_deg.to_radians();
                tx.rotation = glam::Quat::from_euler(glam::EulerRot::XYZ, rx, ry, rz);
                super::commit_debounced_command(
                    ui.ctx(),
                    egui::Id::new(("node_transform_debounce", node_id)),
                    history,
                    scene,
                    changed,
                    dragging,
                    drag_stopped,
                    |s| {
                        s.nodes.get(&node_id).map(|n| Command::SetNodeTransform {
                            node_id,
                            transform: n.transform,
                        })
                    },
                    Command::SetNodeTransform {
                        node_id,
                        transform: tx,
                    },
                );
            }
            if scene.active_mode == AppMode::Character {
                ui.add_space(4.0);
                super::inspector_rig::show_node_transform_quick_key(ui, scene, history, node_id);
            }
            if scene.active_mode != AppMode::Pixel {
                if matches!(scene.active_mode, AppMode::LowPoly) {
                    ui.add_space(4.0);
                }
                show_selected_light_properties_section(ui, scene, history, node_id);
            }
            ui.add_space(6.0);
        }
    }

    if scene.active_mode == AppMode::LowPoly {
        if let Some(node_id) = scene.active_lowpoly_node() {
            if let Some(mut mat) = scene.lowpoly_meshes.get(&node_id).map(|m| m.material) {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("PBR Material")
                            .strong()
                            .size(12.5)
                            .color(tokens::ON_SURFACE),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icons::hud_icon_button(ui, ToolIcon::Reset, "Reset material", false) {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::SetMeshMaterial {
                                    node_id,
                                    material: tessel_core::MeshMaterial::default(),
                                },
                            );
                        }
                    });
                });
                let mut changed = false;
                let mut dragging = false;
                let mut drag_stopped = false;
                for r in [
                    ui.add(egui::Slider::new(&mut mat.metallic, 0.0..=1.0).text("Metallic")),
                    ui.add(egui::Slider::new(&mut mat.roughness, 0.05..=1.0).text("Roughness")),
                ] {
                    changed |= r.changed();
                    dragging |= r.dragged();
                    drag_stopped |= r.drag_stopped();
                }
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Emissive Glow")
                            .size(11.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    changed |= ui.color_edit_button_rgb(&mut mat.emissive).changed();
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("PBR Preset:")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    for preset in tessel_core::PbrMaterialPreset::ALL {
                        if ui.small_button(preset.as_str()).clicked() {
                            preset.apply_to_mesh_material(&mut mat);
                            changed = true;
                        }
                    }
                });
                for r in [
                    ui.add(
                        egui::Slider::new(&mut mat.emissive_intensity, 0.0..=20.0)
                            .text("Emissive Intensity"),
                    ),
                    ui.add(
                        egui::Slider::new(&mut mat.transmission, 0.0..=1.0).text("Transmission"),
                    ),
                    ui.add(egui::Slider::new(&mut mat.ior, 1.0..=2.5).text("IOR")),
                    ui.add(
                        egui::Slider::new(&mut mat.wrap_sss_strength, 0.0..=1.0).text("Wrap / SSS"),
                    ),
                    ui.add(
                        egui::Slider::new(&mut mat.fresnel_fade_power, 0.0..=8.0)
                            .text("Fresnel Fade"),
                    ),
                    ui.add(
                        egui::Slider::new(&mut mat.dissolve_threshold, 0.0..=1.0).text("Dissolve"),
                    ),
                    ui.add(
                        egui::Slider::new(&mut mat.dissolve_noise_scale, 0.5..=64.0)
                            .text("Dissolve Scale"),
                    ),
                    ui.add(
                        egui::Slider::new(&mut mat.lightmap_intensity, 0.0..=4.0)
                            .text("Lightmap Intensity"),
                    ),
                ] {
                    changed |= r.changed();
                    dragging |= r.dragged();
                    drag_stopped |= r.drag_stopped();
                }
                changed |= ui
                    .checkbox(&mut mat.triplanar_mapping, "GPU Triplanar Mapping")
                    .changed();
                if mat.triplanar_mapping {
                    let r1 = ui.add(
                        egui::Slider::new(&mut mat.triplanar_scale, 0.05..=64.0).text("Tri Scale"),
                    );
                    let r2 = ui.add(
                        egui::Slider::new(&mut mat.triplanar_sharpness, 1.0..=16.0)
                            .text("Tri Sharp"),
                    );
                    changed |= r1.changed() || r2.changed();
                    dragging |= r1.dragged() || r2.dragged();
                    drag_stopped |= r1.drag_stopped() || r2.drag_stopped();
                }
                changed |= ui.checkbox(&mut mat.double_sided, "Double Sided").changed();
                ui.horizontal(|ui| {
                    changed |= ui.checkbox(&mut mat.cast_shadow, "Cast Shadow").changed();
                    changed |= ui.checkbox(&mut mat.receive_shadow, "Receive").changed();
                });
                changed |= ui
                    .checkbox(&mut mat.unlit, "Unlit (KHR_materials_unlit)")
                    .changed();
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Alpha Mode")
                            .size(11.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    let is_opaque = matches!(mat.alpha_mode, tessel_core::AlphaMode::Opaque);
                    if ui.selectable_label(is_opaque, "Opaque").clicked() && !is_opaque {
                        mat.alpha_mode = tessel_core::AlphaMode::Opaque;
                        changed = true;
                    }
                    let is_mask = matches!(mat.alpha_mode, tessel_core::AlphaMode::Mask { .. });
                    if ui.selectable_label(is_mask, "Mask").clicked() && !is_mask {
                        mat.alpha_mode = tessel_core::AlphaMode::Mask { cutoff: 0.5 };
                        changed = true;
                    }
                    let is_blend = matches!(mat.alpha_mode, tessel_core::AlphaMode::Blend);
                    if ui.selectable_label(is_blend, "Blend").clicked() && !is_blend {
                        mat.alpha_mode = tessel_core::AlphaMode::Blend;
                        changed = true;
                    }
                });
                if let tessel_core::AlphaMode::Mask { ref mut cutoff } = mat.alpha_mode {
                    let r = ui.add(egui::Slider::new(cutoff, 0.0..=1.0).text("Cutoff"));
                    changed |= r.changed();
                    dragging |= r.dragged();
                    drag_stopped |= r.drag_stopped();
                }
                if changed || drag_stopped {
                    super::commit_debounced_command(
                        ui.ctx(),
                        egui::Id::new(("mesh_material_debounce", node_id)),
                        history,
                        scene,
                        changed,
                        dragging,
                        drag_stopped,
                        |s| {
                            s.lowpoly_meshes
                                .get(&node_id)
                                .map(|m| Command::SetMeshMaterial {
                                    node_id,
                                    material: m.material,
                                })
                        },
                        Command::SetMeshMaterial {
                            node_id,
                            material: mat,
                        },
                    );
                }
                if let Some((mut smooth, mut auto_angle)) = scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .map(|m| (m.smooth_shading, m.auto_smooth_angle_deg))
                {
                    let node_tier = scene
                        .render_ref_for_node(node_id)
                        .map(|entry| entry.type_file)
                        .unwrap_or_else(|| scene.single_asset_type_file());
                    let allows_smooth_shading =
                        !node_tier.is_poly() || node_tier.allows_dense_sculpt_or_smooth_subdivide();
                    let mut sh_changed = false;
                    let mut sh_dragging = false;
                    let mut sh_stopped = false;
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let smooth_tip = if allows_smooth_shading {
                            "Toggle smooth vertex normals"
                        } else {
                            "Flat shading only on Low-Poly tier; upgrade to Low-Mid-Poly+"
                        };
                        sh_changed |= ui
                            .add_enabled(
                                allows_smooth_shading,
                                egui::Checkbox::new(&mut smooth, "Smooth Shading"),
                            )
                            .on_hover_text(smooth_tip)
                            .changed();
                        let mut auto_on = auto_angle.is_some();
                        if ui
                            .add_enabled(
                                allows_smooth_shading && smooth,
                                egui::Checkbox::new(&mut auto_on, "Auto-Smooth"),
                            )
                            .on_hover_text("Split normals across edges sharper than dihedral angle")
                            .changed()
                        {
                            auto_angle = if auto_on { Some(45.0) } else { None };
                            sh_changed = true;
                        }
                    });
                    if smooth {
                        if let Some(ref mut deg) = auto_angle {
                            let r = ui.add(
                                egui::Slider::new(deg, 0.0..=180.0)
                                    .suffix("°")
                                    .text("Split Angle"),
                            );
                            sh_changed |= r.changed();
                            sh_dragging |= r.dragged();
                            sh_stopped |= r.drag_stopped();
                        }
                    }
                    if sh_changed || sh_stopped {
                        super::commit_debounced_command(
                            ui.ctx(),
                            egui::Id::new(("mesh_shading_debounce", node_id)),
                            history,
                            scene,
                            sh_changed,
                            sh_dragging,
                            sh_stopped,
                            |s| {
                                s.lowpoly_meshes.get(&node_id).map(|m| {
                                    Command::SetMeshSmoothShading {
                                        node_id,
                                        smooth: m.smooth_shading,
                                        auto_smooth_angle_deg: m.auto_smooth_angle_deg,
                                    }
                                })
                            },
                            Command::SetMeshSmoothShading {
                                node_id,
                                smooth,
                                auto_smooth_angle_deg: if smooth { auto_angle } else { None },
                            },
                        );
                    }
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let bake_busy = super::inspector_mesh_bake::is_async_bake_busy(ui.ctx());
                    if ui
                        .add_enabled(
                            !bake_busy,
                            egui::Button::new(if bake_busy { "Baking…" } else { "Bake AO" }),
                        )
                        .on_hover_text("Bake CPU AO map in background (v4.2)")
                        .clicked()
                    {
                        let params = tessel_core::BakeParams {
                            maps: vec![tessel_core::BakeMapKind::Ao],
                            ..tessel_core::BakeParams::default()
                        };
                        super::inspector_mesh_bake::spawn_async_bake_job(ui.ctx(), scene, node_id, params);
                    }
                    if ui
                        .add_enabled(!bake_busy, egui::Button::new("Smart Mat"))
                        .on_hover_text(
                            "Generate procedural edge-wear/dirt texture & AO map in background (v4.4)",
                        )
                        .clicked()
                    {
                        let base_rgba = scene
                            .palette
                            .get(scene.active_color)
                            .map_or(tessel_core::Rgba8::rgba(180, 180, 180, 255), |e| e.color);
                        let params = tessel_core::SmartMaterialParams::from_base(base_rgba);
                        super::inspector_mesh_bake::spawn_async_smart_mat_job(
                            ui.ctx(),
                            scene,
                            node_id,
                            params,
                        );
                    }
                    if icons::text_icon_button(
                        ui,
                        "Validate",
                        "Check mesh topology (sliver/non-manifold, v5.2)",
                        false,
                    ) {
                        if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
                            let report = tessel_core::validate_mesh_topology(mesh);
                            let msg = if report.is_clean {
                                format!("Topology OK ({} tris)", report.triangle_count)
                            } else {
                                format!(
                                    "Issues: {} sliver, {} non-manifold, {} deg-norm",
                                    report.sliver_triangles,
                                    report.non_manifold_edges,
                                    report.degenerate_normals
                                )
                            };
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(
                                    egui::Id::new(("topo_report", scene.scene_uid(), node_id)),
                                    msg,
                                );
                            });
                        }
                    }
                });
                if let Some(msg) = ui.ctx().data(|d| {
                    d.get_temp::<String>(egui::Id::new(("topo_report", scene.scene_uid(), node_id)))
                }) {
                    ui.label(
                        RichText::new(msg)
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                }
                if scene.is_mesh_edit_active() && scene.edit_mode_mesh_node() == Some(node_id) {
                    let (sel_count, resolved_verts, single_face, centroid) = scene
                        .lowpoly_meshes
                        .get(&node_id)
                        .map(|mesh| {
                            let count = scene
                                .mesh_selection
                                .count_for_mode(scene.mesh_sub_element_mode);
                            let verts = scene
                                .mesh_selection
                                .resolved_vertex_indices(mesh, scene.mesh_sub_element_mode);
                            let faces = scene.mesh_selection.resolved_faces(mesh);
                            let single = if scene.mesh_sub_element_mode
                                == tessel_core::SubElementMode::Face
                                && faces.len() == 1
                                && !scene.lowpoly_mirror_x
                                && !scene.proportional_edit_enabled
                            {
                                Some(faces[0])
                            } else {
                                None
                            };
                            let c = scene
                                .mesh_selection
                                .local_centroid(mesh, scene.mesh_sub_element_mode);
                            (count, verts, single, c)
                        })
                        .unwrap_or((0, Vec::new(), None, None));
                    if !resolved_verts.is_empty() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "Move {} ({sel_count})",
                                scene.mesh_sub_element_mode.label()
                            ))
                            .strong()
                            .size(11.5)
                            .color(tokens::PRIMARY),
                        );
                        if let Some(c) = centroid {
                            ui.label(
                                RichText::new(format!(
                                    "Pivot: ({:.2}, {:.2}, {:.2})",
                                    c.x, c.y, c.z
                                ))
                                .monospace()
                                .size(10.0)
                                .color(tokens::ON_SURFACE_VARIANT),
                            );
                        }
                        let step = 0.05;
                        ui.horizontal(|ui| {
                            for (lbl, d) in [
                                ("-X", glam::Vec3::new(-step, 0.0, 0.0)),
                                ("+X", glam::Vec3::new(step, 0.0, 0.0)),
                                ("-Y", glam::Vec3::new(0.0, -step, 0.0)),
                                ("+Y", glam::Vec3::new(0.0, step, 0.0)),
                                ("-Z", glam::Vec3::new(0.0, 0.0, -step)),
                                ("+Z", glam::Vec3::new(0.0, 0.0, step)),
                            ] {
                                if icons::text_icon_button(
                                    ui,
                                    lbl,
                                    &format!("Nudge selection {lbl}"),
                                    false,
                                ) {
                                    let cmd = if let Some(face_id) = single_face {
                                        Command::TranslateMeshFace {
                                            node_id,
                                            face_id,
                                            delta: d,
                                        }
                                    } else {
                                        Command::MoveMeshVertices {
                                            node_id,
                                            vertex_ids: resolved_verts.clone(),
                                            delta: d,
                                            falloff_radius: scene.proportional_edit_enabled.then(
                                                || scene.proportional_edit_radius.clamp(0.05, 50.0),
                                            ),
                                            falloff_type: scene.proportional_edit_falloff,
                                            mirror_x: scene.lowpoly_mirror_x,
                                        }
                                    };
                                    super::exec_history(ui.ctx(), history, scene, cmd);
                                }
                            }
                        });
                    }
                } else if let Some(face_id) = scene.selected_face {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Move Face #{}", face_id.0))
                            .strong()
                            .size(11.5)
                            .color(tokens::ON_SURFACE),
                    );
                    let step = 0.05;
                    ui.horizontal(|ui| {
                        for (lbl, d) in [
                            ("-X", glam::Vec3::new(-step, 0.0, 0.0)),
                            ("+X", glam::Vec3::new(step, 0.0, 0.0)),
                            ("-Y", glam::Vec3::new(0.0, -step, 0.0)),
                            ("+Y", glam::Vec3::new(0.0, step, 0.0)),
                            ("-Z", glam::Vec3::new(0.0, 0.0, -step)),
                            ("+Z", glam::Vec3::new(0.0, 0.0, step)),
                        ] {
                            if icons::text_icon_button(ui, lbl, &format!("Nudge face {lbl}"), false)
                            {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::TranslateMeshFace {
                                        node_id,
                                        face_id,
                                        delta: d,
                                    },
                                );
                            }
                        }
                    });
                }
                ui.add_space(6.0);
            }
            let explicit_morph_tier = scene
                .render_ref_for_node(node_id)
                .map(|r| r.type_file)
                .or_else(|| {
                    scene
                        .render_refs
                        .get(&tessel_core::GroupPath::single_asset_root())
                        .map(|r| r.type_file)
                });
            let allows_morphs =
                explicit_morph_tier.is_none_or(|t| !t.is_poly() || t.allows_morph_targets());
            let is_lowpoly_mesh = scene.lowpoly_meshes.contains_key(&node_id);
            let mesh_vertex_count = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.vertices.len());
            let morph_entries: Vec<(String, f32)> = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| {
                    m.morphs
                        .iter()
                        .map(|t| (t.name.clone(), t.default_weight))
                        .collect()
                })
                .unwrap_or_default();
            if is_lowpoly_mesh {
                ui.label(
                    RichText::new("Morph Targets / Blend Shapes")
                        .strong()
                        .size(12.0)
                        .color(tokens::ON_SURFACE),
                );
                if !allows_morphs {
                    ui.label(
                        RichText::new(
                            "Morph Targets require Low-Mid-Poly or higher tier (Low-Poly uses rigid/hard-weight animation).",
                        )
                        .size(10.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                    );
                }
                let can_key_morph = allows_morphs
                    && scene
                        .character_rig
                        .as_ref()
                        .is_some_and(|r| !r.animations.is_empty());
                let has_any_morph = !morph_entries.is_empty();
                ui.add_enabled_ui(allows_morphs, |ui| {
                    for (m_name, cur_w) in &morph_entries {
                        let cur_w = *cur_w;
                        ui.push_id(m_name, |ui| {
                            let mut w = cur_w;
                            let has_key_at_playhead =
                                scene.character_rig.as_ref().is_some_and(|rig| {
                                    let play_t = rig.active_clip_time();
                                    rig.animations
                                        .get(rig.active_animation)
                                        .is_some_and(|clip| {
                                            clip.morph_tracks.iter().any(|tr| {
                                                tr.node == node_id
                                                    && tr.target == *m_name
                                                    && tr.keys.iter().any(|k| {
                                                        (k.time_secs - play_t).abs() <= 1e-3
                                                    })
                                            })
                                        })
                                });
                            ui.horizontal(|ui| {
                                let resp =
                                    ui.add(egui::Slider::new(&mut w, 0.0..=1.0).text(m_name));
                                if resp.changed() || resp.drag_stopped() {
                                    let target_name = m_name.clone();
                                    super::commit_debounced_command(
                                        ui.ctx(),
                                        egui::Id::new(("morph_weight_debounce", node_id, m_name)),
                                        history,
                                        scene,
                                        resp.changed(),
                                        resp.dragged(),
                                        resp.drag_stopped(),
                                        |_| {
                                            Some(Command::SetMorphDefaultWeight {
                                                node_id,
                                                name: target_name.clone(),
                                                weight: cur_w,
                                            })
                                        },
                                        Command::SetMorphDefaultWeight {
                                            node_id,
                                            name: m_name.clone(),
                                            weight: w,
                                        },
                                    );
                                }
                                if ui
                                    .add_enabled(can_key_morph, egui::Button::new("Key").small())
                                    .on_hover_text("Keyframe morph weight")
                                    .clicked()
                                {
                                    if let Some(rig) = &scene.character_rig {
                                        let clip_index = rig.active_animation;
                                        let time_secs = rig.active_clip_time();
                                        super::exec_history(
                                            ui.ctx(),
                                            history,
                                            scene,
                                            Command::SetMorphWeightKeyframe {
                                                clip_index,
                                                node_id,
                                                target: m_name.clone(),
                                                time_secs,
                                                weight: w,
                                            },
                                        );
                                    }
                                }
                                if ui
                                    .add_enabled(
                                        has_key_at_playhead,
                                        egui::Button::new("-Key").small(),
                                    )
                                    .on_hover_text("Remove morph weight keyframe at playhead")
                                    .clicked()
                                {
                                    if let Some(rig) = &scene.character_rig {
                                        let clip_index = rig.active_animation;
                                        let time_secs = rig.active_clip_time();
                                        super::exec_history(
                                            ui.ctx(),
                                            history,
                                            scene,
                                            Command::RemoveMorphWeightKeyframe {
                                                clip_index,
                                                node_id,
                                                target: m_name.clone(),
                                                time_secs,
                                            },
                                        );
                                    }
                                }
                            });
                        });
                    }

                    // Morph Target Authoring (`PL-07`)
                    let author_id = egui::Id::new(("morph_author_ui", scene.scene_uid(), node_id));
                    let mut author = ui
                        .ctx()
                        .data(|d| d.get_temp::<MorphAuthorUiState>(author_id))
                        .unwrap_or_default();
                    let max_vert = mesh_vertex_count.saturating_sub(1);
                    if author.vertex_index > max_vert {
                        author.vertex_index = max_vert;
                    }
                    ui.add_space(3.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut author.target_name)
                                .desired_width(96.0)
                                .hint_text("Morph name"),
                        );
                        ui.add(
                            egui::DragValue::new(&mut author.vertex_index)
                                .range(0..=max_vert)
                                .prefix("Vert #"),
                        )
                        .on_hover_text("Target vertex index on this mesh");
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut author.delta[0])
                                .speed(0.01)
                                .range(-10.0..=10.0)
                                .prefix("dX "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut author.delta[1])
                                .speed(0.01)
                                .range(-10.0..=10.0)
                                .prefix("dY "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut author.delta[2])
                                .speed(0.01)
                                .range(-10.0..=10.0)
                                .prefix("dZ "),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        let target_trimmed = author.target_name.trim();
                        let can_add = !target_trimmed.is_empty() && mesh_vertex_count > 0;
                        if ui
                            .add_enabled(can_add, egui::Button::new("Add Morph Delta").small())
                            .on_hover_text(
                                "Add/accumulate a vertex delta onto the named morph target",
                            )
                            .clicked()
                        {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::AddMorphDelta {
                                    node_id,
                                    name: target_trimmed.to_string(),
                                    vertex_ids: vec![author.vertex_index],
                                    delta: glam::Vec3::from_array(author.delta),
                                },
                            );
                        }
                        if ui
                            .add_enabled(has_any_morph, egui::Button::new("Clear Morphs").small())
                            .on_hover_text("Clear all morph targets on this mesh")
                            .clicked()
                        {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::ClearMorphs {
                                    node_id,
                                    name: None,
                                },
                            );
                        }
                    });
                    ui.ctx().data_mut(|d| d.insert_temp(author_id, author));
                });
                ui.add_space(6.0);
            }
            show_decal_properties_section(ui, scene, history, node_id);
            show_metadata_and_collision_section(ui, scene, history, node_id);
        }
    } else {
        ui.label(
            RichText::new("No node selected.")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    }
}

fn show_decal_properties_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    node_id: NodeId,
) {
    let Some(mut decal) = scene.decals.get(&node_id).cloned() else {
        return;
    };
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(
        RichText::new("Decal Properties")
            .strong()
            .size(12.0)
            .color(tokens::PRIMARY),
    );
    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    changed |= ui.checkbox(&mut decal.enabled, "Enabled").changed();
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Preset:")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for preset in [
            tessel_core::DecalPreset::Crack,
            tessel_core::DecalPreset::Moss,
            tessel_core::DecalPreset::Stain,
            tessel_core::DecalPreset::Custom,
        ] {
            if ui
                .selectable_label(decal.preset == preset, format!("{preset:?}"))
                .clicked()
                && decal.preset != preset
            {
                let mut next = tessel_core::DecalNode::default_for_preset(preset);
                next.box_extents = decal.box_extents;
                next.enabled = decal.enabled;
                decal = next;
                changed = true;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Blend:")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for mode in [
            tessel_core::DecalBlendMode::Alpha,
            tessel_core::DecalBlendMode::Multiply,
            tessel_core::DecalBlendMode::Additive,
        ] {
            if ui
                .selectable_label(decal.blend_mode == mode, format!("{mode:?}"))
                .clicked()
                && decal.blend_mode != mode
            {
                decal.blend_mode = mode;
                changed = true;
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Tint")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        changed |= ui.color_edit_button_rgb(&mut decal.color).changed();
    });
    for r in [
        ui.add(egui::Slider::new(&mut decal.opacity, 0.0..=1.0).text("Opacity")),
        ui.add(egui::Slider::new(&mut decal.normal_fade, 0.0..=1.0).text("Normal Fade")),
    ] {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Extents")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for (idx, pfx) in [(0, "W "), (1, "H "), (2, "D ")] {
            let r = ui.add(
                egui::DragValue::new(&mut decal.box_extents[idx])
                    .speed(0.02)
                    .range(0.01..=100.0)
                    .prefix(pfx),
            );
            changed |= r.changed();
            dragging |= r.dragged();
            drag_stopped |= r.drag_stopped();
        }
    });
    let r_seed = ui.add(
        egui::DragValue::new(&mut decal.seed)
            .speed(1.0)
            .prefix("Seed "),
    );
    changed |= r_seed.changed();
    dragging |= r_seed.dragged();
    drag_stopped |= r_seed.drag_stopped();

    if changed || drag_stopped {
        super::commit_debounced_command(
            ui.ctx(),
            egui::Id::new(("decal_props_debounce", node_id)),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| {
                s.decals
                    .get(&node_id)
                    .cloned()
                    .map(|d| Command::UpdateDecalNode { node_id, decal: d })
            },
            Command::UpdateDecalNode { node_id, decal },
        );
    }
}

#[derive(Clone, Copy)]
struct ArrayScatterUiState {
    linear_count: usize,
    linear_offset: [f32; 3],
    radial_count: usize,
    radial_radius: f32,
    radial_angle_deg: f32,
    scatter_count: usize,
    scatter_radius: f32,
    scatter_min_spacing: f32,
    scatter_seed: u64,
    scatter_snap: bool,
}

impl Default for ArrayScatterUiState {
    fn default() -> Self {
        Self {
            linear_count: 4,
            linear_offset: [1.2, 0.0, 0.0],
            radial_count: 6,
            radial_radius: 2.0,
            radial_angle_deg: 360.0,
            scatter_count: 12,
            scatter_radius: 4.0,
            scatter_min_spacing: 0.4,
            scatter_seed: 42,
            scatter_snap: true,
        }
    }
}

fn show_array_and_scatter_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let Some(node_id) = scene.active_lowpoly_node() else {
        ui.label(
            RichText::new("Select a Low-Poly mesh node to run Array or Scatter.")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    };
    let state_id = egui::Id::new(("array_scatter_ui", scene.scene_uid()));
    let mut st = ui
        .ctx()
        .data(|d| d.get_temp::<ArrayScatterUiState>(state_id))
        .unwrap_or_default();

    ui.label(
        RichText::new("Linear Array")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.linear_count)
                .range(2..=256)
                .prefix("N "),
        );
        for (i, pfx) in [(0, "X "), (1, "Y "), (2, "Z ")] {
            ui.add(
                egui::DragValue::new(&mut st.linear_offset[i])
                    .speed(0.05)
                    .prefix(pfx),
            );
        }
        if ui.small_button("Apply Linear").clicked() {
            let params = tessel_core::LinearArrayParams {
                count: st.linear_count.clamp(2, 256),
                offset: glam::Vec3::from_array(st.linear_offset),
                rotation_step_deg: glam::Vec3::ZERO,
                scale_step: glam::Vec3::ONE,
            };
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::ArrayLinearMesh { node_id, params },
            );
        }
    });

    ui.add_space(4.0);
    ui.label(
        RichText::new("Radial Array")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.radial_count)
                .range(2..=256)
                .prefix("N "),
        );
        ui.add(
            egui::DragValue::new(&mut st.radial_radius)
                .speed(0.05)
                .range(0.0..=100.0)
                .prefix("R "),
        );
        ui.add(
            egui::DragValue::new(&mut st.radial_angle_deg)
                .speed(1.0)
                .range(-3600.0..=3600.0)
                .suffix("°"),
        );
        if ui.small_button("Apply Radial").clicked() {
            let params = tessel_core::RadialArrayParams {
                count: st.radial_count.clamp(2, 256),
                radius: st.radial_radius.max(0.0),
                center: glam::Vec3::ZERO,
                start_angle_deg: 0.0,
                angle_deg: if st.radial_angle_deg.abs() < 1e-3 {
                    360.0
                } else {
                    st.radial_angle_deg
                },
                axis: 1,
                align_to_arc: true,
                include_end: false,
            };
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::ArrayRadialMesh { node_id, params },
            );
        }
    });

    ui.add_space(4.0);
    ui.label(
        RichText::new("Scatter (Instances)")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.scatter_count)
                .range(1..=512)
                .prefix("N "),
        );
        ui.add(
            egui::DragValue::new(&mut st.scatter_radius)
                .speed(0.1)
                .range(0.1..=200.0)
                .prefix("R "),
        );
        ui.add(
            egui::DragValue::new(&mut st.scatter_min_spacing)
                .speed(0.05)
                .range(0.0..=50.0)
                .prefix("Gap "),
        );
        ui.add(
            egui::DragValue::new(&mut st.scatter_seed)
                .speed(1.0)
                .prefix("Seed "),
        );
        ui.checkbox(&mut st.scatter_snap, "Snap");
        if ui.small_button("Scatter").clicked() {
            let center = scene
                .nodes
                .get(&node_id)
                .map(|n| n.transform.translation)
                .unwrap_or(glam::Vec3::ZERO);
            let params = tessel_core::ScatterParams {
                region: tessel_core::ScatterRegion::Disc {
                    center,
                    radius: st.scatter_radius.max(0.1),
                },
                count: st.scatter_count.clamp(1, 512),
                min_spacing: st.scatter_min_spacing.max(0.0),
                random_rotation: true,
                rotation_jitter_deg: glam::Vec3::ZERO,
                scale_jitter: 0.15,
                seed: st.scatter_seed,
                snap_to_surface: st.scatter_snap,
                surface_node_id: None,
                align_to_normal: false,
                color_tint_jitter: 0.0,
            };
            match tessel_core::generate_scatter_transforms(scene, node_id, &params) {
                Ok(res) if !res.transforms.is_empty() => {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetMeshInstances {
                            node_id,
                            transforms: res.transforms,
                        },
                    );
                }
                Ok(_) => {
                    super::push_ui_error(
                        ui.ctx(),
                        "Scatter placed 0 copies (try smaller Gap or larger Radius).",
                    );
                }
                Err(err) => {
                    super::push_ui_error(ui.ctx(), format!("Scatter failed: {err}"));
                }
            }
        }
    });

    ui.ctx().data_mut(|d| d.insert_temp(state_id, st));
}

fn show_scene_budget_section(ui: &mut egui::Ui, scene: &SceneState) {
    let is_studio_ws =
        super::active_tab_is_studio_workspace(ui.ctx()) || scene.is_studio_workspace();
    if !is_studio_ws && scene.active_mode == AppMode::Pixel {
        if let Some(canvas) = scene
            .active_pixel_node()
            .and_then(|id| scene.pixel_canvases.get(&id))
        {
            let layers = canvas.current_frame().map_or(0, |f| f.layers.len());
            ui.label(
                RichText::new(format!(
                    "Canvas: {}×{} px · Frames: {} · Layers: {}",
                    canvas.width,
                    canvas.height,
                    canvas.frames.len(),
                    layers
                ))
                .monospace()
                .size(10.5)
                .color(tokens::ON_SURFACE),
            );
            ui.label(
                RichText::new(format!(
                    "Active Frame: {} · FPS: {} · Palette: {} colors",
                    canvas.active_frame + 1,
                    canvas.fps,
                    scene.palette.iter().count()
                ))
                .monospace()
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
            );
        } else {
            ui.label(
                RichText::new("No active pixel canvas.")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        }
        return;
    }
    let max_triangles = scene.active_preflight_max_triangles();
    let report = tessel_core::preflight_check_scene(scene, max_triangles);
    let b = &report.budget;
    ui.label(
        RichText::new(format!(
            "Triangles: {} / {} · Verts: {}",
            b.total_triangles, max_triangles, b.total_vertices
        ))
        .monospace()
        .size(10.5)
        .color(tokens::ON_SURFACE),
    );
    let tex_mb = (b.texture_memory_bytes as f64) / (1024.0 * 1024.0);
    ui.label(
        RichText::new(format!(
            "Textures: {} ({tex_mb:.2} MB) · Draw Calls: {}",
            b.unique_textures, b.unique_draw_calls
        ))
        .monospace()
        .size(10.5)
        .color(tokens::ON_SURFACE_VARIANT),
    );
    if !report.issues.is_empty() {
        ui.add_space(2.0);
        for issue in report.issues.iter().take(4) {
            let color = match issue.severity {
                tessel_core::PreflightSeverity::Fail => tokens::ERROR,
                tessel_core::PreflightSeverity::Warn => egui::Color32::from_rgb(245, 183, 59),
                tessel_core::PreflightSeverity::Pass => tokens::ON_SURFACE_VARIANT,
            };
            ui.label(RichText::new(&issue.message).size(10.0).color(color));
        }
    }
}

fn show_metadata_and_collision_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    node_id: NodeId,
) {
    egui::CollapsingHeader::new(
        RichText::new("Metadata & Collision")
            .strong()
            .size(12.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt(("transform_metadata_collision", node_id))
    .default_open(false)
    .show(ui, |ui| {
        ui.label(
            RichText::new("Node Extras")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let extras = scene.node_extras.get(&node_id).cloned().unwrap_or_default();
        if extras.is_empty() {
            ui.label(
                RichText::new("No custom metadata.")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        } else {
            let mut remove_key: Option<String> = None;
            for (k, v) in &extras {
                ui.push_id(k, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{k}: {v}")).monospace().size(10.5));
                        if ui.small_button("×").on_hover_text("Remove key").clicked() {
                            remove_key = Some(k.clone());
                        }
                    });
                });
            }
            if let Some(key) = remove_key {
                let mut next = extras.clone();
                next.remove(&key);
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetNodeExtras {
                        node_id,
                        extras: next,
                    },
                );
            }
        }
        let draft_id = egui::Id::new(("node_extras_draft", scene.scene_uid(), node_id));
        let (mut draft_k, mut draft_v) = ui
            .ctx()
            .data(|d| d.get_temp::<(String, String)>(draft_id))
            .unwrap_or_default();
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut draft_k)
                    .desired_width(68.0)
                    .hint_text("key"),
            );
            ui.add(
                egui::TextEdit::singleline(&mut draft_v)
                    .desired_width(84.0)
                    .hint_text("value"),
            );
            if ui.small_button("Set").clicked() {
                let k = draft_k.trim().to_string();
                if !k.is_empty() {
                    let mut next = extras;
                    next.insert(k, draft_v.clone());
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetNodeExtras {
                            node_id,
                            extras: next,
                        },
                    );
                    draft_k.clear();
                    draft_v.clear();
                }
            }
        });
        ui.ctx()
            .data_mut(|d| d.insert_temp(draft_id, (draft_k, draft_v)));

        ui.add_space(6.0);
        ui.label(
            RichText::new("Collision Hull")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let current_hull = scene.collision_hulls.get(&node_id).cloned();
        let hull_label = match &current_hull {
            None => "None",
            Some(CollisionHull::Box { .. }) => "Box",
            Some(CollisionHull::Capsule { .. }) => "Capsule",
            Some(CollisionHull::ConvexHull { .. }) => "Convex Hull",
        };
        egui::ComboBox::from_id_salt(("collision_hull_kind", node_id))
            .width(120.0)
            .selected_text(hull_label)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(current_hull.is_none(), "None")
                    .clicked()
                    && current_hull.is_some()
                {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetCollisionHull {
                            node_id,
                            hull: None,
                        },
                    );
                }
                if ui
                    .selectable_label(
                        matches!(current_hull, Some(CollisionHull::Box { .. })),
                        "Box",
                    )
                    .clicked()
                    && !matches!(current_hull, Some(CollisionHull::Box { .. }))
                {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetCollisionHull {
                            node_id,
                            hull: Some(CollisionHull::Box {
                                half_extents: [0.5, 0.5, 0.5],
                                offset: [0.0, 0.0, 0.0],
                            }),
                        },
                    );
                }
                if ui
                    .selectable_label(
                        matches!(current_hull, Some(CollisionHull::Capsule { .. })),
                        "Capsule",
                    )
                    .clicked()
                    && !matches!(current_hull, Some(CollisionHull::Capsule { .. }))
                {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetCollisionHull {
                            node_id,
                            hull: Some(CollisionHull::Capsule {
                                radius: 0.4,
                                height: 1.0,
                                offset: [0.0, 0.5, 0.0],
                            }),
                        },
                    );
                }
                if ui
                    .selectable_label(
                        matches!(current_hull, Some(CollisionHull::ConvexHull { .. })),
                        "Convex Hull",
                    )
                    .clicked()
                    && !matches!(current_hull, Some(CollisionHull::ConvexHull { .. }))
                {
                    let points = vec![
                        [-0.5, -0.5, -0.5],
                        [0.5, -0.5, -0.5],
                        [0.5, 0.5, -0.5],
                        [-0.5, 0.5, -0.5],
                        [-0.5, -0.5, 0.5],
                        [0.5, -0.5, 0.5],
                        [0.5, 0.5, 0.5],
                        [-0.5, 0.5, 0.5],
                    ];
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetCollisionHull {
                            node_id,
                            hull: Some(CollisionHull::ConvexHull { points }),
                        },
                    );
                }
            });

        match current_hull {
            Some(CollisionHull::Box {
                mut half_extents,
                mut offset,
            }) => {
                let mut changed = false;
                let mut dragging = false;
                let mut drag_stopped = false;
                ui.horizontal(|ui| {
                    ui.label("Half");
                    for v in &mut half_extents {
                        let r = ui.add(egui::DragValue::new(v).speed(0.02).range(0.01..=1000.0));
                        changed |= r.changed();
                        dragging |= r.dragged();
                        drag_stopped |= r.drag_stopped();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Offset");
                    for v in &mut offset {
                        let r = ui.add(egui::DragValue::new(v).speed(0.02).range(-1000.0..=1000.0));
                        changed |= r.changed();
                        dragging |= r.dragged();
                        drag_stopped |= r.drag_stopped();
                    }
                });
                if (changed || drag_stopped)
                    && half_extents.iter().all(|v| v.is_finite())
                    && offset.iter().all(|v| v.is_finite())
                {
                    super::commit_debounced_command(
                        ui.ctx(),
                        egui::Id::new(("collision_box_debounce", node_id)),
                        history,
                        scene,
                        changed,
                        dragging,
                        drag_stopped,
                        |s| {
                            Some(Command::SetCollisionHull {
                                node_id,
                                hull: s.collision_hulls.get(&node_id).cloned(),
                            })
                        },
                        Command::SetCollisionHull {
                            node_id,
                            hull: Some(CollisionHull::Box {
                                half_extents,
                                offset,
                            }),
                        },
                    );
                }
            }
            Some(CollisionHull::Capsule {
                mut radius,
                mut height,
                mut offset,
            }) => {
                let mut changed = false;
                let mut dragging = false;
                let mut drag_stopped = false;
                ui.horizontal(|ui| {
                    let r_rad = ui.add(
                        egui::DragValue::new(&mut radius)
                            .speed(0.02)
                            .range(0.01..=1000.0)
                            .prefix("R "),
                    );
                    let r_h = ui.add(
                        egui::DragValue::new(&mut height)
                            .speed(0.02)
                            .range(0.01..=1000.0)
                            .prefix("H "),
                    );
                    changed |= r_rad.changed() || r_h.changed();
                    dragging |= r_rad.dragged() || r_h.dragged();
                    drag_stopped |= r_rad.drag_stopped() || r_h.drag_stopped();
                });
                ui.horizontal(|ui| {
                    ui.label("Offset");
                    for v in &mut offset {
                        let r = ui.add(egui::DragValue::new(v).speed(0.02).range(-1000.0..=1000.0));
                        changed |= r.changed();
                        dragging |= r.dragged();
                        drag_stopped |= r.drag_stopped();
                    }
                });
                if (changed || drag_stopped)
                    && radius.is_finite()
                    && height.is_finite()
                    && offset.iter().all(|v| v.is_finite())
                {
                    super::commit_debounced_command(
                        ui.ctx(),
                        egui::Id::new(("collision_capsule_debounce", node_id)),
                        history,
                        scene,
                        changed,
                        dragging,
                        drag_stopped,
                        |s| {
                            Some(Command::SetCollisionHull {
                                node_id,
                                hull: s.collision_hulls.get(&node_id).cloned(),
                            })
                        },
                        Command::SetCollisionHull {
                            node_id,
                            hull: Some(CollisionHull::Capsule {
                                radius,
                                height,
                                offset,
                            }),
                        },
                    );
                }
            }
            Some(CollisionHull::ConvexHull { points }) => {
                ui.label(
                    RichText::new(format!("{} hull vertices", points.len()))
                        .size(10.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
            }
            None => {}
        }
    });
}

/// Edits an sRGB `[f32; 3]` (`0.0..=1.0`) color using `egui::Ui::color_edit_button_srgb` so
use super::color_edit_srgb_f32;

fn show_sumie_style_section(ui: &mut egui::Ui, scene: &mut SceneState, history: &mut HistoryStack) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Ink & Paper")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Reset Sumi-e style to defaults")
                .clicked()
            {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetSumieSettings(SumieSettings::default()),
                );
            }
        });
    });

    let mut sumie = scene.sumie;
    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    let mut track = |r: egui::Response| {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
    };

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Ink Color")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        track(color_edit_srgb_f32(ui, &mut sumie.ink_color));
    });
    track(
        ui.add(
            egui::Slider::new(&mut sumie.outline_width, 0.0..=0.06)
                .step_by(0.001)
                .text("Outline Width"),
        ),
    );
    track(
        ui.add(
            egui::Slider::new(&mut sumie.outline_distance_scale, 0.0..=0.5)
                .step_by(0.005)
                .text("Outline Dist Scale"),
        ),
    );
    track(ui.add(egui::Slider::new(&mut sumie.paper_grain, 0.0..=0.25).text("Paper Grain")));
    track(ui.add(egui::Slider::new(&mut sumie.paper_grain_scale, 2.0..=120.0).text("Grain Scale")));
    track(ui.add(egui::Slider::new(&mut sumie.ink_rim_strength, 0.0..=1.0).text("Ink Rim")));
    track(ui.add(egui::Slider::new(&mut sumie.ink_rim_power, 0.5..=8.0).text("Rim Power")));
    track(ui.add(egui::Slider::new(&mut sumie.specular_strength, 0.0..=0.6).text("Specular Step")));
    let r_lo = ui.add(
        egui::Slider::new(&mut sumie.band_thresholds[0], 0.0..=1.0)
            .step_by(0.01)
            .text("Band Low"),
    );
    if r_lo.changed() && sumie.band_thresholds[0] > sumie.band_thresholds[1] {
        sumie.band_thresholds[1] = sumie.band_thresholds[0];
    }
    track(r_lo);
    let r_hi = ui.add(
        egui::Slider::new(&mut sumie.band_thresholds[1], 0.0..=1.0)
            .step_by(0.01)
            .text("Band High"),
    );
    if r_hi.changed() && sumie.band_thresholds[1] < sumie.band_thresholds[0] {
        sumie.band_thresholds[0] = sumie.band_thresholds[1];
    }
    track(r_hi);

    if changed || drag_stopped {
        super::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("sumie_style_debounce"),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| Some(Command::SetSumieSettings(s.sumie)),
            Command::SetSumieSettings(sumie),
        );
    }
}

fn show_camera_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    cameras: InspectorCameraRefs<'_>,
) {
    // 1. Viewport Camera
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Viewport Camera")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Reset viewport camera to default")
                .clicked()
            {
                *cameras.camera_3d_target = Some(tessel_render::OrbitCamera::new());
            }
            if ui
                .small_button("Focus")
                .on_hover_text("Frame selected object or full scene (F)")
                .clicked()
            {
                let mut goal = *cameras.camera_3d;
                super::viewport::focus_camera_on_selection_or_scene(scene, &mut goal);
                *cameras.camera_3d_target = Some(goal);
            }
        });
    });

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Projection")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        if ui
            .selectable_label(!cameras.camera_3d.orthographic, "Persp")
            .clicked()
        {
            cameras.camera_3d.set_orthographic(false);
            *cameras.camera_3d_target = None;
        }
        if ui
            .selectable_label(cameras.camera_3d.orthographic, "Ortho")
            .clicked()
        {
            cameras.camera_3d.set_orthographic(true);
            *cameras.camera_3d_target = None;
        }
    });

    if !cameras.camera_3d.orthographic {
        let mut fov_deg = cameras
            .camera_3d
            .fov_y_radians
            .to_degrees()
            .clamp(15.0, 110.0);
        if ui
            .add(
                egui::Slider::new(&mut fov_deg, 15.0..=110.0)
                    .text("FOV")
                    .suffix("°"),
            )
            .changed()
            && fov_deg.is_finite()
        {
            cameras.camera_3d.fov_y_radians = fov_deg.to_radians();
            *cameras.camera_3d_target = None;
        }
    }

    let mut vp_dist = cameras.camera_3d.distance.clamp(
        tessel_render::MIN_CAMERA_DISTANCE,
        tessel_render::MAX_CAMERA_DISTANCE,
    );
    if ui
        .add(
            egui::Slider::new(
                &mut vp_dist,
                tessel_render::MIN_CAMERA_DISTANCE..=tessel_render::MAX_CAMERA_DISTANCE,
            )
            .logarithmic(true)
            .text("Distance")
            .suffix("m"),
        )
        .changed()
    {
        cameras.camera_3d.set_distance(vp_dist);
        *cameras.camera_3d_target = None;
    }

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Target")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let mut t = cameras.camera_3d.target;
        let rx = ui.add(egui::DragValue::new(&mut t.x).speed(0.1).prefix("X "));
        let ry = ui.add(egui::DragValue::new(&mut t.y).speed(0.1).prefix("Y "));
        let rz = ui.add(egui::DragValue::new(&mut t.z).speed(0.1).prefix("Z "));
        if (rx.changed() || ry.changed() || rz.changed()) && t.is_finite() {
            cameras.camera_3d.target = t;
            *cameras.camera_3d_target = None;
        }
    });

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // 2. Scene Camera (Projector)
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Scene Camera")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Reset Scene Camera gizmo to default")
                .clicked()
            {
                *cameras.showcase_camera_target =
                    Some(tessel_render::OrbitCamera::default_showcase());
            }
            if ui
                .small_button("Snap View")
                .on_hover_text("Align viewport to Scene Camera")
                .clicked()
            {
                *cameras.camera_3d_target = Some(*cameras.showcase_camera);
            }
        });
    });

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Projection")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        if ui
            .selectable_label(!cameras.showcase_camera.orthographic, "Persp")
            .clicked()
        {
            cameras.showcase_camera.set_orthographic(false);
            *cameras.showcase_camera_target = None;
        }
        if ui
            .selectable_label(cameras.showcase_camera.orthographic, "Ortho")
            .clicked()
        {
            cameras.showcase_camera.set_orthographic(true);
            *cameras.showcase_camera_target = None;
        }
    });

    if !cameras.showcase_camera.orthographic {
        let mut sc_fov = cameras
            .showcase_camera
            .fov_y_radians
            .to_degrees()
            .clamp(15.0, 110.0);
        if ui
            .add(
                egui::Slider::new(&mut sc_fov, 15.0..=110.0)
                    .text("FOV")
                    .suffix("°"),
            )
            .changed()
            && sc_fov.is_finite()
        {
            cameras.showcase_camera.fov_y_radians = sc_fov.to_radians();
            *cameras.showcase_camera_target = None;
        }
    }

    let mut sc_dist = cameras.showcase_camera.distance.clamp(
        tessel_render::MIN_CAMERA_DISTANCE,
        tessel_render::MAX_CAMERA_DISTANCE,
    );
    if ui
        .add(
            egui::Slider::new(
                &mut sc_dist,
                tessel_render::MIN_CAMERA_DISTANCE..=tessel_render::MAX_CAMERA_DISTANCE,
            )
            .logarithmic(true)
            .text("Distance")
            .suffix("m"),
        )
        .changed()
    {
        cameras.showcase_camera.set_distance(sc_dist);
        *cameras.showcase_camera_target = None;
    }

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Target")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let mut t = cameras.showcase_camera.target;
        let rx = ui.add(egui::DragValue::new(&mut t.x).speed(0.1).prefix("X "));
        let ry = ui.add(egui::DragValue::new(&mut t.y).speed(0.1).prefix("Y "));
        let rz = ui.add(egui::DragValue::new(&mut t.z).speed(0.1).prefix("Z "));
        if (rx.changed() || ry.changed() || rz.changed()) && t.is_finite() {
            cameras.showcase_camera.target = t;
            *cameras.showcase_camera_target = None;
        }
    });

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    show_camera_bookmarks_section(ui, scene, history, cameras);
}

fn show_camera_bookmarks_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    cameras: InspectorCameraRefs<'_>,
) {
    ui.label(
        RichText::new("Camera Bookmarks")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    let draft_id = egui::Id::new(("camera_bookmark_draft_name", scene.scene_uid()));
    let mut draft_name = ui
        .ctx()
        .data(|d| d.get_temp::<String>(draft_id))
        .unwrap_or_default();
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut draft_name)
                .desired_width(130.0)
                .hint_text("Bookmark name"),
        );
        if ui
            .small_button("Save")
            .on_hover_text("Save current viewport camera as bookmark")
            .clicked()
        {
            let name = if draft_name.trim().is_empty() {
                format!("View {}", scene.camera_bookmarks.len() + 1)
            } else {
                draft_name.trim().to_string()
            };
            let bookmark = CameraBookmark {
                name,
                target: cameras.camera_3d.target.to_array(),
                yaw: cameras.camera_3d.yaw,
                pitch: cameras.camera_3d.pitch,
                distance: cameras
                    .camera_3d
                    .distance
                    .max(tessel_render::MIN_CAMERA_DISTANCE),
            };
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SaveCameraBookmark { bookmark },
            );
            draft_name.clear();
        }
    });
    ui.ctx().data_mut(|d| d.insert_temp(draft_id, draft_name));

    if scene.camera_bookmarks.is_empty() {
        ui.label(
            RichText::new("No saved bookmarks.")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    }

    let mut delete_idx: Option<usize> = None;
    for (idx, bm) in scene.camera_bookmarks.iter().enumerate() {
        ui.push_id(idx, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .button(&bm.name)
                    .on_hover_text("Jump viewport camera to bookmark")
                    .clicked()
                    && bm.target.iter().all(|v| v.is_finite())
                    && bm.yaw.is_finite()
                    && bm.pitch.is_finite()
                    && bm.distance.is_finite()
                {
                    let mut goal = *cameras.camera_3d;
                    goal.target = glam::Vec3::from_array(bm.target);
                    goal.yaw = bm.yaw;
                    goal.pitch = bm.pitch;
                    goal.set_distance(bm.distance.max(tessel_render::MIN_CAMERA_DISTANCE));
                    *cameras.camera_3d_target = Some(goal);
                }
                if ui
                    .small_button("×")
                    .on_hover_text("Delete bookmark")
                    .clicked()
                {
                    delete_idx = Some(idx);
                }
            });
        });
    }
    if let Some(idx) = delete_idx {
        super::exec_history(
            ui.ctx(),
            history,
            scene,
            Command::DeleteCameraBookmark { index: idx },
        );
    }
}

fn lookdev_preset_label(preset: LookDevPreset) -> &'static str {
    match preset {
        LookDevPreset::Daylight => "Daylight",
        LookDevPreset::Night => "Night",
        LookDevPreset::Indoor => "Indoor",
        LookDevPreset::Sunset => "Sunset",
    }
}

fn show_selected_light_properties_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    node_id: NodeId,
) {
    let Some(mut light) = scene.scene_lights.get(&node_id).copied() else {
        return;
    };
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Light Properties")
                .strong()
                .size(12.0)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icons::hud_icon_button(ui, ToolIcon::Reset, "Reset light properties", false) {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::UpdateLightNode {
                        node_id,
                        light: tessel_core::SceneLight::default_for_kind(light.kind),
                    },
                );
            }
        });
    });

    if ui.checkbox(&mut light.enabled, "Enabled").changed() {
        super::exec_history(
            ui.ctx(),
            history,
            scene,
            Command::UpdateLightNode { node_id, light },
        );
    }

    let mut kind_changed = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Kind")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        egui::ComboBox::from_id_salt(("light_kind_combo", node_id))
            .width(96.0)
            .selected_text(light.kind.label())
            .show_ui(ui, |ui| {
                for candidate in tessel_core::SceneLightKind::ALL {
                    if ui
                        .selectable_label(light.kind == candidate, candidate.label())
                        .clicked()
                        && light.kind != candidate
                    {
                        light.kind = candidate;
                        kind_changed = true;
                    }
                }
            });
    });
    if kind_changed {
        super::exec_history(
            ui.ctx(),
            history,
            scene,
            Command::UpdateLightNode { node_id, light },
        );
    }

    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    let mut track = |r: egui::Response| {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
    };

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Color")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let mut rgb = [
            light.color[0].clamp(0.0, 1.0),
            light.color[1].clamp(0.0, 1.0),
            light.color[2].clamp(0.0, 1.0),
        ];
        let r_col = color_edit_srgb_f32(ui, &mut rgb);
        if r_col.changed() {
            light.color = rgb;
        }
        track(r_col);
    });
    track(ui.add(egui::Slider::new(&mut light.intensity, 0.0..=50.0).text("Intensity")));
    if matches!(
        light.kind,
        tessel_core::SceneLightKind::Point | tessel_core::SceneLightKind::Spot
    ) {
        track(
            ui.add(
                egui::Slider::new(&mut light.range, 0.05..=500.0)
                    .logarithmic(true)
                    .text("Range (m)"),
            ),
        );
    }
    if light.kind == tessel_core::SceneLightKind::Spot {
        let r_inner =
            ui.add(egui::Slider::new(&mut light.inner_cone_deg, 0.0..=89.0).text("Inner Cone °"));
        if r_inner.changed() && light.inner_cone_deg > light.outer_cone_deg {
            light.outer_cone_deg = light.inner_cone_deg.clamp(1.0, 89.5);
        }
        track(r_inner);
        let r_outer =
            ui.add(egui::Slider::new(&mut light.outer_cone_deg, 1.0..=89.5).text("Outer Cone °"));
        if r_outer.changed() && light.inner_cone_deg > light.outer_cone_deg {
            light.inner_cone_deg = light.outer_cone_deg.min(89.0);
        }
        track(r_outer);
    }

    if changed || drag_stopped {
        super::commit_debounced_command(
            ui.ctx(),
            egui::Id::new(("scene_light_props_debounce", node_id)),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| {
                s.scene_lights
                    .get(&node_id)
                    .copied()
                    .map(|l| Command::UpdateLightNode { node_id, light: l })
            },
            Command::UpdateLightNode { node_id, light },
        );
    }
}

fn show_scene_lights_subsection(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let (_, active_count) = tessel_core::select_active_scene_lights(scene);
    let at_cap = scene.scene_lights.len() >= tessel_core::MAX_SCENE_LIGHT_NODES;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "Scene Lights ({active_count}/{})",
                tessel_core::MAX_ACTIVE_SCENE_LIGHTS
            ))
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
        );
    });
    ui.horizontal(|ui| {
        ui.add_enabled_ui(!at_cap, |ui| {
            for (label, kind) in [
                ("+ Point", tessel_core::SceneLightKind::Point),
                ("+ Spot", tessel_core::SceneLightKind::Spot),
                ("+ Rim", tessel_core::SceneLightKind::Rim),
            ] {
                if ui.small_button(label).clicked() {
                    let cmd = create_outliner_light_command(scene, kind);
                    super::exec_history(ui.ctx(), history, scene, cmd);
                }
            }
        });
    });

    if scene.scene_lights.is_empty() {
        ui.label(
            RichText::new("No local lights. Add Point, Spot, or Rim lights.")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    }

    let entries: Vec<(NodeId, String, tessel_core::SceneLight)> = scene
        .scene_lights
        .iter()
        .filter_map(|(&id, &light)| scene.nodes.get(&id).map(|n| (id, n.name.clone(), light)))
        .collect();

    for (id, name, mut light) in entries {
        let selected = scene.selected_node == Some(id);
        ui.push_id(("scene_light_row", id), |ui| {
            ui.horizontal(|ui| {
                if ui
                    .checkbox(&mut light.enabled, "")
                    .on_hover_text("Toggle light enabled")
                    .changed()
                {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::UpdateLightNode { node_id: id, light },
                    );
                }
                let row_label = format!("{name} [{}]", light.kind.label());
                if ui.selectable_label(selected, row_label).clicked() && !selected {
                    super::exec_history(ui.ctx(), history, scene, Command::SelectNode(Some(id)));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if outliner_icon_button(ui, ToolIcon::Close, "Delete light", false, true) {
                        super::exec_history(ui.ctx(), history, scene, Command::DeleteNode(id));
                    }
                });
            });
        });
    }
}

fn show_lighting_and_atmosphere_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    if scene.active_mode == AppMode::Pixel {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Studio Lighting")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset Light")
                .on_hover_text("Reset 3-point lighting intensities & key color")
                .clicked()
            {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetLightingSettings(LightingSettings::default()),
                );
            }
        });
    });
    let mut az_deg = scene.light_azimuth.to_degrees();
    let mut el_deg = scene.light_elevation.to_degrees();
    let r_az = ui.add(egui::Slider::new(&mut az_deg, -180.0..=180.0).text("Azimuth"));
    let r_el = ui.add(egui::Slider::new(&mut el_deg, 5.0..=85.0).text("Elevation"));
    let changed = r_az.changed() || r_el.changed();
    let dragging = r_az.dragged() || r_el.dragged();
    let drag_stopped = r_az.drag_stopped() || r_el.drag_stopped();
    if changed || drag_stopped {
        super::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("studio_lighting_debounce"),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| {
                Some(Command::SetLightDirection {
                    azimuth: s.light_azimuth,
                    elevation: s.light_elevation,
                })
            },
            Command::SetLightDirection {
                azimuth: az_deg.to_radians(),
                elevation: el_deg.to_radians(),
            },
        );
    }

    let mut light = scene.lighting;
    let mut l_changed = false;
    let mut l_dragging = false;
    let mut l_stopped = false;
    let mut track_l = |r: egui::Response| {
        l_changed |= r.changed();
        l_dragging |= r.dragged();
        l_stopped |= r.drag_stopped();
    };
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Key Color")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let mut key_rgb = [
            light.key_light_color[0].clamp(0.0, 1.0),
            light.key_light_color[1].clamp(0.0, 1.0),
            light.key_light_color[2].clamp(0.0, 1.0),
        ];
        let r_col = color_edit_srgb_f32(ui, &mut key_rgb);
        if r_col.changed() {
            light.key_light_color = key_rgb;
        }
        track_l(r_col);
    });
    track_l(
        ui.add(egui::Slider::new(&mut light.shadow_strength, 0.0..=1.0).text("Shadow Strength")),
    );
    track_l(ui.add(egui::Slider::new(&mut light.key_intensity, 0.0..=3.0).text("Key Intensity")));
    track_l(ui.add(egui::Slider::new(&mut light.ambient_intensity, 0.0..=2.0).text("Ambient")));
    track_l(ui.add(egui::Slider::new(&mut light.fill_intensity, 0.0..=2.0).text("Fill")));
    track_l(ui.add(egui::Slider::new(&mut light.rim_intensity, 0.0..=2.0).text("Rim")));
    if l_changed || l_stopped {
        super::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("studio_lighting_settings_debounce"),
            history,
            scene,
            l_changed,
            l_dragging,
            l_stopped,
            |s| Some(Command::SetLightingSettings(s.lighting)),
            Command::SetLightingSettings(light),
        );
    }
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    show_scene_lights_subsection(ui, scene, history);

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    show_post_process_section(ui, scene, history);

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Look-Dev Preset")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        egui::ComboBox::from_id_salt("lookdev_preset_combo")
            .width(108.0)
            .selected_text(lookdev_preset_label(scene.lookdev_preset))
            .show_ui(ui, |ui| {
                for preset in [
                    LookDevPreset::Daylight,
                    LookDevPreset::Night,
                    LookDevPreset::Indoor,
                    LookDevPreset::Sunset,
                ] {
                    if ui
                        .selectable_label(
                            scene.lookdev_preset == preset,
                            lookdev_preset_label(preset),
                        )
                        .clicked()
                        && scene.lookdev_preset != preset
                    {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetLookDevPreset { preset },
                        );
                    }
                }
            });
    });

    ui.add_space(4.0);
    ui.label(
        RichText::new("NPR Look")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    let mut npr = scene.npr_look;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("MSAA")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for samples in [1u32, 4u32] {
            if ui
                .selectable_label(npr.msaa_samples == samples, format!("{samples}×"))
                .clicked()
                && npr.msaa_samples != samples
            {
                let mut next = npr;
                next.msaa_samples = samples;
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetNprLookParams { params: next },
                );
            }
        }
    });
    let r_hatch =
        ui.add(egui::Slider::new(&mut npr.hatching_strength, 0.0..=1.0).text("Hatching Strength"));
    if r_hatch.changed() || r_hatch.drag_stopped() {
        super::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("npr_look_hatching_debounce"),
            history,
            scene,
            r_hatch.changed(),
            r_hatch.dragged(),
            r_hatch.drag_stopped(),
            |s| Some(Command::SetNprLookParams { params: s.npr_look }),
            Command::SetNprLookParams { params: npr },
        );
    }
}

fn show_post_process_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Post-Processing & Atmosphere")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Reset post-processing & atmosphere")
                .clicked()
            {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetPostProcess(PostProcessSettings::default()),
                );
            }
        });
    });
    if scene.shading_mode != ViewportShadingMode::Pbr {
        let note = if scene.shading_mode == ViewportShadingMode::NprSumie
            && scene.post_process.allow_post_process_in_npr
        {
            "SSAO, Bloom, Exposure & ACES active in Sumi-e (opt-in enabled)."
        } else {
            "SSAO, Bloom, Exposure & ACES are bypassed in NPR / analysis modes; Fog applies to PBR & Sumi-e."
        };
        ui.label(
            RichText::new(note)
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    }

    let mut pp = scene.post_process;
    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    let mut track = |r: egui::Response| {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
    };

    track(ui.checkbox(&mut pp.fog_enabled, "Atmospheric Fog"));
    if pp.fog_enabled {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Fog Color")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            track(color_edit_srgb_f32(ui, &mut pp.fog_color));
        });
        track(ui.add(egui::Slider::new(&mut pp.fog_density, 0.0..=1.0).text("Density")));
        track(
            ui.add(
                egui::Slider::new(&mut pp.fog_start, 0.0..=5000.0)
                    .logarithmic(true)
                    .smallest_positive(0.5)
                    .text("Start"),
            ),
        );
        track(
            ui.add(egui::Slider::new(&mut pp.fog_height_falloff, 0.0..=5.0).text("Height Falloff")),
        );
    }

    track(ui.checkbox(&mut pp.ssao_enabled, "Screen-Space AO (SSAO)"));
    if pp.ssao_enabled {
        track(ui.add(egui::Slider::new(&mut pp.ssao_radius, 0.05..=5.0).text("Radius (m)")));
        track(ui.add(egui::Slider::new(&mut pp.ssao_intensity, 0.0..=4.0).text("Intensity")));
        track(ui.add(egui::Slider::new(&mut pp.ssao_bias, 0.0..=0.5).text("Bias")));
    }

    track(ui.checkbox(&mut pp.bloom_enabled, "Bloom"));
    if pp.bloom_enabled {
        track(ui.add(egui::Slider::new(&mut pp.bloom_threshold, 0.0..=10.0).text("Threshold")));
        track(ui.add(egui::Slider::new(&mut pp.bloom_intensity, 0.0..=4.0).text("Intensity")));
        track(ui.add(egui::Slider::new(&mut pp.bloom_radius, 0.25..=4.0).text("Radius")));
    }

    track(ui.add(egui::Slider::new(&mut pp.exposure, 0.05..=8.0).text("Exposure")));
    track(ui.checkbox(&mut pp.aces_enabled, "ACES Tone Mapping"));

    ui.add_space(2.0);
    ui.label(
        RichText::new("Color Grading & Vignette")
            .size(11.0)
            .color(tokens::ON_SURFACE_VARIANT),
    );
    track(ui.add(egui::Slider::new(&mut pp.contrast, 0.5..=2.0).text("Contrast")));
    track(ui.add(egui::Slider::new(&mut pp.saturation, 0.0..=2.0).text("Saturation")));
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Shadow Tint")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        track(color_edit_srgb_f32(ui, &mut pp.shadow_tint));
        ui.label(
            RichText::new("Highlight")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        track(color_edit_srgb_f32(ui, &mut pp.highlight_tint));
    });
    track(ui.add(egui::Slider::new(&mut pp.vignette_strength, 0.0..=1.0).text("Vignette")));

    track(ui.checkbox(&mut pp.dof_enabled, "Depth of Field (DoF)"));
    if pp.dof_enabled {
        track(
            ui.add(
                egui::Slider::new(&mut pp.dof_focus_distance, 0.1..=500.0)
                    .logarithmic(true)
                    .text("Focus Dist (m)"),
            ),
        );
        track(ui.add(egui::Slider::new(&mut pp.dof_aperture, 0.0..=1.0).text("Aperture")));
    }

    track(ui.checkbox(
        &mut pp.allow_post_process_in_npr,
        "Allow Post-Process in Sumi-e",
    ));

    if changed || drag_stopped {
        super::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("post_process_debounce"),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| Some(Command::SetPostProcess(s.post_process)),
            Command::SetPostProcess(pp),
        );
    }
}

fn show_environment_and_grid_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Viewport Background")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Reset environment, grid, and ground shadow to defaults")
                .clicked()
            {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetEnvironmentSettings(EnvironmentSettings::default()),
                );
            }
        });
    });

    super::show_background_controls(ui, scene, history, "inspector_env_bg_debounce");

    let mut env = scene.environment;
    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    let mut track = |r: egui::Response| {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
    };

    if scene.active_mode != AppMode::Pixel {
        if env.background_mode != tessel_core::ViewportBackgroundMode::Sky {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Sky Horizon")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                let r_hor = color_edit_srgb_f32(ui, &mut env.sky_horizon_color);
                if r_hor.changed() {
                    env.sky_preset = tessel_core::SkyPreset::Custom;
                }
                track(r_hor);
                ui.label(
                    RichText::new("Zenith")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                let r_zen = color_edit_srgb_f32(ui, &mut env.sky_zenith_color);
                if r_zen.changed() {
                    env.sky_preset = tessel_core::SkyPreset::Custom;
                }
                track(r_zen);
            });
        }

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ui.label(
            RichText::new("Sky / HDRI IBL")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        track(ui.checkbox(&mut env.ibl_enabled, "Enable Sky/HDRI IBL"));
        if env.ibl_enabled {
            track(
                ui.add(
                    egui::Slider::new(&mut env.ibl_intensity, 0.0..=3.0)
                        .step_by(0.05)
                        .text("IBL Intensity"),
                ),
            );
            track(
                ui.add(
                    egui::Slider::new(&mut env.ibl_rotation_deg, -360.0..=360.0)
                        .step_by(1.0)
                        .suffix("°")
                        .text("IBL Rotation"),
                ),
            );
            track(ui.checkbox(
                &mut env.reflection_probe_enabled,
                "Cubemap Reflection Probe",
            ));
            if env.reflection_probe_enabled {
                track(
                    ui.add(
                        egui::Slider::new(&mut env.reflection_probe_intensity, 0.0..=3.0)
                            .step_by(0.05)
                            .text("Probe Intensity"),
                    ),
                );
            }
        }
        track(ui.checkbox(
            &mut env.planar_reflection_enabled,
            "Planar Reflections (Water/Floor)",
        ));
        if env.planar_reflection_enabled {
            track(
                ui.add(
                    egui::Slider::new(&mut env.planar_reflection_height, -100.0..=100.0)
                        .step_by(0.05)
                        .suffix("m")
                        .text("Plane Height"),
                ),
            );
            track(
                ui.add(
                    egui::Slider::new(&mut env.planar_reflection_intensity, 0.0..=2.0)
                        .step_by(0.05)
                        .text("Planar Intensity"),
                ),
            );
            track(
                ui.add(
                    egui::Slider::new(&mut env.planar_reflection_roughness_cutoff, 0.05..=1.0)
                        .step_by(0.05)
                        .text("Roughness Cutoff"),
                ),
            );
        }

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ui.label(
            RichText::new("Hemisphere Light")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Sky")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            track(color_edit_srgb_f32(ui, &mut env.hemisphere_sky_color));
            ui.label(
                RichText::new("Ground")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            track(color_edit_srgb_f32(ui, &mut env.hemisphere_ground_color));
        });
        track(
            ui.add(
                egui::Slider::new(&mut env.hemisphere_intensity, 0.0..=3.0)
                    .step_by(0.05)
                    .text("Bounce Intensity"),
            ),
        );

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ui.label(
            RichText::new("Reference Grid")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        track(ui.checkbox(&mut env.show_grid, "Show Grid"));
        if env.show_grid {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Grid Color")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                track(color_edit_srgb_f32(ui, &mut env.grid_color));
            });
            track(
                ui.add(
                    egui::Slider::new(&mut env.grid_spacing, 0.1..=10.0)
                        .logarithmic(true)
                        .text("Spacing")
                        .suffix("m"),
                ),
            );
            track(ui.add(egui::Slider::new(&mut env.grid_opacity, 0.0..=1.0).text("Opacity")));
        }

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ui.label(
            RichText::new("Ground Shadow & Pedestal")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        track(ui.checkbox(&mut env.show_ground_shadow, "Show Ground Shadow"));
        if env.show_ground_shadow {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Pedestal")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                track(color_edit_srgb_f32(ui, &mut env.pedestal_color));
            });
            track(ui.add(
                egui::Slider::new(&mut env.ground_shadow_opacity, 0.0..=1.0).text("Shadow Opacity"),
            ));
        }

        ui.add_space(4.0);
        ui.label(
            RichText::new("Directional Shadow Tuning")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        track(
            ui.add(
                egui::Slider::new(&mut env.shadow_softness, 0.0..=4.0)
                    .step_by(0.05)
                    .text("Softness (PCF)"),
            ),
        );
        track(
            ui.add(
                egui::Slider::new(&mut env.shadow_bias, 0.0..=0.02)
                    .fixed_decimals(4)
                    .text("Depth Bias"),
            ),
        );
        track(
            ui.add(
                egui::Slider::new(&mut env.shadow_normal_bias, 0.0..=4.0)
                    .step_by(0.05)
                    .text("Normal Bias"),
            ),
        );
    }

    if changed || drag_stopped {
        super::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("environment_grid_debounce"),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| Some(Command::SetEnvironmentSettings(s.environment)),
            Command::SetEnvironmentSettings(env),
        );
    }
}

#[derive(Clone)]
struct ReferencePlaneUiState {
    name: String,
    path: String,
    position: [f32; 3],
    size: [f32; 2],
    opacity: f32,
}

impl Default for ReferencePlaneUiState {
    fn default() -> Self {
        Self {
            name: "Reference".to_string(),
            path: String::new(),
            position: [0.0, 1.0, -2.0],
            size: [2.0, 2.0],
            opacity: 0.6,
        }
    }
}

#[derive(Clone)]
struct MorphAuthorUiState {
    target_name: String,
    vertex_index: usize,
    delta: [f32; 3],
}

impl Default for MorphAuthorUiState {
    fn default() -> Self {
        Self {
            target_name: "BlendShape".to_string(),
            vertex_index: 0,
            delta: [0.0, 0.1, 0.0],
        }
    }
}

fn truncate_path_display(path: &str, max_chars: usize) -> String {
    let char_count = path.chars().count();
    if char_count <= max_chars {
        return path.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let tail: String = path
        .chars()
        .rev()
        .take(keep)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("…{tail}")
}

fn show_reference_planes_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
) {
    if scene.active_mode == AppMode::Pixel {
        return;
    }
    let locked = scene.is_view_renderer_locked();
    let active_root = get_active_reference_plane_root(ui.ctx()).or_else(|| {
        (!allowed_export_dir.as_os_str().is_empty()).then(|| allowed_export_dir.to_path_buf())
    });
    let at_plane_limit = scene.reference_planes.len() >= tessel_core::MAX_REFERENCE_IMAGE_PLANES;
    let state_id = egui::Id::new(("tessel_ref_plane_ui", scene.scene_uid()));
    let mut st = ui
        .ctx()
        .data(|d| d.get_temp::<ReferencePlaneUiState>(state_id))
        .unwrap_or_default();

    ui.add_enabled_ui(!locked, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Name")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::TextEdit::singleline(&mut st.name)
                    .desired_width(130.0)
                    .hint_text("Front Ref"),
            );
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut st.path)
                    .desired_width(130.0)
                    .hint_text("Relative image path…"),
            );
            if ui
                .small_button("Browse...")
                .on_hover_text("Choose a reference image inside the active project or export folder")
                .clicked()
            {
                let mut dialog = rfd::FileDialog::new().add_filter(
                    "Images",
                    &["png", "jpg", "jpeg", "webp", "tga", "tif", "tiff", "exr"],
                );
                if let Some(root_dir) = active_root.as_deref() {
                    if root_dir.is_dir() {
                        dialog = dialog.set_directory(root_dir);
                    }
                }
                if let Some(picked) = dialog.pick_file() {
                    if let Some(root_dir) = active_root.as_deref() {
                        match (
                            std::fs::canonicalize(root_dir),
                            std::fs::canonicalize(&picked),
                        ) {
                            (Ok(canon_root), Ok(canon_picked)) => {
                                match canon_picked.strip_prefix(&canon_root) {
                                    Ok(rel) => {
                                        let rel_str = rel
                                            .components()
                                            .map(|c| c.as_os_str().to_string_lossy())
                                            .collect::<Vec<_>>()
                                            .join("/");
                                        if rel_str.is_empty() {
                                            super::push_ui_error(
                                                ui.ctx(),
                                                "Reference image path must be a file inside the active project or export folder.",
                                            );
                                        } else {
                                            if st.name.trim().is_empty() || st.name == "Reference" {
                                                if let Some(stem) =
                                                    picked.file_stem().and_then(|s| s.to_str())
                                                {
                                                    let trimmed = stem.trim();
                                                    if !trimmed.is_empty() {
                                                        st.name = trimmed.to_string();
                                                    }
                                                }
                                            }
                                            st.path = rel_str;
                                        }
                                    }
                                    Err(_) => {
                                        super::push_ui_error(
                                            ui.ctx(),
                                            format!(
                                                "Reference image must be inside '{}'. Copy it into the project or export folder first.",
                                                canon_root.display()
                                            ),
                                        );
                                    }
                                }
                            }
                            (Err(err), _) => {
                                super::push_ui_error(
                                    ui.ctx(),
                                    format!(
                                        "Reference image folder '{}' is not accessible: {err}",
                                        root_dir.display()
                                    ),
                                );
                            }
                            (_, Err(err)) => {
                                super::push_ui_error(
                                    ui.ctx(),
                                    format!("Selected reference image is not accessible: {err}"),
                                );
                            }
                        }
                    } else {
                        super::push_ui_error(
                            ui.ctx(),
                            "No active project or export directory is available for reference images.",
                        );
                    }
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Pos")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut st.position[0])
                    .speed(0.05)
                    .prefix("X "),
            );
            ui.add(
                egui::DragValue::new(&mut st.position[1])
                    .speed(0.05)
                    .prefix("Y "),
            );
            ui.add(
                egui::DragValue::new(&mut st.position[2])
                    .speed(0.05)
                    .prefix("Z "),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Size")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut st.size[0])
                    .speed(0.05)
                    .range(0.05..=200.0)
                    .prefix("W "),
            );
            ui.add(
                egui::DragValue::new(&mut st.size[1])
                    .speed(0.05)
                    .range(0.05..=200.0)
                    .prefix("H "),
            );
        });
        ui.add(egui::Slider::new(&mut st.opacity, 0.0..=1.0).text("Opacity"));
        let can_add =
            !at_plane_limit && !st.name.trim().is_empty() && !st.path.trim().is_empty();
        let add_tooltip = if at_plane_limit {
            format!(
                "Maximum {} reference planes reached. Remove a plane to add another.",
                tessel_core::MAX_REFERENCE_IMAGE_PLANES
            )
        } else {
            "Add a 3D viewport reference image plane".to_string()
        };
        if ui
            .add_enabled(can_add, egui::Button::new("Add Plane").small())
            .on_hover_text(add_tooltip)
            .clicked()
        {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddReferenceImagePlane {
                    plane: tessel_core::ReferenceImagePlane {
                        name: st.name.trim().to_string(),
                        path: st.path.trim().to_string(),
                        position: st.position,
                        size: st.size,
                        opacity: st.opacity.clamp(0.0, 1.0),
                    },
                },
            );
        }
        if at_plane_limit {
            ui.label(
                RichText::new(format!(
                    "Limit reached ({}/{}).",
                    scene.reference_planes.len(),
                    tessel_core::MAX_REFERENCE_IMAGE_PLANES
                ))
                .size(9.5)
                .color(tokens::ON_SURFACE_VARIANT),
            );
        }
    });

    ui.ctx().data_mut(|d| d.insert_temp(state_id, st));

    ui.add_space(4.0);
    if scene.reference_planes.is_empty() {
        ui.label(
            RichText::new(format!(
                "No reference planes loaded (0/{}).",
                tessel_core::MAX_REFERENCE_IMAGE_PLANES
            ))
            .size(10.0)
            .color(tokens::ON_SURFACE_VARIANT),
        );
    } else {
        ui.label(
            RichText::new(format!(
                "Loaded Planes ({}/{})",
                scene.reference_planes.len(),
                tessel_core::MAX_REFERENCE_IMAGE_PLANES
            ))
            .strong()
            .size(10.5)
            .color(tokens::ON_SURFACE),
        );
        let mut remove_idx: Option<usize> = None;
        for (idx, plane) in scene.reference_planes.iter().enumerate() {
            ui.push_id(("ref_plane_item", idx), |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} ({:.2}×{:.2}, {:.0}%)",
                            plane.name,
                            plane.size[0],
                            plane.size[1],
                            plane.opacity * 100.0
                        ))
                        .size(10.5)
                        .color(tokens::ON_SURFACE),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!locked, egui::Button::new("×").small())
                            .on_hover_text("Remove reference plane")
                            .clicked()
                        {
                            remove_idx = Some(idx);
                        }
                    });
                });
                let short_path = truncate_path_display(&plane.path, 32);
                ui.label(
                    RichText::new(short_path)
                        .monospace()
                        .size(9.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                )
                .on_hover_text(&plane.path);
            });
        }
        if let Some(index) = remove_idx {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::RemoveReferenceImagePlane { index },
            );
        }
    }
}

fn apply_provider_selection(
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

fn show_direct_ai_section(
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

#[derive(Debug, Clone, Copy)]
struct VoxelVolumeOpsUiState {
    hollow_thickness: u32,
    mirror_copy: bool,
    replace_from: u8,
    flood_seed: [i32; 3],
    region_min: [i32; 3],
    region_max: [i32; 3],
    extrude_axis: tessel_core::VoxelAxis,
    extrude_distance: i32,
    move_offset: [i32; 3],
    move_copy: bool,
}

impl Default for VoxelVolumeOpsUiState {
    fn default() -> Self {
        Self {
            hollow_thickness: 1,
            mirror_copy: false,
            replace_from: 1,
            flood_seed: [0, 0, 0],
            region_min: [0, 0, 0],
            region_max: [3, 3, 3],
            extrude_axis: tessel_core::VoxelAxis::Y,
            extrude_distance: 2,
            move_offset: [2, 0, 0],
            move_copy: false,
        }
    }
}

fn show_voxel_volume_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let Some(node_id) = scene.active_voxel_node() else {
        ui.label(
            RichText::new("Select or create a Voxel Volume to inspect stats and volume tools.")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    };
    let Some(vol) = scene.voxel_volumes.get(&node_id) else {
        return;
    };

    let voxel_count = vol.voxel_count();
    let chunk_count = vol.chunks().len();
    let bounds = vol.bounds();
    let span = tessel_core::voxel::ops::volume_span(vol);
    let used_colors = tessel_core::voxel::ops::volume_used_palette_count(vol);

    egui::Grid::new("voxel_volume_stats_grid")
        .num_columns(2)
        .spacing([8.0, 2.0])
        .show(ui, |ui| {
            ui.label(
                RichText::new("Voxels")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.label(
                RichText::new(format!("{voxel_count}"))
                    .monospace()
                    .size(11.0),
            );
            ui.end_row();

            ui.label(
                RichText::new("Chunks")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.label(
                RichText::new(format!("{chunk_count}"))
                    .monospace()
                    .size(11.0),
            );
            ui.end_row();

            ui.label(
                RichText::new("Colors")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.label(
                RichText::new(format!("{used_colors}"))
                    .monospace()
                    .size(11.0),
            );
            ui.end_row();

            ui.label(
                RichText::new("Bounds")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            if let Some((mn, mx)) = bounds {
                ui.label(
                    RichText::new(format!(
                        "[{},{},{}]..[{},{},{}]",
                        mn.x, mn.y, mn.z, mx.x, mx.y, mx.z
                    ))
                    .monospace()
                    .size(10.5),
                );
            } else {
                ui.label(
                    RichText::new("Empty")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
            }
            ui.end_row();

            ui.label(
                RichText::new("Span")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            if let Some([dx, dy, dz]) = span {
                ui.label(
                    RichText::new(format!("{dx} × {dy} × {dz}"))
                        .monospace()
                        .size(11.0),
                );
            } else {
                ui.label(RichText::new("0 × 0 × 0").monospace().size(11.0));
            }
            ui.end_row();
        });

    if let Some(s) = span {
        let max_dim = s[0].max(s[1]).max(s[2]);
        if max_dim > tessel_core::GREEDY_MESH_MAX_SPAN {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "⚠ Span ({max_dim}) exceeds Greedy Mesher limit ({}) — viewport mesh will render empty!",
                    tessel_core::GREEDY_MESH_MAX_SPAN
                ))
                .size(10.5)
                .color(tokens::ERROR),
            );
        } else if max_dim > tessel_core::VOX_MAX_DIM {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "⚠ Span ({max_dim}) exceeds MagicaVoxel .vox limit ({}) — .vox export unavailable.",
                    tessel_core::VOX_MAX_DIM
                ))
                .size(10.5)
                .color(egui::Color32::from_rgb(0xE5, 0x9C, 0x3C)),
            );
        }
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(
        RichText::new("Volume Operations")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    ui.add_space(3.0);

    let state_id = egui::Id::new(("tessel_dp3_voxel_ops_ui", scene.scene_uid(), node_id));
    let mut ops_ui = ui
        .ctx()
        .data(|d| d.get_temp::<VoxelVolumeOpsUiState>(state_id))
        .unwrap_or_default();

    // 1. Hollow Shell
    ui.horizontal(|ui| {
        ui.add(
            egui::DragValue::new(&mut ops_ui.hollow_thickness)
                .range(1..=8)
                .prefix("Wall "),
        )
        .on_hover_text("Outer shell wall thickness in voxels (1..=8)");
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Hollow Shell"))
            .on_hover_text("Erase interior voxels while keeping the outer shell")
            .clicked()
        {
            if let Some(v) = scene.voxel_volumes.get(&node_id) {
                let edits = tessel_core::voxel::ops::hollow_volume_edits(
                    v,
                    ops_ui.hollow_thickness,
                    tessel_core::MAX_VOXEL_OP_EDITS,
                );
                if !edits.is_empty() {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetVoxels { node_id, edits },
                    );
                }
            }
        }
    });

    // 2. Mirror Volume
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Mirror")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.checkbox(&mut ops_ui.mirror_copy, "Copy")
            .on_hover_text("Keep originals and mirror across origin (unchecked = flip in place)");
        for (lbl, axis) in [
            ("X", tessel_core::VoxelAxis::X),
            ("Y", tessel_core::VoxelAxis::Y),
            ("Z", tessel_core::VoxelAxis::Z),
        ] {
            if ui
                .add_enabled(voxel_count > 0, egui::Button::new(lbl))
                .clicked()
            {
                if let Some(v) = scene.voxel_volumes.get(&node_id) {
                    let edits = tessel_core::voxel::ops::mirror_volume_edits(
                        v,
                        axis,
                        ops_ui.mirror_copy,
                        None,
                        tessel_core::MAX_VOXEL_OP_EDITS,
                    );
                    if !edits.is_empty() {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                }
            }
        }
    });

    // 3. Rotate 90°
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Rotate 90°")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for (lbl, axis) in [
            ("X", tessel_core::VoxelAxis::X),
            ("Y", tessel_core::VoxelAxis::Y),
            ("Z", tessel_core::VoxelAxis::Z),
        ] {
            if ui
                .add_enabled(voxel_count > 0, egui::Button::new(lbl))
                .on_hover_text(format!("Rotate volume +90° around {lbl} axis"))
                .clicked()
            {
                if let Some(v) = scene.voxel_volumes.get(&node_id) {
                    let edits = tessel_core::voxel::ops::rotate_volume_90_edits(
                        v,
                        axis,
                        1,
                        tessel_core::MAX_VOXEL_OP_EDITS,
                    );
                    if !edits.is_empty() {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                }
            }
        }
    });

    // 4. Replace Color
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Replace")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.replace_from)
                .range(1..=255)
                .prefix("#"),
        )
        .on_hover_text("Source palette slot index (1..=255)");
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("-> Active"))
            .on_hover_text("Replace all voxels of source slot with the active palette color")
            .clicked()
        {
            if let Ok(from_idx) = tessel_core::PaletteIndex::new(ops_ui.replace_from) {
                if let Some(v) = scene.voxel_volumes.get(&node_id) {
                    let edits = tessel_core::voxel::ops::replace_color_edits(
                        v,
                        from_idx,
                        Some(scene.active_color),
                        tessel_core::MAX_VOXEL_OP_EDITS,
                    );
                    if !edits.is_empty() {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                }
            }
        }
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Erase"))
            .on_hover_text("Erase all voxels using the source palette slot")
            .clicked()
        {
            if let Ok(from_idx) = tessel_core::PaletteIndex::new(ops_ui.replace_from) {
                if let Some(v) = scene.voxel_volumes.get(&node_id) {
                    let edits = tessel_core::voxel::ops::replace_color_edits(
                        v,
                        from_idx,
                        None,
                        tessel_core::MAX_VOXEL_OP_EDITS,
                    );
                    if !edits.is_empty() {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                }
            }
        }
    });

    ui.add_space(4.0);
    // 5. Flood Fill 3D (`VX-05`)
    ui.label(
        RichText::new("Flood Fill 3D")
            .size(11.0)
            .strong()
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut ops_ui.flood_seed[0])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("X "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.flood_seed[1])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Y "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.flood_seed[2])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Z "),
        );
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Fill Active").small())
            .on_hover_text("6-connected 3D flood fill from seed with active palette color")
            .clicked()
        {
            let seed = tessel_core::VoxelCoord::new(
                ops_ui.flood_seed[0],
                ops_ui.flood_seed[1],
                ops_ui.flood_seed[2],
            );
            if let Some(v) = scene.voxel_volumes.get(&node_id) {
                let edits = tessel_core::voxel::ops::flood_fill_3d_edits(
                    v,
                    seed,
                    Some(scene.active_color),
                    tessel_core::MAX_VOXEL_OP_EDITS,
                );
                if edits.is_empty() {
                    super::push_ui_error(
                        ui.ctx(),
                        "Flood Fill 3D produced no edits (seed already matches color or is outside volume bounds).",
                    );
                } else {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetVoxels { node_id, edits },
                    );
                }
            }
        }
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Erase").small())
            .on_hover_text("6-connected 3D flood erase starting at seed")
            .clicked()
        {
            let seed = tessel_core::VoxelCoord::new(
                ops_ui.flood_seed[0],
                ops_ui.flood_seed[1],
                ops_ui.flood_seed[2],
            );
            if let Some(v) = scene.voxel_volumes.get(&node_id) {
                let edits = tessel_core::voxel::ops::flood_fill_3d_edits(
                    v,
                    seed,
                    None,
                    tessel_core::MAX_VOXEL_OP_EDITS,
                );
                if edits.is_empty() {
                    super::push_ui_error(
                        ui.ctx(),
                        "Flood Fill 3D erase produced no edits (seed voxel is already empty).",
                    );
                } else {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetVoxels { node_id, edits },
                    );
                }
            }
        }
    });

    ui.add_space(4.0);
    // 6. Region AABB (shared by Extrude Region & Move / Copy Region, `VX-05`)
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Region Bounds")
                .size(11.0)
                .strong()
                .color(tokens::ON_SURFACE),
        );
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Fit Bounds").small())
            .on_hover_text("Populate Region Min/Max from occupied volume bounds")
            .clicked()
        {
            if let Some((mn, mx)) = scene.voxel_volumes.get(&node_id).and_then(|v| v.bounds()) {
                ops_ui.region_min = [mn.x, mn.y, mn.z];
                ops_ui.region_max = [mx.x, mx.y, mx.z];
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Min")
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_min[0])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("X "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_min[1])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Y "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_min[2])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Z "),
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Max")
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_max[0])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("X "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_max[1])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Y "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_max[2])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Z "),
        );
    });

    // 6a. Extrude Region (`VX-05`)
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Extrude")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for (lbl, axis) in [
            ("X", tessel_core::VoxelAxis::X),
            ("Y", tessel_core::VoxelAxis::Y),
            ("Z", tessel_core::VoxelAxis::Z),
        ] {
            if ui
                .selectable_label(ops_ui.extrude_axis == axis, lbl)
                .clicked()
            {
                ops_ui.extrude_axis = axis;
            }
        }
        let prev_dist = ops_ui.extrude_distance;
        if ui
            .add(
                egui::DragValue::new(&mut ops_ui.extrude_distance)
                    .range(-64..=64)
                    .prefix("Dist "),
            )
            .on_hover_text("Extrude distance in voxels (-64..=64, non-zero)")
            .changed()
            && ops_ui.extrude_distance == 0
        {
            ops_ui.extrude_distance = if prev_dist > 0 { -1 } else { 1 };
        }
        if ops_ui.extrude_distance == 0 {
            ops_ui.extrude_distance = 1;
        }
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Extrude").small())
            .on_hover_text("Extrude the leading face of occupied voxels inside Region Bounds")
            .clicked()
        {
            let min = tessel_core::VoxelCoord::new(
                ops_ui.region_min[0],
                ops_ui.region_min[1],
                ops_ui.region_min[2],
            );
            let max = tessel_core::VoxelCoord::new(
                ops_ui.region_max[0],
                ops_ui.region_max[1],
                ops_ui.region_max[2],
            );
            if let Some(v) = scene.voxel_volumes.get(&node_id) {
                match tessel_core::extrude_region_edits(
                    v,
                    min,
                    max,
                    ops_ui.extrude_axis,
                    ops_ui.extrude_distance,
                    tessel_core::MAX_VOXEL_OP_EDITS,
                ) {
                    Ok(edits) if !edits.is_empty() => {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                    Ok(_) => {
                        super::push_ui_error(
                            ui.ctx(),
                            "Extrude Region produced no edits (no occupied voxels inside region).",
                        );
                    }
                    Err(err) => {
                        super::push_ui_error(ui.ctx(), format!("Extrude Region failed: {err}"));
                    }
                }
            }
        }
    });

    // 6b. Move / Copy Region (`VX-05`)
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Move/Copy")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.move_offset[0])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("dX "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.move_offset[1])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("dY "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.move_offset[2])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("dZ "),
        );
        ui.checkbox(&mut ops_ui.move_copy, "Copy")
            .on_hover_text("Keep original voxels (unchecked = move region)");
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Apply").small())
            .on_hover_text("Move or copy occupied voxels inside Region Bounds by offset")
            .clicked()
        {
            let min = tessel_core::VoxelCoord::new(
                ops_ui.region_min[0],
                ops_ui.region_min[1],
                ops_ui.region_min[2],
            );
            let max = tessel_core::VoxelCoord::new(
                ops_ui.region_max[0],
                ops_ui.region_max[1],
                ops_ui.region_max[2],
            );
            let offset = tessel_core::VoxelCoord::new(
                ops_ui.move_offset[0],
                ops_ui.move_offset[1],
                ops_ui.move_offset[2],
            );
            if let Some(v) = scene.voxel_volumes.get(&node_id) {
                match tessel_core::move_or_copy_region_edits(
                    v,
                    min,
                    max,
                    offset,
                    ops_ui.move_copy,
                    tessel_core::MAX_VOXEL_OP_EDITS,
                ) {
                    Ok(edits) if !edits.is_empty() => {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                    Ok(_) => {
                        super::push_ui_error(
                            ui.ctx(),
                            "Move/Copy Region produced no edits (empty region or zero offset).",
                        );
                    }
                    Err(err) => {
                        super::push_ui_error(ui.ctx(), format!("Move/Copy Region failed: {err}"));
                    }
                }
            }
        }
    });

    ui.ctx().data_mut(|d| d.insert_temp(state_id, ops_ui));

    // 5. Voxel Flipbook / Frame-Swap Animation (`RV-02`)
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(
        RichText::new("Voxel Flipbook / Frame-Swap")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    ui.add_space(3.0);

    // Tick ephemeral preview playback only when not locked in read-only View Renderer (`D25-01`).
    let dt = ui.input(|i| i.stable_dt);
    if let Some(period_ms) = tick_voxel_flipbook_preview(scene, node_id, dt) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(period_ms));
    }

    let (fb_frame_count, fb_active, mut fb_fps, mut fb_looping, fb_playing, fb_names) = scene
        .voxel_flipbooks
        .get(&node_id)
        .map(|fb| {
            (
                fb.frames.len(),
                fb.active_frame,
                fb.fps,
                fb.looping,
                fb.playing,
                fb.frames
                    .iter()
                    .enumerate()
                    .map(|(i, f)| (i, f.name.clone()))
                    .collect::<Vec<_>>(),
            )
        })
        .unwrap_or_else(|| (1, 0, 8.0, true, false, vec![(0, "Frame 1".to_string())]));

    ui.horizontal_wrapped(|ui| {
        if ui
            .small_button("+ Empty")
            .on_hover_text("Add a blank voxel flipbook frame")
            .clicked()
        {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddVoxelFlipbookFrame {
                    node_id,
                    name: None,
                    duplicate_current: false,
                },
            );
        }
        if ui
            .small_button("+ Dup")
            .on_hover_text("Duplicate current voxel frame into a new flipbook frame")
            .clicked()
        {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddVoxelFlipbookFrame {
                    node_id,
                    name: None,
                    duplicate_current: true,
                },
            );
        }
        if ui
            .add_enabled(fb_frame_count > 1, egui::Button::new("Del Frame").small())
            .on_hover_text("Remove the active flipbook frame")
            .clicked()
        {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::RemoveVoxelFlipbookFrame {
                    node_id,
                    frame_index: fb_active,
                },
            );
        }
        if ui
            .add_enabled(
                fb_frame_count > 1,
                egui::Button::new(if fb_playing { "Stop" } else { "Play" }).small(),
            )
            .on_hover_text("Preview stop-motion voxel flipbook animation")
            .clicked()
        {
            if let Some(fb) = scene.voxel_flipbooks.get_mut(&node_id) {
                fb.playing = !fb.playing;
                fb.playback_accum_secs = 0.0;
                if fb.playing {
                    ui.ctx().request_repaint();
                }
            }
        }
    });

    if fb_frame_count > 1 {
        ui.horizontal_wrapped(|ui| {
            for (idx, fname) in &fb_names {
                if ui
                    .selectable_label(*idx == fb_active, format!("{} ({})", idx + 1, fname))
                    .clicked()
                    && *idx != fb_active
                {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetVoxelFlipbookFrame {
                            node_id,
                            frame_index: *idx,
                        },
                    );
                }
            }
        });
        let fps_resp = ui
            .horizontal(|ui| {
                let r1 = ui.add(
                    egui::DragValue::new(&mut fb_fps)
                        .speed(0.5)
                        .range(
                            tessel_core::MIN_VOXEL_FLIPBOOK_FPS
                                ..=tessel_core::MAX_VOXEL_FLIPBOOK_FPS,
                        )
                        .prefix("FPS "),
                );
                let r2 = ui.checkbox(&mut fb_looping, "Loop");
                r1.changed() || r2.changed()
            })
            .inner;
        if fps_resp {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SetVoxelFlipbookFps {
                    node_id,
                    fps: fb_fps,
                    looping: fb_looping,
                },
            );
        }
    }

    // 6. Rigid Voxel Rig Auto-Split shortcut when a CharacterRig exists (`RV-02`).
    if scene
        .character_rig
        .as_ref()
        .is_some_and(|r| !r.bones.is_empty())
    {
        ui.add_space(4.0);
        if ui
            .add_enabled(
                voxel_count > 0,
                egui::Button::new("Auto-Split by Rig (Rigid Parts)").small(),
            )
            .on_hover_text(
                "Split this VoxelVolume into per-bone rigid child VoxelVolume parts bound to the active CharacterRig",
            )
            .clicked()
        {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SplitVoxelVolumeByRig {
                    node_id,
                    regions: Vec::new(),
                    hide_source: true,
                },
            );
        }
    }
}

fn show_voxel_convert_to_lowpoly_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let Some(voxel_node_id) = scene.active_voxel_node() else {
        ui.label(
            RichText::new("Select a Voxel Volume to convert to a Low-Poly mesh.")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    };

    let mut vox_cfg = super::get_voxel_convert_settings(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Mode")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for (lbl, mode) in [
            ("Greedy", tessel_core::VoxelRemeshMode::Greedy),
            (
                "Dual Contouring",
                tessel_core::VoxelRemeshMode::DualContouring,
            ),
            ("Laplacian", tessel_core::VoxelRemeshMode::Laplacian),
        ] {
            if ui
                .selectable_label(vox_cfg.remesh.mode == mode, lbl)
                .clicked()
            {
                vox_cfg.remesh.mode = mode;
            }
        }
    });

    if vox_cfg.remesh.mode != tessel_core::VoxelRemeshMode::Greedy {
        let mut iters = vox_cfg.remesh.effective_smooth_iterations();
        if ui
            .add(
                egui::Slider::new(
                    &mut iters,
                    0..=tessel_core::MAX_VOXEL_REMESH_SMOOTH_ITERATIONS,
                )
                .text("Smooth Iters"),
            )
            .changed()
        {
            vox_cfg.remesh.smooth_iterations = Some(iters);
        }
        ui.add(
            egui::Slider::new(&mut vox_cfg.remesh.smooth_strength, 0.0..=1.0)
                .fixed_decimals(2)
                .text("Strength"),
        );
        ui.checkbox(
            &mut vox_cfg.remesh.preserve_volume,
            "Preserve Volume (Taubin)",
        );
        if vox_cfg.remesh.mode == tessel_core::VoxelRemeshMode::DualContouring {
            ui.checkbox(&mut vox_cfg.remesh.sharp_features, "Sharp Features (QEF)")
                .on_hover_text("Preserve crisp creases and edges during Dual Contouring");
            if vox_cfg.remesh.sharp_features {
                ui.add(
                    egui::Slider::new(&mut vox_cfg.remesh.qef_threshold, 1e-4..=1.0)
                        .logarithmic(true)
                        .fixed_decimals(4)
                        .text("QEF Threshold"),
                );
            }
        }
    }

    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Shading")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for (lbl, val) in [
            ("Auto", None),
            ("Smooth", Some(true)),
            ("Flat", Some(false)),
        ] {
            if ui
                .selectable_label(vox_cfg.remesh.smooth_shading == val, lbl)
                .clicked()
            {
                vox_cfg.remesh.smooth_shading = val;
            }
        }
    });

    let mut auto_smooth_enabled = vox_cfg.remesh.auto_smooth_angle_deg.is_some();
    if ui
        .checkbox(&mut auto_smooth_enabled, "Auto-Smooth Angle")
        .changed()
    {
        vox_cfg.remesh.auto_smooth_angle_deg = if auto_smooth_enabled {
            Some(45.0)
        } else {
            None
        };
    }
    if let Some(ref mut deg) = vox_cfg.remesh.auto_smooth_angle_deg {
        ui.add(egui::Slider::new(deg, 0.0..=180.0).suffix("°"));
    }

    super::set_voxel_convert_settings(ui.ctx(), vox_cfg);

    ui.add_space(6.0);
    if ui
        .button(format!(
            "{} Convert to Low-Poly Mesh",
            ToolIcon::ToMesh.glyph()
        ))
        .clicked()
    {
        if let Some(vol) = scene.voxel_volumes.get(&voxel_node_id) {
            let report = tessel_core::evaluate_voxel_remesh_guard(vol, &vox_cfg.remesh, None);
            if super::report_polyguard_warnings(ui.ctx(), &report) {
                return;
            }
        }
        super::exec_history(
            ui.ctx(),
            history,
            scene,
            Command::Transaction(vec![
                Command::ConvertVoxelToLowPoly {
                    voxel_node_id,
                    name: "LowPoly Mesh".into(),
                    remesh: vox_cfg.remesh,
                },
                Command::SetMode(AppMode::LowPoly),
            ]),
        );
    }
}

/// Advances ephemeral voxel flipbook preview playback when the scene is NOT locked in
/// read-only `View Renderer` mode (`D25-01`). Returns an optional repaint delay in milliseconds.
fn tick_voxel_flipbook_preview(scene: &mut SceneState, node_id: NodeId, dt: f32) -> Option<u64> {
    if scene.is_view_renderer_locked() {
        return None;
    }
    let mut repaint_ms: Option<u64> = None;
    let next_preview_frame = scene.voxel_flipbooks.get_mut(&node_id).and_then(|fb| {
        let next = fb.advance_playback(dt);
        if fb.playing && fb.frames.len() > 1 {
            let period_ms = (1000.0 / fb.clamped_fps()).clamp(16.0, 500.0) as u64;
            repaint_ms = Some(period_ms.min(33));
        }
        next
    });
    if let Some(next_idx) = next_preview_frame {
        if let Some(cur_vol) = scene.voxel_volumes.get(&node_id).cloned() {
            if let Some(fb) = scene.voxel_flipbooks.get_mut(&node_id) {
                if let Some(cur_f) = fb.frames.get_mut(fb.active_frame) {
                    cur_f.volume = cur_vol;
                }
                if let Some(target_f) = fb.frames.get(next_idx) {
                    let swapped = target_f.volume.clone();
                    fb.active_frame = next_idx;
                    scene.voxel_volumes.insert(node_id, swapped);
                    scene.mark_modified();
                }
            }
        }
    }
    repaint_ms
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression test: with enough swatches to force the vertical scrollbar
    /// (which steals panel width), no painted shape may extend past the panel
    /// edge — i.e. the swatch grid truly fits instead of clipping.
    #[test]
    fn palette_grid_never_overflows_panel() {
        let mut scene = SceneState::default();
        for raw in 9u8..=48 {
            if let Ok(idx) = PaletteIndex::new(raw) {
                scene.palette.set(
                    idx,
                    PaletteEntry::matte(format!("Test {raw}"), Rgba8::rgb(raw, raw, 200)),
                );
            }
        }
        let mut history = HistoryStack::new();

        let ctx = egui::Context::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 600.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw_input, |ctx| {
            egui::SidePanel::right("test_inspector")
                .exact_width(256.0)
                .resizable(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        show_palette_section(ui, &mut scene, &mut history);
                    });
                });
        });
        let right_edge = 1280.0;
        let mut max_x = 0.0f32;
        for s in &out.shapes {
            max_x = max_x.max(s.shape.visual_bounding_rect().max.x);
        }
        assert!(
            max_x <= right_edge + 0.5,
            "palette paints past the panel edge: max_x={max_x}"
        );
    }

    #[test]
    fn toggle_bone_in_mask_adds_removes_and_clears_to_none() {
        let b1 = BoneId(1);
        let b2 = BoneId(2);
        let m1 = toggle_bone_in_mask(None, b1);
        assert_eq!(m1, Some(vec![b1]));

        let m2 = toggle_bone_in_mask(m1.as_deref(), b2);
        assert_eq!(m2, Some(vec![b1, b2]));

        let m3 = toggle_bone_in_mask(m2.as_deref(), b1);
        assert_eq!(m3, Some(vec![b2]));

        let m4 = toggle_bone_in_mask(m3.as_deref(), b2);
        assert_eq!(m4, None);
    }

    #[test]
    fn rename_node_if_changed_commits_trimmed_and_ignores_blank_or_same() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "Helmet".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let node_id = scene.selected_node.unwrap();

        assert!(!rename_node_if_changed(
            &mut scene,
            &mut history,
            node_id,
            "   "
        ));
        assert!(!rename_node_if_changed(
            &mut scene,
            &mut history,
            node_id,
            "Helmet"
        ));
        assert!(rename_node_if_changed(
            &mut scene,
            &mut history,
            node_id,
            "  AltynHelmet  "
        ));
        assert_eq!(scene.nodes[&node_id].name, "AltynHelmet");

        history.undo(&mut scene).unwrap();
        assert_eq!(scene.nodes[&node_id].name, "Helmet");
    }

    #[test]
    fn inspector_renders_outliner_and_character_rig_without_panic() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "Torso".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let node_id = scene.selected_node.unwrap();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetNodeVisibility {
                    node_id,
                    visible: false,
                },
            )
            .unwrap();

        let ctx = egui::Context::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw_input, |ctx| {
            egui::SidePanel::right("test_inspector_v23")
                .exact_width(256.0)
                .resizable(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        show_character_rig_section(ui, &mut scene, &mut history);
                        let mut rename_state = OutlinerRenameState::default();
                        show_outliner_section(ui, &mut scene, &mut history, &mut rename_state);
                    });
                });
        });
        assert!(!out.shapes.is_empty());
    }

    #[test]
    fn c1_gui_parity_controls_render_and_dispatch_commands() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let default_material = scene.active_color;
        history
            .execute(
                &mut scene,
                Command::CreateTerrainMesh {
                    name: "ParityTerrain".into(),
                    params: tessel_core::TerrainParams {
                        width: 8.0,
                        depth: 8.0,
                        subdiv_x: 8,
                        subdiv_z: 8,
                        height_scale: 1.5,
                        seed: 42,
                        octaves: 3,
                        frequency: 0.35,
                        island_falloff: 0.3,
                        heights: None,
                        palette_bands: Vec::new(),
                        default_material,
                        smooth_shading: false,
                    },
                    transform: tessel_core::Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetShadingMode(tessel_core::ViewportShadingMode::NprSumie),
            )
            .unwrap();
        assert_eq!(
            scene.shading_mode,
            tessel_core::ViewportShadingMode::NprSumie
        );

        let ctx = egui::Context::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw_input, |ctx| {
            egui::SidePanel::right("test_inspector_c1")
                .exact_width(256.0)
                .resizable(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        let mut show_gizmo = true;
                        let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
                        let mut free_view = false;
                        let mut render_preview = false;
                        let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
                        show_transform_section(
                            ui,
                            &mut scene,
                            &mut history,
                            &mut show_gizmo,
                            &mut gizmo_mode,
                            &mut free_view,
                            &mut render_preview,
                            &mut tool,
                        );
                    });
                });
        });
        assert!(!out.shapes.is_empty());
    }

    fn find_text_center_in_shape(shape: &egui::epaint::Shape, target: &str) -> Option<egui::Pos2> {
        match shape {
            egui::epaint::Shape::Text(t) if t.galley.job.text == target => {
                Some(t.pos + t.galley.size() * 0.5)
            }
            egui::epaint::Shape::Vec(v) => {
                v.iter().find_map(|s| find_text_center_in_shape(s, target))
            }
            _ => None,
        }
    }

    fn find_label_center(
        shapes: &[egui::epaint::ClippedShape],
        target: &str,
    ) -> Option<egui::Pos2> {
        shapes
            .iter()
            .find_map(|cs| find_text_center_in_shape(&cs.shape, target))
    }

    fn click_at(ctx: &egui::Context, pos: egui::Pos2, mut draw: impl FnMut(&egui::Context)) {
        let screen_h = (pos.y + 400.0).max(1600.0);
        let press = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, screen_h),
            )),
            events: vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let _ = ctx.run(press, &mut draw);
        let release = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, screen_h),
            )),
            events: vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = ctx.run(release, &mut draw);
    }

    #[test]
    fn c1_click_simulation_bake_smart_mat_validate_and_floor() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "ClickCube".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let node_id = scene.selected_node.unwrap();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();

        let ctx = egui::Context::default();
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let draw_inspector =
            |ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack| {
                egui::SidePanel::right("test_click_c1")
                    .exact_width(256.0)
                    .resizable(false)
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            let mut show_gizmo = true;
                            let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
                            let mut free_view = false;
                            let mut render_preview = false;
                            let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
                            show_transform_section(
                                ui,
                                scene,
                                history,
                                &mut show_gizmo,
                                &mut gizmo_mode,
                                &mut free_view,
                                &mut render_preview,
                                &mut tool,
                            );
                            if scene.active_mode != AppMode::Pixel {
                                show_inspector_group(
                                    ui,
                                    "inspector_group_lighting_atmosphere",
                                    "Lighting & Atmosphere",
                                    false,
                                    |ui| {
                                        show_lighting_and_atmosphere_section(ui, scene, history);
                                    },
                                );
                            }
                        });
                    });
            };

        let wait_async_bake =
            |ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack| {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while crate::ui::inspector_mesh_bake::is_async_bake_busy(ctx) {
                    crate::ui::inspector_mesh_bake::poll_async_bake_job(ctx, scene, history);
                    if !crate::ui::inspector_mesh_bake::is_async_bake_busy(ctx) {
                        break;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "async bake job timed out"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                crate::ui::inspector_mesh_bake::poll_async_bake_job(ctx, scene, history);
            };

        let out = ctx.run(base_input.clone(), |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        let bake_pos = find_label_center(&out.shapes, "Bake AO").unwrap();
        click_at(&ctx, bake_pos, |c| {
            draw_inspector(c, &mut scene, &mut history)
        });
        wait_async_bake(&ctx, &mut scene, &mut history);
        assert!(scene.lowpoly_meshes[&node_id].ao_map.is_some());

        // Re-render frame so Smart Mat button is enabled again after Bake AO finishes.
        let out_after_ao = ctx.run(base_input.clone(), |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        let smart_pos = find_label_center(&out_after_ao.shapes, "Smart Mat").unwrap();
        click_at(&ctx, smart_pos, |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        wait_async_bake(&ctx, &mut scene, &mut history);
        assert!(scene.lowpoly_meshes[&node_id].texture.is_some());
        assert!(scene.lowpoly_meshes[&node_id].ao_map.is_some());

        let val_pos = find_label_center(&out.shapes, "Validate").unwrap();
        click_at(&ctx, val_pos, |c| {
            draw_inspector(c, &mut scene, &mut history)
        });
        let msg = ctx.data(|d| {
            d.get_temp::<String>(egui::Id::new(("topo_report", scene.scene_uid(), node_id)))
        });
        assert!(msg.unwrap().contains("Topology OK"));

        // Character Floor clamp click simulation
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();
        let root_id = scene.character_rig.as_ref().unwrap().bones[0].id;
        history
            .execute(
                &mut scene,
                Command::SetBoneTranslation {
                    bone_id: root_id,
                    translation: glam::Vec3::new(0.0, 2.0, 0.0),
                },
            )
            .unwrap();
        let draw_rig = |ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack| {
            egui::SidePanel::right("test_click_floor")
                .exact_width(256.0)
                .resizable(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        show_character_rig_section(ui, scene, history);
                    });
                });
        };
        let rig_out = ctx.run(base_input, |c| draw_rig(c, &mut scene, &mut history));
        let floor_pos = find_label_center(&rig_out.shapes, "Floor").unwrap();
        click_at(&ctx, floor_pos, |c| draw_rig(c, &mut scene, &mut history));
        let root_y = scene.character_rig.as_ref().unwrap().bones[0]
            .pose_local
            .translation
            .y;
        assert!(root_y < 1.0, "Floor click must lower root y, got {root_y}");
    }

    #[test]
    fn direct_ai_ui_state_poll_response_executes_tools_and_surfaces_errors() {
        let dir = std::env::temp_dir().join("tessel_c2_direct_ai_ui_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let mut ai_state = DirectAiUiState::default();

        let (tx, rx) = mpsc::channel();
        ai_state.pending = Some(rx);
        tx.send(Ok(DirectAiResponse {
            reply: "Built a centered cube.".into(),
            tool_calls: vec![tessel_ai::direct::PlannedToolCall {
                name: "mesh_create_primitive".into(),
                arguments: serde_json::json!({
                    "name": "AiCube",
                    "kind": "cube",
                    "size": 1.0,
                    "anchor": "center"
                }),
            }],
        }))
        .unwrap();

        ai_state.poll_response(&mut scene, &mut history, &dir);
        assert!(ai_state.pending.is_none());
        assert_eq!(scene.lowpoly_meshes.len(), 1);
        let ok_msg = ai_state
            .last_result
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .as_str();
        assert!(ok_msg.contains("[OK] mesh_create_primitive"));
        assert!(ok_msg.contains("Built a centered cube."));

        // Error path surfaces directly to last_result without panicking or losing scene state.
        let (tx2, rx2) = mpsc::channel();
        ai_state.pending = Some(rx2);
        tx2.send(Err("provider status 401: <redacted>".into()))
            .unwrap();
        ai_state.poll_response(&mut scene, &mut history, &dir);
        assert!(matches!(
            &ai_state.last_result,
            Some(Err(msg)) if msg.contains("401")
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_provider_selection_uses_saved_settings_profile() {
        let target_provider = AiProviderKind::ALL
            .into_iter()
            .find(|p| *p != AiProviderKind::Ollama)
            .unwrap();
        let mut settings = crate::settings::AppSettings::default();
        settings.set_profile(
            target_provider,
            crate::settings::ProviderProfile {
                model: "custom-model-v2".into(),
                base_url: "http://127.0.0.1:9999/v1".into(),
            },
        );
        let mut ai_state = DirectAiUiState::default();
        apply_provider_selection(&mut ai_state, &settings, target_provider);
        assert_eq!(ai_state.config.provider, target_provider);
        assert_eq!(ai_state.config.model, "custom-model-v2");
        assert_eq!(ai_state.config.base_url, "http://127.0.0.1:9999/v1");
    }

    #[test]
    fn outliner_add_button_creates_unique_mode_appropriate_nodes() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        // Voxel mode: adds unique VoxelVolume nodes.
        scene.active_mode = AppMode::Voxel;
        let cmd1 = create_outliner_node_command(&scene);
        history.execute(&mut scene, cmd1).unwrap();
        let cmd2 = create_outliner_node_command(&scene);
        history.execute(&mut scene, cmd2).unwrap();
        assert_eq!(scene.voxel_volumes.len(), 2);
        let names: Vec<&str> = scene.nodes.values().map(|n| n.name.as_str()).collect();
        assert!(names.contains(&"Voxel Volume"));
        assert!(names.contains(&"Voxel Volume 2"));

        // Character mode (`CH-07`): applies Humanoid rig when none exists, then adds child bones (never raw Mesh/Voxel).
        scene.active_mode = AppMode::Character;
        assert!(scene.character_rig.is_none());
        let cmd_ch_rig = create_outliner_node_command(&scene);
        assert!(matches!(cmd_ch_rig, Command::ApplyHumanoidRig));
        history.execute(&mut scene, cmd_ch_rig).unwrap();
        assert_eq!(scene.voxel_volumes.len(), 2);
        let bone_count_before = scene.character_rig.as_ref().unwrap().bones.len();

        let cmd_ch_bone = create_outliner_node_command(&scene);
        assert!(matches!(cmd_ch_bone, Command::AddBone { .. }));
        history.execute(&mut scene, cmd_ch_bone).unwrap();
        assert_eq!(
            scene.character_rig.as_ref().unwrap().bones.len(),
            bone_count_before + 1
        );

        // Pixel mode: adds PixelCanvas.
        scene.active_mode = AppMode::Pixel;
        let cmd_px = create_outliner_node_command(&scene);
        history.execute(&mut scene, cmd_px).unwrap();
        assert_eq!(scene.pixel_canvases.len(), 1);

        // LowPoly mode: adds LowPolyMesh.
        scene.active_mode = AppMode::LowPoly;
        let cmd_lp = create_outliner_node_command(&scene);
        history.execute(&mut scene, cmd_lp).unwrap();
        assert_eq!(scene.lowpoly_meshes.len(), 1);
    }

    #[test]
    fn outliner_tree_orders_hierarchy_and_falls_back_for_orphans() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "RootGroup".into(),
                    transform: tessel_core::Transform::default(),
                    parent: None,
                },
            )
            .unwrap();
        let root_group_id = scene.selected_node.unwrap();

        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "SubGroup".into(),
                    transform: tessel_core::Transform::default(),
                    parent: Some(root_group_id),
                },
            )
            .unwrap();
        let sub_group_id = scene.selected_node.unwrap();

        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "LeafCube".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let leaf_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: leaf_id,
                    parent: Some(sub_group_id),
                },
            )
            .unwrap();

        // Inject an orphan node pointing to a non-existent parent ID.
        let orphan_id = scene.allocate_node_id();
        scene.nodes.insert(
            orphan_id,
            tessel_core::SceneNode {
                id: orphan_id,
                name: "Orphan".into(),
                kind: tessel_core::NodeKind::Group,
                visible: true,
                parent: Some(NodeId(999_999)),
                transform: tessel_core::Transform::default(),
            },
        );

        let rows = build_outliner_tree_rows(&scene, &BTreeSet::new());
        let summary: Vec<(&str, usize, bool)> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.depth, r.has_children))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("RootGroup", 0, true),
                ("SubGroup", 1, true),
                ("LeafCube", 2, false),
                ("Orphan", 0, false),
            ]
        );
    }

    #[test]
    fn outliner_tree_collapse_hides_descendants_but_keeps_siblings() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "GroupA".into(),
                    transform: tessel_core::Transform::default(),
                    parent: None,
                },
            )
            .unwrap();
        let group_a = scene.selected_node.unwrap();

        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "ChildA1".into(),
                    transform: tessel_core::Transform::default(),
                    parent: Some(group_a),
                },
            )
            .unwrap();
        let child_a1 = scene.selected_node.unwrap();

        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "GrandChildA1".into(),
                    transform: tessel_core::Transform::default(),
                    parent: Some(child_a1),
                },
            )
            .unwrap();

        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "SiblingB".into(),
                    transform: tessel_core::Transform::default(),
                    parent: None,
                },
            )
            .unwrap();

        let mut collapsed = BTreeSet::new();
        collapsed.insert(group_a);
        let rows = build_outliner_tree_rows(&scene, &collapsed);
        let names: Vec<(&str, usize, bool, bool)> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.depth, r.has_children, r.collapsed))
            .collect();
        assert_eq!(
            names,
            vec![("GroupA", 0, true, true), ("SiblingB", 0, false, false),]
        );
    }

    #[test]
    fn outliner_tree_handles_cycles_with_16_hop_guard_without_dropping_nodes() {
        let mut scene = SceneState::new();
        let id1 = scene.allocate_node_id();
        let id2 = scene.allocate_node_id();
        let id3 = scene.allocate_node_id();
        scene.nodes.insert(
            id1,
            tessel_core::SceneNode {
                id: id1,
                name: "CycleA".into(),
                kind: tessel_core::NodeKind::Group,
                visible: true,
                parent: Some(id2),
                transform: tessel_core::Transform::default(),
            },
        );
        scene.nodes.insert(
            id2,
            tessel_core::SceneNode {
                id: id2,
                name: "CycleB".into(),
                kind: tessel_core::NodeKind::Group,
                visible: true,
                parent: Some(id1),
                transform: tessel_core::Transform::default(),
            },
        );
        scene.nodes.insert(
            id3,
            tessel_core::SceneNode {
                id: id3,
                name: "CycleChild".into(),
                kind: tessel_core::NodeKind::Group,
                visible: true,
                parent: Some(id2),
                transform: tessel_core::Transform::default(),
            },
        );

        let rows = build_outliner_tree_rows(&scene, &BTreeSet::new());
        assert_eq!(rows.len(), 3);
        let ids: BTreeSet<NodeId> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids.len(), 3);
        assert!(ids.contains(&id1));
        assert!(ids.contains(&id2));
        assert!(ids.contains(&id3));
        assert_eq!(rows[0].depth, 0);

        // Also verify a chain deeper than MAX_OUTLINER_DEPTH terminates and renders every node once.
        let mut deep_scene = SceneState::new();
        let mut prev: Option<NodeId> = None;
        for idx in 0..=(MAX_OUTLINER_DEPTH + 4) {
            let nid = deep_scene.allocate_node_id();
            deep_scene.nodes.insert(
                nid,
                tessel_core::SceneNode {
                    id: nid,
                    name: format!("Deep{idx}"),
                    kind: tessel_core::NodeKind::Group,
                    visible: true,
                    parent: prev,
                    transform: tessel_core::Transform::default(),
                },
            );
            prev = Some(nid);
        }
        let deep_rows = build_outliner_tree_rows(&deep_scene, &BTreeSet::new());
        assert_eq!(deep_rows.len(), MAX_OUTLINER_DEPTH + 5);
        assert!(deep_rows.iter().all(|r| r.depth <= MAX_OUTLINER_DEPTH));
        let unique: BTreeSet<NodeId> = deep_rows.iter().map(|r| r.id).collect();
        assert_eq!(unique.len(), deep_rows.len());
    }

    #[test]
    fn valid_parent_candidates_excludes_self_and_all_descendants() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        for name in ["Root", "Child", "GrandChild", "Other"] {
            history
                .execute(
                    &mut scene,
                    Command::CreateGroupNode {
                        name: name.into(),
                        transform: tessel_core::Transform::default(),
                        parent: None,
                    },
                )
                .unwrap();
        }
        let ids: BTreeMap<String, NodeId> = scene
            .nodes
            .values()
            .map(|n| (n.name.clone(), n.id))
            .collect();
        let root_id = ids["Root"];
        let child_id = ids["Child"];
        let grandchild_id = ids["GrandChild"];
        let other_id = ids["Other"];

        history
            .execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: child_id,
                    parent: Some(root_id),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: grandchild_id,
                    parent: Some(child_id),
                },
            )
            .unwrap();

        let root_candidates: Vec<NodeId> = valid_parent_candidates(&scene, root_id)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(root_candidates, vec![other_id]);

        let child_candidates: Vec<NodeId> = valid_parent_candidates(&scene, child_id)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(child_candidates, vec![root_id, other_id]);
    }

    #[test]
    fn outliner_create_group_and_reparent_commands_work_with_undo() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        // No selection -> creates root Group.
        let cmd1 = create_outliner_group_command(&scene);
        history.execute(&mut scene, cmd1).unwrap();
        let group1 = scene.selected_node.unwrap();
        assert_eq!(scene.nodes[&group1].kind, tessel_core::NodeKind::Group);
        assert_eq!(scene.nodes[&group1].parent, None);
        assert_eq!(scene.nodes[&group1].name, "Group");

        // Group selected -> nests new Group inside selected Group.
        let cmd2 = create_outliner_group_command(&scene);
        history.execute(&mut scene, cmd2).unwrap();
        let group2 = scene.selected_node.unwrap();
        assert_eq!(scene.nodes[&group2].parent, Some(group1));
        assert_eq!(scene.nodes[&group2].name, "Group 2");

        // Non-group selected -> creates root Group.
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "Prop".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let prop_id = scene.selected_node.unwrap();
        let cmd3 = create_outliner_group_command(&scene);
        history.execute(&mut scene, cmd3).unwrap();
        let group3 = scene.selected_node.unwrap();
        assert_eq!(scene.nodes[&group3].parent, None);

        // Reparent Prop inside Group 2 and undo back to root.
        history
            .execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: prop_id,
                    parent: Some(group2),
                },
            )
            .unwrap();
        assert_eq!(scene.nodes[&prop_id].parent, Some(group2));
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.nodes[&prop_id].parent, None);
    }

    #[test]
    fn outliner_click_group_button_and_parent_selector_render_cleanly() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let mut rename_state = OutlinerRenameState::default();

        let ctx = egui::Context::default();
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let draw_outliner = |ctx: &egui::Context,
                             scene: &mut SceneState,
                             history: &mut HistoryStack,
                             rename_state: &mut OutlinerRenameState| {
            egui::SidePanel::right("test_outliner_g2")
                .exact_width(256.0)
                .resizable(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        show_outliner_section(ui, scene, history, rename_state);
                        let mut show_gizmo = false;
                        let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
                        let mut free_view = false;
                        let mut render_preview = false;
                        let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
                        show_transform_section(
                            ui,
                            scene,
                            history,
                            &mut show_gizmo,
                            &mut gizmo_mode,
                            &mut free_view,
                            &mut render_preview,
                            &mut tool,
                        );
                    });
                });
        };

        let out = ctx.run(base_input, |c| {
            draw_outliner(c, &mut scene, &mut history, &mut rename_state);
        });
        let add_group_pos = find_label_center(&out.shapes, "+ Group").unwrap();
        click_at(&ctx, add_group_pos, |c| {
            draw_outliner(c, &mut scene, &mut history, &mut rename_state);
        });
        assert_eq!(scene.nodes.len(), 1);
        let group_id = scene.selected_node.unwrap();
        assert_eq!(scene.nodes[&group_id].kind, tessel_core::NodeKind::Group);

        // Deleted node IDs are pruned from collapsed_nodes automatically.
        rename_state.collapsed_nodes.insert(NodeId(987_654));
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 720.0),
                )),
                ..Default::default()
            },
            |c| {
                draw_outliner(c, &mut scene, &mut history, &mut rename_state);
            },
        );
        assert!(rename_state.collapsed_nodes.is_empty());
    }

    #[test]
    fn next_bone_name_generates_unique_names() {
        let mut rig = tessel_core::CharacterRig::default();
        assert_eq!(next_bone_name(&rig, "Root"), "Root");
        assert_eq!(next_bone_name(&rig, "Bone"), "Bone");

        let add = |rig: &mut tessel_core::CharacterRig, id: u32, name: &str| {
            rig.bones.push(tessel_core::Bone::new(
                BoneId(id),
                name.to_string(),
                None,
                tessel_core::Transform::default(),
            ));
        };
        add(&mut rig, 0, "Root");
        assert_eq!(next_bone_name(&rig, "Root"), "Root 2");
        add(&mut rig, 1, "Root 2");
        assert_eq!(next_bone_name(&rig, "Root"), "Root 3");
        add(&mut rig, 2, "Bone");
        assert_eq!(next_bone_name(&rig, "Bone"), "Bone 2");
    }

    #[test]
    fn valid_bone_parent_candidates_excludes_self_descendants_and_cycles() {
        let mut rig = tessel_core::CharacterRig::default();
        rig.bones.push(tessel_core::Bone::new(
            BoneId(0),
            "Root",
            None,
            tessel_core::Transform::default(),
        ));
        rig.bones.push(tessel_core::Bone::new(
            BoneId(1),
            "Spine",
            Some(BoneId(0)),
            tessel_core::Transform::default(),
        ));
        rig.bones.push(tessel_core::Bone::new(
            BoneId(2),
            "Head",
            Some(BoneId(1)),
            tessel_core::Transform::default(),
        ));
        rig.bones.push(tessel_core::Bone::new(
            BoneId(3),
            "Arm",
            None,
            tessel_core::Transform::default(),
        ));

        let root_cands: Vec<BoneId> = valid_bone_parent_candidates(&rig, BoneId(0))
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(root_cands, vec![BoneId(3)]);

        let spine_cands: Vec<BoneId> = valid_bone_parent_candidates(&rig, BoneId(1))
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(spine_cands, vec![BoneId(0), BoneId(3)]);

        // Cyclic parent links must terminate cleanly without hanging.
        let mut cyclic = tessel_core::CharacterRig::default();
        cyclic.bones.push(tessel_core::Bone::new(
            BoneId(10),
            "CycleA",
            Some(BoneId(11)),
            tessel_core::Transform::default(),
        ));
        cyclic.bones.push(tessel_core::Bone::new(
            BoneId(11),
            "CycleB",
            Some(BoneId(10)),
            tessel_core::Transform::default(),
        ));
        cyclic.bones.push(tessel_core::Bone::new(
            BoneId(12),
            "Free",
            None,
            tessel_core::Transform::default(),
        ));
        let cyclic_cands: Vec<BoneId> = valid_bone_parent_candidates(&cyclic, BoneId(12))
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert!(cyclic_cands.is_empty());
    }

    #[test]
    fn custom_rig_builder_full_command_and_undo_flow() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        // 1. New Empty Rig
        history
            .execute(
                &mut scene,
                Command::SetCharacterRig {
                    rig: Some(tessel_core::CharacterRig::default()),
                },
            )
            .unwrap();
        assert!(scene.character_rig.as_ref().unwrap().bones.is_empty());

        // 2. + Root Bone
        let root_name = next_bone_name(scene.character_rig.as_ref().unwrap(), "Root");
        history
            .execute(
                &mut scene,
                Command::AddBone {
                    name: root_name,
                    parent: None,
                    position: glam::Vec3::new(0.0, 0.8, 0.0),
                },
            )
            .unwrap();
        let root_id = scene.character_rig.as_ref().unwrap().bones[0].id;

        // 3. + Child Bone
        let child_name = next_bone_name(scene.character_rig.as_ref().unwrap(), "Bone");
        history
            .execute(
                &mut scene,
                Command::AddBone {
                    name: child_name,
                    parent: Some(root_id),
                    position: glam::Vec3::new(0.0, 0.25, 0.0),
                },
            )
            .unwrap();
        let child_id = scene.character_rig.as_ref().unwrap().bones[1].id;
        assert_eq!(
            scene
                .character_rig
                .as_ref()
                .unwrap()
                .bone(child_id)
                .unwrap()
                .parent,
            Some(root_id)
        );

        // 4. RenameBone (empty/unchanged are no-ops)
        assert!(!rename_bone_if_changed(&mut scene, &mut history, child_id, "   ").unwrap());
        assert!(!rename_bone_if_changed(&mut scene, &mut history, child_id, "Bone").unwrap());
        assert!(rename_bone_if_changed(&mut scene, &mut history, child_id, "Pelvis").unwrap());
        assert_eq!(
            scene
                .character_rig
                .as_ref()
                .unwrap()
                .bone(child_id)
                .unwrap()
                .name,
            "Pelvis"
        );

        // 5. ReparentBone (to None / root, then undo back to root_id)
        history
            .execute(
                &mut scene,
                Command::ReparentBone {
                    bone_id: child_id,
                    parent: None,
                },
            )
            .unwrap();
        assert_eq!(
            scene
                .character_rig
                .as_ref()
                .unwrap()
                .bone(child_id)
                .unwrap()
                .parent,
            None
        );
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene
                .character_rig
                .as_ref()
                .unwrap()
                .bone(child_id)
                .unwrap()
                .parent,
            Some(root_id)
        );

        // 6. SetBoneRestPosition
        let target_pos = glam::Vec3::new(1.0, 2.0, -0.5);
        history
            .execute(
                &mut scene,
                Command::SetBoneRestPosition {
                    bone_id: child_id,
                    position: target_pos,
                },
            )
            .unwrap();
        assert_eq!(
            scene
                .character_rig
                .as_ref()
                .unwrap()
                .bone(child_id)
                .unwrap()
                .rest_local
                .translation,
            target_pos
        );

        // 7. RemoveBone removes root + child subtree, and Undo restores both.
        history
            .execute(&mut scene, Command::RemoveBone { bone_id: root_id })
            .unwrap();
        assert!(scene.character_rig.as_ref().unwrap().bones.is_empty());
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.character_rig.as_ref().unwrap().bones.len(), 2);
    }

    #[test]
    fn show_character_rig_section_renders_none_empty_and_biped_cleanly() {
        let mut scene = SceneState::new();
        scene.active_mode = AppMode::Character;
        let mut history = HistoryStack::new();

        let ctx = egui::Context::default();
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let draw_rig = |ctx: &egui::Context,
                        scene: &mut SceneState,
                        history: &mut HistoryStack,
                        last_req: &mut super::super::RigIoRequests| {
            egui::SidePanel::right("test_rig_builder_g4")
                .exact_width(256.0)
                .resizable(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        *last_req = show_character_rig_section(ui, scene, history);
                    });
                });
        };

        // 1. None rig: renders Apply Biped, New Empty Rig, Import Rig.
        let mut req = super::super::RigIoRequests::default();
        let out_none = ctx.run(base_input.clone(), |c| {
            draw_rig(c, &mut scene, &mut history, &mut req);
        });
        assert!(find_label_center(&out_none.shapes, "Apply Biped").is_some());
        let new_empty_pos = find_label_center(&out_none.shapes, "New Empty Rig").unwrap();
        let import_pos = find_label_center(&out_none.shapes, "Import Rig").unwrap();

        // Click Import Rig -> requests.import_rig == true
        click_at(&ctx, import_pos, |c| {
            draw_rig(c, &mut scene, &mut history, &mut req);
        });
        assert!(req.import_rig);

        // Click New Empty Rig -> creates empty CharacterRig
        click_at(&ctx, new_empty_pos, |c| {
            draw_rig(c, &mut scene, &mut history, &mut req);
        });
        assert!(scene
            .character_rig
            .as_ref()
            .is_some_and(|r| r.bones.is_empty()));

        // 2. Empty rig: Bone Builder is visible; + Root Bone & + Child Bone work; Export Rig works.
        let out_empty = ctx.run(base_input.clone(), |c| {
            draw_rig(c, &mut scene, &mut history, &mut req);
        });
        assert!(find_label_center(&out_empty.shapes, "Bone Builder").is_some());
        let add_root_pos = find_label_center(&out_empty.shapes, "+ Root Bone").unwrap();
        let export_pos = find_label_center(&out_empty.shapes, "Export Rig").unwrap();

        click_at(&ctx, export_pos, |c| {
            draw_rig(c, &mut scene, &mut history, &mut req);
        });
        assert!(req.export_rig);

        click_at(&ctx, add_root_pos, |c| {
            draw_rig(c, &mut scene, &mut history, &mut req);
        });
        assert_eq!(scene.character_rig.as_ref().unwrap().bones.len(), 1);
        assert!(scene.selected_bone.is_some());

        let out_one = ctx.run(base_input.clone(), |c| {
            draw_rig(c, &mut scene, &mut history, &mut req);
        });
        let add_child_pos = find_label_center(&out_one.shapes, "+ Child Bone").unwrap();
        click_at(&ctx, add_child_pos, |c| {
            draw_rig(c, &mut scene, &mut history, &mut req);
        });
        assert_eq!(scene.character_rig.as_ref().unwrap().bones.len(), 2);

        let out_two = ctx.run(base_input.clone(), |c| {
            draw_rig(c, &mut scene, &mut history, &mut req);
        });
        let del_pos = find_label_center(&out_two.shapes, "Delete").unwrap();
        click_at(&ctx, del_pos, |c| {
            draw_rig(c, &mut scene, &mut history, &mut req);
        });
        assert_eq!(scene.character_rig.as_ref().unwrap().bones.len(), 1);

        // 3. Populated Biped rig renders cleanly without panic.
        history.execute(&mut scene, Command::ApplyBipedRig).unwrap();
        let out_biped = ctx.run(base_input, |c| {
            draw_rig(c, &mut scene, &mut history, &mut req);
        });
        assert!(!out_biped.shapes.is_empty());
    }

    #[test]
    fn h4b_palette_material_inspector_expands_and_updates_entry_with_undo() {
        let mut scene = SceneState::new();
        scene.active_mode = AppMode::Voxel;
        let mut history = HistoryStack::new();
        let active_idx = scene.active_color;
        let original_entry = scene.palette.get(active_idx).cloned().unwrap();

        let ctx = egui::Context::default();
        ctx.style_mut(|s| s.animation_time = 0.0);
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 1200.0),
            )),
            ..Default::default()
        };
        let draw_palette =
            |ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack| {
                egui::SidePanel::right("test_h4b_palette")
                    .exact_width(256.0)
                    .resizable(false)
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            show_palette_section(ui, scene, history);
                        });
                    });
            };

        let out_closed = ctx.run(base_input.clone(), |c| {
            draw_palette(c, &mut scene, &mut history);
        });
        let header_pos = find_label_center(&out_closed.shapes, "Palette Material").unwrap();
        click_at(&ctx, header_pos, |c| {
            draw_palette(c, &mut scene, &mut history)
        });

        let out_open = ctx.run(base_input, |c| {
            draw_palette(c, &mut scene, &mut history);
        });
        for slider_label in ["Roughness", "Metallic", "Emissive", "Transmission", "IOR"] {
            assert!(
                find_label_center(&out_open.shapes, slider_label).is_some(),
                "expected palette material slider `{slider_label}` when expanded"
            );
        }

        let mut updated = original_entry.clone();
        updated.roughness = 0.2;
        updated.metallic = 0.75;
        updated.emissive = 4.5;
        updated.transmission = 0.8;
        updated.ior = 1.75;
        history
            .execute(
                &mut scene,
                Command::SetPaletteEntry {
                    index: active_idx,
                    entry: updated.clone(),
                },
            )
            .unwrap();
        assert_eq!(scene.palette.get(active_idx), Some(&updated));

        history.undo(&mut scene).unwrap();
        assert_eq!(scene.palette.get(active_idx), Some(&original_entry));
    }

    #[test]
    fn h4b_post_process_and_lowpoly_material_inspector_modes_and_undo() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "H4bCube".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let node_id = scene.selected_node.unwrap();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();

        let ctx = egui::Context::default();
        ctx.style_mut(|s| s.animation_time = 0.0);
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 2400.0),
            )),
            ..Default::default()
        };
        let draw_inspector =
            |ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack| {
                egui::SidePanel::right("test_h4b_inspector")
                    .exact_width(256.0)
                    .resizable(false)
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            let mut show_gizmo = false;
                            let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
                            let mut free_view = false;
                            let mut render_preview = false;
                            let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
                            show_transform_section(
                                ui,
                                scene,
                                history,
                                &mut show_gizmo,
                                &mut gizmo_mode,
                                &mut free_view,
                                &mut render_preview,
                                &mut tool,
                            );
                            if scene.active_mode != AppMode::Pixel {
                                show_inspector_group(
                                    ui,
                                    "inspector_group_lighting_atmosphere",
                                    "Lighting & Atmosphere",
                                    false,
                                    |ui| {
                                        show_lighting_and_atmosphere_section(ui, scene, history);
                                    },
                                );
                            }
                        });
                    });
            };

        // 1. LowPoly renders new PBR Material sliders and Post-Processing header.
        let out_lp = ctx.run(base_input.clone(), |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        for label in ["Emissive Intensity", "Transmission", "IOR"] {
            assert!(
                find_label_center(&out_lp.shapes, label).is_some(),
                "expected LowPoly PBR slider `{label}`"
            );
        }
        let pp_header_pos = find_label_center(&out_lp.shapes, "Lighting & Atmosphere").unwrap();

        // Verify Command::SetMeshMaterial updates & undo for the new H1/H4b fields.
        let orig_mat = scene.lowpoly_meshes[&node_id].material;
        let mut custom_mat = orig_mat;
        custom_mat.emissive_intensity = 6.5;
        custom_mat.transmission = 0.9;
        custom_mat.ior = 1.65;
        history
            .execute(
                &mut scene,
                Command::SetMeshMaterial {
                    node_id,
                    material: custom_mat,
                },
            )
            .unwrap();
        assert_eq!(scene.lowpoly_meshes[&node_id].material, custom_mat);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.lowpoly_meshes[&node_id].material, orig_mat);

        // 2. Expand "Post-Processing & Atmosphere" and toggle Bloom, Fog, ACES, Reset.
        click_at(&ctx, pp_header_pos, |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        let out_open = ctx.run(base_input.clone(), |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        let bloom_pos = find_label_center(&out_open.shapes, "Bloom").unwrap();
        assert!(find_label_center(&out_open.shapes, "Exposure").is_some());
        assert!(find_label_center(&out_open.shapes, "ACES Tone Mapping").is_some());
        assert!(find_label_center(&out_open.shapes, "Atmospheric Fog").is_some());
        assert!(find_label_center(&out_open.shapes, "Reset").is_some());

        click_at(&ctx, bloom_pos, |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        assert!(scene.post_process.bloom_enabled);

        let out_bloom = ctx.run(base_input.clone(), |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        assert!(find_label_center(&out_bloom.shapes, "Threshold").is_some());
        assert!(find_label_center(&out_bloom.shapes, "Intensity").is_some());

        let fog_pos = find_label_center(&out_bloom.shapes, "Atmospheric Fog").unwrap();
        click_at(&ctx, fog_pos, |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        assert!(scene.post_process.fog_enabled);

        let out_fog = ctx.run(base_input.clone(), |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        for fog_label in ["Fog Color", "Density", "Start", "Height Falloff"] {
            assert!(
                find_label_center(&out_fog.shapes, fog_label).is_some(),
                "expected fog control `{fog_label}`"
            );
        }

        let aces_pos = find_label_center(&out_fog.shapes, "ACES Tone Mapping").unwrap();
        click_at(&ctx, aces_pos, |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        assert!(!scene.post_process.aces_enabled);

        let out_aces = ctx.run(base_input.clone(), |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        let ssao_pos = find_label_center(&out_aces.shapes, "Screen-Space AO (SSAO)").unwrap();
        click_at(&ctx, ssao_pos, |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        assert!(scene.post_process.ssao_enabled);

        let out_ssao = ctx.run(base_input.clone(), |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        assert!(find_label_center(&out_ssao.shapes, "Radius (m)").is_some());
        assert!(find_label_center(&out_ssao.shapes, "Bias").is_some());
        assert!(find_label_center(&out_ssao.shapes, "Contrast").is_some());
        assert!(find_label_center(&out_ssao.shapes, "Saturation").is_some());
        assert!(find_label_center(&out_ssao.shapes, "Vignette").is_some());

        let dof_pos = find_label_center(&out_ssao.shapes, "Depth of Field (DoF)").unwrap();
        click_at(&ctx, dof_pos, |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        assert!(scene.post_process.dof_enabled);
        let out_dof = ctx.run(base_input.clone(), |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        assert!(find_label_center(&out_dof.shapes, "Focus Dist (m)").is_some());
        assert!(find_label_center(&out_dof.shapes, "Aperture").is_some());

        let reset_pos = find_label_center(&out_dof.shapes, "Reset").unwrap();
        click_at(&ctx, reset_pos, |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        assert_eq!(scene.post_process, PostProcessSettings::default());

        // Undo Reset restores previous post-processing state.
        history.undo(&mut scene).unwrap();
        assert!(scene.post_process.dof_enabled);
        assert!(scene.post_process.ssao_enabled);
        assert!(scene.post_process.bloom_enabled);
        assert!(scene.post_process.fog_enabled);
        assert!(!scene.post_process.aces_enabled);

        // 3. Voxel + NprSumie renders Post-Processing section with NPR bypass hint.
        history
            .execute(&mut scene, Command::SetMode(AppMode::Voxel))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetShadingMode(ViewportShadingMode::NprSumie),
            )
            .unwrap();
        let out_voxel = ctx.run(base_input.clone(), |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        assert!(find_label_center(&out_voxel.shapes, "Post-Processing & Atmosphere").is_some());
        assert!(find_label_center(
            &out_voxel.shapes,
            "SSAO, Bloom, Exposure & ACES are bypassed in NPR / analysis modes; Fog applies to PBR & Sumi-e."
        )
        .is_some());

        // 4. Pixel mode hides "Lighting & Atmosphere".
        history
            .execute(&mut scene, Command::SetMode(AppMode::Pixel))
            .unwrap();
        let out_pixel = ctx.run(base_input, |c| {
            draw_inspector(c, &mut scene, &mut history);
        });
        assert!(find_label_center(&out_pixel.shapes, "Lighting & Atmosphere").is_none());
    }

    #[test]
    fn right_sidebar_groups_are_collapsible_and_expose_camera_and_fog_controls() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "Box".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 2.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();

        let mut ai_state = DirectAiUiState::default();
        let settings = crate::settings::AppSettings::default();
        let export_dir = std::path::PathBuf::from("/tmp");
        let mut camera_3d = tessel_render::OrbitCamera::new();
        let mut camera_3d_target = None;
        let mut showcase_camera = tessel_render::OrbitCamera::default_showcase();
        let mut showcase_camera_target = None;
        let mut show_gizmo = false;
        let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
        let mut free_view = false;
        let mut render_preview = false;
        let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
        let mut outliner_rename = OutlinerRenameState::default();
        let mut ui_vis = crate::settings::UiVisibilitySettings::default();

        let ctx = egui::Context::default();
        ctx.style_mut(|s| s.animation_time = 0.0);
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 2400.0),
            )),
            ..Default::default()
        };

        // 1. Scene tab shows Scene Outliner & Scene Budget
        ui_vis.active_inspector_tab = crate::settings::InspectorTab::Scene;
        let out_scene = ctx.run(base_input.clone(), |c| {
            show_inspector(
                c,
                crate::tabs::TabId(1),
                &mut scene,
                &mut history,
                &mut ai_state,
                &export_dir,
                &settings,
                InspectorCameraRefs {
                    camera_3d: &mut camera_3d,
                    camera_3d_target: &mut camera_3d_target,
                    showcase_camera: &mut showcase_camera,
                    showcase_camera_target: &mut showcase_camera_target,
                },
                &mut show_gizmo,
                &mut gizmo_mode,
                &mut free_view,
                &mut render_preview,
                &mut tool,
                &mut outliner_rename,
                &mut ui_vis,
            );
        });
        assert!(find_label_center(&out_scene.shapes, "Scene Outliner").is_some());

        // 2. Properties tab shows Palette & Transform & Material
        ui_vis.active_inspector_tab = crate::settings::InspectorTab::Properties;
        let out_props = ctx.run(base_input.clone(), |c| {
            show_inspector(
                c,
                crate::tabs::TabId(1),
                &mut scene,
                &mut history,
                &mut ai_state,
                &export_dir,
                &settings,
                InspectorCameraRefs {
                    camera_3d: &mut camera_3d,
                    camera_3d_target: &mut camera_3d_target,
                    showcase_camera: &mut showcase_camera,
                    showcase_camera_target: &mut showcase_camera_target,
                },
                &mut show_gizmo,
                &mut gizmo_mode,
                &mut free_view,
                &mut render_preview,
                &mut tool,
                &mut outliner_rename,
                &mut ui_vis,
            );
        });
        assert!(find_label_center(&out_props.shapes, "Palette").is_some());
        assert!(find_label_center(&out_props.shapes, "Transform & Material").is_some());

        // 3. AI tab shows Direct AI
        ui_vis.active_inspector_tab = crate::settings::InspectorTab::Ai;
        let out_ai = ctx.run(base_input.clone(), |c| {
            show_inspector(
                c,
                crate::tabs::TabId(1),
                &mut scene,
                &mut history,
                &mut ai_state,
                &export_dir,
                &settings,
                InspectorCameraRefs {
                    camera_3d: &mut camera_3d,
                    camera_3d_target: &mut camera_3d_target,
                    showcase_camera: &mut showcase_camera,
                    showcase_camera_target: &mut showcase_camera_target,
                },
                &mut show_gizmo,
                &mut gizmo_mode,
                &mut free_view,
                &mut render_preview,
                &mut tool,
                &mut outliner_rename,
                &mut ui_vis,
            );
        });
        assert!(find_label_center(&out_ai.shapes, "Direct AI").is_some());

        // 4. World tab shows Camera & Lighting & Atmosphere, and expanding Camera reveals controls
        ui_vis.active_inspector_tab = crate::settings::InspectorTab::World;
        let out = ctx.run(base_input.clone(), |c| {
            show_inspector(
                c,
                crate::tabs::TabId(1),
                &mut scene,
                &mut history,
                &mut ai_state,
                &export_dir,
                &settings,
                InspectorCameraRefs {
                    camera_3d: &mut camera_3d,
                    camera_3d_target: &mut camera_3d_target,
                    showcase_camera: &mut showcase_camera,
                    showcase_camera_target: &mut showcase_camera_target,
                },
                &mut show_gizmo,
                &mut gizmo_mode,
                &mut free_view,
                &mut render_preview,
                &mut tool,
                &mut outliner_rename,
                &mut ui_vis,
            );
        });

        for header in ["Camera", "Lighting & Atmosphere"] {
            assert!(
                find_label_center(&out.shapes, header).is_some(),
                "expected collapsible group `{header}` in World tab"
            );
        }

        let cam_header = find_label_center(&out.shapes, "Camera").unwrap();
        let click_input = |pos: egui::Pos2, pressed: bool| egui::RawInput {
            screen_rect: base_input.screen_rect,
            events: vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        for pressed in [true, false] {
            let _ = ctx.run(click_input(cam_header, pressed), |c| {
                show_inspector(
                    c,
                    crate::tabs::TabId(1),
                    &mut scene,
                    &mut history,
                    &mut ai_state,
                    &export_dir,
                    &settings,
                    InspectorCameraRefs {
                        camera_3d: &mut camera_3d,
                        camera_3d_target: &mut camera_3d_target,
                        showcase_camera: &mut showcase_camera,
                        showcase_camera_target: &mut showcase_camera_target,
                    },
                    &mut show_gizmo,
                    &mut gizmo_mode,
                    &mut free_view,
                    &mut render_preview,
                    &mut tool,
                    &mut outliner_rename,
                    &mut ui_vis,
                );
            });
        }
        let out_cam = ctx.run(base_input, |c| {
            show_inspector(
                c,
                crate::tabs::TabId(1),
                &mut scene,
                &mut history,
                &mut ai_state,
                &export_dir,
                &settings,
                InspectorCameraRefs {
                    camera_3d: &mut camera_3d,
                    camera_3d_target: &mut camera_3d_target,
                    showcase_camera: &mut showcase_camera,
                    showcase_camera_target: &mut showcase_camera_target,
                },
                &mut show_gizmo,
                &mut gizmo_mode,
                &mut free_view,
                &mut render_preview,
                &mut tool,
                &mut outliner_rename,
                &mut ui_vis,
            );
        });
        for label in [
            "Viewport Camera",
            "Scene Camera",
            "Projection",
            "Ortho",
            "Snap View",
        ] {
            assert!(
                find_label_center(&out_cam.shapes, label).is_some(),
                "expected camera control `{label}` when Camera group is expanded"
            );
        }
    }

    #[test]
    fn sumie_style_group_appears_only_in_npr_sumie_mode() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Voxel))
            .unwrap();

        let mut ai_state = DirectAiUiState::default();
        let settings = crate::settings::AppSettings::default();
        let export_dir = std::path::PathBuf::from("/tmp");
        let mut camera_3d = tessel_render::OrbitCamera::new();
        let mut camera_3d_target = None;
        let mut showcase_camera = tessel_render::OrbitCamera::default_showcase();
        let mut showcase_camera_target = None;
        let mut show_gizmo = false;
        let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
        let mut free_view = false;
        let mut render_preview = false;
        let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
        let mut outliner_rename = OutlinerRenameState::default();
        let mut ui_vis = crate::settings::UiVisibilitySettings {
            active_inspector_tab: crate::settings::InspectorTab::World,
            ..Default::default()
        };

        let ctx = egui::Context::default();
        ctx.style_mut(|s| s.animation_time = 0.0);
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 2400.0),
            )),
            ..Default::default()
        };

        // Hidden in PBR mode.
        let out_pbr = ctx.run(base_input.clone(), |c| {
            show_inspector(
                c,
                crate::tabs::TabId(1),
                &mut scene,
                &mut history,
                &mut ai_state,
                &export_dir,
                &settings,
                InspectorCameraRefs {
                    camera_3d: &mut camera_3d,
                    camera_3d_target: &mut camera_3d_target,
                    showcase_camera: &mut showcase_camera,
                    showcase_camera_target: &mut showcase_camera_target,
                },
                &mut show_gizmo,
                &mut gizmo_mode,
                &mut free_view,
                &mut render_preview,
                &mut tool,
                &mut outliner_rename,
                &mut ui_vis,
            );
        });
        assert!(find_label_center(&out_pbr.shapes, "Sumi-e Style").is_none());

        // Visible and expanded in NprSumie mode.
        history
            .execute(
                &mut scene,
                Command::SetShadingMode(ViewportShadingMode::NprSumie),
            )
            .unwrap();
        let out_sumie = ctx.run(base_input, |c| {
            show_inspector(
                c,
                crate::tabs::TabId(1),
                &mut scene,
                &mut history,
                &mut ai_state,
                &export_dir,
                &settings,
                InspectorCameraRefs {
                    camera_3d: &mut camera_3d,
                    camera_3d_target: &mut camera_3d_target,
                    showcase_camera: &mut showcase_camera,
                    showcase_camera_target: &mut showcase_camera_target,
                },
                &mut show_gizmo,
                &mut gizmo_mode,
                &mut free_view,
                &mut render_preview,
                &mut tool,
                &mut outliner_rename,
                &mut ui_vis,
            );
        });
        for label in [
            "Sumi-e Style",
            "Ink Color",
            "Outline Width",
            "Paper Grain",
            "Ink Rim",
            "Specular Step",
        ] {
            assert!(
                find_label_center(&out_sumie.shapes, label).is_some(),
                "expected Sumi-e control `{label}` in right sidebar"
            );
        }
    }

    #[test]
    fn s2_controls_render_and_delete_camera_bookmark_is_undoable() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();
        let create_cmd = create_outliner_node_command(&scene);
        history.execute(&mut scene, create_cmd).unwrap();
        history
            .execute(
                &mut scene,
                Command::SaveCameraBookmark {
                    bookmark: CameraBookmark {
                        name: "Hero".into(),
                        target: [0.0, 0.5, 0.0],
                        yaw: 0.5,
                        pitch: 0.3,
                        distance: 4.0,
                    },
                },
            )
            .unwrap();
        assert_eq!(scene.camera_bookmarks.len(), 1);
        let rev_before = scene.revision;
        history
            .execute(&mut scene, Command::DeleteCameraBookmark { index: 0 })
            .unwrap();
        assert!(scene.camera_bookmarks.is_empty());
        assert!(scene.revision > rev_before);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.camera_bookmarks.len(), 1);

        let ctx = egui::Context::default();
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 960.0),
            )),
            ..Default::default()
        };
        let mut ai_state = DirectAiUiState::default();
        let mut camera_3d = tessel_render::OrbitCamera::new();
        let mut camera_3d_target = None;
        let mut showcase_camera = tessel_render::OrbitCamera::new();
        let mut showcase_camera_target = None;
        let mut show_gizmo = true;
        let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
        let mut free_view = false;
        let mut render_preview = false;
        let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
        let mut outliner_rename = OutlinerRenameState::default();
        let mut ui_vis = crate::settings::UiVisibilitySettings::default();
        let export_dir = std::env::temp_dir();
        let settings = crate::settings::AppSettings::default();

        let out = ctx.run(base_input.clone(), |c| {
            show_inspector(
                c,
                crate::tabs::TabId(1),
                &mut scene,
                &mut history,
                &mut ai_state,
                &export_dir,
                &settings,
                InspectorCameraRefs {
                    camera_3d: &mut camera_3d,
                    camera_3d_target: &mut camera_3d_target,
                    showcase_camera: &mut showcase_camera,
                    showcase_camera_target: &mut showcase_camera_target,
                },
                &mut show_gizmo,
                &mut gizmo_mode,
                &mut free_view,
                &mut render_preview,
                &mut tool,
                &mut outliner_rename,
                &mut ui_vis,
            );
        });
        assert!(find_label_center(&out.shapes, "Scene Outliner").is_some());
        assert!(find_label_center(&out.shapes, "Dup").is_none());
        ui_vis.active_inspector_tab = crate::settings::InspectorTab::Properties;
        let out_props = ctx.run(base_input, |c| {
            show_inspector(
                c,
                crate::tabs::TabId(1),
                &mut scene,
                &mut history,
                &mut ai_state,
                &export_dir,
                &settings,
                InspectorCameraRefs {
                    camera_3d: &mut camera_3d,
                    camera_3d_target: &mut camera_3d_target,
                    showcase_camera: &mut showcase_camera,
                    showcase_camera_target: &mut showcase_camera_target,
                },
                &mut show_gizmo,
                &mut gizmo_mode,
                &mut free_view,
                &mut render_preview,
                &mut tool,
                &mut outliner_rename,
                &mut ui_vis,
            );
        });
        assert!(find_label_center(&out_props.shapes, "Metadata & Collision").is_some());
    }

    #[test]
    fn s3_s4_inspector_panels_render_and_trigger_commands() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "S4Target".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(3).unwrap(),
                },
            )
            .unwrap();
        let lp_id = scene.selected_node.unwrap();

        let ctx = egui::Context::default();
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 2400.0),
            )),
            ..Default::default()
        };

        let out_env = ctx.run(base_input.clone(), |c| {
            egui::CentralPanel::default().show(c, |ui| {
                show_environment_and_grid_section(ui, &mut scene, &mut history);
            });
        });
        let washi_pos = find_label_center(&out_env.shapes, "Washi Paper").unwrap();
        click_at(&ctx, washi_pos, |c| {
            egui::CentralPanel::default().show(c, |ui| {
                show_environment_and_grid_section(ui, &mut scene, &mut history);
            });
        });
        assert_eq!(
            scene.environment.background_color,
            EnvironmentSettings::washi_paper().background_color
        );

        let out_proc = ctx.run(base_input.clone(), |c| {
            egui::CentralPanel::default().show(c, |ui| {
                crate::ui::inspector_mesh_bake::show_procedural_mesh_section(
                    ui,
                    &mut scene,
                    &mut history,
                );
            });
        });
        for label in ["Lathe", "Loft", "Extruded Polygon", "Curve Tube", "Ribbon"] {
            assert!(
                find_label_center(&out_proc.shapes, label).is_some(),
                "expected S4 procedural generator `{label}`"
            );
        }

        let out_def = ctx.run(base_input.clone(), |c| {
            egui::CentralPanel::default().show(c, |ui| {
                crate::ui::inspector_mesh_bake::show_mesh_deformers_and_pipeline_section(
                    ui,
                    &mut scene,
                    &mut history,
                    lp_id,
                );
            });
        });
        for label in ["Taper", "Bend", "Set Origin", "Cleanup", "Preflight"] {
            assert!(
                find_label_center(&out_def.shapes, label).is_some(),
                "expected S4 deformer/pipeline control `{label}`"
            );
        }

        let out_paint = ctx.run(base_input, |c| {
            egui::CentralPanel::default().show(c, |ui| {
                crate::ui::inspector_mesh_bake::show_paint_layers_and_bake_section(
                    ui,
                    &mut scene,
                    &mut history,
                    lp_id,
                );
            });
        });
        assert!(find_label_center(&out_paint.shapes, "3D Paint Layers").is_some());
        assert!(find_label_center(&out_paint.shapes, "Bake Selected Maps").is_some());
    }

    #[test]
    fn s5_character_rigging_solvers_and_cloth_panels_render_and_trigger_commands() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Character))
            .unwrap();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "HeroProp".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 0.4,
                    material: PaletteIndex::new(2).unwrap(),
                },
            )
            .unwrap();
        let prop_id = scene.selected_node.unwrap();

        let ctx = egui::Context::default();
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 1800.0),
            )),
            ..Default::default()
        };

        let out_solvers = ctx.run(base_input.clone(), |c| {
            egui::CentralPanel::default().show(c, |ui| {
                crate::ui::inspector_rig::show_rigging_and_solvers_section(
                    ui,
                    &mut scene,
                    &mut history,
                );
            });
        });
        for label in [
            "2-Bone IK Solver",
            "Chain IK Solver (CCD)",
            "Constraints (0)",
            "Sockets (0)",
            "Pose Presets (0)",
            "Foot Roll",
        ] {
            assert!(
                find_label_center(&out_solvers.shapes, label).is_some(),
                "expected S5 Rigging & Solvers header `{label}`"
            );
        }

        let out_cloth = ctx.run(base_input.clone(), |c| {
            egui::CentralPanel::default().show(c, |ui| {
                crate::ui::inspector_rig::show_cloth_and_secondary_section(
                    ui,
                    &mut scene,
                    &mut history,
                );
            });
        });
        for label in [
            "Cloth Bone Grid",
            "Cloth Wind Bake",
            "Bake Spring Bones (0 active)",
        ] {
            assert!(
                find_label_center(&out_cloth.shapes, label).is_some(),
                "expected S5 Cloth & Secondary header `{label}`"
            );
        }

        // Quick non-rig node transform keyframe button executes via Command Bus and is undoable
        let out_quick = ctx.run(base_input, |c| {
            egui::CentralPanel::default().show(c, |ui| {
                crate::ui::inspector_rig::show_node_transform_quick_key(
                    ui,
                    &mut scene,
                    &mut history,
                    prop_id,
                );
            });
        });
        let btn_pos = find_label_center(&out_quick.shapes, "+ Node Transform Key").unwrap();
        click_at(&ctx, btn_pos, |c| {
            egui::CentralPanel::default().show(c, |ui| {
                crate::ui::inspector_rig::show_node_transform_quick_key(
                    ui,
                    &mut scene,
                    &mut history,
                    prop_id,
                );
            });
        });
        assert_eq!(
            scene.character_rig.as_ref().unwrap().animations[0]
                .node_transform_tracks
                .len(),
            1
        );
        history.undo(&mut scene).unwrap();
        assert!(scene.character_rig.as_ref().unwrap().animations[0]
            .node_transform_tracks
            .is_empty());
    }

    #[test]
    fn c1b_scene_lights_outliner_and_inspector_controls() {
        let ctx = egui::Context::default();
        let mut scene = SceneState::new();
        scene.active_mode = AppMode::LowPoly;
        let mut history = HistoryStack::new();
        let mut outliner_rename = OutlinerRenameState::default();

        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(420.0, 900.0),
            )),
            ..Default::default()
        };

        // 1. Outliner "+ Light" adds a Point Light node via Command Bus.
        let out = ctx.run(base_input.clone(), |c| {
            egui::CentralPanel::default().show(c, |ui| {
                show_outliner_section(ui, &mut scene, &mut history, &mut outliner_rename);
            });
        });
        let add_light_pos = find_label_center(&out.shapes, "+ Light")
            .expect("3D outliner must show + Light button");
        click_at(&ctx, add_light_pos, |c| {
            egui::CentralPanel::default().show(c, |ui| {
                show_outliner_section(ui, &mut scene, &mut history, &mut outliner_rename);
            });
        });
        assert_eq!(scene.scene_lights.len(), 1);
        let pt_id = scene.selected_node.unwrap();
        assert_eq!(
            scene.scene_lights[&pt_id].kind,
            tessel_core::SceneLightKind::Point
        );

        // 2. Lighting & Atmosphere "+ Spot" and "+ Rim" quick buttons create Spot and Rim lights.
        let out_lights = ctx.run(base_input.clone(), |c| {
            egui::CentralPanel::default().show(c, |ui| {
                show_scene_lights_subsection(ui, &mut scene, &mut history);
            });
        });
        let add_spot_pos = find_label_center(&out_lights.shapes, "+ Spot")
            .expect("Scene Lights subsection must show + Spot");
        click_at(&ctx, add_spot_pos, |c| {
            egui::CentralPanel::default().show(c, |ui| {
                show_scene_lights_subsection(ui, &mut scene, &mut history);
            });
        });
        let spot_id = scene.selected_node.unwrap();
        assert_eq!(
            scene.scene_lights[&spot_id].kind,
            tessel_core::SceneLightKind::Spot
        );

        // 3. Selected Spot Light displays Light Properties (Intensity, Range, Inner/Outer Cone).
        let out_props = ctx.run(base_input, |c| {
            egui::CentralPanel::default().show(c, |ui| {
                show_selected_light_properties_section(ui, &mut scene, &mut history, spot_id);
            });
        });
        for expected in [
            "Light Properties",
            "Intensity",
            "Range (m)",
            "Inner Cone °",
            "Outer Cone °",
        ] {
            assert!(
                find_label_center(&out_props.shapes, expected).is_some(),
                "expected selected Spot light inspector control `{expected}`"
            );
        }

        // Undo removes Spot Light cleanly.
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.scene_lights.len(), 1);
        assert!(!scene.scene_lights.contains_key(&spot_id));
    }

    #[test]
    fn mf5b_outliner_row_cache_invalidates_on_uid_revision_and_collapsed_hash() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let active_color = scene.active_color;
        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "RootGroup".into(),
                    transform: tessel_core::Transform::default(),
                    parent: None,
                },
            )
            .unwrap();
        let group_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "ChildMesh".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: active_color,
                },
            )
            .unwrap();
        let child_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: child_id,
                    parent: Some(group_id),
                },
            )
            .unwrap();

        let mut rename_state = OutlinerRenameState::default();
        let rows_first = rename_state
            .row_cache
            .get_or_build(&scene, &rename_state.collapsed_nodes);
        let rows_second = rename_state
            .row_cache
            .get_or_build(&scene, &rename_state.collapsed_nodes);
        // Same (scene_uid, revision, collapsed_hash) reuses cached Arc allocation.
        assert!(std::sync::Arc::ptr_eq(&rows_first, &rows_second));
        assert_eq!(rows_first.len(), 2);

        // Collapsing a node changes collapsed_hash -> rebuilds rows.
        rename_state.collapsed_nodes.insert(group_id);
        let rows_collapsed = rename_state
            .row_cache
            .get_or_build(&scene, &rename_state.collapsed_nodes);
        assert!(!std::sync::Arc::ptr_eq(&rows_first, &rows_collapsed));
        assert_eq!(rows_collapsed.len(), 1);

        // Mutating scene bumps revision -> rebuilds rows.
        rename_state.collapsed_nodes.clear();
        let rows_expanded = rename_state
            .row_cache
            .get_or_build(&scene, &rename_state.collapsed_nodes);
        history
            .execute(
                &mut scene,
                Command::RenameNode {
                    node_id: child_id,
                    name: "RenamedChild".into(),
                },
            )
            .unwrap();
        let rows_renamed = rename_state
            .row_cache
            .get_or_build(&scene, &rename_state.collapsed_nodes);
        assert!(!std::sync::Arc::ptr_eq(&rows_expanded, &rows_renamed));
        assert_eq!(rows_renamed[1].name, "RenamedChild");

        // Switching to a different SceneState changes scene_uid -> rebuilds even at same revision.
        let mut other_scene = SceneState::new();
        other_scene.revision = scene.revision;
        let rows_other = rename_state
            .row_cache
            .get_or_build(&other_scene, &rename_state.collapsed_nodes);
        assert!(!std::sync::Arc::ptr_eq(&rows_renamed, &rows_other));
        assert!(rows_other.is_empty());

        rename_state.clear();
        assert!(rename_state.row_cache.key.is_none());
    }

    #[test]
    fn mf5b_outliner_and_rig_targets_virtual_scroll_limits_visible_widgets() {
        let mut scene = SceneState::new();
        scene.active_mode = AppMode::Character;
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::SetCharacterRig {
                    rig: Some(tessel_core::CharacterRig::default()),
                },
            )
            .unwrap();
        let active_color = scene.active_color;
        for idx in 0..300 {
            history
                .execute(
                    &mut scene,
                    Command::CreatePrimitiveMesh {
                        name: format!("VirtNode_{idx:03}"),
                        kind: tessel_core::PrimitiveKind::Cube,
                        size: 0.5,
                        material: active_color,
                    },
                )
                .unwrap();
        }

        let ctx = egui::Context::default();
        let mut outliner_rename = OutlinerRenameState::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(360.0, 720.0),
            )),
            ..Default::default()
        };

        let out_outliner = ctx.run(raw_input.clone(), |c| {
            egui::CentralPanel::default().show(c, |ui| {
                show_outliner_section(ui, &mut scene, &mut history, &mut outliner_rename);
            });
        });
        assert_eq!(
            outliner_rename
                .row_cache
                .get_or_build(&scene, &outliner_rename.collapsed_nodes)
                .len(),
            300
        );
        // Virtual scrolling only renders the visible slice (~12 rows) inside the 280px scroll area,
        // so nodes deep in the list (e.g. VirtNode_250) are not tessellated.
        assert!(find_label_center(&out_outliner.shapes, "VirtNode_000 (LowPolyMesh)").is_some());
        assert!(find_label_center(&out_outliner.shapes, "VirtNode_250 (LowPolyMesh)").is_none());

        let out_rig = ctx.run(raw_input, |c| {
            egui::CentralPanel::default().show(c, |ui| {
                let _ = show_character_rig_section(ui, &mut scene, &mut history);
            });
        });
        assert!(find_label_center(&out_rig.shapes, "VirtNode_000").is_some());
        assert!(find_label_center(&out_rig.shapes, "VirtNode_250").is_none());
    }

    #[test]
    fn s5_morph_weight_key_and_remove_key_are_undoable() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "Head".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let node_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::AddMorphDelta {
                    node_id,
                    name: "Blink".into(),
                    vertex_ids: vec![0],
                    delta: glam::Vec3::new(0.0, 0.1, 0.0),
                },
            )
            .unwrap();

        let ctx = egui::Context::default();
        let mut show_gizmo = false;
        let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
        let mut free_view = false;
        let mut render_preview = false;
        let mut interaction_tool = crate::ui::viewport::ViewportInteractionTool::Select;
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 1800.0),
            )),
            ..Default::default()
        };

        let mut render_tx = |c: &egui::Context, s: &mut SceneState, h: &mut HistoryStack| {
            egui::CentralPanel::default().show(c, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    show_transform_section(
                        ui,
                        s,
                        h,
                        &mut show_gizmo,
                        &mut gizmo_mode,
                        &mut free_view,
                        &mut render_preview,
                        &mut interaction_tool,
                    );
                });
            });
        };

        let out0 = ctx.run(base_input.clone(), |c| {
            render_tx(c, &mut scene, &mut history)
        });
        let key_pos =
            find_label_center(&out0.shapes, "Key").expect("Morph target Key button should render");
        click_at(&ctx, key_pos, |c| render_tx(c, &mut scene, &mut history));
        assert_eq!(
            scene.character_rig.as_ref().unwrap().animations[0]
                .morph_tracks
                .len(),
            1
        );

        let out1 = ctx.run(base_input, |c| render_tx(c, &mut scene, &mut history));
        let rm_key_pos = find_label_center(&out1.shapes, "-Key")
            .expect("Morph target -Key button should render");
        click_at(&ctx, rm_key_pos, |c| render_tx(c, &mut scene, &mut history));
        assert!(scene.character_rig.as_ref().unwrap().animations[0]
            .morph_tracks
            .is_empty());

        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.character_rig.as_ref().unwrap().animations[0]
                .morph_tracks
                .len(),
            1
        );
    }

    #[test]
    fn so2_so3_outliner_distinguishes_studio_hierarchy_and_supports_checked_group_bulk_actions() {
        let mut scene = SceneState::default();
        let mut history = HistoryStack::default();

        let main_gp = tessel_core::GroupPath::new("group-scenes/city_block").unwrap();
        let child_gp = tessel_core::GroupPath::new("group-scenes/city_block/tower_unit").unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: main_gp,
                    name: "city_block".into(),
                    type_file: tessel_core::GroupTypeFile::LowPoly,
                    transform: tessel_core::Transform::default(),
                },
            )
            .unwrap();
        let main_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: child_gp.clone(),
                    name: "tower_unit".into(),
                    type_file: tessel_core::GroupTypeFile::LowPoly,
                    transform: tessel_core::Transform::default(),
                },
            )
            .unwrap();
        let child_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: child_gp,
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "VeryLongTowerMeshNameThatShouldTruncateWithEllipsisInSidebar".into(),
                        kind: tessel_core::PrimitiveKind::Cube,
                        size: 1.0,
                        material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            )
            .unwrap();

        let ctx = egui::Context::default();
        crate::ui::set_active_tab_is_studio_workspace(&ctx, true);
        let mut rename_state = OutlinerRenameState::default();
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(480.0, 640.0),
            )),
            ..Default::default()
        };

        let render_outliner = |c: &egui::Context,
                               s: &mut SceneState,
                               h: &mut HistoryStack,
                               r: &mut OutlinerRenameState| {
            egui::SidePanel::right("test_so2_so3_outliner")
                .default_width(304.0)
                .show(c, |ui| {
                    show_outliner_section(ui, s, h, r);
                });
        };

        let out0 = ctx.run(base_input.clone(), |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert!(find_label_center(
            &out0.shapes,
            "TesselStudio · Main Group → Child Group → Object"
        )
        .is_some());
        assert!(find_label_center(&out0.shapes, "city_block [Main Group]").is_some());
        assert!(find_label_center(&out0.shapes, "tower_unit [Child Group]").is_some());

        // Check Main Group -> bulk bar renders and supports Move, Hide, and Delete with Undo.
        rename_state.checked_groups.insert(main_id);
        rename_state.checked_groups.insert(child_id);
        rename_state.group_move_delta = [2.0, 0.0, -1.0];

        let out1 = ctx.run(base_input.clone(), |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert!(find_label_center(&out1.shapes, "Checked Groups (2)").is_some());

        // Trigger bulk Move (only top-most main_id should translate, avoiding double translation).
        let move_pos = find_label_center(&out1.shapes, "Move").expect("Move button");
        click_at(&ctx, move_pos, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert_eq!(
            scene.nodes[&main_id].transform.translation,
            glam::Vec3::new(2.0, 0.0, -1.0)
        );
        assert_eq!(
            scene.nodes[&child_id].transform.translation,
            glam::Vec3::ZERO
        );

        // Trigger bulk Hide.
        let out2 = ctx.run(base_input.clone(), |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        let hide_pos = find_label_center(&out2.shapes, "Hide").expect("Hide button");
        click_at(&ctx, hide_pos, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert!(!scene.nodes[&main_id].visible);
        assert!(!scene.nodes[&child_id].visible);

        // Trigger bulk Delete -> opens confirmation modal first (does NOT delete immediately).
        let out3 = ctx.run(base_input.clone(), |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        let del_pos = find_label_center(&out3.shapes, "Delete").expect("Delete button");
        click_at(&ctx, del_pos, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert!(
            !scene.nodes.is_empty(),
            "Delete must wait for confirmation modal"
        );
        assert!(rename_state.pending_delete.is_some());

        // Render modal & click Confirm Delete -> removes whole subtree atomically, undoable.
        let out_modal = ctx.run(base_input, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        let confirm_pos =
            find_label_center(&out_modal.shapes, "Confirm Delete").expect("Confirm Delete button");
        click_at(&ctx, confirm_pos, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert!(scene.nodes.is_empty());
        assert!(rename_state.checked_groups.is_empty());
        assert!(rename_state.pending_delete.is_none());

        history.undo(&mut scene).unwrap();
        assert!(scene.nodes.contains_key(&main_id));
        assert!(scene.nodes.contains_key(&child_id));
        assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());
    }

    #[test]
    fn f1_f5_studio_outliner_enforces_strict_main_child_object_creation_and_phosphor_toggle() {
        let mut scene = SceneState::default();
        let mut history = HistoryStack::default();
        history
            .execute(&mut scene, Command::SetStudioWorkspace(true))
            .unwrap();

        let ctx = egui::Context::default();
        crate::ui::theme::apply_tactile_precision_theme(&ctx);
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        ctx.set_fonts(fonts);
        crate::ui::set_active_tab_is_studio_workspace(&ctx, true);

        let mut rename_state = OutlinerRenameState::default();
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1280.0, 640.0),
            )),
            ..Default::default()
        };
        let render_outliner = |c: &egui::Context,
                               s: &mut SceneState,
                               h: &mut HistoryStack,
                               r: &mut OutlinerRenameState| {
            egui::SidePanel::right("test_f1_studio_outliner")
                .default_width(304.0)
                .show(c, |ui| {
                    show_outliner_section(ui, s, h, r);
                });
        };

        // 1. Studio Outliner shows "+ Main" and "+ Child" (not raw "+ Group").
        let out0 = ctx.run(base_input.clone(), |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert!(find_label_center(&out0.shapes, "+ Group").is_none());
        let main_btn = find_label_center(&out0.shapes, "+ Main").expect("+ Main button");
        click_at(&ctx, main_btn, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert_eq!(scene.render_refs.len(), 1);
        assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

        // 2. Click "+ Child" while Main Group is selected -> creates direct Child Group (depth 3).
        let out1 = ctx.run(base_input.clone(), |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        let child_btn = find_label_center(&out1.shapes, "+ Child").expect("+ Child button");
        click_at(&ctx, child_btn, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        let child_gp = scene
            .selected_node
            .and_then(|nid| scene.group_path_for_node(nid).cloned())
            .expect("selected child group");
        assert!(child_gp.is_studio_direct_child_group());
        assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

        // 3. Click "+ Child" again while Child Group is selected -> normalizes to Main Group (sibling Child Group, never depth 4!).
        let out2 = ctx.run(base_input.clone(), |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        let child_btn2 = find_label_center(&out2.shapes, "+ Child").expect("+ Child button 2");
        click_at(&ctx, child_btn2, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        let sibling_gp = scene
            .selected_node
            .and_then(|nid| scene.group_path_for_node(nid).cloned())
            .expect("sibling child group");
        assert!(sibling_gp.is_studio_direct_child_group());
        assert_eq!(sibling_gp.studio_main_group(), child_gp.studio_main_group());
        assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

        // 4. Adding object & light inside active Child Group keeps strict 3-level hierarchy valid.
        let add_cmd = create_studio_outliner_node_command(&scene, &sibling_gp).unwrap();
        history.execute(&mut scene, add_cmd).unwrap();
        let light_cmd = create_studio_outliner_light_command(
            &scene,
            &sibling_gp,
            tessel_core::SceneLightKind::Point,
        )
        .unwrap();
        history.execute(&mut scene, light_cmd).unwrap();
        assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

        // 5. Render tree with children -> expand/collapse toggle uses Phosphor ToolIcon::Remove (not raw "▾"/"▸").
        let out3 = ctx.run(base_input, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert!(find_label_center(&out3.shapes, "▾").is_none());
        assert!(find_label_center(&out3.shapes, "▸").is_none());
        assert!(find_label_center(&out3.shapes, ToolIcon::Remove.glyph()).is_some());
        // Idle outliner row shows ONLY Eye and Delete (no Dup, no Pencil, no Save).
        assert!(find_label_center(&out3.shapes, "Dup").is_none());
        assert!(find_label_center(&out3.shapes, ToolIcon::Pencil.glyph()).is_none());
        assert!(find_label_center(&out3.shapes, "Save").is_none());
        assert!(find_label_center(&out3.shapes, ToolIcon::EyeOpen.glyph()).is_some());
        assert!(find_label_center(&out3.shapes, ToolIcon::Close.glyph()).is_some());

        // Strict 20px column grid alignment:
        // MainGroup:  [-] [ ] Text (col 2)
        // ChildGroup:     [-] [ ] Text (col 3 = MainGroup + 20px)
        // Object:             Text (col 3 = aligned directly under ChildGroup text, zero dead checkbox gap)
        let main_x = find_label_left_x(&out3.shapes, "[Main Group]").expect("main label");
        let child1_x = find_label_left_x(&out3.shapes, "child [Child Group]").expect("child");
        let child2_x = find_label_left_x(&out3.shapes, "child_2 [Child Group]").expect("child_2");
        let mesh_x = find_label_left_x(&out3.shapes, "Mesh (LowPolyMesh)").expect("mesh label");
        assert!(
            (child1_x - child2_x).abs() < 0.5,
            "Sibling ChildGroups must align identically (empty={child1_x}, non-empty={child2_x})"
        );
        assert!(
            ((child1_x - main_x) - OUTLINER_SLOT_PX).abs() < 0.5,
            "ChildGroup ({child1_x}) must indent by exactly {OUTLINER_SLOT_PX}px from MainGroup ({main_x})"
        );
        assert!(
            (mesh_x - child2_x).abs() < 0.5,
            "Object leaf ({mesh_x}) must align directly under its ChildGroup text ({child2_x})"
        );

        // Verify right scrollbar padding on normal rows: Delete icon stays >= 14px inside panel right edge (1280px).
        let del_pos = find_label_center(&out3.shapes, ToolIcon::Close.glyph()).expect("Delete");
        assert!(
            del_pos.x <= 1280.0 - OUTLINER_SCROLL_RIGHT_PAD_PX,
            "Delete icon ({}) must stay clear of right scrollbar padding",
            del_pos.x
        );

        // Enter rename mode on the mesh row: full-width input + floating Save icon (no "Save" text),
        // while Eye & Delete hide on that row.
        let mesh_id = scene.nodes.values().find(|n| n.name == "Mesh").unwrap().id;
        rename_state.active = Some((mesh_id, "RenamedMesh".into()));
        rename_state.request_focus = true;
        let out_edit = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1280.0, 640.0),
                )),
                ..Default::default()
            },
            |c| render_outliner(c, &mut scene, &mut history, &mut rename_state),
        );
        assert!(find_label_center(&out_edit.shapes, "Save").is_none());
        let save_pos =
            find_label_center(&out_edit.shapes, ToolIcon::Save.glyph()).expect("Save icon button");
        let edit_text_x =
            find_label_left_x(&out_edit.shapes, "RenamedMesh").expect("full-width rename input");
        // Full-width input starts near panel left edge (well left of indented mesh text).
        assert!(
            edit_text_x < main_x,
            "Full-width rename input ({edit_text_x}) should span from left edge, left of MainGroup text ({main_x})"
        );
        assert!(
            save_pos.x <= 1280.0 - OUTLINER_SCROLL_RIGHT_PAD_PX,
            "Floating Save icon ({}) must leave clearance from right edge/scrollbar",
            save_pos.x
        );
        let row_y = save_pos.y;
        // On the renaming row (same y), Eye and Delete must be hidden.
        let eye_on_edit_row =
            find_label_on_same_row(&out_edit.shapes, ToolIcon::EyeOpen.glyph(), row_y);
        let del_on_edit_row =
            find_label_on_same_row(&out_edit.shapes, ToolIcon::Close.glyph(), row_y);
        assert!(
            eye_on_edit_row.is_none(),
            "Eye must be hidden while renaming"
        );
        assert!(
            del_on_edit_row.is_none(),
            "Delete must be hidden while renaming"
        );

        // Clicking floating Save icon commits the rename and exits rename mode.
        click_at(&ctx, save_pos, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert_eq!(scene.nodes[&mesh_id].name, "RenamedMesh");
        assert!(rename_state.active.is_none());

        // Clicking single-row Delete '×' opens confirmation modal; Cancel preserves node, Confirm deletes it.
        let base_in = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1280.0, 640.0),
            )),
            ..Default::default()
        };
        let out_idle = ctx.run(base_in.clone(), |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        let renamed_y = find_label_center(&out_idle.shapes, "RenamedMesh (LowPolyMesh)")
            .expect("RenamedMesh row")
            .y;
        let mesh_del_pos =
            find_label_on_same_row(&out_idle.shapes, ToolIcon::Close.glyph(), renamed_y)
                .expect("Delete icon on mesh row");
        click_at(&ctx, mesh_del_pos, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert!(
            scene.nodes.contains_key(&mesh_id),
            "Clicking × must NOT delete node immediately without confirmation"
        );
        assert!(rename_state.pending_delete.is_some());

        // Cancel keeps the node intact.
        let out_confirm1 = ctx.run(base_in.clone(), |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        let msg_pos = find_label_center(
            &out_confirm1.shapes,
            "Are you sure you want to delete 'RenamedMesh'?",
        )
        .expect("Confirm modal message");
        let cancel_pos = find_label_center(&out_confirm1.shapes, "Cancel").expect("Cancel button");
        assert!(
            cancel_pos.y > msg_pos.y && (cancel_pos.y - msg_pos.y) < 90.0,
            "Confirm Delete modal must stay vertically compact (msg_y={}, cancel_y={})",
            msg_pos.y,
            cancel_pos.y
        );
        click_at(&ctx, cancel_pos, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert!(scene.nodes.contains_key(&mesh_id));
        assert!(rename_state.pending_delete.is_none());

        // Click × again and Confirm Delete -> deletes the node cleanly.
        click_at(&ctx, mesh_del_pos, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        let out_confirm2 = ctx.run(base_in, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        let confirm_pos = find_label_center(&out_confirm2.shapes, "Confirm Delete")
            .expect("Confirm Delete button");
        click_at(&ctx, confirm_pos, |c| {
            render_outliner(c, &mut scene, &mut history, &mut rename_state)
        });
        assert!(!scene.nodes.contains_key(&mesh_id));
        assert!(rename_state.pending_delete.is_none());
    }

    fn find_label_left_x(shapes: &[egui::epaint::ClippedShape], needle: &str) -> Option<f32> {
        for clipped in shapes {
            if let egui::epaint::Shape::Text(text) = &clipped.shape {
                if text.galley.text().contains(needle) {
                    return Some(text.pos.x);
                }
            }
        }
        None
    }

    fn find_label_on_same_row(
        shapes: &[egui::epaint::ClippedShape],
        needle: &str,
        target_y: f32,
    ) -> Option<egui::Pos2> {
        for clipped in shapes {
            if let egui::epaint::Shape::Text(text) = &clipped.shape {
                if text.galley.text().contains(needle) {
                    let center = text.visual_bounding_rect().center();
                    if (center.y - target_y).abs() < 10.0 {
                        return Some(center);
                    }
                }
            }
        }
        None
    }

    #[test]
    fn ux4_parity_controls_toolbar_modifiers_boolean_bridge_unwrap_and_polyguard() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "MeshA".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let node_a = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "MeshB".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let node_b = scene.selected_node.unwrap();
        history
            .execute(&mut scene, Command::SelectNode(Some(node_a)))
            .unwrap();

        // Add two modifiers and verify native Command::MoveMeshModifier reorder + single-delta undo/redo.
        history
            .execute(
                &mut scene,
                Command::AddMeshModifier {
                    node_id: node_a,
                    modifier: tessel_core::MeshModifier::Bevel {
                        width: 0.1,
                        enabled: true,
                    },
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::AddMeshModifier {
                    node_id: node_a,
                    modifier: tessel_core::MeshModifier::Solidify {
                        thickness: 0.05,
                        enabled: true,
                    },
                },
            )
            .unwrap();

        let ctx = egui::Context::default();
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 900.0),
            )),
            ..Default::default()
        };
        let mut tool = super::super::viewport::ViewportInteractionTool::Select;
        let mut free_view = false;
        let mut compact = false;
        let out_tb = ctx.run(base_input.clone(), |c| {
            super::super::toolbar::show_toolbar(
                c,
                &mut scene,
                &mut history,
                &mut tool,
                &mut free_view,
                &mut compact,
            );
            egui::SidePanel::right("ux4_test_deformers")
                .default_width(320.0)
                .show(c, |ui| {
                    super::super::inspector_mesh_bake::show_mesh_deformers_and_pipeline_section(
                        ui,
                        &mut scene,
                        &mut history,
                        node_a,
                    );
                    super::super::inspector_mesh_bake::show_paint_layers_and_bake_section(
                        ui,
                        &mut scene,
                        &mut history,
                        node_a,
                    );
                });
        });
        assert!(!out_tb.shapes.is_empty());
        assert!(find_label_center(&out_tb.shapes, "Live Sym X").is_some());
        assert!(find_label_center(&out_tb.shapes, "Auto-UV").is_some());
        assert!(find_label_center(&out_tb.shapes, "CSG Boolean").is_some());
        assert!(find_label_center(&out_tb.shapes, "Bridge / Stitch").is_some());
        assert!(find_label_center(&out_tb.shapes, "Modifier Stack").is_some());

        // Click the first modifier's move-down button ("↓") and verify native single-delta reorder + undo/redo.
        let down_pos =
            find_label_center(&out_tb.shapes, "↓").expect("move-down modifier button must exist");
        click_at(&ctx, down_pos, |c| {
            egui::SidePanel::right("ux4_test_deformers")
                .default_width(320.0)
                .show(c, |ui| {
                    super::super::inspector_mesh_bake::show_mesh_deformers_and_pipeline_section(
                        ui,
                        &mut scene,
                        &mut history,
                        node_a,
                    );
                });
        });
        assert!(matches!(
            scene.lowpoly_meshes[&node_a].modifiers.first(),
            Some(tessel_core::MeshModifier::Solidify { .. })
        ));
        history.undo(&mut scene).unwrap();
        assert!(matches!(
            scene.lowpoly_meshes[&node_a].modifiers.first(),
            Some(tessel_core::MeshModifier::Bevel { .. })
        ));
        history.redo(&mut scene).unwrap();
        assert!(matches!(
            scene.lowpoly_meshes[&node_a].modifiers.first(),
            Some(tessel_core::MeshModifier::Solidify { .. })
        ));
        // Click the second modifier's move-up button ("↑") to restore Bevel to index 0.
        let up_pos = out_tb
            .shapes
            .iter()
            .rev()
            .find_map(|cs| find_text_center_in_shape(&cs.shape, "↑"))
            .expect("second modifier move-up button must exist");
        click_at(&ctx, up_pos, |c| {
            egui::SidePanel::right("ux4_test_deformers")
                .default_width(320.0)
                .show(c, |ui| {
                    super::super::inspector_mesh_bake::show_mesh_deformers_and_pipeline_section(
                        ui,
                        &mut scene,
                        &mut history,
                        node_a,
                    );
                });
        });
        assert!(matches!(
            scene.lowpoly_meshes[&node_a].modifiers.first(),
            Some(tessel_core::MeshModifier::Bevel { .. })
        ));
        let cmd_wire = Command::MoveMeshModifier {
            node_id: node_a,
            from_index: 0,
            to_index: 1,
        };
        let encoded = serde_json::to_string(&cmd_wire).unwrap();
        let decoded: Command = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, cmd_wire);

        // Verify Polycount Guard warning toast + Billboard & Auto-Unwrap dialogs render cleanly.
        let pg =
            tessel_core::evaluate_texture_bake_guard("mesh_bake_maps", 20_000, 1024, 16, 1, None);
        assert!(!super::super::report_polyguard_warnings(&ctx, &pg));
        super::super::open_billboard_dialog(&ctx);
        super::super::open_auto_unwrap_dialog(&ctx);
        let _ = ctx.run(base_input.clone(), |c| {
            super::super::show_ux4_dialogs(c, &mut scene, &mut history);
            super::super::show_ui_warning_toast(c);
        });
        let out_dlg = ctx.run(base_input, |c| {
            super::super::show_ux4_dialogs(c, &mut scene, &mut history);
            super::super::show_ui_warning_toast(c);
        });
        assert!(find_label_center(&out_dlg.shapes, "Create Billboard").is_some());
        assert!(find_label_center(&out_dlg.shapes, "Auto-Unwrap UV").is_some());
        assert!(find_label_center(&out_dlg.shapes, "POLYCOUNT GUARD").is_some());
        assert!(scene.nodes.contains_key(&node_b));
    }

    #[test]
    fn arp2_shift_click_group_checkbox_toggles_contiguous_range() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let mut g_ids = Vec::new();
        for idx in 0..4 {
            history
                .execute(
                    &mut scene,
                    Command::CreateGroupNode {
                        name: format!("Grp{idx}"),
                        parent: None,
                        transform: Default::default(),
                    },
                )
                .unwrap();
            g_ids.push(scene.selected_node.unwrap());
        }
        let rows = build_outliner_tree_rows(&scene, &BTreeSet::new());
        let mut state = OutlinerRenameState::default();

        // First click sets anchor on g_ids[0], then Shift+Click on g_ids[2] checks 0..=2 only.
        apply_group_checkbox_toggle(&rows, &mut state, g_ids[0], true, false);
        apply_group_checkbox_toggle(&rows, &mut state, g_ids[2], true, true);
        assert!(state.checked_groups.contains(&g_ids[0]));
        assert!(state.checked_groups.contains(&g_ids[1]));
        assert!(state.checked_groups.contains(&g_ids[2]));
        assert!(!state.checked_groups.contains(&g_ids[3]));

        // Shift+Click uncheck from g_ids[2] back to g_ids[1] unchecks 1..=2 while keeping 0.
        apply_group_checkbox_toggle(&rows, &mut state, g_ids[1], false, true);
        assert!(state.checked_groups.contains(&g_ids[0]));
        assert!(!state.checked_groups.contains(&g_ids[1]));
        assert!(!state.checked_groups.contains(&g_ids[2]));
    }

    #[test]
    fn d25_01_voxel_flipbook_preview_is_blocked_under_view_renderer_lock() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreateVoxelVolume {
                    name: "FlipVox".into(),
                },
            )
            .unwrap();
        let node_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::AddVoxelFlipbookFrame {
                    node_id,
                    name: Some("F2".into()),
                    duplicate_current: true,
                },
            )
            .unwrap();
        if let Some(fb) = scene.voxel_flipbooks.get_mut(&node_id) {
            fb.playing = true;
            fb.fps = 10.0;
        }
        let rev_before = scene.revision;

        // Under strict read-only View Renderer lock, preview ticker must NOT mutate scene or swap frames.
        scene.view_renderer.active = true;
        assert_eq!(tick_voxel_flipbook_preview(&mut scene, node_id, 0.12), None);
        assert_eq!(scene.revision, rev_before);
        assert_eq!(scene.voxel_flipbooks[&node_id].active_frame, 1);

        // Once unlocked, preview ticker advances one frame (10 fps * 0.12 s -> frame 0) and requests repaint.
        scene.view_renderer.active = false;
        assert!(tick_voxel_flipbook_preview(&mut scene, node_id, 0.12).is_some());
        assert_eq!(scene.voxel_flipbooks[&node_id].active_frame, 0);
        assert!(scene.revision > rev_before);
    }

    #[test]
    fn direct_ai_records_project_save_and_open_for_legacy_and_grouped_tools() {
        let mut st = DirectAiUiState::default();

        // Legacy names
        st.record_project_tool_paths(
            &PlannedToolCall {
                name: "project_save".into(),
                arguments: serde_json::json!({}),
            },
            &serde_json::json!({ "output_path": "/tmp/legacy_save.tessel" }),
        );
        assert_eq!(
            st.last_saved_path.as_deref(),
            Some(std::path::Path::new("/tmp/legacy_save.tessel"))
        );
        st.record_project_tool_paths(
            &PlannedToolCall {
                name: "project_open".into(),
                arguments: serde_json::json!({}),
            },
            &serde_json::json!({ "path": "/tmp/legacy_open.tessel" }),
        );
        assert_eq!(
            st.last_opened_path.as_deref(),
            Some(std::path::Path::new("/tmp/legacy_open.tessel"))
        );

        // Grouped `project` with top-level `action`
        st.record_project_tool_paths(
            &PlannedToolCall {
                name: "project".into(),
                arguments: serde_json::json!({ "action": "save" }),
            },
            &serde_json::json!({ "output_path": "/tmp/grouped_save.tessel" }),
        );
        assert_eq!(
            st.last_saved_path.as_deref(),
            Some(std::path::Path::new("/tmp/grouped_save.tessel"))
        );

        // Grouped `project` with nested `args.action`
        st.record_project_tool_paths(
            &PlannedToolCall {
                name: "project".into(),
                arguments: serde_json::json!({ "args": { "action": "open" } }),
            },
            &serde_json::json!({ "path": "/tmp/grouped_open.tessel" }),
        );
        assert_eq!(
            st.last_opened_path.as_deref(),
            Some(std::path::Path::new("/tmp/grouped_open.tessel"))
        );

        // Non-save/open action must not overwrite recorded paths
        st.record_project_tool_paths(
            &PlannedToolCall {
                name: "project".into(),
                arguments: serde_json::json!({ "action": "new" }),
            },
            &serde_json::json!({ "output_path": "/tmp/ignored.tessel", "path": "/tmp/ignored.tessel" }),
        );
        assert_eq!(
            st.last_saved_path.as_deref(),
            Some(std::path::Path::new("/tmp/grouped_save.tessel"))
        );
        assert_eq!(
            st.last_opened_path.as_deref(),
            Some(std::path::Path::new("/tmp/grouped_open.tessel"))
        );
    }
}
