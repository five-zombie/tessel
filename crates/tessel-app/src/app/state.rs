use std::sync::Arc;

use tessel_ai::LiveMcpServerHandle;
use tessel_core::{
    Command, GroupTypeFile, HistoryStack, NodeId, PixelCoord, SceneState, TwoLevelBvh,
    ViewRendererHelper, WalkthroughCharacterConfig, WalkthroughCharacterState,
};
use tessel_render::WalkthroughHelperVisual;

use crate::mcp_debounce::McpRedrawDebouncer;
use crate::settings::{load_api_key_from_keyring, load_or_create_mcp_token, AppPaths, AppSettings};
use crate::tabs::{NewProjectKind, TabId, TabManager, TabSession};
use crate::ui;

/// Viewport interaction, gizmo, navigation, and inline outliner editing state.
pub(super) struct InteractionState {
    pub(super) pixel_drag_start: Option<PixelCoord>,
    pub(super) gizmo_drag: Option<ui::viewport::GizmoDragState>,
    pub(super) gizmo_mode: tessel_render::TransformGizmoMode,
    pub(super) rotate_axis_mode: ui::viewport::RotateAxisMode,
    pub(super) show_transform_gizmo: bool,
    pub(super) outliner_rename: ui::inspector::OutlinerRenameState,
    pub(super) scene_gadget_drag: Option<ui::viewport::SceneGadgetDrag>,
    pub(super) selected_showcase_camera: Option<ui::viewport::ShowcaseCameraHandle>,
    pub(super) light_gizmo_selection: ui::viewport::LightGizmoSelection,
    pub(super) gadget_visibility: ui::viewport::ViewportGadgetVisibility,
    pub(super) interaction_tool: ui::viewport::ViewportInteractionTool,
    pub(super) free_view: bool,
    pub(super) pan_view: bool,
    pub(super) pan_axis_lock: tessel_render::PanAxisLock,
    pub(super) walk_view: bool,
}

/// Modal dialogs, popups, pending confirmations, and transient error banners.
pub(super) struct DialogState {
    pub(super) export_dialog: ui::export_dialog::ExportDialogState,
    pub(super) converter_dialog: ui::converter_dialog::ConverterDialogState,
    pub(super) settings_dialog: ui::settings_dialog::SettingsDialogState,
    pub(super) mcp_dialog: ui::mcp_dialog::McpDialogState,
    pub(super) pixel_preview: ui::pixel_preview::PixelPreviewState,
    pub(super) ai_state: ui::inspector::DirectAiUiState,
    pub(super) command_palette: ui::command_palette::CommandPaletteState,
    pub(super) quick_start: ui::quick_start::QuickStartState,
    pub(super) about_open: bool,
    pub(super) shortcuts_open: bool,
    pub(super) confirm_new_project: bool,
    pub(super) new_project_kind: NewProjectKind,
    pub(super) pending_new_project: Option<NewProjectKind>,
    pub(super) pending_mode_switch: Option<PendingModeSwitch>,
    pub(super) pending_quick_start_confirm: Option<ui::quick_start::QuickStartAction>,
    pub(super) pending_close_tab: Option<TabId>,
    pub(super) confirm_exit: bool,
    pub(super) pending_save_and_quit: bool,
    pub(super) quit_confirmed: bool,
    pub(super) last_error: Option<String>,
}

/// View Renderer walkthrough physics, gait animation, camera mode, and look-dev overrides.
pub(super) struct WalkthroughState {
    pub(super) bvh: TwoLevelBvh,
    pub(super) character: Option<WalkthroughCharacterState>,
    pub(super) camera_view: ui::view_renderer_bar::WalkthroughCameraView,
    pub(super) pointer_lock: bool,
    pub(super) helper_visual: WalkthroughHelperVisual,
    pub(super) look_dev: ui::view_renderer_bar::ViewRendererLookDev,
    pub(super) walk_phase: f32,
    pub(super) walk_blend: f32,
    pub(super) gait_mode: tessel_core::math::GaitMode,
    pub(super) third_person_distance: f32,
    pub(super) character_preset: ui::view_renderer_bar::WalkthroughCharacterPreset,
    pub(super) character_config: WalkthroughCharacterConfig,
}

/// Live HTTP MCP server handle, bearer token, and redraw debouncer.
pub(super) struct LiveMcpState {
    pub(super) token: String,
    pub(super) server: Option<LiveMcpServerHandle>,
    pub(super) debouncer: McpRedrawDebouncer,
}

pub(super) struct StudioState {
    pub(super) tabs: TabManager,
    pub(super) interaction: InteractionState,
    pub(super) dialogs: DialogState,
    pub(super) walkthrough: WalkthroughState,
    pub(super) paths: AppPaths,
    pub(super) settings: AppSettings,
    pub(super) mcp: LiveMcpState,
    pub(super) jobs: BackgroundJobs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PendingModeSwitch {
    pub(super) target_kind: NewProjectKind,
}

pub(super) fn is_canvas_mode(mode: tessel_core::AppMode) -> bool {
    NewProjectKind::from_app_mode(mode).is_some()
}

pub(super) fn should_confirm_discard(
    scene: &SceneState,
    has_unsaved_changes: bool,
    has_saved_file: bool,
) -> bool {
    scene.has_authored_content() || has_unsaved_changes || has_saved_file
}

pub(super) struct ModeSwitchContext<'a> {
    pub(super) scene: &'a mut SceneState,
    pub(super) history: &'a mut HistoryStack,
    pub(super) character_origin: &'a mut NewProjectKind,
    pub(super) pending: &'a mut Option<PendingModeSwitch>,
    pub(super) pending_new_project: &'a mut Option<NewProjectKind>,
    pub(super) has_unsaved_changes: bool,
    pub(super) has_saved_file: bool,
}

/// Routes mode switches across canvas modes and Character mode without losing unsaved work.
pub(super) fn request_mode_switch(
    ctx: ModeSwitchContext<'_>,
    target_mode: tessel_core::AppMode,
) -> Result<(), String> {
    let ModeSwitchContext {
        scene,
        history,
        character_origin,
        pending,
        pending_new_project,
        has_unsaved_changes,
        has_saved_file,
    } = ctx;
    if scene.active_mode == target_mode {
        *pending = None;
        return Ok(());
    }
    if is_canvas_mode(scene.active_mode) {
        *character_origin = crate::tabs::infer_canvas_origin(scene);
    }
    if let Some(target_kind) = NewProjectKind::from_app_mode(target_mode) {
        let returning_to_origin_poly =
            target_mode == tessel_core::AppMode::Poly && character_origin.is_poly();
        let matches_origin = target_kind == *character_origin || returning_to_origin_poly;
        let must_start_new_project = is_canvas_mode(scene.active_mode) || !matches_origin;
        if must_start_new_project {
            if should_confirm_discard(scene, has_unsaved_changes, has_saved_file) {
                *pending = Some(PendingModeSwitch { target_kind });
            } else {
                *pending = None;
                *pending_new_project = Some(target_kind);
            }
            return Ok(());
        }
    }
    *pending = None;
    history
        .execute(scene, Command::SetMode(target_mode))
        .map_err(|e| format!("Mode switch failed: {e}"))
}

pub(super) enum SaveJobOutcome {
    Saved {
        tab_id: TabId,
        path: std::path::PathBuf,
        kind: tessel_io::BundleKind,
        revision: u64,
        generation: u64,
        save_and_quit: bool,
        result: Result<(), String>,
    },
    Cancelled {
        save_and_quit: bool,
    },
}

pub(super) enum OpenBundleError {
    Legacy { schema_version: u32 },
    Other(String),
}

pub(super) type ImportStudioModuleJobResult = Option<(
    TabId,
    u64,
    std::path::PathBuf,
    Result<tessel_io::PreparedModuleImport, String>,
)>;
pub(super) type ImportMeshJobResult = Option<(
    TabId,
    u64,
    std::path::PathBuf,
    Result<(String, tessel_core::PolyMesh), String>,
)>;
pub(super) type ImportVoxJobResult = Option<(
    TabId,
    u64,
    std::path::PathBuf,
    Result<(String, tessel_core::VoxelVolume, tessel_core::Palette), String>,
)>;
pub(super) type OpenProjectJobResult = Option<(
    std::path::PathBuf,
    Result<tessel_io::LoadedBundle, OpenBundleError>,
)>;
pub(super) type ImportRigJobResult = Option<(
    TabId,
    u64,
    std::path::PathBuf,
    Result<tessel_core::CharacterRig, String>,
)>;
pub(super) type ExportRigJobResult = Option<(std::path::PathBuf, Result<(), String>)>;

#[derive(Default)]
pub(super) struct BackgroundJobs {
    pub(super) import_studio_module: ui::AsyncJobSlot<ImportStudioModuleJobResult>,
    pub(super) import_mesh: ui::AsyncJobSlot<ImportMeshJobResult>,
    pub(super) import_vox: ui::AsyncJobSlot<ImportVoxJobResult>,
    pub(super) open_project: ui::AsyncJobSlot<OpenProjectJobResult>,
    pub(super) save_project: ui::AsyncJobSlot<Option<SaveJobOutcome>>,
    pub(super) standard_export: ui::AsyncJobSlot<Result<String, String>>,
    pub(super) viewport_screenshot: ui::AsyncJobSlot<Result<String, String>>,
    pub(super) turntable_gif: ui::AsyncJobSlot<Result<String, String>>,
    pub(super) sprite_sheet: ui::AsyncJobSlot<Result<String, String>>,
    pub(super) import_rig: ui::AsyncJobSlot<ImportRigJobResult>,
    pub(super) export_rig: ui::AsyncJobSlot<ExportRigJobResult>,
    pub(super) browse_converter_files: ui::AsyncJobSlot<Option<Vec<std::path::PathBuf>>>,
    pub(super) browse_converter_output_dir: ui::AsyncJobSlot<Option<std::path::PathBuf>>,
    pub(super) convert_legacy: ui::AsyncJobSlot<Vec<ui::converter_dialog::ConverterFileOutcome>>,
}

impl BackgroundJobs {
    pub(super) fn any_busy(&self) -> bool {
        self.import_studio_module.is_busy()
            || self.import_mesh.is_busy()
            || self.import_vox.is_busy()
            || self.open_project.is_busy()
            || self.save_project.is_busy()
            || self.standard_export.is_busy()
            || self.viewport_screenshot.is_busy()
            || self.turntable_gif.is_busy()
            || self.sprite_sheet.is_busy()
            || self.import_rig.is_busy()
            || self.export_rig.is_busy()
            || self.browse_converter_files.is_busy()
            || self.browse_converter_output_dir.is_busy()
            || self.convert_legacy.is_busy()
    }
}

pub(super) fn load_project_or_detect_legacy(
    path: &std::path::Path,
) -> Result<tessel_io::LoadedBundle, OpenBundleError> {
    match tessel_io::load_modular_bundle(path) {
        Ok(bundle) => Ok(bundle),
        Err(tessel_io::IoError::LegacyFormatRequiresConverter { schema_version }) => {
            Err(OpenBundleError::Legacy { schema_version })
        }
        Err(err) => Err(OpenBundleError::Other(err.to_string())),
    }
}

pub(super) fn normalize_bundle_save_path(
    path: std::path::PathBuf,
    kind: tessel_io::BundleKind,
) -> std::path::PathBuf {
    let expected = match kind {
        tessel_io::BundleKind::Asset => "tessel",
        tessel_io::BundleKind::Studio => "tesselstudio",
    };
    let matches_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(expected));
    if matches_ext {
        path
    } else {
        path.with_extension(expected)
    }
}

pub(super) fn prepare_scene_for_bundle_save(scene: &mut SceneState, kind: tessel_io::BundleKind) {
    if kind != tessel_io::BundleKind::Studio {
        return;
    }
    scene.studio_workspace = true;
    if !scene.render_refs.is_empty() || scene.nodes.is_empty() {
        return;
    }
    let has_pixel = !scene.pixel_canvases.is_empty();
    let has_voxel = !scene.voxel_volumes.is_empty();
    let has_poly = !scene.lowpoly_meshes.is_empty();
    let active_poly_tier = scene.single_asset_type_file();
    let inferred = if has_poly || scene.character_rig.is_some() {
        let max_tris = scene
            .lowpoly_meshes
            .values()
            .map(|m| m.triangle_count())
            .max()
            .unwrap_or(0);
        let tier_by_tris = if max_tris <= GroupTypeFile::LowPoly.max_triangles_per_mesh() {
            GroupTypeFile::LowPoly
        } else if max_tris <= GroupTypeFile::LowMidPoly.max_triangles_per_mesh() {
            GroupTypeFile::LowMidPoly
        } else if max_tris <= GroupTypeFile::MidPoly.max_triangles_per_mesh() {
            GroupTypeFile::MidPoly
        } else {
            GroupTypeFile::MidHighPoly
        };
        if active_poly_tier.is_poly()
            && active_poly_tier.max_triangles_per_mesh() >= tier_by_tris.max_triangles_per_mesh()
        {
            active_poly_tier
        } else {
            tier_by_tris
        }
    } else if has_voxel {
        GroupTypeFile::Voxel
    } else if has_pixel {
        GroupTypeFile::Pixel
    } else {
        match scene.active_mode {
            tessel_core::AppMode::Pixel => GroupTypeFile::Pixel,
            tessel_core::AppMode::Voxel => GroupTypeFile::Voxel,
            tessel_core::AppMode::Poly | tessel_core::AppMode::Character => {
                if active_poly_tier.is_poly() {
                    active_poly_tier
                } else {
                    GroupTypeFile::LowPoly
                }
            }
        }
    };
    let _ = tessel_core::wrap_scene_into_studio_main_child(scene, "main", "items", inferred);
}

/// Resolves the active reference-plane sandbox root directory (`DP-01`).
pub(super) fn active_reference_plane_root(
    tab: &TabSession,
    workspaces: &[tessel_io::WorkspaceEntry],
    export_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    if let Some(parent) = tab
        .file_path()
        .and_then(|p| p.parent())
        .filter(|p| !p.as_os_str().is_empty())
    {
        return Some(parent.to_path_buf());
    }
    if let Some(ws_id) = tab.workspace_id() {
        if let Some(ws) = workspaces.iter().find(|w| w.id == ws_id) {
            if !ws.root_dir.as_os_str().is_empty() {
                return Some(ws.root_dir.clone());
            }
        }
    }
    if !export_dir.as_os_str().is_empty() {
        return Some(export_dir.to_path_buf());
    }
    None
}

pub(super) fn save_scene_bundle_to_path(
    path: &std::path::Path,
    kind: tessel_io::BundleKind,
    scene: &SceneState,
    thumb: Option<&[u8]>,
) -> Result<tessel_io::BundleSaveReport, String> {
    let mut prepared = scene.clone();
    prepare_scene_for_bundle_save(&mut prepared, kind);
    let mut opts = if kind == tessel_io::BundleKind::Studio {
        tessel_io::SaveBundleOptions::incremental_dirty_only()
    } else {
        tessel_io::SaveBundleOptions::default()
    };
    if let Some(png) = thumb {
        opts = opts.with_thumbnail(png.to_vec());
    }
    tessel_io::save_modular_bundle(path, kind, &prepared, &opts).map_err(|e| e.to_string())
}

pub(super) fn write_bytes_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    tessel_io::write_file_bytes_atomic(path, bytes).map_err(|e| e.to_string())
}

pub(super) fn resolve_studio_import_placement(
    scene: &SceneState,
    checked_groups: &std::collections::BTreeSet<NodeId>,
) -> tessel_io::ContextualGroupPlacement {
    if scene.selected_node.is_none() && checked_groups.len() == 1 {
        if let Some(&gid) = checked_groups.iter().next() {
            if let Some(gp) = scene.group_path_for_node(gid) {
                if let Some(main_gp) = gp.studio_main_group() {
                    return tessel_io::ContextualGroupPlacement::ChildOf(main_gp);
                }
            }
        }
    }
    tessel_io::ContextualGroupPlacement::Auto
}

pub(super) fn handle_dropped_files(ctx: &egui::Context, studio: &mut StudioState) -> bool {
    let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .filter_map(|f| f.path.clone())
            .collect()
    });
    if dropped.is_empty() {
        return false;
    }

    if studio.dialogs.converter_dialog.open {
        let legacy_paths: Vec<std::path::PathBuf> = dropped
            .into_iter()
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("tessel"))
            })
            .collect();
        if !legacy_paths.is_empty() {
            studio
                .dialogs
                .converter_dialog
                .add_source_paths(legacy_paths);
            return true;
        }
        return false;
    }

    if !studio.tabs.active().is_studio_workspace()
        || studio.tabs.active().scene.is_view_renderer_locked()
    {
        return false;
    }

    let mut changed = false;
    let checked_groups = studio.interaction.outliner_rename.checked_groups.clone();
    for path in dropped {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if (path.is_dir() && ext == "tessel")
            || (path.is_file() && matches!(ext.as_str(), "glb" | "obj"))
        {
            let tab = studio.tabs.active_mut();
            let placement = resolve_studio_import_placement(&tab.scene, &checked_groups);
            let opts = tessel_io::ModuleImportOptions {
                target: tessel_io::ModuleImportTarget::Studio,
                placement,
                ..tessel_io::ModuleImportOptions::default()
            };
            match tessel_io::prepare_module_import(&tab.scene, &path, &opts) {
                Ok(prepared) => {
                    if let Err(err) = tab.history.execute(&mut tab.scene, prepared.command) {
                        let msg = format!("Drop import failed ({}): {err}", path.display());
                        tracing::error!("{msg}");
                        studio.dialogs.last_error = Some(msg);
                    }
                    changed = true;
                }
                Err(err) => {
                    let msg = format!("Drop import failed ({}): {err}", path.display());
                    tracing::error!("{msg}");
                    studio.dialogs.last_error = Some(msg);
                    changed = true;
                }
            }
        } else if path.is_file() && ext == "tessel" {
            studio.dialogs.converter_dialog.add_source_paths(vec![path]);
            studio.dialogs.converter_dialog.open_batch_dialog();
            changed = true;
        }
    }
    changed
}

pub(super) struct GaitStepInput {
    pub(super) current_phase_rad: f32,
    pub(super) current_blend: f32,
    pub(super) moved_dist: f32,
    pub(super) dt: f32,
    pub(super) grounded: bool,
    pub(super) character_height_m: f32,
    pub(super) walk_speed_mps: f32,
    pub(super) gravity: f32,
}

/// Advances walkthrough character gait phase (`radians`) and blend (`0..=1`) using Phase M5
/// Froude-number gait classification and distance-driven phase (`delta_phi = (v * dt) / L_stride`).
pub(super) fn advance_walkthrough_gait_state(
    input: GaitStepInput,
) -> (f32, f32, tessel_core::math::GaitMode) {
    let leg_length_m = (input.character_height_m * 0.52).clamp(0.25, 2.5);
    let dt_safe = input.dt.max(1e-3);
    let speed = if input.grounded && input.moved_dist > 1e-4 {
        input.moved_dist / dt_safe
    } else {
        0.0
    };
    let mode = if input.grounded && input.moved_dist > 1e-4 {
        tessel_core::math::classify_gait_by_froude(speed, leg_length_m, input.gravity)
    } else {
        tessel_core::math::GaitMode::Idle
    };

    let is_moving =
        input.grounded && input.moved_dist > 1e-4 && mode != tessel_core::math::GaitMode::Idle;
    let next_phase_rad = if is_moving {
        let stride = tessel_core::math::rational_stride_length_m(
            tessel_core::math::AnatomySpecies::Humanoid,
            mode,
            leg_length_m,
        );
        let norm_prev = (input.current_phase_rad / std::f32::consts::TAU).rem_euclid(1.0);
        let norm_next =
            tessel_core::math::advance_distance_driven_phase(norm_prev, speed, dt_safe, stride);
        norm_next * std::f32::consts::TAU
    } else {
        input.current_phase_rad
    };

    let target_blend = if is_moving {
        let mode_gain = match mode {
            tessel_core::math::GaitMode::Idle => 0.0,
            tessel_core::math::GaitMode::Walk => 0.65,
            tessel_core::math::GaitMode::JogTrot => 0.85,
            tessel_core::math::GaitMode::SprintGallop => 1.0,
        };
        ((speed / input.walk_speed_mps.max(0.5)).clamp(0.35, 1.0) * mode_gain).clamp(0.30, 1.0)
    } else {
        0.0
    };

    let blend_alpha = (1.0 - (-12.0 * input.dt.max(0.0)).exp()).clamp(0.0, 1.0);
    let mut next_blend = input.current_blend + (target_blend - input.current_blend) * blend_alpha;
    if next_blend < 0.005 && target_blend == 0.0 {
        next_blend = 0.0;
    }

    (next_phase_rad, next_blend, mode)
}

impl StudioState {
    pub(super) fn replace_scene(
        &mut self,
        scene: SceneState,
        history: HistoryStack,
        clear_recovery: bool,
    ) {
        self.tabs
            .active_mut()
            .replace_scene(scene, history, clear_recovery);
        self.reset_transient_ui_state();
        self.dialogs.new_project_kind = self.tabs.active().inferred_project_kind();
        if clear_recovery {
            self.dialogs.quick_start.has_recovery =
                self.tabs.active().project_files.has_recovery_snapshot();
        }
    }

    pub(super) fn sync_after_external_scene_replace(&mut self) {
        self.tabs.active_mut().sync_after_external_scene_replace();
        self.reset_transient_ui_state();
        self.dialogs.new_project_kind = self.tabs.active().inferred_project_kind();
        self.dialogs.quick_start.has_recovery =
            self.tabs.active().project_files.has_recovery_snapshot();
    }

    pub(super) fn finalize_active_tab_interactions(&mut self, ctx: Option<&egui::Context>) {
        let tab = self.tabs.active_mut();
        ui::viewport::cancel_gizmo_drag(&mut tab.scene, &mut self.interaction.gizmo_drag);
        ui::viewport::cancel_scene_gadget_drag(
            &mut tab.scene,
            &mut tab.showcase_camera,
            &mut self.interaction.scene_gadget_drag,
        );
        self.interaction.pixel_drag_start = None;
        if let Some(egui_ctx) = ctx {
            ui::viewport::cancel_poly_tool_drag(egui_ctx, &mut tab.scene);
            ui::flush_debounced_commands(egui_ctx, &mut tab.history, &mut tab.scene);
        }
    }

    pub(super) fn close_tab_cleanly(&mut self, id: TabId, ctx: Option<&egui::Context>) {
        let was_active = self.tabs.active_id() == id;
        if was_active {
            self.finalize_active_tab_interactions(ctx);
        }
        self.dialogs.ai_state.cancel_if_bound_to_tab(id);
        if self.tabs.close_tab(id) && was_active {
            self.reset_transient_ui_state();
            self.dialogs.new_project_kind = self.tabs.active().inferred_project_kind();
        }
    }

    pub(super) fn switch_to_tab(&mut self, id: TabId, ctx: Option<&egui::Context>) -> bool {
        if self.tabs.active_id() == id {
            return false;
        }
        self.sync_active_gui_walkthrough_to_session();
        self.finalize_active_tab_interactions(ctx);
        if !self.tabs.select_tab(id) {
            return false;
        }
        self.reset_transient_ui_state();
        self.restore_active_tab_walkthrough_from_session();
        self.dialogs.new_project_kind = self.tabs.active().inferred_project_kind();
        true
    }

    pub(super) fn reset_transient_ui_state(&mut self) {
        self.interaction.pixel_drag_start = None;
        self.interaction.gizmo_drag = None;
        self.interaction.gizmo_mode = tessel_render::TransformGizmoMode::Move;
        self.interaction.rotate_axis_mode = ui::viewport::RotateAxisMode::Free;
        self.interaction.show_transform_gizmo = true;
        self.interaction.outliner_rename.clear();
        self.interaction.scene_gadget_drag = None;
        self.interaction.selected_showcase_camera = None;
        self.interaction.light_gizmo_selection = ui::viewport::LightGizmoSelection::default();
        self.interaction.interaction_tool = ui::viewport::ViewportInteractionTool::Select;
        self.interaction.free_view = false;
        self.interaction.pan_view = false;
        self.interaction.pan_axis_lock = tessel_render::PanAxisLock::Free;
        self.interaction.walk_view = false;
        self.dialogs.export_dialog.status_message = None;
        self.dialogs.export_dialog.turntable_clip = None;
        self.dialogs.shortcuts_open = false;
        self.dialogs.about_open = false;
        self.dialogs.command_palette.open = false;
        self.dialogs.command_palette.query.clear();
        self.dialogs.command_palette.selected_index = 0;
        self.dialogs.confirm_exit = false;
        self.dialogs.confirm_new_project = false;
        self.dialogs.pending_new_project = None;
        self.dialogs.pending_mode_switch = None;
        self.dialogs.pending_quick_start_confirm = None;
        self.dialogs.pending_close_tab = None;
        self.walkthrough.character = None;
        self.walkthrough.camera_view = ui::view_renderer_bar::WalkthroughCameraView::ThirdPerson;
        self.walkthrough.pointer_lock = false;
    }

    pub(super) fn open_loaded_bundle_in_gui(
        &mut self,
        path: std::path::PathBuf,
        bundle: tessel_io::LoadedBundle,
        ctx: Option<&egui::Context>,
    ) {
        self.finalize_active_tab_interactions(ctx);
        let ws_id = crate::tabs::workspace_for_path(&path, &self.settings.workspaces);
        match self
            .tabs
            .open_bundle_in_tab(ws_id, path.clone(), bundle.kind, bundle.scene)
        {
            Ok(_) => {
                self.dialogs.quick_start.open = false;
                self.reset_transient_ui_state();
                self.dialogs.new_project_kind = self.tabs.active().inferred_project_kind();
                self.settings.record_recent_project(path);
                if let Err(err) = self.settings.save(&self.paths) {
                    tracing::error!("{err}");
                    self.dialogs.last_error = Some(err.to_string());
                }
            }
            Err(err) => {
                self.dialogs.last_error = Some(err);
            }
        }
    }

    pub(super) fn active_view_renderer_workspace_kind(
        &self,
    ) -> ui::view_renderer_bar::ViewRendererWorkspaceKind {
        let tab = self.tabs.active();
        if tab.is_studio_workspace() {
            ui::view_renderer_bar::ViewRendererWorkspaceKind::Studio
        } else if tab.scene.active_mode == tessel_core::AppMode::Voxel {
            ui::view_renderer_bar::ViewRendererWorkspaceKind::VoxelStandalone
        } else {
            ui::view_renderer_bar::ViewRendererWorkspaceKind::Standard3D
        }
    }

    pub(super) fn toggle_preview_or_view_renderer(&mut self, ctx: Option<&egui::Context>) {
        let tab = self.tabs.active();
        if !tab.is_studio_workspace() && tab.scene.active_mode == tessel_core::AppMode::Pixel {
            self.dialogs.pixel_preview.open = !self.dialogs.pixel_preview.open;
        } else {
            let currently_active = tab.scene.view_renderer.active;
            self.set_view_renderer_mode(!currently_active, None, ctx);
        }
    }

    pub(super) fn set_view_renderer_mode(
        &mut self,
        active: bool,
        helper: Option<ViewRendererHelper>,
        ctx: Option<&egui::Context>,
    ) {
        self.finalize_active_tab_interactions(ctx);
        let tab = self.tabs.active_mut();
        let was_active = tab.scene.view_renderer.active;
        let next_helper = helper.unwrap_or(tab.scene.view_renderer.active_helper);
        if let Err(err) = tab.history.execute(
            &mut tab.scene,
            Command::SetViewRenderer {
                active,
                helper: Some(next_helper),
            },
        ) {
            self.dialogs.last_error = Some(format!("View Renderer switch failed: {err}"));
            return;
        }
        if active {
            let ws_kind = self.active_view_renderer_workspace_kind();
            if !was_active {
                self.walkthrough.helper_visual = ws_kind.default_helper_visual();
                let tab_ref = self.tabs.active();
                self.walkthrough.look_dev = ui::view_renderer_bar::ViewRendererLookDev {
                    sun_azimuth: tab_ref.scene.light_azimuth,
                    sun_elevation: tab_ref.scene.light_elevation,
                    shadow_preview: !tab_ref.scene.draft_mode,
                };
            } else if ws_kind == ui::view_renderer_bar::ViewRendererWorkspaceKind::VoxelStandalone
                && self.walkthrough.helper_visual == WalkthroughHelperVisual::HumanClay
            {
                self.walkthrough.helper_visual = WalkthroughHelperVisual::VoxelCharacter;
            }
            let tab = self.tabs.active_mut();
            self.interaction.free_view = true;
            self.interaction.pan_view = false;
            self.interaction.walk_view = false;
            self.interaction.selected_showcase_camera = None;
            self.interaction.light_gizmo_selection = ui::viewport::LightGizmoSelection::default();
            self.interaction.interaction_tool = ui::viewport::ViewportInteractionTool::Select;
            tab.scene.lowpoly_paint_mode = false;
            tab.scene.sculpt_mode = false;
            tab.scene.weight_paint_mode = false;
            self.walkthrough.bvh.sync(&tab.scene);
            if next_helper == ViewRendererHelper::SpawnCharacterHelper {
                if tab.camera_3d.distance > 1.0 {
                    self.walkthrough.third_person_distance = tab.camera_3d.distance;
                }
                let target = tab.camera_3d.target;
                let yaw = tab.camera_3d.yaw;
                let spawned = tessel_core::spawn_walkthrough_character(
                    &tab.scene,
                    &self.walkthrough.bvh,
                    [target.x, target.z],
                    target.y,
                    yaw,
                    self.walkthrough.character_config,
                );
                ui::view_renderer_bar::apply_walkthrough_camera_pose(
                    &mut tab.camera_3d,
                    &spawned,
                    self.walkthrough.camera_view,
                );
                self.walkthrough.character = Some(spawned);
                self.sync_active_gui_walkthrough_to_session();
            } else {
                if self.walkthrough.camera_view
                    == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
                {
                    tab.camera_3d
                        .set_distance(self.walkthrough.third_person_distance.max(2.0));
                }
                self.walkthrough.character = None;
                self.walkthrough.pointer_lock = false;
            }
        } else {
            if self.walkthrough.camera_view
                == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
            {
                tab.camera_3d
                    .set_distance(self.walkthrough.third_person_distance.max(2.0));
            }
            self.walkthrough.character = None;
            self.walkthrough.pointer_lock = false;
            self.interaction.free_view = false;
        }
    }

    pub(super) fn set_walkthrough_camera_view(
        &mut self,
        next_view: ui::view_renderer_bar::WalkthroughCameraView,
    ) {
        if self.walkthrough.camera_view == next_view {
            return;
        }
        let tab = self.tabs.active_mut();
        match next_view {
            ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye => {
                if tab.camera_3d.distance > 0.8 {
                    self.walkthrough.third_person_distance = tab.camera_3d.distance;
                }
            }
            ui::view_renderer_bar::WalkthroughCameraView::ThirdPerson => {
                self.walkthrough.pointer_lock = false;
                tab.camera_3d
                    .set_distance(self.walkthrough.third_person_distance.max(2.5));
            }
        }
        self.walkthrough.camera_view = next_view;
        tab.camera_3d_target = None;
        if let Some(ch) = self.walkthrough.character.as_ref() {
            ui::view_renderer_bar::apply_walkthrough_camera_pose(
                &mut tab.camera_3d,
                ch,
                self.walkthrough.camera_view,
            );
        }
    }

    pub(super) fn respawn_walkthrough_character(&mut self) {
        let tab = self.tabs.active_mut();
        self.walkthrough.bvh.sync(&tab.scene);
        let target = tab.camera_3d.target;
        let yaw = tab.camera_3d.yaw;
        let spawned = tessel_core::spawn_walkthrough_character(
            &tab.scene,
            &self.walkthrough.bvh,
            [target.x, target.z],
            target.y,
            yaw,
            self.walkthrough.character_config,
        );
        ui::view_renderer_bar::apply_walkthrough_camera_pose(
            &mut tab.camera_3d,
            &spawned,
            self.walkthrough.camera_view,
        );
        self.walkthrough.character = Some(spawned);
        self.walkthrough.walk_phase = 0.0;
        self.walkthrough.walk_blend = 0.0;
        self.walkthrough.gait_mode = tessel_core::math::GaitMode::Idle;
        self.sync_active_gui_walkthrough_to_session();
    }

    /// Pushes the active GUI walkthrough capsule state and camera pitch into the active tab's
    /// persistent MCP [`tessel_ai::WalkthroughSessionStore`] (`WT3`).
    pub(super) fn sync_active_gui_walkthrough_to_session(&mut self) {
        let Some(gui_ch) = self.walkthrough.character else {
            return;
        };
        let tab = self.tabs.active();
        let owner_ws = tab.workspace_id();
        let pitch_deg = tab.camera_3d.pitch.to_degrees().clamp(
            tessel_ai::walkthrough_session::WALKTHROUGH_MIN_PITCH_DEG,
            tessel_ai::walkthrough_session::WALKTHROUGH_MAX_PITCH_DEG,
        );
        let mut guard = tab
            .mcp_walkthrough_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let session = guard.get_or_default_mut(owner_ws);
        let prev_height = session.character.map(|c| c.config.height);
        if !session.crouching
            || prev_height.is_some_and(|h| (h - gui_ch.config.height).abs() > 1e-3)
        {
            session.crouching = false;
            session.standing_height_m = gui_ch.config.height;
            session.standing_eye_height_ratio = gui_ch.config.eye_height_ratio;
        }
        session.character = Some(gui_ch);
        if pitch_deg.is_finite() {
            session.pitch_deg = pitch_deg;
        }
    }

    /// Captures a lightweight snapshot of the active tab's walkthrough session before an MCP call
    /// so post-dispatch sync can detect whether a walkthrough or batch call updated the capsule.
    pub(super) fn snapshot_active_walkthrough_session(
        &self,
    ) -> Option<(WalkthroughCharacterState, f32, bool)> {
        let tab = self.tabs.active();
        let owner_ws = tab.workspace_id();
        let guard = tab
            .mcp_walkthrough_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let session = guard.get(owner_ws)?;
        let ch = session.character?;
        Some((ch, session.pitch_deg, session.crouching))
    }

    /// Restores the live GUI walkthrough capsule when switching back to a tab that already has
    /// `View Renderer -> Spawn Character Helper` active (`WT3`).
    fn restore_active_tab_walkthrough_from_session(&mut self) {
        let vr = self.tabs.active().scene.view_renderer;
        if !vr.active || vr.active_helper != ViewRendererHelper::SpawnCharacterHelper {
            return;
        }
        self.interaction.free_view = true;
        let tab = self.tabs.active();
        let owner_ws = tab.workspace_id();
        let restored = {
            let guard = tab
                .mcp_walkthrough_sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.get(owner_ws).and_then(|s| {
                s.character.map(|ch| {
                    (
                        ch,
                        s.crouching,
                        s.standing_height_m,
                        s.standing_eye_height_ratio,
                    )
                })
            })
        };
        if let Some((ch, crouching, standing_h, standing_eye_ratio)) = restored {
            self.walkthrough.bvh.sync(&self.tabs.active().scene);
            self.walkthrough.character = Some(ch);
            self.apply_standing_walkthrough_config(
                ch.config,
                crouching,
                standing_h,
                standing_eye_ratio,
            );
        }
    }

    fn apply_standing_walkthrough_config(
        &mut self,
        active_cfg: WalkthroughCharacterConfig,
        crouching: bool,
        standing_height_m: f32,
        standing_eye_height_ratio: f32,
    ) {
        let mut standing_cfg = active_cfg;
        if crouching {
            standing_cfg.height = standing_height_m;
            standing_cfg.eye_height_ratio = standing_eye_height_ratio;
        }
        let standing_cfg = standing_cfg.sanitized();
        let preset_cfg = self
            .walkthrough
            .character_preset
            .apply_to(self.walkthrough.character_config);
        if (standing_cfg.height - preset_cfg.height).abs() > 1e-3
            || (standing_cfg.radius - preset_cfg.radius).abs() > 1e-3
            || (standing_cfg.step_up_height - preset_cfg.step_up_height).abs() > 1e-3
        {
            self.walkthrough.character_preset =
                ui::view_renderer_bar::WalkthroughCharacterPreset::Custom;
        }
        self.walkthrough.character_config = standing_cfg;
    }

    /// Synchronizes MCP View Renderer and walkthrough capsule updates back into the active GUI
    /// `WalkthroughState` and `camera_3d`. Returns `true` when the viewport should redraw (`WT3`).
    pub(super) fn sync_active_mcp_walkthrough_to_gui(
        &mut self,
        call_name: &str,
        prev_vr: tessel_core::ViewRendererState,
        prev_session_snap: Option<(WalkthroughCharacterState, f32, bool)>,
    ) -> bool {
        let mut changed = false;
        let cur_vr = self.tabs.active().scene.view_renderer;
        let vr_changed = cur_vr != prev_vr;

        if vr_changed {
            if cur_vr.active {
                let ws_kind = self.active_view_renderer_workspace_kind();
                if !prev_vr.active {
                    self.walkthrough.helper_visual = ws_kind.default_helper_visual();
                    let tab_ref = self.tabs.active();
                    self.walkthrough.look_dev = ui::view_renderer_bar::ViewRendererLookDev {
                        sun_azimuth: tab_ref.scene.light_azimuth,
                        sun_elevation: tab_ref.scene.light_elevation,
                        shadow_preview: !tab_ref.scene.draft_mode,
                    };
                } else if ws_kind
                    == ui::view_renderer_bar::ViewRendererWorkspaceKind::VoxelStandalone
                    && self.walkthrough.helper_visual == WalkthroughHelperVisual::HumanClay
                {
                    self.walkthrough.helper_visual = WalkthroughHelperVisual::VoxelCharacter;
                }
                self.interaction.free_view = true;
                self.interaction.pan_view = false;
                self.interaction.walk_view = false;
                self.interaction.selected_showcase_camera = None;
                self.interaction.light_gizmo_selection =
                    ui::viewport::LightGizmoSelection::default();
                self.interaction.interaction_tool = ui::viewport::ViewportInteractionTool::Select;
                {
                    let tab = self.tabs.active_mut();
                    tab.scene.lowpoly_paint_mode = false;
                    tab.scene.sculpt_mode = false;
                    tab.scene.weight_paint_mode = false;
                }
                self.walkthrough.bvh.sync(&self.tabs.active().scene);
                if cur_vr.active_helper == ViewRendererHelper::SpawnCharacterHelper {
                    let existing_session_char = {
                        let tab = self.tabs.active();
                        let owner_ws = tab.workspace_id();
                        let guard = tab
                            .mcp_walkthrough_sessions
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.get(owner_ws).and_then(|s| s.character)
                    };
                    if existing_session_char.is_none() {
                        let tab = self.tabs.active_mut();
                        if tab.camera_3d.distance > 1.0 {
                            self.walkthrough.third_person_distance = tab.camera_3d.distance;
                        }
                        let target = tab.camera_3d.target;
                        let yaw = tab.camera_3d.yaw;
                        let spawned = tessel_core::spawn_walkthrough_character(
                            &tab.scene,
                            &self.walkthrough.bvh,
                            [target.x, target.z],
                            target.y,
                            yaw,
                            self.walkthrough.character_config,
                        );
                        ui::view_renderer_bar::apply_walkthrough_camera_pose(
                            &mut tab.camera_3d,
                            &spawned,
                            self.walkthrough.camera_view,
                        );
                        tab.camera_3d_target = None;
                        self.walkthrough.character = Some(spawned);
                        self.sync_active_gui_walkthrough_to_session();
                    }
                } else {
                    if self.walkthrough.camera_view
                        == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
                    {
                        self.tabs
                            .active_mut()
                            .camera_3d
                            .set_distance(self.walkthrough.third_person_distance.max(2.0));
                    }
                    self.walkthrough.character = None;
                    self.walkthrough.pointer_lock = false;
                }
            } else {
                if self.walkthrough.camera_view
                    == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
                {
                    self.tabs
                        .active_mut()
                        .camera_3d
                        .set_distance(self.walkthrough.third_person_distance.max(2.0));
                }
                self.walkthrough.character = None;
                self.walkthrough.pointer_lock = false;
                self.interaction.free_view = false;
            }
            changed = true;
        }

        let session_data = {
            let tab = self.tabs.active();
            let owner_ws = tab.workspace_id();
            let guard = tab
                .mcp_walkthrough_sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.get(owner_ws).and_then(|s| {
                s.character.map(|ch| {
                    (
                        ch,
                        s.pitch_deg,
                        s.crouching,
                        s.standing_height_m,
                        s.standing_eye_height_ratio,
                    )
                })
            })
        };

        let Some((next_ch, pitch_deg, crouching, standing_h, standing_eye_ratio)) = session_data
        else {
            return changed;
        };

        let cur_snap = Some((next_ch, pitch_deg, crouching));
        let session_changed = cur_snap != prev_session_snap;
        let is_walkthrough_mutation = matches!(
            call_name,
            "viewport_walkthrough_teleport"
                | "viewport_walkthrough_move"
                | "viewport_walkthrough_follow_path"
        );
        let is_walkthrough_read = call_name == "viewport_get_walkthrough_state";
        let in_char_helper =
            cur_vr.active && cur_vr.active_helper == ViewRendererHelper::SpawnCharacterHelper;

        if !is_walkthrough_mutation && !session_changed && !vr_changed {
            return changed;
        }

        self.apply_standing_walkthrough_config(
            next_ch.config,
            crouching,
            standing_h,
            standing_eye_ratio,
        );

        if in_char_helper {
            let had_gui_char = self.walkthrough.character.is_some();
            self.walkthrough.bvh.sync(&self.tabs.active().scene);
            self.walkthrough.character = Some(next_ch);

            let should_align_camera = is_walkthrough_mutation
                || vr_changed
                || (!is_walkthrough_read && session_changed)
                || !had_gui_char;
            if should_align_camera {
                if call_name == "viewport_walkthrough_teleport" {
                    self.walkthrough.walk_phase = 0.0;
                }
                self.walkthrough.walk_blend = 0.0;
                self.walkthrough.gait_mode = tessel_core::math::GaitMode::Idle;

                let camera_view = self.walkthrough.camera_view;
                let tab = self.tabs.active_mut();
                if next_ch.yaw.is_finite() {
                    tab.camera_3d.yaw = next_ch.yaw;
                }
                if pitch_deg.is_finite() {
                    tab.camera_3d.pitch = pitch_deg.to_radians().clamp(-1.52, 1.52);
                }
                tab.camera_3d_target = None;
                ui::view_renderer_bar::apply_walkthrough_camera_pose(
                    &mut tab.camera_3d,
                    &next_ch,
                    camera_view,
                );
                changed = true;
            }
        }

        changed
    }

    pub(super) fn open_virtual_studio_for_node(
        &mut self,
        node_id: NodeId,
        ctx: Option<&egui::Context>,
    ) -> Result<TabId, String> {
        if self.tabs.active().is_virtual_studio() {
            return Err("Already editing inside Virtual Studio.".into());
        }
        if self.tabs.active().scene.is_view_renderer_locked() {
            return Err("Exit View Renderer before opening Virtual Studio.".into());
        }
        let parent_id = self.tabs.active_id();
        let extraction = tessel_core::extract_virtual_studio_group(
            &self.tabs.active().scene,
            None,
            Some(node_id),
        )
        .map_err(|e| e.to_string())?;
        self.finalize_active_tab_interactions(ctx);
        let vs_tab_id = self.tabs.open_virtual_studio_tab(parent_id, extraction)?;
        self.reset_transient_ui_state();
        self.dialogs.new_project_kind = self.tabs.active().inferred_project_kind();
        let tab = self.tabs.active_mut();
        ui::viewport::focus_camera_on_selection_or_scene(&tab.scene, &mut tab.camera_3d);
        Ok(vs_tab_id)
    }

    pub(super) fn commit_active_virtual_studio(
        &mut self,
        ctx: Option<&egui::Context>,
    ) -> Result<(), String> {
        let vs_tab_id = self.tabs.active_id();
        let (parent_id, origin, edited_scene) = {
            let tab = self.tabs.active();
            let Some(vs) = tab.virtual_studio.as_ref() else {
                return Err("Active tab is not a Virtual Studio session.".into());
            };
            if tab.scene.is_view_renderer_locked() {
                return Err("Exit View Renderer before committing Virtual Studio edits.".into());
            }
            (vs.parent_tab_id, vs.origin.clone(), tab.scene.clone())
        };
        self.finalize_active_tab_interactions(ctx);
        let merged = {
            let Some(parent) = self.tabs.by_id(parent_id) else {
                return Err(
                    "Parent Studio tab was closed; use Save As to export this Virtual Studio scene standalone or Discard & Close."
                        .into(),
                );
            };
            tessel_core::merge_virtual_studio_into_main(&parent.scene, &origin, &edited_scene)
                .map_err(|e| e.to_string())?
        };
        if let Some(parent) = self.tabs.by_id_mut(parent_id) {
            parent
                .history
                .execute(
                    &mut parent.scene,
                    Command::ReplaceSceneState(Arc::new(merged)),
                )
                .map_err(|e| format!("Commit Virtual Studio to Main Studio failed: {e}"))?;
            parent.scene.dirty_viewport = true;
        }
        self.close_tab_cleanly(vs_tab_id, ctx);
        let _ = self.switch_to_tab(parent_id, ctx);
        Ok(())
    }

    pub(super) fn discard_active_virtual_studio(&mut self, ctx: Option<&egui::Context>) {
        let vs_tab_id = self.tabs.active_id();
        let parent_id = self
            .tabs
            .active()
            .virtual_studio
            .as_ref()
            .map(|vs| vs.parent_tab_id);
        self.close_tab_cleanly(vs_tab_id, ctx);
        if let Some(pid) = parent_id {
            let _ = self.switch_to_tab(pid, ctx);
        }
    }

    pub(super) fn any_blocking_modal_open(&self) -> bool {
        self.dialogs.confirm_new_project
            || self.dialogs.confirm_exit
            || self.dialogs.pending_mode_switch.is_some()
            || self.dialogs.pending_quick_start_confirm.is_some()
            || self.dialogs.pending_close_tab.is_some()
            || self.dialogs.quick_start.open
            || self.dialogs.shortcuts_open
            || self.dialogs.about_open
            || self.dialogs.command_palette.open
            || self.dialogs.export_dialog.open
            || self.dialogs.converter_dialog.open
            || self.dialogs.settings_dialog.open
            || self.dialogs.mcp_dialog.open
            || self.dialogs.last_error.is_some()
    }
}

impl Default for StudioState {
    fn default() -> Self {
        let paths = AppPaths::resolve();
        let settings = AppSettings::load(&paths);
        let mcp_token = load_or_create_mcp_token(&paths);

        let mut scene = SceneState::new();
        settings.apply_default_environment(&mut scene);
        let mut startup_error: Option<String> = None;
        if let Err(err) = (Command::CreateVoxelVolume {
            name: "Starter Voxel".into(),
        })
        .apply(&mut scene)
        {
            tracing::error!("startup scene initialization failed: {err}");
            startup_error = Some(format!("Startup scene initialization failed: {err}"));
        }
        if let Some(voxel_id) = scene.active_voxel_node() {
            if let Err(err) = (Command::FillVoxelBox {
                node_id: voxel_id,
                min: tessel_core::VoxelCoord::new(-2, 0, -2),
                max: tessel_core::VoxelCoord::new(2, 4, 2),
                color: Some(scene.active_color),
                hollow: false,
            })
            .apply(&mut scene)
            {
                tracing::error!("startup starter voxel fill failed: {err}");
                startup_error = Some(format!("Startup starter voxel fill failed: {err}"));
            }
        }

        let mut initial_tab = TabSession::new(
            TabId(1),
            None,
            scene,
            HistoryStack::new(),
            None,
            paths.recovery_file.clone(),
        );
        let has_recovery = initial_tab.project_files.has_recovery_snapshot();
        initial_tab.project_files.set_autosave_paused(has_recovery);
        let tabs = TabManager::new(initial_tab, paths.recovery_file.clone());

        let export_dialog = ui::export_dialog::ExportDialogState {
            output_dir: settings.allowed_export_dir.clone(),
            ..Default::default()
        };
        let settings_dialog = ui::settings_dialog::SettingsDialogState::from_settings(&settings);

        let mut ai_state = ui::inspector::DirectAiUiState::default();
        let active_profile = settings.profile_for(settings.ai_provider);
        ai_state.config.provider = settings.ai_provider;
        ai_state.config.model = active_profile.model;
        ai_state.config.base_url = active_profile.base_url;
        ai_state.config.api_key = load_api_key_from_keyring(settings.ai_provider);

        let show_transform_gizmo = settings.ui_visibility.transform_gizmo;
        let sun_camera_gadgets = settings.ui_visibility.sun_camera_gadgets;

        Self {
            tabs,
            interaction: InteractionState {
                pixel_drag_start: None,
                gizmo_drag: None,
                gizmo_mode: tessel_render::TransformGizmoMode::Move,
                rotate_axis_mode: ui::viewport::RotateAxisMode::Free,
                show_transform_gizmo,
                outliner_rename: ui::inspector::OutlinerRenameState::default(),
                scene_gadget_drag: None,
                selected_showcase_camera: None,
                light_gizmo_selection: ui::viewport::LightGizmoSelection::default(),
                gadget_visibility: ui::viewport::ViewportGadgetVisibility {
                    camera: sun_camera_gadgets,
                    sun: sun_camera_gadgets,
                },
                interaction_tool: ui::viewport::ViewportInteractionTool::default(),
                free_view: false,
                pan_view: false,
                pan_axis_lock: tessel_render::PanAxisLock::Free,
                walk_view: false,
            },
            dialogs: DialogState {
                export_dialog,
                converter_dialog: ui::converter_dialog::ConverterDialogState::default(),
                settings_dialog,
                mcp_dialog: ui::mcp_dialog::McpDialogState::default(),
                pixel_preview: ui::pixel_preview::PixelPreviewState::default(),
                ai_state,
                command_palette: ui::command_palette::CommandPaletteState::default(),
                quick_start: ui::quick_start::QuickStartState {
                    open: true,
                    has_recovery,
                    error_message: None,
                    example_thumbs: None,
                },
                about_open: false,
                shortcuts_open: false,
                confirm_new_project: false,
                new_project_kind: NewProjectKind::default(),
                pending_new_project: None,
                pending_mode_switch: None,
                pending_quick_start_confirm: None,
                pending_close_tab: None,
                confirm_exit: false,
                pending_save_and_quit: false,
                quit_confirmed: false,
                last_error: startup_error,
            },
            walkthrough: WalkthroughState {
                bvh: TwoLevelBvh::new(),
                character: None,
                camera_view: ui::view_renderer_bar::WalkthroughCameraView::ThirdPerson,
                pointer_lock: false,
                helper_visual: WalkthroughHelperVisual::HumanClay,
                look_dev: ui::view_renderer_bar::ViewRendererLookDev::default(),
                walk_phase: 0.0,
                walk_blend: 0.0,
                gait_mode: tessel_core::math::GaitMode::Idle,
                third_person_distance: 4.5,
                character_preset: ui::view_renderer_bar::WalkthroughCharacterPreset::HumanStandard,
                character_config: WalkthroughCharacterConfig::default(),
            },
            paths,
            settings,
            mcp: LiveMcpState {
                token: mcp_token,
                server: None,
                debouncer: McpRedrawDebouncer::default(),
            },
            jobs: BackgroundJobs::default(),
        }
    }
}
