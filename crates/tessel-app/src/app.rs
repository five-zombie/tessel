use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use thiserror::Error;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, DeviceId, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{CursorGrabMode, Window, WindowId};

use tessel_ai::LiveMcpServerHandle;
use tessel_core::{
    Command, GroupTypeFile, HistoryStack, NodeId, PixelCoord, SceneState, TwoLevelBvh,
    ViewRendererHelper, WalkthroughCharacterConfig, WalkthroughCharacterState, WalkthroughInput,
};
use tessel_render::{
    CameraPreset, OrbitCamera, RenderError, ViewportRenderer, WalkthroughCapsuleOverlay,
    WalkthroughHelperVisual,
};

use crate::input::{handle_global_shortcuts, handle_ui_layout_shortcuts, GlobalShortcutContext};
use crate::mcp_debounce::McpRedrawDebouncer;
use crate::mcp_render_worker::{McpRenderJob, McpRenderWorker};
use crate::settings::{
    load_api_key_from_keyring, load_or_create_mcp_token, rotate_mcp_token, AppPaths, AppSettings,
};
use crate::tabs::{
    create_character_project_scene, create_project_scene, NewProjectKind, TabId, TabManager,
    TabSession,
};
use crate::ui;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("event loop error: {0}")]
    EventLoop(#[from] winit::error::EventLoopError),

    #[error("render initialization error: {0}")]
    Render(#[from] RenderError),
}

pub fn run() -> Result<(), AppError> {
    let event_loop = EventLoop::new()?;
    let mut app = TesselApp::default();
    event_loop.run_app(&mut app)?;
    if let Some(err) = app.fatal_error {
        return Err(err);
    }
    Ok(())
}

struct StudioState {
    tabs: TabManager,
    pixel_drag_start: Option<PixelCoord>,
    gizmo_drag: Option<ui::viewport::GizmoDragState>,
    gizmo_mode: tessel_render::TransformGizmoMode,
    rotate_axis_mode: ui::viewport::RotateAxisMode,
    show_transform_gizmo: bool,
    outliner_rename: ui::inspector::OutlinerRenameState,
    scene_gadget_drag: Option<ui::viewport::SceneGadgetDrag>,
    selected_showcase_camera: Option<ui::viewport::ShowcaseCameraHandle>,
    light_gizmo_selection: ui::viewport::LightGizmoSelection,
    gadget_visibility: ui::viewport::ViewportGadgetVisibility,
    interaction_tool: ui::viewport::ViewportInteractionTool,
    free_view: bool,
    pan_view: bool,
    pan_axis_lock: tessel_render::PanAxisLock,
    walk_view: bool,
    export_dialog: ui::export_dialog::ExportDialogState,
    converter_dialog: ui::converter_dialog::ConverterDialogState,
    settings_dialog: ui::settings_dialog::SettingsDialogState,
    mcp_dialog: ui::mcp_dialog::McpDialogState,
    pixel_preview: ui::pixel_preview::PixelPreviewState,
    ai_state: ui::inspector::DirectAiUiState,
    command_palette: ui::command_palette::CommandPaletteState,
    quick_start: ui::quick_start::QuickStartState,
    walkthrough_bvh: TwoLevelBvh,
    walkthrough_character: Option<WalkthroughCharacterState>,
    walkthrough_camera_view: ui::view_renderer_bar::WalkthroughCameraView,
    walkthrough_pointer_lock: bool,
    walkthrough_helper_visual: WalkthroughHelperVisual,
    view_renderer_look_dev: ui::view_renderer_bar::ViewRendererLookDev,
    walkthrough_walk_phase: f32,
    walkthrough_walk_blend: f32,
    walkthrough_gait_mode: tessel_core::math::GaitMode,
    walkthrough_third_person_distance: f32,
    walkthrough_character_preset: ui::view_renderer_bar::WalkthroughCharacterPreset,
    walkthrough_character_config: WalkthroughCharacterConfig,
    about_open: bool,
    shortcuts_open: bool,
    confirm_new_project: bool,
    new_project_kind: NewProjectKind,
    pending_new_project: Option<NewProjectKind>,
    pending_mode_switch: Option<PendingModeSwitch>,
    pending_quick_start_confirm: Option<ui::quick_start::QuickStartAction>,
    pending_close_tab: Option<TabId>,
    confirm_exit: bool,
    pending_save_and_quit: bool,
    quit_confirmed: bool,
    last_error: Option<String>,
    paths: AppPaths,
    settings: AppSettings,
    mcp_token: String,
    live_mcp: Option<LiveMcpServerHandle>,
    mcp_debouncer: McpRedrawDebouncer,
    jobs: BackgroundJobs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingModeSwitch {
    target_kind: NewProjectKind,
}

fn is_canvas_mode(mode: tessel_core::AppMode) -> bool {
    NewProjectKind::from_app_mode(mode).is_some()
}

fn should_confirm_discard(
    scene: &SceneState,
    has_unsaved_changes: bool,
    has_saved_file: bool,
) -> bool {
    scene.has_authored_content() || has_unsaved_changes || has_saved_file
}

/// Routes mode switches:
/// - Switching between `Pixel`, `Voxel`, and `LowPoly` always starts a brand-new empty project
///   (prompting first if the current scene has authored content, unsaved changes, or an open file;
///   users who want to bring objects across modes use the dedicated Convert tools).
/// - Entering `Character` records `character_origin` from the current canvas mode and stays
///   in-project via `Command::SetMode(Character)`.
/// - Leaving `Character` back to its recorded `character_origin` (e.g. `Voxel -> Character -> Voxel`
///   or `LowPoly -> Character -> LowPoly`, even on an empty Low-Poly scene) stays in-project;
///   leaving `Character` to any OTHER canvas mode starts a new project.
#[allow(clippy::too_many_arguments)]
fn request_mode_switch(
    scene: &mut SceneState,
    history: &mut HistoryStack,
    character_origin: &mut NewProjectKind,
    pending: &mut Option<PendingModeSwitch>,
    pending_new_project: &mut Option<NewProjectKind>,
    has_unsaved_changes: bool,
    has_saved_file: bool,
    target_mode: tessel_core::AppMode,
) -> Result<(), String> {
    if scene.active_mode == target_mode {
        *pending = None;
        return Ok(());
    }
    if is_canvas_mode(scene.active_mode) {
        *character_origin = crate::tabs::infer_canvas_origin(scene);
    }
    if let Some(target_kind) = NewProjectKind::from_app_mode(target_mode) {
        let returning_to_origin_poly =
            target_mode == tessel_core::AppMode::LowPoly && character_origin.is_poly();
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

enum SaveJobOutcome {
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

enum OpenBundleError {
    Legacy { schema_version: u32 },
    Other(String),
}

type ImportStudioModuleJobResult = Option<(
    TabId,
    u64,
    std::path::PathBuf,
    Result<tessel_io::PreparedModuleImport, String>,
)>;
type ImportMeshJobResult = Option<(
    TabId,
    u64,
    std::path::PathBuf,
    Result<(String, tessel_core::LowPolyMesh), String>,
)>;
type ImportVoxJobResult = Option<(
    TabId,
    u64,
    std::path::PathBuf,
    Result<(String, tessel_core::VoxelVolume, tessel_core::Palette), String>,
)>;
type OpenProjectJobResult = Option<(
    std::path::PathBuf,
    Result<tessel_io::LoadedBundle, OpenBundleError>,
)>;
type ImportRigJobResult = Option<(
    TabId,
    u64,
    std::path::PathBuf,
    Result<tessel_core::CharacterRig, String>,
)>;
type ExportRigJobResult = Option<(std::path::PathBuf, Result<(), String>)>;

#[derive(Default)]
struct BackgroundJobs {
    import_studio_module: ui::AsyncJobSlot<ImportStudioModuleJobResult>,
    import_mesh: ui::AsyncJobSlot<ImportMeshJobResult>,
    import_vox: ui::AsyncJobSlot<ImportVoxJobResult>,
    open_project: ui::AsyncJobSlot<OpenProjectJobResult>,
    save_project: ui::AsyncJobSlot<Option<SaveJobOutcome>>,
    standard_export: ui::AsyncJobSlot<Result<String, String>>,
    viewport_screenshot: ui::AsyncJobSlot<Result<String, String>>,
    turntable_gif: ui::AsyncJobSlot<Result<String, String>>,
    sprite_sheet: ui::AsyncJobSlot<Result<String, String>>,
    import_rig: ui::AsyncJobSlot<ImportRigJobResult>,
    export_rig: ui::AsyncJobSlot<ExportRigJobResult>,
    browse_converter_files: ui::AsyncJobSlot<Option<Vec<std::path::PathBuf>>>,
    browse_converter_output_dir: ui::AsyncJobSlot<Option<std::path::PathBuf>>,
    convert_legacy: ui::AsyncJobSlot<Vec<ui::converter_dialog::ConverterFileOutcome>>,
}

impl BackgroundJobs {
    fn any_busy(&self) -> bool {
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

fn load_project_or_detect_legacy(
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

fn normalize_bundle_save_path(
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

fn prepare_scene_for_bundle_save(scene: &mut SceneState, kind: tessel_io::BundleKind) {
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
    let inferred = if has_poly || scene.character_rig.is_some() {
        let max_tris = scene
            .lowpoly_meshes
            .values()
            .map(|m| m.triangle_count())
            .max()
            .unwrap_or(0);
        if max_tris <= GroupTypeFile::LowPoly.max_triangles_per_mesh() {
            GroupTypeFile::LowPoly
        } else if max_tris <= GroupTypeFile::LowMidPoly.max_triangles_per_mesh() {
            GroupTypeFile::LowMidPoly
        } else if max_tris <= GroupTypeFile::MidPoly.max_triangles_per_mesh() {
            GroupTypeFile::MidPoly
        } else {
            GroupTypeFile::MidHighPoly
        }
    } else if has_voxel {
        GroupTypeFile::Voxel
    } else if has_pixel {
        GroupTypeFile::Pixel
    } else {
        match scene.active_mode {
            tessel_core::AppMode::Pixel => GroupTypeFile::Pixel,
            tessel_core::AppMode::Voxel => GroupTypeFile::Voxel,
            tessel_core::AppMode::LowPoly | tessel_core::AppMode::Character => {
                GroupTypeFile::LowPoly
            }
        }
    };
    let _ = tessel_core::wrap_scene_into_studio_main_child(scene, "main", "items", inferred);
}

/// Resolves the active reference-plane sandbox root directory (`DP-01`):
/// active tab's saved project parent directory, else active tab's bound workspace root,
/// else the active export directory (`None` if unavailable).
fn active_reference_plane_root(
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

fn save_scene_bundle_to_path(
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

fn write_bytes_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    tessel_io::write_file_bytes_atomic(path, bytes).map_err(|e| e.to_string())
}

/// Live-viewport camera tools for MCP agents (orbit/zoom/pan/preset/look-at).
/// Only the GUI app hosts a camera, so these are intercepted in
/// [`StudioState::poll_live_mcp`] instead of going through the shared
/// [`tessel_ai::translator::execute_tool_call`] path (which correctly rejects
/// them as needing a live viewport).
fn camera_state_json(cam: &OrbitCamera) -> serde_json::Value {
    serde_json::json!({
        "target": cam.target.to_array(),
        "yaw": cam.yaw,
        "pitch": cam.pitch,
        "distance": cam.distance,
        "orthographic": cam.orthographic,
        "fov_deg": cam.fov_y_radians.to_degrees(),
    })
}

fn read_vec3(args: &serde_json::Value, key: &str) -> Result<glam::Vec3, tessel_ai::AiError> {
    use tessel_ai::AiError;
    let arr = args
        .get(key)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| AiError::InvalidArguments(format!("missing '{key}' [x, y, z]")))?;
    if arr.len() != 3 {
        return Err(AiError::InvalidArguments(format!(
            "'{key}' must have 3 numbers"
        )));
    }
    let mut out = [0.0f32; 3];
    for (i, v) in arr.iter().enumerate() {
        out[i] = v
            .as_f64()
            .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[{i}]' must be a number")))?
            as f32;
    }
    let vec = glam::Vec3::from_array(out);
    if !vec.is_finite() {
        return Err(AiError::InvalidArguments(format!("'{key}' must be finite")));
    }
    Ok(vec)
}

fn read_finite(args: &serde_json::Value, key: &str) -> Result<f32, tessel_ai::AiError> {
    use tessel_ai::AiError;
    args.get(key)
        .and_then(serde_json::Value::as_f64)
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
        .ok_or_else(|| AiError::InvalidArguments(format!("missing finite number '{key}'")))
}

pub fn shortest_angle_delta(from: f32, to: f32) -> f32 {
    (to - from + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// Exponentially eases `current` toward `target`. Returns `true` while still moving.
pub fn smooth_step_camera(current: &mut OrbitCamera, target: OrbitCamera, dt: f32) -> bool {
    if !target.target.is_finite()
        || !target.yaw.is_finite()
        || !target.pitch.is_finite()
        || !target.distance.is_finite()
        || !target.fov_y_radians.is_finite()
    {
        return false;
    }
    let alpha = 1.0 - (-12.0 * dt.clamp(0.001, 0.05)).exp();
    let dyaw = shortest_angle_delta(current.yaw, target.yaw);
    let dpitch = target.pitch - current.pitch;
    let ddist = target.distance - current.distance;
    let dtarget = target.target - current.target;
    let dfov = target.fov_y_radians - current.fov_y_radians;
    current.orthographic = target.orthographic;
    let target_eps = 1e-4 * target.target.length().max(1.0);
    let dist_eps = 1e-4 * target.distance.abs().max(1.0);
    if dtarget.length() < target_eps
        && dyaw.abs() < 1e-4
        && dpitch.abs() < 1e-4
        && ddist.abs() < dist_eps
        && dfov.abs() < 1e-4
    {
        *current = target;
        return false;
    }
    let prev = (
        current.target,
        current.yaw,
        current.pitch,
        current.distance,
        current.fov_y_radians,
    );
    current.target = current.target.lerp(target.target, alpha);
    current.yaw += dyaw * alpha;
    current.pitch += dpitch * alpha;
    current.distance += ddist * alpha;
    current.fov_y_radians += dfov * alpha;
    let next = (
        current.target,
        current.yaw,
        current.pitch,
        current.distance,
        current.fov_y_radians,
    );
    if next == prev {
        *current = target;
        return false;
    }
    true
}

/// Exponentially eases display light angles toward target angles. Returns `true` while still moving.
pub fn smooth_step_light(
    cur_az: &mut f32,
    cur_el: &mut f32,
    target_az: f32,
    target_el: f32,
    dt: f32,
) -> bool {
    let alpha = 1.0 - (-12.0 * dt.clamp(0.001, 0.05)).exp();
    let daz = shortest_angle_delta(*cur_az, target_az);
    let del = target_el - *cur_el;
    if daz.abs() < 1e-4 && del.abs() < 1e-4 {
        *cur_az = target_az;
        *cur_el = target_el;
        return false;
    }
    *cur_az = (*cur_az + daz * alpha).rem_euclid(std::f32::consts::TAU);
    *cur_el += del * alpha;
    true
}

fn select_camera_target(args: &serde_json::Value) -> Result<bool, tessel_ai::AiError> {
    match args.get("camera") {
        None | Some(serde_json::Value::Null) => Ok(false),
        Some(serde_json::Value::String(s)) if s == "viewport" => Ok(false),
        Some(serde_json::Value::String(s)) if s == "scene" => Ok(true),
        Some(_) => Err(tessel_ai::AiError::InvalidArguments(
            "'camera' must be 'viewport' or 'scene'".into(),
        )),
    }
}

fn resolve_framing_bounds(
    scene: &SceneState,
    args: &serde_json::Value,
) -> Result<Option<(glam::Vec3, glam::Vec3, &'static str)>, tessel_ai::AiError> {
    use tessel_ai::AiError;
    let raw_id = args.get("node_id").filter(|v| !v.is_null());
    let raw_name = args.get("node_name").filter(|v| !v.is_null());
    if let Some(raw_id) = raw_id {
        let id = raw_id
            .as_u64()
            .filter(|&n| n >= 1)
            .map(tessel_core::NodeId)
            .ok_or_else(|| AiError::InvalidArguments("'node_id' must be integer >= 1".into()))?;
        let Some(node) = scene.nodes.get(&id) else {
            return Err(AiError::InvalidArguments(format!(
                "node {} not found",
                id.0
            )));
        };
        if let Some(raw_name) = raw_name {
            let pat = raw_name
                .as_str()
                .ok_or_else(|| AiError::InvalidArguments("'node_name' must be a string".into()))?
                .trim();
            if pat.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'node_name' must not be empty".into(),
                ));
            }
            let matches_name = if pat.contains('*') || pat.contains('?') {
                tessel_ai::translator::glob_match(pat, &node.name)
            } else {
                node.name == pat
            };
            if !matches_name {
                return Err(AiError::InvalidArguments(format!(
                    "'node_id' ({}) refers to '{}', which does not match 'node_name' ('{pat}')",
                    id.0, node.name
                )));
            }
        }
        return Ok(scene.node_world_bounds(id).map(|(a, b)| (a, b, "node")));
    }
    if let Some(raw_name) = raw_name {
        let pattern = raw_name
            .as_str()
            .ok_or_else(|| AiError::InvalidArguments("'node_name' must be a string".into()))?;
        let trimmed = pattern.trim();
        if trimmed.is_empty() {
            return Err(AiError::InvalidArguments(
                "'node_name' must not be empty".into(),
            ));
        }
        let has_glob = trimmed.contains('*') || trimmed.contains('?');
        let matched: Vec<tessel_core::NodeId> = scene
            .nodes
            .iter()
            .filter_map(|(&id, n)| {
                let ok = if has_glob {
                    tessel_ai::translator::glob_match(trimmed, &n.name)
                } else {
                    n.name == trimmed
                };
                ok.then_some(id)
            })
            .collect();
        match matched.as_slice() {
            [] => {
                return Err(AiError::InvalidArguments(format!(
                    "no node matching 'node_name' = '{trimmed}'"
                )));
            }
            [only] => {
                return Ok(scene.node_world_bounds(*only).map(|(a, b)| (a, b, "node")));
            }
            many => {
                let mut wmin = glam::Vec3::splat(f32::INFINITY);
                let mut wmax = glam::Vec3::splat(f32::NEG_INFINITY);
                let mut any = false;
                for &nid in many {
                    if let Some((a, b)) = scene.node_world_bounds(nid) {
                        wmin = wmin.min(a);
                        wmax = wmax.max(b);
                        any = true;
                    }
                }
                return Ok(any.then_some((wmin, wmax, "nodes")));
            }
        }
    }
    if let Some(sel) = scene.selected_node {
        if let Some((a, b)) = scene.node_world_bounds(sel) {
            return Ok(Some((a, b, "selected_node")));
        }
    }
    Ok(tessel_core::scene_visible_world_bounds(scene).map(|(a, b)| (a, b, "scene")))
}

fn camera_framing_json(
    scene: &SceneState,
    cam: &OrbitCamera,
    args: &serde_json::Value,
    default_aspect: f32,
) -> Result<serde_json::Value, tessel_ai::AiError> {
    use tessel_ai::AiError;
    let aspect = match args.get("aspect").filter(|v| !v.is_null()) {
        None => {
            if default_aspect.is_finite() && default_aspect > 0.05 {
                default_aspect
            } else {
                16.0 / 9.0
            }
        }
        Some(v) => {
            let a = v.as_f64().ok_or_else(|| {
                AiError::InvalidArguments("'aspect' must be a finite number in 0.1..=10.0".into())
            })? as f32;
            if !a.is_finite() || !(0.1..=10.0).contains(&a) {
                return Err(AiError::InvalidArguments(
                    "'aspect' must be a finite number in 0.1..=10.0".into(),
                ));
            }
            a
        }
    };
    let Some((bmin, bmax, target_kind)) = resolve_framing_bounds(scene, args)? else {
        return Ok(serde_json::Value::Null);
    };
    let Some(report) = cam.evaluate_bounds_framing(bmin, bmax, aspect) else {
        return Ok(serde_json::Value::Null);
    };
    Ok(serde_json::json!({
        "target_kind": target_kind,
        "aspect": aspect,
        "fully_in_frustum": report.fully_in_frustum,
        "any_in_frustum": report.any_in_frustum,
        "clipped_sides": report.clipped_sides,
        "screen_coverage_x": report.screen_coverage_x,
        "screen_coverage_y": report.screen_coverage_y,
        "recommended_distance": report.recommended_distance,
        "bounds_min": report.bounds_min,
        "bounds_max": report.bounds_max,
    }))
}

#[cfg_attr(not(test), allow(dead_code))]
fn handle_camera_tool_call(
    tool_name: &str,
    args: &serde_json::Value,
    scene: &SceneState,
    viewport_cam: &mut OrbitCamera,
    scene_cam: &mut OrbitCamera,
) -> Result<serde_json::Value, tessel_ai::AiError> {
    handle_camera_tool_call_with_aspect(tool_name, args, scene, viewport_cam, scene_cam, 16.0 / 9.0)
}

fn parse_camera_snap_from(args: &serde_json::Value) -> Result<&'static str, tessel_ai::AiError> {
    use tessel_ai::AiError;
    match args.get("from") {
        None | Some(serde_json::Value::Null) => Ok("scene"),
        Some(serde_json::Value::String(raw)) => {
            if raw.chars().any(|c| {
                (c.is_control() && c != '\t')
                    || matches!(
                        c,
                        '\u{00A0}' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'
                    )
            }) {
                return Err(AiError::InvalidArguments(
                    "'from' must be 'scene' or 'viewport'".into(),
                ));
            }
            match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
                "scene" => Ok("scene"),
                "viewport" => Ok("viewport"),
                _ => Err(AiError::InvalidArguments(
                    "'from' must be 'scene' or 'viewport'".into(),
                )),
            }
        }
        Some(_) => Err(AiError::InvalidArguments(
            "'from' must be a string ('scene' or 'viewport')".into(),
        )),
    }
}

fn handle_camera_tool_call_with_aspect(
    tool_name: &str,
    args: &serde_json::Value,
    scene: &SceneState,
    viewport_cam: &mut OrbitCamera,
    scene_cam: &mut OrbitCamera,
    viewport_aspect: f32,
) -> Result<serde_json::Value, tessel_ai::AiError> {
    use tessel_ai::AiError;
    if tool_name == "camera_snap" {
        let from = parse_camera_snap_from(args)?;
        let (target_label, snapped) = if from == "scene" {
            let src = *scene_cam;
            viewport_cam.target = src.target;
            viewport_cam.yaw = src.yaw;
            viewport_cam.pitch = src.pitch.clamp(-1.52, 1.52);
            viewport_cam.set_distance(src.distance);
            viewport_cam.fov_y_radians = src.fov_y_radians;
            viewport_cam.orthographic = src.orthographic;
            ("viewport", *viewport_cam)
        } else {
            let src = *viewport_cam;
            scene_cam.target = src.target;
            scene_cam.yaw = src.yaw;
            scene_cam.pitch = src.pitch.clamp(-1.52, 1.52);
            scene_cam.set_distance(src.distance);
            scene_cam.fov_y_radians = src.fov_y_radians;
            scene_cam.orthographic = src.orthographic;
            ("scene", *scene_cam)
        };
        let framing = camera_framing_json(scene, &snapped, args, viewport_aspect)?;
        return Ok(serde_json::json!({
            "ok": true,
            "from": from,
            "target_camera": target_label,
            "camera": camera_state_json(&snapped),
            "viewport": camera_state_json(viewport_cam),
            "scene": camera_state_json(scene_cam),
            "framing": framing,
        }));
    }
    let is_scene = select_camera_target(args)?;
    let cam_label = if is_scene { "scene" } else { "viewport" };
    if tool_name == "camera_get" {
        let selected: &OrbitCamera = if is_scene { scene_cam } else { viewport_cam };
        let framing = camera_framing_json(scene, selected, args, viewport_aspect)?;
        return Ok(serde_json::json!({
            "ok": true,
            "target_camera": cam_label,
            "camera": camera_state_json(selected),
            "viewport": camera_state_json(viewport_cam),
            "scene": camera_state_json(scene_cam),
            "framing": framing,
        }));
    }
    let cam = if is_scene { scene_cam } else { viewport_cam };
    match tool_name {
        "camera_apply_bookmark" => {
            let name = args
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing string 'name'".into()))?;
            let bm = scene
                .camera_bookmarks
                .iter()
                .find(|b| b.name == name)
                .ok_or_else(|| {
                    let avail: Vec<&str> = scene
                        .camera_bookmarks
                        .iter()
                        .map(|b| b.name.as_str())
                        .collect();
                    AiError::InvalidArguments(format!(
                        "camera bookmark '{name}' not found; available: [{}]",
                        avail.join(", ")
                    ))
                })?;
            cam.target = glam::Vec3::from_array(bm.target);
            cam.yaw = bm.yaw;
            cam.pitch = bm.pitch.clamp(-1.52, 1.52);
            cam.set_distance(bm.distance);
            cam.fov_y_radians = OrbitCamera::DEFAULT_FOV_Y_RADIANS;
            cam.orthographic = false;
            let framing = camera_framing_json(scene, cam, args, viewport_aspect)?;
            Ok(serde_json::json!({
                "ok": true,
                "target_camera": cam_label,
                "bookmark": bm.name,
                "camera": camera_state_json(cam),
                "framing": framing,
            }))
        }
        "camera_set_pose" => {
            let mut next = *cam;
            let mut any = false;
            if args.get("target").is_some_and(|v| !v.is_null()) {
                next.target = read_vec3(args, "target")?;
                any = true;
            }
            if args.get("yaw_deg").is_some_and(|v| !v.is_null()) {
                next.yaw = read_finite(args, "yaw_deg")?.to_radians();
                any = true;
            } else if args.get("yaw").is_some_and(|v| !v.is_null()) {
                next.yaw = read_finite(args, "yaw")?;
                any = true;
            }
            if args.get("pitch_deg").is_some_and(|v| !v.is_null()) {
                next.pitch = read_finite(args, "pitch_deg")?
                    .to_radians()
                    .clamp(-1.52, 1.52);
                any = true;
            } else if args.get("pitch").is_some_and(|v| !v.is_null()) {
                next.pitch = read_finite(args, "pitch")?.clamp(-1.52, 1.52);
                any = true;
            }
            if args.get("distance").is_some_and(|v| !v.is_null()) {
                let d = read_finite(args, "distance")?;
                if d <= 0.0 {
                    return Err(AiError::InvalidArguments(
                        "'distance' must be a finite number > 0".into(),
                    ));
                }
                next.set_distance(d);
                any = true;
            }
            match args.get("telephoto") {
                None | Some(serde_json::Value::Null) => {}
                Some(serde_json::Value::Bool(telephoto)) => {
                    if *telephoto {
                        next.set_telephoto();
                    } else {
                        next.fov_y_radians = OrbitCamera::DEFAULT_FOV_Y_RADIANS;
                    }
                    any = true;
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'telephoto' must be a boolean".into(),
                    ));
                }
            }
            if args.get("fov_deg").is_some_and(|v| !v.is_null()) {
                let fov_deg = read_finite(args, "fov_deg")?;
                if !(15.0..=110.0).contains(&fov_deg) {
                    return Err(AiError::InvalidArguments(
                        "'fov_deg' must be a finite number in 15.0..=110.0".into(),
                    ));
                }
                next.set_fov_degrees(fov_deg);
                any = true;
            }
            match args.get("orthographic") {
                None | Some(serde_json::Value::Null) => {}
                Some(serde_json::Value::Bool(ortho)) => {
                    next.set_orthographic(*ortho);
                    any = true;
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'orthographic' must be a boolean".into(),
                    ));
                }
            }
            if !any {
                return Err(AiError::InvalidArguments(
                    "camera_set_pose needs at least one of target, yaw_deg/yaw, pitch_deg/pitch, distance, fov_deg, orthographic, telephoto".into(),
                ));
            }
            *cam = next;
            let framing = camera_framing_json(scene, cam, args, viewport_aspect)?;
            Ok(serde_json::json!({
                "ok": true,
                "target_camera": cam_label,
                "camera": camera_state_json(cam),
                "framing": framing,
            }))
        }
        "camera_focus" => {
            if !ui::viewport::focus_camera_on_selection_or_scene(scene, cam) && is_scene {
                *cam = OrbitCamera::default_showcase();
            }
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_look_at" => {
            cam.target = read_vec3(args, "target")?;
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_zoom" => {
            if let Some(f) = args.get("factor").and_then(serde_json::Value::as_f64) {
                let f = f as f32;
                if !f.is_finite() || f <= 0.0 {
                    return Err(AiError::InvalidArguments(
                        "'factor' must be a finite number > 0".into(),
                    ));
                }
                cam.zoom_step(f.clamp(0.001, 1000.0));
            } else if let Some(d) = args.get("distance").and_then(serde_json::Value::as_f64) {
                let d = d as f32;
                if !d.is_finite() || d <= 0.0 {
                    return Err(AiError::InvalidArguments(
                        "'distance' must be a finite number > 0".into(),
                    ));
                }
                cam.set_distance(d);
            } else {
                return Err(AiError::InvalidArguments(
                    "camera_zoom needs 'factor' or 'distance'".into(),
                ));
            }
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_orbit" => {
            let (dx, dy) = (read_finite(args, "dx")?, read_finite(args, "dy")?);
            cam.orbit(dx, dy);
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_pan" => {
            let (dx, dy) = (read_finite(args, "dx")?, read_finite(args, "dy")?);
            cam.pan(dx, dy);
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_reset" => {
            if is_scene {
                *cam = OrbitCamera::default_showcase();
            } else {
                cam.reset();
            }
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_preset" => {
            let name = args
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let preset = match name {
                "iso" => CameraPreset::Iso,
                "front" => CameraPreset::Front,
                "back" => CameraPreset::Back,
                "right" => CameraPreset::Right,
                "left" => CameraPreset::Left,
                "top" => CameraPreset::Top,
                _ => {
                    return Err(AiError::InvalidArguments(
                        "unknown preset; use iso|front|back|right|left|top".into(),
                    ));
                }
            };
            cam.set_preset(preset);
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct McpPollOutcome {
    request_redraw: bool,
}

impl StudioState {
    fn poll_live_mcp(
        &mut self,
        now: Instant,
        viewport_size: (u32, u32),
        pixels_per_point: f32,
        mut dispatch_render: impl FnMut(McpRenderJob),
    ) -> McpPollOutcome {
        const MAX_MCP_REQS_PER_POLL: usize = 8;
        let mut outcome = McpPollOutcome::default();
        if self.live_mcp.is_none() {
            return outcome;
        }
        let (vp_w, vp_h) = viewport_size;
        let viewport_aspect = vp_w.max(1) as f32 / vp_h.max(1) as f32;
        let mut processed = 0usize;
        while processed < MAX_MCP_REQS_PER_POLL {
            let req = match self.live_mcp.as_ref().and_then(|h| h.rx.try_recv().ok()) {
                Some(r) => r,
                None => break,
            };
            processed += 1;
            // Only skip silently if the HTTP client already cancelled; if deadline elapsed while
            // the HTTP thread is still waiting, let `http.rs` or structured timeout handle it (`F-02`).
            if req.cancelled.load(Ordering::Acquire) {
                continue;
            }
            if Instant::now() >= req.deadline {
                let req_id = req
                    .payload
                    .get("id")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let raw_tool_name = req
                    .payload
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
                let _ = req.reply_tx.send(Some(serde_json::json!({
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
                })));
                continue;
            }
            let method = req
                .payload
                .get("method")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            // Short-circuit MCP notifications immediately without allocating any tab (`F-02`, `API-02`).
            if method.starts_with("notifications/") {
                let _ = req.reply_tx.send(None);
                continue;
            }
            let is_tools_call = method == "tools/call";
            let call_name = if is_tools_call {
                req.payload
                    .get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
            } else {
                ""
            };
            let req_id = req
                .payload
                .get("id")
                .cloned()
                .unwrap_or(serde_json::Value::Null);

            // Resolve optional workspace_id (HTTP header X-Tessel-Workspace-Id + body).
            // Fail closed on unknown workspace ID or header/body mismatch.
            let active_ws_entry = match tessel_ai::extract_body_workspace_id(&req.payload).and_then(
                |body_ws| {
                    tessel_ai::resolve_workspace(
                        req.workspace_id.as_deref(),
                        body_ws.as_deref(),
                        &self.settings.workspaces,
                    )
                },
            ) {
                Ok(ws_opt) => ws_opt.cloned(),
                Err(err) => {
                    tessel_ai::mcp::log_workspace_auth_failure(&err);
                    let err_reply = if is_tools_call {
                        Some(serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                                "isError": true
                            }
                        }))
                    } else {
                        Some(serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "error": {
                                "code": -32002,
                                "message": err.to_string(),
                                "data": err.to_structured_json()
                            }
                        }))
                    };
                    let _ = req.reply_tx.send(err_reply);
                    continue;
                }
            };

            // Stateless / filesystem-only MCP methods never allocate a new GUI tab (`F-02`, `API-02`, `D23-01`).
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
            let is_stateless_mcp = matches!(
                method,
                "initialize" | "tools/list" | "resources/list" | "prompts/list" | "prompts/get"
            ) || (!is_tools_call && method != "resources/read")
                || (method == "resources/read"
                    && (read_uri == Some("tessel://recipes/scene_batch")
                        || is_tools_schema_resource))
                || (is_tools_call
                    && matches!(
                        call_name,
                        "workspace_verify"
                            | "workspace_mkdir"
                            | "workspace_move_file"
                            | "workspace_list_files"
                    ));
            if is_stateless_mcp {
                let target_ws_id = active_ws_entry.as_ref().map(|w| w.id.as_str());
                let dispatch_opts = tessel_ai::McpDispatchOptions {
                    preview_png: None,
                    tool_modes: &self.mcp_dialog.tool_modes,
                    workspaces: &self.settings.workspaces,
                    header_workspace_id: req.workspace_id.as_deref(),
                    is_background_tab: false,
                    change_sessions: None,
                    progress_tx: req.progress_tx.as_ref(),
                };
                let resp = if is_tier_aware_stateless {
                    if let Some(tab) = self.tabs.find_mcp_target_tab_mut(target_ws_id) {
                        tessel_ai::dispatch_mcp_message_with_options(
                            &req.payload,
                            &mut tab.scene,
                            &mut tab.history,
                            &self.export_dialog.output_dir,
                            dispatch_opts,
                        )
                    } else {
                        let mut dummy_scene = SceneState::new();
                        let mut dummy_history = HistoryStack::new();
                        tessel_ai::dispatch_mcp_message_with_options(
                            &req.payload,
                            &mut dummy_scene,
                            &mut dummy_history,
                            &self.export_dialog.output_dir,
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
                        &self.export_dialog.output_dir,
                        dispatch_opts,
                    )
                };
                let _ = req.reply_tx.send(resp);
                continue;
            }

            let is_live_camera =
                call_name.starts_with("camera_") && call_name != "camera_list_bookmarks";
            let is_render_tool = matches!(
                call_name,
                "viewport_screenshot"
                    | "viewport_screenshot_grid"
                    | "viewport_render_bookmarks"
                    | "viewport_render_turntable_gif"
            );
            let is_workspace_gui_load = call_name == "workspace_load_to_gui";
            let is_live_intercept = is_live_camera
                || call_name == "viewport_set_preview"
                || call_name == "viewport_screenshot_read_chunk"
                || is_render_tool
                || is_workspace_gui_load;

            let mode_denied_reply = if is_live_intercept {
                match tessel_ai::check_tool_mode_allowed(call_name, &self.mcp_dialog.tool_modes) {
                    Ok(()) => None,
                    Err(err) => Some(Some(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                            "isError": true
                        }
                    }))),
                }
            } else {
                None
            };
            let invalid_args_reply = if mode_denied_reply.is_none() && is_live_intercept {
                let raw_args = req.payload.get("params").and_then(|p| p.get("arguments"));
                if !matches!(
                    raw_args,
                    None | Some(serde_json::Value::Null) | Some(serde_json::Value::Object(_))
                ) {
                    Some(Some(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": { "code": -32602, "message": "Invalid params: 'arguments' must be a JSON object" }
                    })))
                } else {
                    None
                }
            } else {
                None
            };

            if let Some(err_reply) = mode_denied_reply.or(invalid_args_reply) {
                let _ = req.reply_tx.send(err_reply);
                continue;
            }

            if is_workspace_gui_load {
                let args = req
                    .payload
                    .get("params")
                    .and_then(|p| p.get("arguments"))
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                let load_res = (|| -> Result<serde_json::Value, tessel_ai::AiError> {
                    let ws = active_ws_entry
                        .as_ref()
                        .ok_or(tessel_ai::AiError::WorkspaceRequired)?;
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
                    self.quick_start.open = false;
                    self.reset_transient_ui_state();
                    self.new_project_kind = self.tabs.active().inferred_project_kind();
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
                let result = match load_res {
                    Ok(val) => serde_json::json!({
                        "content": [{ "type": "text", "text": val.to_string() }],
                        "isError": false
                    }),
                    Err(err) => {
                        tessel_ai::mcp::log_workspace_auth_failure(&err);
                        serde_json::json!({
                            "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                            "isError": true
                        })
                    }
                };
                let _ = req.reply_tx.send(Some(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result,
                })));
                continue;
            }

            let effective_export_dir = active_ws_entry
                .as_ref()
                .map(|w| w.root_dir.clone())
                .unwrap_or_else(|| self.export_dialog.output_dir.clone());
            let target_ws_id = active_ws_entry.as_ref().map(|w| w.id.as_str());
            let (target_tab, is_active_tab, created_new_tab) = match self
                .tabs
                .resolve_mcp_target_tab_mut(target_ws_id)
            {
                Ok(triple) => triple,
                Err(msg) => {
                    let err_reply = if is_tools_call {
                        let err = tessel_ai::AiError::InvalidArguments(msg);
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                                "isError": true
                            }
                        })
                    } else {
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "error": { "code": -32003, "message": msg }
                        })
                    };
                    let _ = req.reply_tx.send(Some(err_reply));
                    continue;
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
                if self.mcp_debouncer.flush() {
                    outcome.request_redraw = true;
                }
                dispatch_render(McpRenderJob::PreviewResource {
                    req_id,
                    scene: Box::new(target_tab.scene.clone()),
                    camera_3d: target_tab.camera_3d_target.unwrap_or(target_tab.camera_3d),
                    camera_2d: target_tab.camera_2d,
                    width: vp_w.max(16),
                    height: vp_h.max(16),
                    pixels_per_point,
                    render_preview: target_tab.render_preview,
                    light_azimuth: target_tab.display_light_azimuth,
                    light_elevation: target_tab.display_light_elevation,
                    reply_tx: req.reply_tx,
                    cancelled: req.cancelled,
                    deadline: req.deadline,
                });
                continue;
            }

            let reply = if is_live_camera {
                let params = req
                    .payload
                    .get("params")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let mut vp_goal = target_tab.camera_3d_target.unwrap_or(target_tab.camera_3d);
                let mut sc_goal = target_tab
                    .showcase_camera_target
                    .unwrap_or(target_tab.showcase_camera);
                let result = match handle_camera_tool_call_with_aspect(
                    call_name,
                    &args,
                    &target_tab.scene,
                    &mut vp_goal,
                    &mut sc_goal,
                    viewport_aspect,
                ) {
                    Ok(val) => {
                        if call_name != "camera_get" {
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
                        serde_json::json!({
                            "content": [{ "type": "text", "text": val.to_string() }],
                            "isError": false
                        })
                    }
                    Err(err) => serde_json::json!({
                        "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                        "isError": true
                    }),
                };
                Some(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result,
                }))
            } else if call_name == "viewport_set_preview" {
                let preview = req
                    .payload
                    .get("params")
                    .and_then(|p| p.get("arguments"))
                    .and_then(|a| a.get("preview"))
                    .and_then(serde_json::Value::as_bool);
                let result = match preview {
                    Some(p) => {
                        target_tab.render_preview = p;
                        target_tab.scene.dirty_viewport = true;
                        if is_active_tab {
                            outcome.request_redraw = true;
                        }
                        let val = serde_json::json!({ "ok": true, "preview": p });
                        serde_json::json!({
                            "content": [{ "type": "text", "text": val.to_string() }],
                            "isError": false
                        })
                    }
                    None => {
                        let err = tessel_ai::AiError::InvalidArguments(
                            "missing boolean 'preview'".into(),
                        );
                        serde_json::json!({
                            "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                            "isError": true
                        })
                    }
                };
                Some(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result,
                }))
            } else if call_name == "viewport_screenshot_read_chunk" {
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
                    let result = match store.execute_read_chunk_for_owner(&args, target_ws_id) {
                        Ok(val) => serde_json::json!({
                            "content": [{ "type": "text", "text": val.to_string() }],
                            "isError": false
                        }),
                        Err(err) => serde_json::json!({
                            "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                            "isError": true
                        }),
                    };
                    Some(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": result,
                    }))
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
                    continue;
                }
            } else if is_render_tool {
                if is_active_tab && self.mcp_debouncer.flush() {
                    outcome.request_redraw = true;
                }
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
                            let base_cam = if !parsed.has_camera_override {
                                Some(target_tab.camera_3d_target.unwrap_or(target_tab.camera_3d))
                            } else {
                                None
                            };
                            dispatch_render(McpRenderJob::OffscreenRender {
                                req_id,
                                tool_name: call_name.to_string(),
                                scene: Box::new(target_tab.scene.clone()),
                                export_dir: effective_export_dir,
                                args,
                                chunk_store: Arc::clone(&target_tab.mcp_chunk_store),
                                active_ws: active_ws_entry,
                                base_cam,
                                reply_tx: req.reply_tx,
                                progress_tx: req.progress_tx,
                                cancelled: req.cancelled,
                                deadline: req.deadline,
                            });
                        }
                        Err(err) => {
                            let result = serde_json::json!({
                                "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                                "isError": true
                            });
                            let _ = req.reply_tx.send(Some(serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": req_id,
                                "result": result,
                            })));
                        }
                    }
                } else {
                    dispatch_render(McpRenderJob::OffscreenRender {
                        req_id,
                        tool_name: call_name.to_string(),
                        scene: Box::new(target_tab.scene.clone()),
                        export_dir: effective_export_dir,
                        args,
                        chunk_store: Arc::clone(&target_tab.mcp_chunk_store),
                        active_ws: active_ws_entry,
                        base_cam: None,
                        reply_tx: req.reply_tx,
                        progress_tx: req.progress_tx,
                        cancelled: req.cancelled,
                        deadline: req.deadline,
                    });
                }
                if is_active_tab {
                    outcome.request_redraw = true;
                }
                continue;
            } else {
                let prev_uid = target_tab.scene.scene_uid();
                let prev_rev = target_tab.scene.revision;
                let prev_dirty = target_tab.scene.dirty_viewport;
                let prev_tab_dirty = target_tab.is_dirty();
                let resp = tessel_ai::dispatch_mcp_message_with_options(
                    &req.payload,
                    &mut target_tab.scene,
                    &mut target_tab.history,
                    &self.export_dialog.output_dir,
                    tessel_ai::McpDispatchOptions {
                        preview_png: None,
                        tool_modes: &self.mcp_dialog.tool_modes,
                        workspaces: &self.settings.workspaces,
                        header_workspace_id: req.workspace_id.as_deref(),
                        is_background_tab: !is_active_tab,
                        change_sessions: Some(target_tab.mcp_change_sessions.as_ref()),
                        progress_tx: req.progress_tx.as_ref(),
                    },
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
                // Synchronize tab file_path / clean revision when MCP invokes project_save or project_open (`F-06`).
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
                    self.new_project_kind = next_project_kind;
                    self.quick_start.has_recovery =
                        self.tabs.active().project_files.has_recovery_snapshot();
                }
                if mutated && is_active_tab && self.mcp_debouncer.record_mutation(now) {
                    outcome.request_redraw = true;
                }
                resp
            };
            let _ = req.reply_tx.send(reply);
        }
        outcome
    }

    fn toggle_live_mcp(&mut self) {
        if let Some(handle) = self.live_mcp.take() {
            self.mcp_debouncer.flush();
            handle.stop();
            tracing::info!("Live MCP HTTP server stopped");
        } else {
            match LiveMcpServerHandle::start_with_token(38421, self.mcp_token.clone()) {
                Ok(handle) => {
                    tracing::info!(
                        "Live MCP HTTP server listening on http://127.0.0.1:{}/mcp",
                        handle.port
                    );
                    self.live_mcp = Some(handle);
                }
                Err(err) => {
                    tracing::error!("Failed to start live MCP server: {err}");
                }
            }
        }
    }

    /// Single authoritative scene replacement boundary on the active tab: increments
    /// `scene_generation` to invalidate in-flight async save jobs, resets transient viewport/UI
    /// state, syncs `new_project_kind`, and optionally clears any stale autosave recovery snapshot.
    fn replace_scene(&mut self, scene: SceneState, history: HistoryStack, clear_recovery: bool) {
        self.tabs
            .active_mut()
            .replace_scene(scene, history, clear_recovery);
        self.reset_transient_ui_state();
        self.new_project_kind = self.tabs.active().inferred_project_kind();
        if clear_recovery {
            self.quick_start.has_recovery =
                self.tabs.active().project_files.has_recovery_snapshot();
        }
    }

    /// Reconciles active tab after an external boundary (Live HTTP MCP or Direct AI
    /// `project_new` / `project_open`) replaced its scene in place.
    fn sync_after_external_scene_replace(&mut self) {
        self.tabs.active_mut().sync_after_external_scene_replace();
        self.reset_transient_ui_state();
        self.new_project_kind = self.tabs.active().inferred_project_kind();
        self.quick_start.has_recovery = self.tabs.active().project_files.has_recovery_snapshot();
    }

    /// Cancels in-progress viewport drags and flushes debounced commands on the outgoing active tab
    /// before switching or closing tabs so no drag/edit leaks across tabs (`F-03`).
    fn finalize_active_tab_interactions(&mut self, ctx: Option<&egui::Context>) {
        let tab = self.tabs.active_mut();
        ui::viewport::cancel_gizmo_drag(&mut tab.scene, &mut self.gizmo_drag);
        ui::viewport::cancel_scene_gadget_drag(
            &mut tab.scene,
            &mut tab.showcase_camera,
            &mut self.scene_gadget_drag,
        );
        self.pixel_drag_start = None;
        if let Some(egui_ctx) = ctx {
            ui::viewport::cancel_poly_tool_drag(egui_ctx, &mut tab.scene);
            ui::flush_debounced_commands(egui_ctx, &mut tab.history, &mut tab.scene);
        }
    }

    /// Closes tab `id`, finalizing active drags only if `id` is active and cancelling any bound
    /// Direct AI task (`F-03`, `F-06`).
    fn close_tab_cleanly(&mut self, id: TabId, ctx: Option<&egui::Context>) {
        let was_active = self.tabs.active_id() == id;
        if was_active {
            self.finalize_active_tab_interactions(ctx);
        }
        self.ai_state.cancel_if_bound_to_tab(id);
        if self.tabs.close_tab(id) && was_active {
            self.reset_transient_ui_state();
            self.new_project_kind = self.tabs.active().inferred_project_kind();
        }
    }

    /// Switches to tab `id`, finalizing outgoing drags and resetting transient overlays (`F-03`).
    fn switch_to_tab(&mut self, id: TabId, ctx: Option<&egui::Context>) -> bool {
        if self.tabs.active_id() == id {
            return false;
        }
        self.finalize_active_tab_interactions(ctx);
        if !self.tabs.select_tab(id) {
            return false;
        }
        self.reset_transient_ui_state();
        self.new_project_kind = self.tabs.active().inferred_project_kind();
        true
    }

    /// Resets transient interaction/drag/dialog states whenever switching tabs or loading a scene.
    fn reset_transient_ui_state(&mut self) {
        self.pixel_drag_start = None;
        self.gizmo_drag = None;
        self.gizmo_mode = tessel_render::TransformGizmoMode::Move;
        self.rotate_axis_mode = ui::viewport::RotateAxisMode::Free;
        self.show_transform_gizmo = true;
        self.outliner_rename.clear();
        self.scene_gadget_drag = None;
        self.selected_showcase_camera = None;
        self.light_gizmo_selection = ui::viewport::LightGizmoSelection::default();
        self.interaction_tool = ui::viewport::ViewportInteractionTool::Select;
        self.free_view = false;
        self.pan_view = false;
        self.pan_axis_lock = tessel_render::PanAxisLock::Free;
        self.walk_view = false;
        self.export_dialog.status_message = None;
        self.export_dialog.turntable_clip = None;
        self.shortcuts_open = false;
        self.about_open = false;
        self.command_palette.open = false;
        self.command_palette.query.clear();
        self.command_palette.selected_index = 0;
        self.confirm_exit = false;
        self.confirm_new_project = false;
        self.pending_new_project = None;
        self.pending_mode_switch = None;
        self.pending_quick_start_confirm = None;
        self.pending_close_tab = None;
        self.walkthrough_character = None;
        self.walkthrough_camera_view = ui::view_renderer_bar::WalkthroughCameraView::ThirdPerson;
        self.walkthrough_pointer_lock = false;
    }

    fn open_loaded_bundle_in_gui(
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
                self.quick_start.open = false;
                self.reset_transient_ui_state();
                self.new_project_kind = self.tabs.active().inferred_project_kind();
                self.settings.record_recent_project(path);
                if let Err(err) = self.settings.save(&self.paths) {
                    tracing::error!("{err}");
                    self.last_error = Some(err.to_string());
                }
            }
            Err(err) => {
                self.last_error = Some(err);
            }
        }
    }

    fn active_view_renderer_workspace_kind(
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

    fn toggle_preview_or_view_renderer(&mut self, ctx: Option<&egui::Context>) {
        let tab = self.tabs.active();
        if !tab.is_studio_workspace() && tab.scene.active_mode == tessel_core::AppMode::Pixel {
            self.pixel_preview.open = !self.pixel_preview.open;
        } else {
            let currently_active = tab.scene.view_renderer.active;
            self.set_view_renderer_mode(!currently_active, None, ctx);
        }
    }

    fn set_view_renderer_mode(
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
            self.last_error = Some(format!("View Renderer switch failed: {err}"));
            return;
        }
        if active {
            let ws_kind = self.active_view_renderer_workspace_kind();
            if !was_active {
                self.walkthrough_helper_visual = ws_kind.default_helper_visual();
                let tab_ref = self.tabs.active();
                self.view_renderer_look_dev = ui::view_renderer_bar::ViewRendererLookDev {
                    sun_azimuth: tab_ref.scene.light_azimuth,
                    sun_elevation: tab_ref.scene.light_elevation,
                    shadow_preview: !tab_ref.scene.draft_mode,
                };
            } else if ws_kind == ui::view_renderer_bar::ViewRendererWorkspaceKind::VoxelStandalone
                && self.walkthrough_helper_visual == WalkthroughHelperVisual::HumanClay
            {
                self.walkthrough_helper_visual = WalkthroughHelperVisual::VoxelCharacter;
            }
            let tab = self.tabs.active_mut();
            self.free_view = true;
            self.pan_view = false;
            self.walk_view = false;
            self.selected_showcase_camera = None;
            self.light_gizmo_selection = ui::viewport::LightGizmoSelection::default();
            self.interaction_tool = ui::viewport::ViewportInteractionTool::Select;
            tab.scene.lowpoly_paint_mode = false;
            tab.scene.sculpt_mode = false;
            tab.scene.weight_paint_mode = false;
            self.walkthrough_bvh.sync(&tab.scene);
            if next_helper == ViewRendererHelper::SpawnCharacterHelper {
                if tab.camera_3d.distance > 1.0 {
                    self.walkthrough_third_person_distance = tab.camera_3d.distance;
                }
                let target = tab.camera_3d.target;
                let yaw = tab.camera_3d.yaw;
                let spawned = tessel_core::spawn_walkthrough_character(
                    &tab.scene,
                    &self.walkthrough_bvh,
                    [target.x, target.z],
                    target.y,
                    yaw,
                    self.walkthrough_character_config,
                );
                ui::view_renderer_bar::apply_walkthrough_camera_pose(
                    &mut tab.camera_3d,
                    &spawned,
                    self.walkthrough_camera_view,
                );
                self.walkthrough_character = Some(spawned);
            } else {
                if self.walkthrough_camera_view
                    == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
                {
                    tab.camera_3d
                        .set_distance(self.walkthrough_third_person_distance.max(2.0));
                }
                self.walkthrough_character = None;
                self.walkthrough_pointer_lock = false;
            }
        } else {
            if self.walkthrough_camera_view
                == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
            {
                tab.camera_3d
                    .set_distance(self.walkthrough_third_person_distance.max(2.0));
            }
            self.walkthrough_character = None;
            self.walkthrough_pointer_lock = false;
            self.free_view = false;
        }
    }

    fn set_walkthrough_camera_view(
        &mut self,
        next_view: ui::view_renderer_bar::WalkthroughCameraView,
    ) {
        if self.walkthrough_camera_view == next_view {
            return;
        }
        let tab = self.tabs.active_mut();
        match next_view {
            ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye => {
                if tab.camera_3d.distance > 0.8 {
                    self.walkthrough_third_person_distance = tab.camera_3d.distance;
                }
            }
            ui::view_renderer_bar::WalkthroughCameraView::ThirdPerson => {
                self.walkthrough_pointer_lock = false;
                tab.camera_3d
                    .set_distance(self.walkthrough_third_person_distance.max(2.5));
            }
        }
        self.walkthrough_camera_view = next_view;
        tab.camera_3d_target = None;
        if let Some(ch) = self.walkthrough_character.as_ref() {
            ui::view_renderer_bar::apply_walkthrough_camera_pose(
                &mut tab.camera_3d,
                ch,
                self.walkthrough_camera_view,
            );
        }
    }

    fn respawn_walkthrough_character(&mut self) {
        let tab = self.tabs.active_mut();
        self.walkthrough_bvh.sync(&tab.scene);
        let target = tab.camera_3d.target;
        let yaw = tab.camera_3d.yaw;
        let spawned = tessel_core::spawn_walkthrough_character(
            &tab.scene,
            &self.walkthrough_bvh,
            [target.x, target.z],
            target.y,
            yaw,
            self.walkthrough_character_config,
        );
        ui::view_renderer_bar::apply_walkthrough_camera_pose(
            &mut tab.camera_3d,
            &spawned,
            self.walkthrough_camera_view,
        );
        self.walkthrough_character = Some(spawned);
        self.walkthrough_walk_phase = 0.0;
        self.walkthrough_walk_blend = 0.0;
        self.walkthrough_gait_mode = tessel_core::math::GaitMode::Idle;
    }

    fn open_virtual_studio_for_node(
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
        self.new_project_kind = self.tabs.active().inferred_project_kind();
        let tab = self.tabs.active_mut();
        ui::viewport::focus_camera_on_selection_or_scene(&tab.scene, &mut tab.camera_3d);
        Ok(vs_tab_id)
    }

    fn commit_active_virtual_studio(&mut self, ctx: Option<&egui::Context>) -> Result<(), String> {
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

    fn discard_active_virtual_studio(&mut self, ctx: Option<&egui::Context>) {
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

    fn any_blocking_modal_open(&self) -> bool {
        self.confirm_new_project
            || self.confirm_exit
            || self.pending_mode_switch.is_some()
            || self.pending_quick_start_confirm.is_some()
            || self.pending_close_tab.is_some()
            || self.quick_start.open
            || self.shortcuts_open
            || self.about_open
            || self.command_palette.open
            || self.export_dialog.open
            || self.converter_dialog.open
            || self.settings_dialog.open
            || self.mcp_dialog.open
            || self.last_error.is_some()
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

        Self {
            tabs,
            pixel_drag_start: None,
            gizmo_drag: None,
            gizmo_mode: tessel_render::TransformGizmoMode::Move,
            rotate_axis_mode: ui::viewport::RotateAxisMode::Free,
            show_transform_gizmo: settings.ui_visibility.transform_gizmo,
            outliner_rename: ui::inspector::OutlinerRenameState::default(),
            scene_gadget_drag: None,
            selected_showcase_camera: None,
            light_gizmo_selection: ui::viewport::LightGizmoSelection::default(),
            gadget_visibility: ui::viewport::ViewportGadgetVisibility {
                camera: settings.ui_visibility.sun_camera_gadgets,
                sun: settings.ui_visibility.sun_camera_gadgets,
            },
            interaction_tool: ui::viewport::ViewportInteractionTool::default(),
            free_view: false,
            pan_view: false,
            pan_axis_lock: tessel_render::PanAxisLock::Free,
            walk_view: false,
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
            walkthrough_bvh: TwoLevelBvh::new(),
            walkthrough_character: None,
            walkthrough_camera_view: ui::view_renderer_bar::WalkthroughCameraView::ThirdPerson,
            walkthrough_pointer_lock: false,
            walkthrough_helper_visual: WalkthroughHelperVisual::HumanClay,
            view_renderer_look_dev: ui::view_renderer_bar::ViewRendererLookDev::default(),
            walkthrough_walk_phase: 0.0,
            walkthrough_walk_blend: 0.0,
            walkthrough_gait_mode: tessel_core::math::GaitMode::Idle,
            walkthrough_third_person_distance: 4.5,
            walkthrough_character_preset:
                ui::view_renderer_bar::WalkthroughCharacterPreset::HumanStandard,
            walkthrough_character_config: WalkthroughCharacterConfig::default(),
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
            paths,
            settings,
            mcp_token,
            live_mcp: None,
            mcp_debouncer: McpRedrawDebouncer::default(),
            jobs: BackgroundJobs::default(),
        }
    }
}

struct GpuState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    device_lost: Arc<AtomicBool>,
    software_fallback: bool,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    viewport_renderer: ViewportRenderer,
    mcp_render_worker: McpRenderWorker,
    viewport_texture_id: egui::TextureId,
    last_window_title: String,
    cursor_locked: bool,
    window_focused: bool,
}

/// Returns `true` when relative OS mouse pointer lock should be engaged for `FirstPersonEye` (`ARP3`, `au-031`).
pub fn should_engage_first_person_pointer_lock(
    view_renderer_active: bool,
    active_helper: ViewRendererHelper,
    camera_view: ui::view_renderer_bar::WalkthroughCameraView,
    pointer_lock_requested: bool,
    window_focused: bool,
    modal_open: bool,
) -> bool {
    view_renderer_active
        && active_helper == ViewRendererHelper::SpawnCharacterHelper
        && camera_view == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
        && pointer_lock_requested
        && window_focused
        && !modal_open
}

/// Returns `false` for OS pointer/wheel events that must not leak into `egui` widgets while
/// relative `FirstPersonEye` pointer lock is active (`ARP3`, Audit 2 `A2-2`).
pub fn should_forward_window_event_to_egui(cursor_locked: bool, event: &WindowEvent) -> bool {
    !(cursor_locked
        && matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::CursorEntered { .. }
                | WindowEvent::CursorLeft { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
        ))
}

/// Formats the OS window title showing active `.tessel` filename and unsaved `*` indicator.
pub fn format_window_title(current_path: Option<&std::path::Path>, unsaved: bool) -> String {
    let name = current_path
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("Untitled");
    if unsaved {
        format!("Tessel — {name}*")
    } else {
        format!("Tessel — {name}")
    }
}

impl GpuState {
    fn new(window: Arc<Window>) -> Result<Self, RenderError> {
        let size = window.inner_size();
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance.create_surface(Arc::clone(&window))?;

        let (adapter, software_fallback) =
            match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })) {
                Some(adapter) => (adapter, false),
                None => {
                    tracing::warn!(
                        "No hardware GPU adapter found; falling back to software adapter"
                    );
                    let fallback = pollster::block_on(instance.request_adapter(
                        &wgpu::RequestAdapterOptions {
                            power_preference: wgpu::PowerPreference::LowPower,
                            compatible_surface: Some(&surface),
                            force_fallback_adapter: true,
                        },
                    ))
                    .ok_or(RenderError::NoGpuAdapter)?;
                    (fallback, true)
                }
            };

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("tessel-device"),
                ..Default::default()
            },
            None,
        ))?;

        let device_lost = Arc::new(AtomicBool::new(false));
        let lost_flag = Arc::clone(&device_lost);
        device.set_device_lost_callback(move |reason, message| {
            tracing::error!("wgpu device lost ({reason:?}): {message}");
            lost_flag.store(true, Ordering::SeqCst);
        });
        device.on_uncaptured_error(Box::new(|error| {
            tracing::error!("wgpu uncaptured error: {error}");
        }));

        let caps = surface.get_capabilities(&adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| caps.formats.first().copied())
            .ok_or(RenderError::UnsupportedSurfaceFormat)?;

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto),
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let egui_ctx = egui::Context::default();
        ui::theme::apply_tactile_precision_theme(&egui_ctx);
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        egui_ctx.set_fonts(fonts);

        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );

        let mut egui_renderer = egui_wgpu::Renderer::new(&device, surface_format, None, 1, false);
        let viewport_renderer =
            ViewportRenderer::new(&device, surface_config.width, surface_config.height);
        let viewport_texture_id = egui_renderer.register_native_texture(
            &device,
            viewport_renderer.color_view(),
            wgpu::FilterMode::Linear,
        );

        let mcp_render_worker =
            McpRenderWorker::new(device.clone(), queue.clone(), Arc::clone(&device_lost));

        Ok(Self {
            window,
            surface,
            surface_config,
            device,
            queue,
            device_lost,
            software_fallback,
            egui_ctx,
            egui_state,
            egui_renderer,
            viewport_renderer,
            mcp_render_worker,
            viewport_texture_id,
            last_window_title: "Tessel".into(),
            cursor_locked: false,
            window_focused: true,
        })
    }

    fn sync_cursor_lock(&mut self, studio: &mut StudioState) {
        let vr = studio.tabs.active().scene.view_renderer;
        let desired = should_engage_first_person_pointer_lock(
            vr.active,
            vr.active_helper,
            studio.walkthrough_camera_view,
            studio.walkthrough_pointer_lock,
            self.window_focused,
            studio.any_blocking_modal_open(),
        );
        if !desired && studio.walkthrough_pointer_lock {
            // Fail closed: clear request whenever view/tab/modal/focus invalidates pointer lock
            // so closing a modal or switching tabs never unexpectedly re-grabs the OS cursor.
            studio.walkthrough_pointer_lock = false;
        }
        if desired == self.cursor_locked {
            return;
        }
        if desired {
            let grabbed = self
                .window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined));
            match grabbed {
                Ok(()) => {
                    self.window.set_cursor_visible(false);
                    self.cursor_locked = true;
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "OS window refused cursor grab for FirstPersonEye pointer lock"
                    );
                    studio.walkthrough_pointer_lock = false;
                    self.window.set_cursor_visible(true);
                    self.cursor_locked = false;
                }
            }
        } else {
            let _ = self.window.set_cursor_grab(CursorGrabMode::None);
            self.window.set_cursor_visible(true);
            self.cursor_locked = false;
        }
    }

    fn resize_surface(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.surface_config.width = width;
        self.surface_config.height = height;
        self.surface.configure(&self.device, &self.surface_config);
    }

    fn poll_live_mcp(&mut self, studio: &mut StudioState, now: Instant) -> McpPollOutcome {
        let mcp_render_worker = &self.mcp_render_worker;
        let pixels_per_point = self.egui_ctx.pixels_per_point();
        let viewport_size = self.viewport_renderer.size();
        studio.poll_live_mcp(now, viewport_size, pixels_per_point, |job| {
            mcp_render_worker.submit_or_reply_busy(job)
        })
    }

    fn render(&mut self, studio: &mut StudioState) -> Result<RenderOutcome, RenderError> {
        if self.device_lost.load(Ordering::SeqCst) {
            return Err(RenderError::SurfaceTexture(wgpu::SurfaceError::Lost));
        }

        let raw_input = self.egui_state.take_egui_input(&self.window);
        let mut desired_viewport = self.viewport_renderer.size();
        let mut hover_voxel = None;
        let mut active_gizmo_axis = None;
        let mut placement_ghost = None;
        let mut poly_face_handle = None;
        let mut character_overlay = tessel_render::CharacterViewportOverlay::default();
        let mut quick_action = ui::quick_start::QuickStartAction::None;
        let mut top_actions = ui::top_bar::TopBarActions::default();
        let mut toggle_mcp_server = false;
        let mut rotate_mcp = false;
        let mut save_and_quit = std::mem::take(&mut studio.pending_save_and_quit);
        let mut quick_action_confirmed = false;
        let mut export_action = ui::export_dialog::ExportAction::None;
        let mut converter_action = ui::converter_dialog::ConverterAction::None;
        let mut vs_bar_action = ui::virtual_studio_bar::VirtualStudioBarAction::None;
        let mut vr_bar_action = ui::view_renderer_bar::ViewRendererBarAction::None;
        let mut open_vs_node: Option<NodeId> = None;
        let mut palette_open_vs = false;
        let mut rig_io = ui::RigIoRequests::default();
        let mut tab_bar_actions = ui::tab_bar::TabBarActions::default();
        let mut removed_workspace_id: Option<String> = None;

        let mut dropped_dirty = false;
        let full_output = self.egui_ctx.run(raw_input, |ctx| {
            ui::set_active_tab_is_virtual_studio(ctx, studio.tabs.active().is_virtual_studio());
            let scene_uid_key = egui::Id::new("tessel_last_scene_uid");
            let cur_uid = studio.tabs.active().scene.scene_uid();
            let prev_uid = ctx.data(|d| d.get_temp::<u64>(scene_uid_key));
            if prev_uid.is_some_and(|uid| uid != cur_uid) {
                ui::clear_rig_status(ctx);
                ui::clear_debounced_commands(ctx);
            }
            ctx.data_mut(|d| d.insert_temp(scene_uid_key, cur_uid));

            let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
            {
                let tab = studio.tabs.active_mut();
                if let Some(goal) = tab.camera_3d_target {
                    if smooth_step_camera(&mut tab.camera_3d, goal, dt) {
                        ctx.request_repaint();
                    } else {
                        tab.camera_3d_target = None;
                    }
                }
                if let Some(goal) = tab.showcase_camera_target {
                    if smooth_step_camera(&mut tab.showcase_camera, goal, dt) {
                        ctx.request_repaint();
                    } else {
                        tab.showcase_camera_target = None;
                    }
                }
                let (target_az, target_el, snap_light) = if tab.scene.view_renderer.active
                    && !tab.is_studio_workspace()
                    && tab.scene.active_mode == tessel_core::AppMode::Voxel
                {
                    (
                        studio.view_renderer_look_dev.sun_azimuth,
                        studio.view_renderer_look_dev.sun_elevation,
                        true,
                    )
                } else {
                    (
                        tab.scene.light_azimuth,
                        tab.scene.light_elevation,
                        matches!(
                            studio.scene_gadget_drag,
                            Some(ui::viewport::SceneGadgetDrag::Sun { .. })
                        ),
                    )
                };
                if snap_light {
                    tab.display_light_azimuth = target_az;
                    tab.display_light_elevation = target_el;
                } else if smooth_step_light(
                    &mut tab.display_light_azimuth,
                    &mut tab.display_light_elevation,
                    target_az,
                    target_el,
                    dt,
                ) {
                    ctx.request_repaint();
                }
            }

            let mut requested_mode: Option<tessel_core::AppMode> = None;
            let modal_blocking_shortcuts = studio.any_blocking_modal_open();
            let other_modals_blocking_shortcuts_toggle = studio.confirm_new_project
                || studio.confirm_exit
                || studio.pending_mode_switch.is_some()
                || studio.pending_quick_start_confirm.is_some()
                || studio.pending_close_tab.is_some()
                || studio.quick_start.open
                || studio.about_open
                || studio.command_palette.open
                || studio.export_dialog.open
                || studio.converter_dialog.open
                || studio.settings_dialog.open
                || studio.mcp_dialog.open
                || studio.last_error.is_some();
            let other_modals_blocking_palette = studio.confirm_new_project
                || studio.confirm_exit
                || studio.pending_mode_switch.is_some()
                || studio.pending_quick_start_confirm.is_some()
                || studio.pending_close_tab.is_some()
                || studio.quick_start.open
                || studio.shortcuts_open
                || studio.about_open
                || studio.export_dialog.open
                || studio.converter_dialog.open
                || studio.settings_dialog.open
                || studio.mcp_dialog.open
                || studio.last_error.is_some();
            let vp_phys = self.viewport_renderer.size();
            let ppp_cur = ctx.pixels_per_point().max(0.5);
            let viewport_logical_size = [vp_phys.0 as f32 / ppp_cur, vp_phys.1 as f32 / ppp_cur];
            let view_renderer_active = studio.tabs.active().scene.view_renderer.active;
            if view_renderer_active {
                studio.walk_view = false;
                if !ctx.wants_keyboard_input() && !modal_blocking_shortcuts {
                    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                        if studio.walkthrough_pointer_lock {
                            studio.walkthrough_pointer_lock = false;
                            ctx.request_repaint();
                        } else {
                            vr_bar_action =
                                ui::view_renderer_bar::ViewRendererBarAction::ExitViewRenderer;
                        }
                    } else {
                        let helper = studio.tabs.active().scene.view_renderer.active_helper;
                        let (forward, right, up, sprint, jump_pressed, step_dt) = ctx.input(|i| {
                            let mut f = 0.0_f32;
                            let mut r = 0.0_f32;
                            let mut u = 0.0_f32;
                            if i.key_down(egui::Key::W) || i.key_down(egui::Key::ArrowUp) {
                                f += 1.0;
                            }
                            if i.key_down(egui::Key::S) || i.key_down(egui::Key::ArrowDown) {
                                f -= 1.0;
                            }
                            if i.key_down(egui::Key::D) || i.key_down(egui::Key::ArrowRight) {
                                r += 1.0;
                            }
                            if i.key_down(egui::Key::A) || i.key_down(egui::Key::ArrowLeft) {
                                r -= 1.0;
                            }
                            if i.key_down(egui::Key::E) {
                                u += 1.0;
                            }
                            if i.key_down(egui::Key::Q) {
                                u -= 1.0;
                            }
                            (
                                f,
                                r,
                                u,
                                i.modifiers.shift,
                                i.key_pressed(egui::Key::Space),
                                i.stable_dt.clamp(0.0, 0.1),
                            )
                        });
                        match helper {
                            ViewRendererHelper::CameraWalkNoclip => {
                                studio.walkthrough_character = None;
                                if forward != 0.0 || right != 0.0 || up != 0.0 {
                                    let speed = if sprint { 11.25_f32 } else { 4.5_f32 };
                                    let tab = studio.tabs.active_mut();
                                    tab.camera_3d_target = None;
                                    tab.camera_3d.walk_noclip(
                                        forward * speed * step_dt,
                                        right * speed * step_dt,
                                        up * speed * step_dt,
                                    );
                                    ctx.request_repaint();
                                }
                            }
                            ViewRendererHelper::SpawnCharacterHelper => {
                                let (toggle_eye_cam, toggle_pointer_lock) = ctx.input(|i| {
                                    let plain = !i.modifiers.command
                                        && !i.modifiers.ctrl
                                        && !i.modifiers.alt
                                        && !i.modifiers.shift;
                                    (
                                        plain && i.key_pressed(egui::Key::C),
                                        plain && i.key_pressed(egui::Key::L),
                                    )
                                });
                                if toggle_eye_cam {
                                    studio.set_walkthrough_camera_view(
                                        studio.walkthrough_camera_view.toggled(),
                                    );
                                    ctx.request_repaint();
                                } else if toggle_pointer_lock
                                    && studio.walkthrough_camera_view
                                        == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
                                {
                                    studio.walkthrough_pointer_lock =
                                        !studio.walkthrough_pointer_lock;
                                    ctx.request_repaint();
                                }
                                let tab = studio.tabs.active_mut();
                                studio.walkthrough_bvh.sync(&tab.scene);
                                if studio.walkthrough_character.is_none() {
                                    let t = tab.camera_3d.target;
                                    studio.walkthrough_character =
                                        Some(tessel_core::spawn_walkthrough_character(
                                            &tab.scene,
                                            &studio.walkthrough_bvh,
                                            [t.x, t.z],
                                            t.y,
                                            tab.camera_3d.yaw,
                                            studio.walkthrough_character_config,
                                        ));
                                }
                                if let Some(ch) = studio.walkthrough_character.as_mut() {
                                    let prev_xz =
                                        glam::Vec2::new(ch.feet_position.x, ch.feet_position.z);
                                    let input = WalkthroughInput {
                                        move_forward: forward,
                                        move_right: right,
                                        sprint,
                                        jump_pressed,
                                        yaw: tab.camera_3d.yaw,
                                    };
                                    tessel_core::step_walkthrough_character(
                                        ch,
                                        &tab.scene,
                                        &studio.walkthrough_bvh,
                                        input,
                                        step_dt,
                                    );
                                    let next_xz =
                                        glam::Vec2::new(ch.feet_position.x, ch.feet_position.z);
                                    let moved_dist = (next_xz - prev_xz).length();
                                    let (new_phase, new_blend, gait_mode) =
                                        advance_walkthrough_gait_state(
                                            studio.walkthrough_walk_phase,
                                            studio.walkthrough_walk_blend,
                                            moved_dist,
                                            step_dt,
                                            ch.grounded,
                                            ch.config.height,
                                            ch.config.walk_speed,
                                            ch.config.gravity,
                                        );
                                    studio.walkthrough_walk_phase = new_phase;
                                    studio.walkthrough_walk_blend = new_blend;
                                    studio.walkthrough_gait_mode = gait_mode;
                                    tab.camera_3d_target = None;
                                    ui::view_renderer_bar::apply_walkthrough_camera_pose(
                                        &mut tab.camera_3d,
                                        ch,
                                        studio.walkthrough_camera_view,
                                    );
                                    if forward != 0.0
                                        || right != 0.0
                                        || jump_pressed
                                        || !ch.grounded
                                        || ch.velocity.length_squared() > 1e-4
                                        || studio.walkthrough_walk_blend > 0.005
                                        || studio.walkthrough_gait_mode
                                            != tessel_core::math::GaitMode::Idle
                                    {
                                        ctx.request_repaint();
                                    }
                                }
                            }
                        }
                    }
                }
            } else if studio.tabs.active().scene.active_mode == tessel_core::AppMode::Pixel {
                studio.walk_view = false;
            }
            if !view_renderer_active
                && studio.walk_view
                && studio.tabs.active().scene.active_mode != tessel_core::AppMode::Pixel
                && !ctx.wants_keyboard_input()
                && !modal_blocking_shortcuts
                && studio.gizmo_drag.is_none()
                && studio.scene_gadget_drag.is_none()
            {
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    studio.walk_view = false;
                    studio.free_view = false;
                } else {
                    let (forward, right, sprint, dt) = ctx.input(|i| {
                        let mut f = 0.0_f32;
                        let mut r = 0.0_f32;
                        if i.key_down(egui::Key::W) || i.key_down(egui::Key::ArrowUp) {
                            f += 1.0;
                        }
                        if i.key_down(egui::Key::S) || i.key_down(egui::Key::ArrowDown) {
                            f -= 1.0;
                        }
                        if i.key_down(egui::Key::D) || i.key_down(egui::Key::ArrowRight) {
                            r += 1.0;
                        }
                        if i.key_down(egui::Key::A) || i.key_down(egui::Key::ArrowLeft) {
                            r -= 1.0;
                        }
                        (f, r, i.modifiers.shift, i.stable_dt.clamp(0.0, 0.1))
                    });
                    if forward != 0.0 || right != 0.0 {
                        let speed = if sprint { 2.5_f32 } else { 1.0_f32 };
                        let tab = studio.tabs.active_mut();
                        tab.camera_3d_target = None;
                        tab.camera_3d.walk(forward * speed * dt, right * speed * dt);
                        ctx.request_repaint();
                    }
                }
            }
            let mut ui_vis_changed = false;
            let mut ui_vis_grid_toggled = None;
            if !modal_blocking_shortcuts
                && studio.gizmo_drag.is_none()
                && studio.scene_gadget_drag.is_none()
            {
                let layout_out =
                    handle_ui_layout_shortcuts(ctx, &mut studio.settings.ui_visibility);
                if layout_out.changed {
                    ui_vis_changed = true;
                    ui_vis_grid_toggled = layout_out.grid_toggled;
                }
                let tab = studio.tabs.active_mut();
                if let Some(err) = handle_global_shortcuts(
                    ctx,
                    GlobalShortcutContext {
                        scene: &mut tab.scene,
                        history: &mut tab.history,
                        camera_3d: &mut tab.camera_3d,
                        camera_3d_target: &mut tab.camera_3d_target,
                        camera_2d: &mut tab.camera_2d,
                        viewport_logical_size,
                        requested_mode: &mut requested_mode,
                    },
                ) {
                    tracing::error!("{err}");
                    studio.last_error = Some(err);
                }
                if ui::viewport::handle_viewport_navigation_shortcuts(
                    ctx,
                    &mut tab.scene,
                    &mut studio.gizmo_mode,
                    &mut studio.show_transform_gizmo,
                    &mut studio.interaction_tool,
                    &mut studio.free_view,
                    &mut studio.pan_view,
                    &mut studio.pan_axis_lock,
                    &mut studio.walk_view,
                    &mut tab.render_preview,
                    &mut studio.selected_showcase_camera,
                ) {
                    ctx.request_repaint();
                }
            }
            if !ctx.wants_keyboard_input()
                && !other_modals_blocking_shortcuts_toggle
                && studio.gizmo_drag.is_none()
                && studio.scene_gadget_drag.is_none()
                && ctx.input(|i| {
                    !i.modifiers.command
                        && !i.modifiers.ctrl
                        && !i.modifiers.alt
                        && i.events
                            .iter()
                            .any(|e| matches!(e, egui::Event::Text(t) if t == "?"))
                })
            {
                studio.shortcuts_open = !studio.shortcuts_open;
            }
            if !ctx.wants_keyboard_input()
                && ctx.input(|i| i.modifiers.command && !i.modifiers.alt && i.key_pressed(egui::Key::K))
                && !other_modals_blocking_palette
                && studio.gizmo_drag.is_none()
                && studio.scene_gadget_drag.is_none()
            {
                studio.command_palette.open = !studio.command_palette.open;
                if !studio.command_palette.open {
                    studio.command_palette.query.clear();
                    studio.command_palette.selected_index = 0;
                }
            }
            if !ctx.wants_keyboard_input()
                && !modal_blocking_shortcuts
                && studio.gizmo_drag.is_none()
                && studio.scene_gadget_drag.is_none()
            {
                if ctx.input(|i| i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::E)) {
                    studio.export_dialog.open = true;
                }
                if ctx.input(|i| i.modifiers.command && i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::S))
                {
                    top_actions.save_as_project = true;
                } else if ctx.input(|i| i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::S)) {
                    top_actions.save_project = true;
                }
                if ctx.input(|i| i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::O)) {
                    top_actions.open_bundle_folder = true;
                }
                if !view_renderer_active {
                    if ctx.input(|i| i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::I)) {
                        if studio.tabs.active().is_studio_workspace() {
                            top_actions.import_studio_mesh_module = true;
                        } else {
                            top_actions.import_mesh = true;
                        }
                    }
                    if ctx.input(|i| i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::N)) {
                        top_actions.new_project = true;
                    }
                }
            }
            let mcp_port = studio.live_mcp.as_ref().map(|h| h.port);
            let is_studio_workspace = studio.tabs.active().is_studio_workspace();
            ui::set_active_tab_is_studio_workspace(ctx, is_studio_workspace);
            let mut requested_poly_entry = None;
            let bar = {
                let tab = studio.tabs.active_mut();
                ui::top_bar::show_top_bar(
                    ctx,
                    &mut tab.scene,
                    &mut tab.history,
                    self.software_fallback,
                    &mut studio.export_dialog.open,
                    mcp_port,
                    is_studio_workspace,
                    &mut studio.settings.ui_visibility,
                    studio.pixel_preview.open,
                )
            };
            if bar.ui_visibility_changed {
                ui_vis_changed = true;
                if bar.grid_toggled.is_some() {
                    ui_vis_grid_toggled = bar.grid_toggled;
                }
            }
            if ui_vis_changed {
                studio.show_transform_gizmo = studio.settings.ui_visibility.transform_gizmo;
                let sg = studio.settings.ui_visibility.sun_camera_gadgets;
                studio.gadget_visibility.camera = sg;
                studio.gadget_visibility.sun = sg;
                if !studio.settings.ui_visibility.light_gizmos {
                    studio.light_gizmo_selection.spot_rim_target = None;
                }
                if let Some(show_grid) = ui_vis_grid_toggled {
                    let tab = studio.tabs.active_mut();
                    tab.camera_2d.show_grid = show_grid;
                    if !tab.scene.is_view_renderer_locked()
                        && tab.scene.environment.show_grid != show_grid
                    {
                        let mut next_env = tab.scene.environment;
                        next_env.show_grid = show_grid;
                        ui::exec_history(
                            ctx,
                            &mut tab.history,
                            &mut tab.scene,
                            tessel_core::Command::SetEnvironmentSettings(next_env),
                        );
                    }
                }
                if let Err(err) = studio.settings.save(&studio.paths) {
                    tracing::warn!(error = %err, "Failed to save studio settings");
                    studio.last_error = Some(err.to_string());
                }
            }
            top_actions.open_mcp |= bar.open_mcp;
            top_actions.save_project |= bar.save_project;
            top_actions.save_as_project |= bar.save_as_project;
            top_actions.open_project |= bar.open_project;
            top_actions.open_bundle_folder |= bar.open_bundle_folder;
            top_actions.open_converter |= bar.open_converter;
            top_actions.toggle_view_renderer |= bar.toggle_view_renderer;
            top_actions.new_project |= bar.new_project;
            top_actions.new_studio_project |= bar.new_studio_project;
            top_actions.import_mesh |= bar.import_mesh;
            top_actions.import_vox |= bar.import_vox;
            top_actions.import_studio_tessel_folder |= bar.import_studio_tessel_folder;
            top_actions.import_studio_mesh_module |= bar.import_studio_mesh_module;
            top_actions.open_settings |= bar.open_settings;
            top_actions.open_welcome |= bar.open_welcome;
            top_actions.open_about |= bar.open_about;
            top_actions.open_shortcuts |= bar.open_shortcuts;
            if let Some(mode) = bar.request_mode_switch {
                requested_mode = Some(mode);
            }
            if let Some(tier) = bar.request_poly_entry {
                requested_poly_entry = Some(tier);
            }

            tab_bar_actions = ui::tab_bar::show_tab_bar(
                ctx,
                studio.tabs.tabs(),
                studio.tabs.active_id(),
                &studio.settings.workspaces,
            );

            if let Some(vs_session) = studio.tabs.active().virtual_studio.as_ref() {
                vs_bar_action = ui::virtual_studio_bar::show_virtual_studio_bar(
                    ctx,
                    vs_session,
                    studio.tabs.active().scene.is_view_renderer_locked(),
                );
            }
            if studio.tabs.active().scene.view_renderer.active {
                let ws_kind = studio.active_view_renderer_workspace_kind();
                let bar_act = ui::view_renderer_bar::show_view_renderer_bar(
                    ctx,
                    studio.tabs.active().scene.view_renderer,
                    ws_kind,
                    studio.view_renderer_look_dev,
                    studio.walkthrough_character.as_ref(),
                    studio.walkthrough_camera_view,
                    studio.walkthrough_pointer_lock,
                    studio.walkthrough_helper_visual,
                    studio.walkthrough_character_preset,
                    studio.walkthrough_character_config,
                );
                if bar_act != ui::view_renderer_bar::ViewRendererBarAction::None {
                    vr_bar_action = bar_act;
                }
            }

            if studio.settings.ui_visibility.status_bar {
                let tab = studio.tabs.active();
                match ui::status_bar::show_status_bar(
                    ctx,
                    &tab.scene,
                    &tab.history,
                    &tab.camera_3d,
                    &tab.camera_2d,
                    studio.free_view,
                    studio.pan_view,
                    studio.pan_axis_lock,
                    studio.walk_view,
                    tab.is_dirty(),
                    is_studio_workspace,
                ) {
                    ui::status_bar::StatusBarAction::None => {}
                    ui::status_bar::StatusBarAction::NewTessel => {
                        top_actions.new_project = true;
                    }
                    ui::status_bar::StatusBarAction::NewTesselStudio => {
                        top_actions.new_studio_project = true;
                    }
                }
            }
            {
                let tab = studio.tabs.active_mut();
                if studio.settings.ui_visibility.animation_timeline {
                    let live_cam = if tab.render_preview {
                        &tab.showcase_camera
                    } else {
                        &tab.camera_3d
                    };
                    ui::timeline::show_timeline_with_camera(
                        ctx,
                        &mut tab.scene,
                        &mut tab.history,
                        Some(live_cam),
                    );
                }
                if studio.settings.ui_visibility.left_toolbar {
                    let prev_compact = studio.settings.ui_visibility.left_toolbar_compact;
                    if tab.is_studio_workspace() {
                        let studio_tb = ui::studio_panel::show_studio_left_toolbar(
                            ctx,
                            &mut tab.scene,
                            &mut tab.history,
                            &mut studio.interaction_tool,
                            &mut studio.show_transform_gizmo,
                            &mut studio.gizmo_mode,
                            &mut studio.free_view,
                            &mut studio.settings.ui_visibility.left_toolbar_compact,
                        );
                        top_actions.import_studio_tessel_folder |= studio_tb.import_tessel_folder;
                        top_actions.import_studio_mesh_module |= studio_tb.import_mesh_module;
                        top_actions.toggle_view_renderer |= studio_tb.toggle_view_renderer;
                    } else {
                        rig_io.merge(ui::toolbar::show_toolbar(
                            ctx,
                            &mut tab.scene,
                            &mut tab.history,
                            &mut studio.interaction_tool,
                            &mut studio.free_view,
                            &mut studio.settings.ui_visibility.left_toolbar_compact,
                        ));
                    }
                    if studio.settings.ui_visibility.left_toolbar_compact != prev_compact {
                        if let Err(err) = studio.settings.save(&studio.paths) {
                            tracing::warn!(error = %err, "Failed to save studio settings");
                            studio.last_error = Some(err.to_string());
                        }
                    }
                }
            }
            let prev_uid_before_inspector = studio.tabs.active().scene.scene_uid();
            if studio.settings.ui_visibility.right_sidebar {
                let mut ui_vis = studio.settings.ui_visibility;
                let prev_tab = ui_vis.active_inspector_tab;
                let active_tab_id = studio.tabs.active_id();
                let ref_plane_root = active_reference_plane_root(
                    studio.tabs.active(),
                    &studio.settings.workspaces,
                    &studio.export_dialog.output_dir,
                );
                ui::inspector::set_active_reference_plane_root(ctx, ref_plane_root.as_deref());
                let tab = studio.tabs.active_mut();
                rig_io.merge(ui::inspector::show_inspector(
                    ctx,
                    active_tab_id,
                    &mut tab.scene,
                    &mut tab.history,
                    &mut studio.ai_state,
                    &studio.export_dialog.output_dir,
                    &studio.settings,
                    ui::inspector::InspectorCameraRefs {
                        camera_3d: &mut tab.camera_3d,
                        camera_3d_target: &mut tab.camera_3d_target,
                        showcase_camera: &mut tab.showcase_camera,
                        showcase_camera_target: &mut tab.showcase_camera_target,
                    },
                    &mut studio.show_transform_gizmo,
                    &mut studio.gizmo_mode,
                    &mut studio.free_view,
                    &mut tab.render_preview,
                    &mut studio.interaction_tool,
                    &mut studio.outliner_rename,
                    &mut ui_vis,
                ));
                studio.settings.ui_visibility = ui_vis;
                if ui_vis.active_inspector_tab != prev_tab {
                    if let Err(err) = studio.settings.save(&studio.paths) {
                        tracing::warn!(error = %err, "Failed to save studio settings");
                        studio.last_error = Some(err.to_string());
                    }
                }
            }
            if studio.tabs.active().scene.scene_uid() != prev_uid_before_inspector {
                studio.sync_after_external_scene_replace();
            }
            if let Some(nid) = ui::take_open_virtual_studio_request(ctx) {
                open_vs_node = Some(nid);
            }
            if let Some(saved_path) = studio.ai_state.last_saved_path.take() {
                let tab = studio.tabs.active_mut();
                let rev = tab.scene.revision;
                tab.finish_save(saved_path, rev);
                studio.new_project_kind = studio.tabs.active().inferred_project_kind();
            }
            if let Some(opened_path) = studio.ai_state.last_opened_path.take() {
                let tab = studio.tabs.active_mut();
                let rev = tab.scene.revision;
                tab.finish_open(opened_path, rev);
                studio.new_project_kind = studio.tabs.active().inferred_project_kind();
            }
            ui::set_converter_dialog_open(ctx, studio.converter_dialog.open);
            let pointer_lock_active = {
                let vr = studio.tabs.active().scene.view_renderer;
                should_engage_first_person_pointer_lock(
                    vr.active,
                    vr.active_helper,
                    studio.walkthrough_camera_view,
                    studio.walkthrough_pointer_lock,
                    self.window_focused,
                    modal_blocking_shortcuts,
                )
            };
            let vp_out = {
                let tab = studio.tabs.active_mut();
                let out = ui::viewport::show_viewport(
                    ctx,
                    self.viewport_texture_id,
                    &mut tab.scene,
                    &mut tab.history,
                    &mut tab.camera_3d,
                    &mut tab.camera_3d_target,
                    &mut tab.showcase_camera,
                    &mut tab.showcase_camera_target,
                    (tab.display_light_azimuth, tab.display_light_elevation),
                    &mut tab.camera_2d,
                    &mut studio.pixel_drag_start,
                    &mut studio.gizmo_drag,
                    &mut studio.gizmo_mode,
                    &mut studio.rotate_axis_mode,
                    &mut studio.show_transform_gizmo,
                    &mut studio.scene_gadget_drag,
                    &mut studio.selected_showcase_camera,
                    &mut studio.light_gizmo_selection,
                    &mut studio.gadget_visibility,
                    &mut studio.interaction_tool,
                    &mut studio.free_view,
                    &mut studio.pan_view,
                    &mut studio.pan_axis_lock,
                    &mut studio.walk_view,
                    &mut tab.render_preview,
                    &studio.settings.ui_visibility,
                    pointer_lock_active,
                );
                if tab.scene.view_renderer.active
                    && tab.scene.view_renderer.active_helper
                        == ViewRendererHelper::SpawnCharacterHelper
                    && studio.walkthrough_camera_view
                        == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
                {
                    if let Some(ch) = studio.walkthrough_character.as_ref() {
                        ui::view_renderer_bar::apply_walkthrough_camera_pose(
                            &mut tab.camera_3d,
                            ch,
                            studio.walkthrough_camera_view,
                        );
                    }
                }
                out
            };
            desired_viewport = vp_out.desired_size;
            hover_voxel = vp_out.hover_voxel;
            active_gizmo_axis = vp_out.active_gizmo_axis;
            placement_ghost = vp_out.placement_ghost;
            poly_face_handle = vp_out.poly_face_handle;
            character_overlay = vp_out.character_overlay;
            export_action = ui::export_dialog::show_export_dialog(
                ctx,
                &studio.tabs.active().scene,
                &studio.tabs.active().camera_3d,
                &mut studio.export_dialog,
            );
            converter_action =
                ui::converter_dialog::show_converter_dialog(ctx, &mut studio.converter_dialog);
            {
                let tab = studio.tabs.active_mut();
                ui::show_ux4_dialogs(ctx, &mut tab.scene, &mut tab.history);
            }
            ui::show_ui_warning_toast(ctx);
            if handle_dropped_files(ctx, studio) {
                dropped_dirty = true;
            }
            removed_workspace_id = ui::settings_dialog::show_settings_dialog(
                ctx,
                ui::settings_dialog::SettingsDialogContext {
                    state: &mut studio.settings_dialog,
                    settings: &mut studio.settings,
                    paths: &studio.paths,
                    ai_config: &mut studio.ai_state.config,
                    export_dir: &mut studio.export_dialog.output_dir,
                    live_mcp: studio.live_mcp.as_ref(),
                    mcp_dialog_open: &mut studio.mcp_dialog.open,
                },
            );
            let mcp_action = ui::mcp_dialog::show_mcp_dialog(
                ctx,
                &mut studio.mcp_dialog,
                studio.live_mcp.as_ref(),
                &studio.mcp_token,
                &studio.export_dialog.output_dir,
            );
            toggle_mcp_server |= mcp_action.toggle_server;
            rotate_mcp |= mcp_action.rotate_token;
            if studio
                .mcp_debouncer
                .set_enabled(studio.mcp_dialog.debounce_redraw)
            {
                ctx.request_repaint();
            }
            quick_action = ui::quick_start::show_quick_start(
                ctx,
                &mut studio.quick_start,
                &studio.settings.recent_projects,
            );
            if top_actions.open_shortcuts && !other_modals_blocking_shortcuts_toggle {
                studio.shortcuts_open = true;
            }
            if studio.shortcuts_open && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                studio.shortcuts_open = false;
            } else {
                ui::shortcuts_dialog::show_shortcuts_dialog(ctx, &mut studio.shortcuts_open);
            }
            ui::quick_start::show_about_dialog(ctx, &mut studio.about_open);
            ui::pixel_preview::show_pixel_preview(
                ctx,
                &studio.tabs.active().scene,
                is_studio_workspace,
                &mut studio.pixel_preview,
            );
            {
                let tab = studio.tabs.active_mut();
                ui::command_palette::show_command_palette(
                    ctx,
                    ui::command_palette::CommandPaletteContext {
                        state: &mut studio.command_palette,
                        scene: &mut tab.scene,
                        history: &mut tab.history,
                        camera_3d: &mut tab.camera_3d,
                        camera_3d_target: &mut tab.camera_3d_target,
                        camera_2d: &mut tab.camera_2d,
                        viewport_logical_size,
                        export_open: &mut studio.export_dialog.open,
                        import_mesh: &mut top_actions.import_mesh,
                        new_project: &mut top_actions.new_project,
                        requested_mode: &mut requested_mode,
                        free_view: &mut studio.free_view,
                        pan_view: &mut studio.pan_view,
                        walk_view: &mut studio.walk_view,
                        toggle_view_renderer: &mut top_actions.toggle_view_renderer,
                        open_virtual_studio: &mut palette_open_vs,
                        open_converter: &mut top_actions.open_converter,
                    },
                );
            }
            if is_canvas_mode(studio.tabs.active().scene.active_mode) {
                let inferred = crate::tabs::infer_canvas_origin(&studio.tabs.active().scene);
                studio.tabs.active_mut().character_origin = inferred;
            }
            if let Some(target_tier) = requested_poly_entry {
                let target_kind = NewProjectKind::from_poly_entry_tier(target_tier);
                let tab = studio.tabs.active();
                let returning_from_character = !tab.is_studio_workspace()
                    && tab.scene.active_mode == tessel_core::AppMode::Character
                    && tab.character_origin.matches_poly_entry_tier(target_tier);
                let already_active = !tab.is_studio_workspace()
                    && tab.scene.active_mode == tessel_core::AppMode::LowPoly
                    && tab.scene.single_asset_type_file() == target_tier;
                if returning_from_character {
                    requested_mode = Some(tessel_core::AppMode::LowPoly);
                } else if !already_active {
                    let has_unsaved = tab.is_dirty();
                    let has_saved_file = tab.project_files.current_path.is_some();
                    if should_confirm_discard(&tab.scene, has_unsaved, has_saved_file) {
                        studio.pending_mode_switch = Some(PendingModeSwitch { target_kind });
                    } else {
                        studio.pending_mode_switch = None;
                        studio.new_project_kind = target_kind;
                        studio.pending_new_project = Some(target_kind);
                    }
                }
            }
            if top_actions.new_studio_project {
                top_actions.new_studio_project = false;
                let tab = studio.tabs.active();
                let has_unsaved = tab.is_dirty();
                let has_saved_file = tab.project_files.current_path.is_some();
                if should_confirm_discard(&tab.scene, has_unsaved, has_saved_file) {
                    studio.pending_mode_switch = Some(PendingModeSwitch {
                        target_kind: NewProjectKind::TesselStudio,
                    });
                } else {
                    studio.pending_mode_switch = None;
                    studio.new_project_kind = NewProjectKind::TesselStudio;
                    studio.pending_new_project = Some(NewProjectKind::TesselStudio);
                }
            }
            if let Some(target_mode) = requested_mode {
                let tab = studio.tabs.active_mut();
                let has_unsaved = tab.is_dirty();
                let has_saved_file = tab.project_files.current_path.is_some();
                if let Err(err) = request_mode_switch(
                    &mut tab.scene,
                    &mut tab.history,
                    &mut tab.character_origin,
                    &mut studio.pending_mode_switch,
                    &mut studio.pending_new_project,
                    has_unsaved,
                    has_saved_file,
                    target_mode,
                ) {
                    tracing::error!("{err}");
                    studio.last_error = Some(err);
                }
            }
            if let Some(pending) = studio.pending_mode_switch.take() {
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    // Dismiss without changing mode.
                } else {
                    let mut open = true;
                    let mut keep_open = true;
                    let target_kind = pending.target_kind;
                    let mode_label = target_kind.label();
                    let has_unsaved = studio.tabs.active().is_dirty();
                    egui::Window::new(format!("Switch to {mode_label} (New Project)"))
                        .open(&mut open)
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                        .fixed_size(egui::vec2(420.0, 165.0))
                        .show(ctx, |ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Switching to {mode_label} starts a new empty project and discards the current scene. To bring existing objects into another mode, use the Convert tool instead."
                                ))
                                .size(12.0)
                                .color(ui::theme::tokens::ON_SURFACE),
                            );
                            if has_unsaved {
                                ui.add_space(8.0);
                                ui.label(
                                    egui::RichText::new(
                                        "Unsaved changes in the current scene will be lost.",
                                    )
                                    .size(11.5)
                                    .color(ui::theme::tokens::ERROR),
                                );
                            }
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                let create_btn = egui::Button::new(
                                    egui::RichText::new(format!("New {mode_label} Project"))
                                        .strong()
                                        .color(ui::theme::tokens::ON_PRIMARY),
                                )
                                .fill(ui::theme::tokens::PRIMARY_CONTAINER)
                                .corner_radius(egui::CornerRadius::same(4));
                                if ui.add(create_btn).clicked() {
                                    studio.new_project_kind = target_kind;
                                    studio.pending_new_project = Some(target_kind);
                                    keep_open = false;
                                }
                                if ui.button("Cancel").clicked() {
                                    keep_open = false;
                                }
                            });
                        });
                    if open && keep_open {
                        studio.pending_mode_switch = Some(pending);
                    }
                }
            }
            if let Some(ui_err) = ui::take_ui_error(ctx) {
                studio.last_error = Some(ui_err);
            }
            if top_actions.new_project {
                studio.confirm_new_project = true;
                top_actions.new_project = false;
            }
            if studio.confirm_new_project {
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    studio.confirm_new_project = false;
                } else {
                    let mut open = studio.confirm_new_project;
                    let has_unsaved = studio.tabs.active().is_dirty();
                    egui::Window::new("New Project")
                        .open(&mut open)
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                        .fixed_size(egui::vec2(420.0, 210.0))
                        .show(ctx, |ui| {
                            ui.label(
                                egui::RichText::new("Select workspace:")
                                    .strong()
                                    .size(12.0)
                                    .color(ui::theme::tokens::ON_SURFACE),
                            );
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let is_tessel = !studio.new_project_kind.is_studio();
                                if ui
                                    .selectable_label(is_tessel, "Tessel (.tessel Asset)")
                                    .clicked()
                                    && !is_tessel
                                {
                                    studio.new_project_kind = NewProjectKind::Voxel;
                                }
                                if ui
                                    .selectable_label(!is_tessel, "Tessel Studio (.tesselstudio)")
                                    .clicked()
                                {
                                    studio.new_project_kind = NewProjectKind::TesselStudio;
                                }
                            });
                            ui.add_space(8.0);
                            if studio.new_project_kind.is_studio() {
                                ui.label(
                                    egui::RichText::new(
                                        "Modular multi-group assembly workspace: all mediums render together with Structural Clay Pass & View Renderer walkthrough.",
                                    )
                                    .size(11.0)
                                    .color(ui::theme::tokens::ON_SURFACE_VARIANT),
                                );
                            } else {
                                ui.label(
                                    egui::RichText::new("Asset medium / poly entry tier:")
                                        .size(11.0)
                                        .color(ui::theme::tokens::ON_SURFACE_VARIANT),
                                );
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    for kind in NewProjectKind::TESSEL_ASSET_KINDS {
                                        let selected = studio.new_project_kind == kind;
                                        if ui.selectable_label(selected, kind.label()).clicked() {
                                            studio.new_project_kind = kind;
                                        }
                                    }
                                });
                            }
                            if has_unsaved {
                                ui.add_space(8.0);
                                ui.label(
                                    egui::RichText::new(
                                        "Unsaved changes in the current scene will be lost.",
                                    )
                                    .size(11.5)
                                    .color(ui::theme::tokens::ERROR),
                                );
                            }
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                let confirm_btn = egui::Button::new(
                                    egui::RichText::new("Create New Project")
                                        .strong()
                                        .color(ui::theme::tokens::ON_PRIMARY),
                                )
                                .fill(ui::theme::tokens::PRIMARY_CONTAINER)
                                .corner_radius(egui::CornerRadius::same(4));
                                if ui.add(confirm_btn).clicked() {
                                    studio.pending_new_project = Some(studio.new_project_kind);
                                    studio.confirm_new_project = false;
                                }
                                if ui.button("Cancel").clicked() {
                                    studio.confirm_new_project = false;
                                }
                            });
                        });
                    studio.confirm_new_project = open && studio.confirm_new_project;
                }
            }
            if let Some(close_id) = studio.pending_close_tab.take() {
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    // Dismiss without closing tab.
                } else {
                    let mut open = true;
                    let mut keep_open = true;
                    let tab_title = studio
                        .tabs
                        .by_id(close_id)
                        .map(TabSession::title)
                        .unwrap_or_else(|| "Untitled".into());
                    egui::Window::new("Close Unsaved Tab?")
                        .open(&mut open)
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                        .fixed_size(egui::vec2(380.0, 130.0))
                        .show(ctx, |ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Tab '{tab_title}' has unsaved changes. Discard changes and close this tab?"
                                ))
                                .size(12.0)
                                .color(ui::theme::tokens::ON_SURFACE),
                            );
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                let discard_btn = egui::Button::new(
                                    egui::RichText::new("Discard & Close")
                                        .strong()
                                        .color(ui::theme::tokens::ON_PRIMARY),
                                )
                                .fill(ui::theme::tokens::ERROR)
                                .corner_radius(egui::CornerRadius::same(4));
                                if ui.add(discard_btn).clicked() {
                                    studio.close_tab_cleanly(close_id, Some(ctx));
                                    keep_open = false;
                                }
                                if ui.button("Cancel").clicked() {
                                    keep_open = false;
                                }
                            });
                        });
                    if open && keep_open {
                        studio.pending_close_tab = Some(close_id);
                    }
                }
            }
            if studio.confirm_exit {
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    studio.confirm_exit = false;
                } else {
                    let mut open = studio.confirm_exit;
                    let dirty_titles = studio.tabs.dirty_titles();
                    let exit_msg = if dirty_titles.len() <= 1 {
                        "You have unsaved changes in this project. Would you like to save before closing Tessel?".to_string()
                    } else {
                        format!(
                            "You have unsaved changes in {} open tabs ({}). Save each dirty tab before closing Tessel?",
                            dirty_titles.len(),
                            dirty_titles.join(", ")
                        )
                    };
                    egui::Window::new("Unsaved Changes")
                        .open(&mut open)
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                        .fixed_size(egui::vec2(400.0, 145.0))
                        .show(ctx, |ui| {
                            ui.label(
                                egui::RichText::new(exit_msg)
                                    .size(12.0)
                                    .color(ui::theme::tokens::ON_SURFACE),
                            );
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                let save_btn = egui::Button::new(
                                    egui::RichText::new("Save & Quit")
                                        .strong()
                                        .color(ui::theme::tokens::ON_PRIMARY),
                                )
                                .fill(ui::theme::tokens::PRIMARY_CONTAINER)
                                .corner_radius(egui::CornerRadius::same(4));
                                if ui.add(save_btn).clicked() {
                                    if let Some(dirty_id) = studio.tabs.first_dirty_id() {
                                        studio.switch_to_tab(dirty_id, Some(ctx));
                                        save_and_quit = true;
                                    } else {
                                        studio.quit_confirmed = true;
                                    }
                                    studio.confirm_exit = false;
                                }
                                let discard_btn = egui::Button::new(
                                    egui::RichText::new("Discard & Quit")
                                        .strong()
                                        .color(ui::theme::tokens::ON_PRIMARY),
                                )
                                .fill(ui::theme::tokens::ERROR)
                                .corner_radius(egui::CornerRadius::same(4));
                                if ui.add(discard_btn).clicked() {
                                    studio.quit_confirmed = true;
                                    studio.confirm_exit = false;
                                }
                                if ui.button("Cancel").clicked() {
                                    studio.confirm_exit = false;
                                }
                            });
                        });
                    studio.confirm_exit = open && studio.confirm_exit;
                }
            }
            if let Some(pending_qs) = studio.pending_quick_start_confirm.take() {
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    // Dismiss without discarding current scene.
                } else {
                    let mut open = true;
                    let mut keep_open = true;
                    egui::Window::new("Discard Unsaved Changes?")
                        .open(&mut open)
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                        .fixed_size(egui::vec2(400.0, 145.0))
                        .show(ctx, |ui| {
                            ui.label(
                                egui::RichText::new(
                                    "Opening this project will discard unsaved changes in your current scene.",
                                )
                                .size(12.0)
                                .color(ui::theme::tokens::ON_SURFACE),
                            );
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                let continue_btn = egui::Button::new(
                                    egui::RichText::new("Discard & Open")
                                        .strong()
                                        .color(ui::theme::tokens::ON_PRIMARY),
                                )
                                .fill(ui::theme::tokens::PRIMARY_CONTAINER)
                                .corner_radius(egui::CornerRadius::same(4));
                                if ui.add(continue_btn).clicked() {
                                    quick_action = pending_qs.clone();
                                    quick_action_confirmed = true;
                                    keep_open = false;
                                }
                                if ui.button("Cancel").clicked() {
                                    keep_open = false;
                                }
                            });
                        });
                    if open && keep_open {
                        studio.pending_quick_start_confirm = Some(pending_qs);
                    }
                }
            }
            if let Some(err_msg) = studio.last_error.clone() {
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    studio.last_error = None;
                } else {
                    let mut open = true;
                    egui::Window::new("Operation Failed")
                        .open(&mut open)
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                        .fixed_size(egui::vec2(400.0, 120.0))
                        .show(ctx, |ui| {
                            ui.label(
                                egui::RichText::new(&err_msg)
                                    .size(12.0)
                                    .color(ui::theme::tokens::ERROR),
                            );
                            ui.add_space(12.0);
                            if ui.button("Dismiss").clicked() {
                                studio.last_error = None;
                            }
                        });
                    if !open {
                        studio.last_error = None;
                    }
                }
            }
        });

        let mut ui_dirty_post_ui = dropped_dirty;
        if let Some(removed_ws) = removed_workspace_id {
            studio.tabs.detach_workspace(&removed_ws);
            ui_dirty_post_ui = true;
        }
        if let Some(sel_id) = tab_bar_actions.select_tab {
            if studio.switch_to_tab(sel_id, Some(&self.egui_ctx)) {
                ui_dirty_post_ui = true;
            }
        }
        if let Some(close_id) = tab_bar_actions.close_tab {
            let is_dirty = studio
                .tabs
                .by_id(close_id)
                .is_some_and(TabSession::is_dirty);
            if is_dirty {
                studio.pending_close_tab = Some(close_id);
            } else {
                studio.close_tab_cleanly(close_id, Some(&self.egui_ctx));
            }
            ui_dirty_post_ui = true;
        }
        if let Some(ws_opt) = tab_bar_actions.new_tab {
            match create_project_scene(studio.new_project_kind) {
                Ok((mut next_scene, next_history)) => {
                    studio.settings.apply_default_environment(&mut next_scene);
                    studio.finalize_active_tab_interactions(Some(&self.egui_ctx));
                    match studio
                        .tabs
                        .open_new_tab(ws_opt, next_scene, next_history, None)
                    {
                        Ok(_) => {
                            studio.reset_transient_ui_state();
                        }
                        Err(err) => {
                            studio.last_error = Some(err);
                        }
                    }
                }
                Err(err) => {
                    studio.last_error = Some(err);
                }
            }
            ui_dirty_post_ui = true;
        }

        let quick_action_needs_confirm = matches!(
            quick_action,
            ui::quick_start::QuickStartAction::OpenExample(_)
                | ui::quick_start::QuickStartAction::RecoverSession
        ) && studio.tabs.active().is_dirty()
            && !quick_action_confirmed;

        if quick_action_needs_confirm {
            studio.pending_quick_start_confirm = Some(quick_action);
            ui_dirty_post_ui = true;
        } else {
            match quick_action {
                ui::quick_start::QuickStartAction::OpenExample(example) => {
                    match example.load_copy() {
                        Ok(loaded) => {
                            studio.replace_scene(loaded, HistoryStack::new(), false);
                            let tab = studio.tabs.active_mut();
                            if let Some((target, yaw_deg, pitch_deg, distance)) =
                                example.camera_pose()
                            {
                                tab.camera_3d.target = glam::Vec3::from(target);
                                tab.camera_3d.yaw = yaw_deg.to_radians();
                                tab.camera_3d.pitch = pitch_deg.to_radians();
                                tab.camera_3d.set_distance(distance);
                            }
                            // Keep current_path = None so Ctrl+S always prompts Save As
                            // and never overwrites the original example file.
                            tab.set_file_path(None);
                            tab.project_files.mark_baseline_revision(tab.scene.revision);
                            ui_dirty_post_ui = true;
                        }
                        Err(err) => {
                            studio.quick_start.open = true;
                            studio.quick_start.error_message = Some(err);
                            ui_dirty_post_ui = true;
                        }
                    }
                }
                ui::quick_start::QuickStartAction::RecoverSession => {
                    match studio
                        .tabs
                        .active_mut()
                        .project_files
                        .load_recovery_snapshot()
                    {
                        Ok(loaded) => {
                            studio.replace_scene(loaded, HistoryStack::new(), false);
                            studio.quick_start.has_recovery =
                                studio.tabs.active().project_files.has_recovery_snapshot();
                            ui_dirty_post_ui = true;
                        }
                        Err(err) => {
                            studio.quick_start.open = true;
                            studio.quick_start.error_message = Some(err);
                            ui_dirty_post_ui = true;
                        }
                    }
                }
                ui::quick_start::QuickStartAction::OpenRecent(path) => {
                    match load_project_or_detect_legacy(&path) {
                        Ok(bundle) => {
                            studio.open_loaded_bundle_in_gui(path, bundle, Some(&self.egui_ctx));
                            ui_dirty_post_ui = true;
                        }
                        Err(OpenBundleError::Legacy { schema_version }) => {
                            studio.quick_start.open = false;
                            studio
                                .converter_dialog
                                .open_for_legacy_file(path, schema_version);
                            ui_dirty_post_ui = true;
                        }
                        Err(OpenBundleError::Other(err)) => {
                            studio.quick_start.open = true;
                            studio.quick_start.error_message = Some(err);
                            ui_dirty_post_ui = true;
                        }
                    }
                }
                ui::quick_start::QuickStartAction::NewPixel
                | ui::quick_start::QuickStartAction::NewVoxel
                | ui::quick_start::QuickStartAction::OpenAiWorkspace => {
                    let target_kind = match quick_action {
                        ui::quick_start::QuickStartAction::NewPixel => NewProjectKind::Pixel,
                        _ => NewProjectKind::Voxel,
                    };
                    let tab = studio.tabs.active();
                    let has_unsaved = tab.is_dirty();
                    let has_saved_file = tab.project_files.current_path.is_some();
                    if has_unsaved || has_saved_file {
                        studio.pending_mode_switch = Some(PendingModeSwitch { target_kind });
                        ui_dirty_post_ui = true;
                    } else {
                        studio.pending_new_project = Some(target_kind);
                    }
                }
                ui::quick_start::QuickStartAction::NewCharacter => {
                    let tab = studio.tabs.active();
                    let has_unsaved = tab.is_dirty();
                    let has_saved_file = tab.project_files.current_path.is_some();
                    if !has_unsaved && !has_saved_file {
                        match create_character_project_scene() {
                            Ok((mut next_scene, next_history)) => {
                                studio.settings.apply_default_environment(&mut next_scene);
                                studio.replace_scene(next_scene, next_history, true);
                                let t = studio.tabs.active_mut();
                                t.set_file_path(None);
                                t.project_files.mark_baseline_revision(t.scene.revision);
                                ui_dirty_post_ui = true;
                            }
                            Err(err) => {
                                tracing::error!("{err}");
                                studio.last_error = Some(err);
                                ui_dirty_post_ui = true;
                            }
                        }
                    } else {
                        let tab = studio.tabs.active_mut();
                        if let Err(err) = ui::quick_start::apply_quick_start_preset(
                            &quick_action,
                            &mut tab.scene,
                            &mut tab.history,
                        ) {
                            studio.last_error = Some(err);
                            ui_dirty_post_ui = true;
                        } else {
                            ui_dirty_post_ui = true;
                        }
                    }
                }
                ui::quick_start::QuickStartAction::None => {}
            }
        }

        match studio.jobs.standard_export.poll() {
            Ok(Some(res)) => {
                studio.export_dialog.status_message = Some(res);
                ui_dirty_post_ui = true;
            }
            Ok(None) => {}
            Err(err) => {
                studio.export_dialog.status_message = Some(Err(err.into()));
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.viewport_screenshot.poll() {
            Ok(Some(res)) => {
                studio.export_dialog.status_message = Some(res);
                ui_dirty_post_ui = true;
            }
            Ok(None) => {}
            Err(err) => {
                studio.export_dialog.status_message = Some(Err(err.into()));
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.turntable_gif.poll() {
            Ok(Some(res)) => {
                studio.export_dialog.status_message = Some(res);
                ui_dirty_post_ui = true;
            }
            Ok(None) => {}
            Err(err) => {
                studio.export_dialog.status_message = Some(Err(err.into()));
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.sprite_sheet.poll() {
            Ok(Some(Ok(msg))) => {
                studio.export_dialog.status_message = Some(Ok(msg));
                ui_dirty_post_ui = true;
            }
            Ok(Some(Err(err))) => {
                studio.export_dialog.status_message = Some(Err(err));
                ui_dirty_post_ui = true;
            }
            Ok(None) => {}
            Err(err) => {
                studio.export_dialog.status_message = Some(Err(err.into()));
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.import_vox.poll() {
            Ok(Some(Some((origin_tab_id, origin_gen, _path, res)))) => {
                match res {
                    Ok((name, vol, vox_palette)) => {
                        let mut used_indices = std::collections::BTreeSet::new();
                        for (_, color) in vol.iter_voxels() {
                            used_indices.insert(color);
                        }
                        let mut cmds = Vec::with_capacity(used_indices.len() + 2);
                        for idx in used_indices {
                            if let Some(entry) = vox_palette.get(idx) {
                                cmds.push(Command::SetPaletteEntry {
                                    index: idx,
                                    entry: entry.clone(),
                                });
                            }
                        }
                        cmds.push(Command::ImportVoxelVolume {
                            name,
                            volume: Box::new(vol),
                        });
                        cmds.push(Command::SetMode(tessel_core::AppMode::Voxel));
                        if let Some(tab) = studio
                            .tabs
                            .by_id_mut(origin_tab_id)
                            .filter(|t| t.scene_generation == origin_gen)
                        {
                            if let Err(err) = tab
                                .history
                                .execute(&mut tab.scene, Command::Transaction(cmds))
                            {
                                let msg = format!("Import .vox failed: {err}");
                                tracing::error!("{msg}");
                                studio.last_error = Some(msg);
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format!("Import .vox failed: {err}");
                        tracing::error!("{msg}");
                        studio.last_error = Some(msg);
                    }
                }
                ui_dirty_post_ui = true;
            }
            Ok(Some(None)) | Ok(None) => {}
            Err(err) => {
                studio.last_error = Some(err.into());
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.import_studio_module.poll() {
            Ok(Some(Some((origin_tab_id, origin_gen, _path, res)))) => {
                match res {
                    Ok(prepared) => {
                        if let Some(tab) = studio
                            .tabs
                            .by_id_mut(origin_tab_id)
                            .filter(|t| t.scene_generation == origin_gen)
                        {
                            if let Err(err) = tab.history.execute(&mut tab.scene, prepared.command)
                            {
                                let msg = format!("Import studio module failed: {err}");
                                tracing::error!("{msg}");
                                studio.last_error = Some(msg);
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format!("Import studio module failed: {err}");
                        tracing::error!("{msg}");
                        studio.last_error = Some(msg);
                    }
                }
                ui_dirty_post_ui = true;
            }
            Ok(Some(None)) | Ok(None) => {}
            Err(err) => {
                studio.last_error = Some(err.into());
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.import_mesh.poll() {
            Ok(Some(Some((origin_tab_id, origin_gen, _path, res)))) => {
                match res {
                    Ok((name, mesh)) => {
                        if let Some(tab) = studio
                            .tabs
                            .by_id_mut(origin_tab_id)
                            .filter(|t| t.scene_generation == origin_gen)
                        {
                            if let Err(err) = tab.history.execute(
                                &mut tab.scene,
                                Command::Transaction(vec![
                                    Command::ImportLowPolyMesh {
                                        name,
                                        mesh: Box::new(mesh),
                                    },
                                    Command::SetMode(tessel_core::AppMode::LowPoly),
                                ]),
                            ) {
                                let msg = format!("Import 3D mesh failed: {err}");
                                tracing::error!("{msg}");
                                studio.last_error = Some(msg);
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format!("Import 3D mesh failed: {err}");
                        tracing::error!("{msg}");
                        studio.last_error = Some(msg);
                    }
                }
                ui_dirty_post_ui = true;
            }
            Ok(Some(None)) | Ok(None) => {}
            Err(err) => {
                studio.last_error = Some(err.into());
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.open_project.poll() {
            Ok(Some(Some((path, res)))) => {
                match res {
                    Ok(bundle) => {
                        studio.open_loaded_bundle_in_gui(path, bundle, Some(&self.egui_ctx));
                    }
                    Err(OpenBundleError::Legacy { schema_version }) => {
                        studio.quick_start.open = false;
                        studio
                            .converter_dialog
                            .open_for_legacy_file(path, schema_version);
                    }
                    Err(OpenBundleError::Other(err)) => {
                        let msg = format!("Open project failed: {err}");
                        tracing::error!("{msg}");
                        studio.last_error = Some(msg);
                    }
                }
                ui_dirty_post_ui = true;
            }
            Ok(Some(None)) | Ok(None) => {}
            Err(err) => {
                studio.last_error = Some(err.into());
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.browse_converter_files.poll() {
            Ok(Some(Some(paths))) => {
                studio.converter_dialog.add_source_paths(paths);
                ui_dirty_post_ui = true;
            }
            Ok(Some(None)) | Ok(None) => {}
            Err(err) => {
                studio.last_error = Some(err.into());
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.browse_converter_output_dir.poll() {
            Ok(Some(Some(dir))) => {
                studio.converter_dialog.output_dir = Some(dir);
                ui_dirty_post_ui = true;
            }
            Ok(Some(None)) | Ok(None) => {}
            Err(err) => {
                studio.last_error = Some(err.into());
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.convert_legacy.poll() {
            Ok(Some(outcomes)) => {
                studio.converter_dialog.is_running = false;
                let auto_open_target =
                    if studio.converter_dialog.auto_open_converted && outcomes.len() == 1 {
                        outcomes[0]
                            .result
                            .as_ref()
                            .ok()
                            .map(|rep| rep.output_path.clone())
                    } else {
                        None
                    };
                studio.converter_dialog.results = outcomes;
                if let Some(out_path) = auto_open_target {
                    match load_project_or_detect_legacy(&out_path) {
                        Ok(bundle) => {
                            studio.open_loaded_bundle_in_gui(
                                out_path,
                                bundle,
                                Some(&self.egui_ctx),
                            );
                            studio.converter_dialog.open = false;
                        }
                        Err(OpenBundleError::Other(err)) => {
                            studio.last_error =
                                Some(format!("Converted bundle failed to open: {err}"));
                        }
                        Err(OpenBundleError::Legacy { .. }) => {}
                    }
                }
                ui_dirty_post_ui = true;
            }
            Ok(None) => {}
            Err(err) => {
                studio.converter_dialog.is_running = false;
                studio.last_error = Some(err.into());
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.save_project.poll() {
            Ok(Some(Some(SaveJobOutcome::Saved {
                tab_id,
                path,
                kind,
                revision,
                generation,
                save_and_quit,
                result,
            }))) => {
                match result {
                    Ok(()) => {
                        let mut up_to_date = false;
                        if let Some(tab) = studio.tabs.by_id_mut(tab_id) {
                            let same_gen = generation == tab.scene_generation;
                            up_to_date = same_gen && tab.scene.revision == revision;
                            if same_gen {
                                if up_to_date {
                                    tab.finish_save_bundle(path.clone(), kind, revision);
                                    for entry in tab.scene.render_refs.values_mut() {
                                        entry.dirty = false;
                                    }
                                    studio.quick_start.has_recovery =
                                        tab.project_files.has_recovery_snapshot();
                                } else {
                                    tab.bundle_kind = kind;
                                    tab.set_file_path(Some(path.clone()));
                                }
                                studio.settings.record_recent_project(path);
                                if let Err(err) = studio.settings.save(&studio.paths) {
                                    tracing::error!("{err}");
                                    studio.last_error = Some(err.to_string());
                                }
                            }
                        }
                        if save_and_quit {
                            if !up_to_date {
                                studio.confirm_exit = true;
                                studio.last_error = Some(
                                    "Scene was modified while saving; please save again before quitting."
                                        .into(),
                                );
                            } else if let Some(next_dirty) = studio.tabs.first_dirty_id() {
                                studio.switch_to_tab(next_dirty, Some(&self.egui_ctx));
                                studio.pending_save_and_quit = true;
                            } else {
                                studio.quit_confirmed = true;
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format!("Save project failed: {err}");
                        tracing::error!("{msg}");
                        studio.last_error = Some(msg);
                        if save_and_quit {
                            studio.confirm_exit = true;
                        }
                    }
                }
                ui_dirty_post_ui = true;
            }
            Ok(Some(Some(SaveJobOutcome::Cancelled { save_and_quit }))) => {
                if save_and_quit {
                    studio.confirm_exit = true;
                    ui_dirty_post_ui = true;
                }
            }
            Ok(Some(None)) | Ok(None) => {}
            Err(err) => {
                studio.last_error = Some(err.into());
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.import_rig.poll() {
            Ok(Some(Some((origin_tab_id, origin_gen, path, res)))) => {
                match res {
                    Ok(rig) => {
                        let bone_count = rig.bones.len();
                        let first_bone = rig.bones.first().map(|b| b.id);
                        if let Some(tab) = studio
                            .tabs
                            .by_id_mut(origin_tab_id)
                            .filter(|t| t.scene_generation == origin_gen)
                        {
                            if let Err(err) = tab.history.execute(
                                &mut tab.scene,
                                Command::SetCharacterRig { rig: Some(rig) },
                            ) {
                                let msg = format!("Import rig failed: {err}");
                                tracing::error!("{msg}");
                                studio.last_error = Some(msg);
                            } else {
                                if tab.scene.selected_bone.is_none_or(|bid| {
                                    tab.scene
                                        .character_rig
                                        .as_ref()
                                        .is_none_or(|r| r.bone(bid).is_none())
                                }) {
                                    tab.scene.selected_bone = first_bone;
                                }
                                let file_label =
                                    path.file_name().and_then(|n| n.to_str()).unwrap_or("rig");
                                ui::set_rig_status(
                                    &self.egui_ctx,
                                    format!("Imported '{file_label}' ({bone_count} bones)"),
                                );
                                tracing::info!(
                                    "Imported character rig from {} ({bone_count} bones)",
                                    path.display()
                                );
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format!("Import rig failed: {err}");
                        tracing::error!("{msg}");
                        studio.last_error = Some(msg);
                    }
                }
                ui_dirty_post_ui = true;
            }
            Ok(Some(None)) | Ok(None) => {}
            Err(err) => {
                studio.last_error = Some(err.into());
                ui_dirty_post_ui = true;
            }
        }
        match studio.jobs.export_rig.poll() {
            Ok(Some(Some((path, res)))) => {
                match res {
                    Ok(()) => {
                        let file_label = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("character.tesselrig.json");
                        ui::set_rig_status(&self.egui_ctx, format!("Exported rig to {file_label}"));
                        tracing::info!("Exported character rig to {}", path.display());
                    }
                    Err(err) => {
                        let msg = format!("Export rig failed: {err}");
                        tracing::error!("{msg}");
                        studio.last_error = Some(msg);
                    }
                }
                ui_dirty_post_ui = true;
            }
            Ok(Some(None)) | Ok(None) => {}
            Err(err) => {
                studio.last_error = Some(err.into());
                ui_dirty_post_ui = true;
            }
        }

        if !matches!(export_action, ui::export_dialog::ExportAction::None) {
            ui_dirty_post_ui = true;
        }
        match export_action {
            ui::export_dialog::ExportAction::None => {}
            ui::export_dialog::ExportAction::StandardExport {
                output_dir,
                filename,
                format,
                options,
                glb_options,
            } => {
                if studio.jobs.standard_export.is_busy() {
                    studio.export_dialog.status_message =
                        Some(Err("An export is already in progress.".into()));
                } else {
                    let scene = studio.tabs.active().scene.clone();
                    studio.export_dialog.status_message =
                        Some(Ok("Exporting in background...".into()));
                    studio.jobs.standard_export.spawn(move || {
                        std::fs::create_dir_all(&output_dir)
                            .map_err(|err| format!("Failed to create output dir: {err}"))?;
                        let res = if format == tessel_io::ExportFormat::Glb {
                            tessel_io::export_scene_to_dir_in_sandbox_with_glb_options(
                                &scene,
                                &output_dir,
                                &filename,
                                format,
                                glb_options,
                                false,
                            )
                        } else {
                            tessel_io::export_scene_to_dir_with_options(
                                &scene,
                                &output_dir,
                                &filename,
                                format,
                                options,
                            )
                        };
                        res.map(|report| {
                            format!(
                                "Saved {} ({} bytes, {} tris)",
                                report.output_path, report.file_size_bytes, report.triangles
                            )
                        })
                        .map_err(|err| err.to_string())
                    });
                }
            }
            ui::export_dialog::ExportAction::SpriteSheet {
                output_dir,
                target_path,
                options: sheet_opts,
            } => {
                if studio.jobs.sprite_sheet.is_busy() {
                    studio.export_dialog.status_message =
                        Some(Err("A sprite sheet export is already in progress.".into()));
                } else if let Some(pixel_id) = studio.tabs.active().scene.active_pixel_node() {
                    if let Some(canvas) = studio
                        .tabs
                        .active()
                        .scene
                        .pixel_canvases
                        .get(&pixel_id)
                        .cloned()
                    {
                        let palette = studio.tabs.active().scene.palette.clone();
                        studio.export_dialog.status_message =
                            Some(Ok("Exporting sprite sheet in background...".into()));
                        studio.jobs.sprite_sheet.spawn(move || {
                            std::fs::create_dir_all(&output_dir)
                                .map_err(|err| format!("Failed to create output dir: {err}"))?;
                            let (png, meta) = tessel_io::export_sprite_sheet_bytes_with_options(
                                &canvas, &palette, sheet_opts,
                            )
                            .map_err(|e| e.to_string())?;
                            tessel_io::write_sandbox_bytes_atomic(
                                &output_dir,
                                &target_path,
                                &png,
                                false,
                            )
                            .map_err(|e| e.to_string())?;
                            Ok(format!(
                                "Saved {} ({} bytes, {} frames {}x{})",
                                target_path.display(),
                                png.len(),
                                meta.frames.len(),
                                meta.sheet_width,
                                meta.sheet_height
                            ))
                        });
                    }
                }
            }
            ui::export_dialog::ExportAction::ViewportScreenshot {
                output_dir,
                target_path,
            } => {
                if studio.jobs.viewport_screenshot.is_busy() {
                    studio.export_dialog.status_message = Some(Err(
                        "A viewport screenshot save is already in progress.".into(),
                    ));
                } else {
                    let device = self.device.clone();
                    let queue = self.queue.clone();
                    let device_lost = Arc::clone(&self.device_lost);
                    let (vp_w, vp_h) = self.viewport_renderer.size();
                    let render_w = vp_w.clamp(16, 4096);
                    let render_h = vp_h.clamp(16, 4096);
                    let ppp = full_output.pixels_per_point;
                    let tab = studio.tabs.active();
                    let scene = tab.scene.clone();
                    let camera_3d = tab.camera_3d_target.unwrap_or(tab.camera_3d);
                    let camera_2d = tab.camera_2d;
                    let render_preview = tab.render_preview;
                    let light_az = tab.display_light_azimuth;
                    let light_el = tab.display_light_elevation;
                    studio.export_dialog.status_message =
                        Some(Ok("Saving viewport screenshot in background...".into()));
                    studio.jobs.viewport_screenshot.spawn(move || {
                        if device_lost.load(Ordering::Acquire) {
                            return Err(
                                "GPU device lost; retry after viewport recovery".to_string()
                            );
                        }
                        std::fs::create_dir_all(&output_dir)
                            .map_err(|err| format!("Failed to create output dir: {err}"))?;
                        let mut vp = ViewportRenderer::new(&device, render_w, render_h);
                        let png = tessel_ai::headless::render_viewport_png_offscreen_cancellable(
                            &mut vp,
                            &device,
                            &queue,
                            &scene,
                            &camera_3d,
                            &camera_2d,
                            render_w,
                            render_h,
                            ppp,
                            render_preview,
                            light_az,
                            light_el,
                            || device_lost.load(Ordering::Acquire),
                        )
                        .map_err(|e| format!("Viewport screenshot failed: {e}"))?;
                        tessel_io::write_sandbox_bytes_atomic(
                            &output_dir,
                            &target_path,
                            &png,
                            false,
                        )
                        .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "Saved {} ({} bytes)",
                            target_path.display(),
                            png.len()
                        ))
                    });
                }
            }
            ui::export_dialog::ExportAction::TurntableGif(args) => {
                if studio.jobs.turntable_gif.is_busy() {
                    studio.export_dialog.status_message =
                        Some(Err("A turntable GIF render is already in progress.".into()));
                } else {
                    let device = self.device.clone();
                    let queue = self.queue.clone();
                    let scene = studio.tabs.active().scene.clone();
                    studio.export_dialog.status_message =
                        Some(Ok("Rendering turntable GIF in background...".into()));
                    studio.jobs.turntable_gif.spawn(move || {
                        std::fs::create_dir_all(&args.allowed_export_dir)
                            .map_err(|err| format!("Failed to create output dir: {err}"))?;
                        let mut vp = ViewportRenderer::new(&device, args.width, args.height);
                        tessel_ai::headless::render_turntable_gif_with_renderer(
                            &mut vp, &device, &queue, &scene, &args,
                        )
                        .map(|val| {
                            let path = val
                                .get("output_path")
                                .and_then(|v| v.as_str())
                                .unwrap_or("turntable.gif");
                            let bytes = val
                                .get("file_size_bytes")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            format!(
                                "Saved {path} ({bytes} bytes, {} frames @ {} fps)",
                                args.frames, args.fps
                            )
                        })
                        .map_err(|e| e.to_string())
                    });
                }
            }
        }

        if top_actions.toggle_view_renderer {
            studio.toggle_preview_or_view_renderer(Some(&self.egui_ctx));
            ui_dirty_post_ui = true;
        }
        match vr_bar_action {
            ui::view_renderer_bar::ViewRendererBarAction::None => {}
            ui::view_renderer_bar::ViewRendererBarAction::SetHelper(helper) => {
                studio.set_view_renderer_mode(true, Some(helper), Some(&self.egui_ctx));
                ui_dirty_post_ui = true;
            }
            ui::view_renderer_bar::ViewRendererBarAction::RespawnCharacter => {
                studio.respawn_walkthrough_character();
                ui_dirty_post_ui = true;
            }
            ui::view_renderer_bar::ViewRendererBarAction::SetCameraView(view) => {
                studio.set_walkthrough_camera_view(view);
                ui_dirty_post_ui = true;
            }
            ui::view_renderer_bar::ViewRendererBarAction::SetPointerLock(enabled) => {
                studio.walkthrough_pointer_lock = enabled
                    && studio.walkthrough_camera_view
                        == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye;
                ui_dirty_post_ui = true;
            }
            ui::view_renderer_bar::ViewRendererBarAction::SetHelperVisual(visual) => {
                studio.walkthrough_helper_visual = visual;
                ui_dirty_post_ui = true;
            }
            ui::view_renderer_bar::ViewRendererBarAction::SetCharacterPreset(preset) => {
                studio.walkthrough_character_preset = preset;
                let updated = preset.apply_to(studio.walkthrough_character_config);
                studio.walkthrough_character_config = updated;
                if let Some(ch) = studio.walkthrough_character.as_mut() {
                    ch.config = updated;
                    ui::view_renderer_bar::apply_walkthrough_camera_pose(
                        &mut studio.tabs.active_mut().camera_3d,
                        ch,
                        studio.walkthrough_camera_view,
                    );
                }
                ui_dirty_post_ui = true;
            }
            ui::view_renderer_bar::ViewRendererBarAction::UpdateCharacterConfig(cfg) => {
                let sanitized = cfg.sanitized();
                studio.walkthrough_character_preset =
                    ui::view_renderer_bar::WalkthroughCharacterPreset::Custom;
                studio.walkthrough_character_config = sanitized;
                if let Some(ch) = studio.walkthrough_character.as_mut() {
                    ch.config = sanitized;
                    ui::view_renderer_bar::apply_walkthrough_camera_pose(
                        &mut studio.tabs.active_mut().camera_3d,
                        ch,
                        studio.walkthrough_camera_view,
                    );
                }
                ui_dirty_post_ui = true;
            }
            ui::view_renderer_bar::ViewRendererBarAction::SetLookDev(look_dev) => {
                studio.view_renderer_look_dev = look_dev;
                let tab = studio.tabs.active_mut();
                tab.display_light_azimuth = look_dev.sun_azimuth;
                tab.display_light_elevation = look_dev.sun_elevation;
                ui_dirty_post_ui = true;
            }
            ui::view_renderer_bar::ViewRendererBarAction::ExitViewRenderer => {
                studio.set_view_renderer_mode(false, None, Some(&self.egui_ctx));
                ui_dirty_post_ui = true;
            }
        }
        match vs_bar_action {
            ui::virtual_studio_bar::VirtualStudioBarAction::None => {}
            ui::virtual_studio_bar::VirtualStudioBarAction::SwitchStage(stage) => {
                let tab = studio.tabs.active_mut();
                tessel_core::apply_virtual_studio_stage(&mut tab.scene, stage);
                if let Some(vs) = tab.virtual_studio.as_mut() {
                    vs.stage = stage;
                }
                ui_dirty_post_ui = true;
            }
            ui::virtual_studio_bar::VirtualStudioBarAction::SaveAndClose => {
                if let Err(err) = studio.commit_active_virtual_studio(Some(&self.egui_ctx)) {
                    studio.last_error = Some(err);
                }
                ui_dirty_post_ui = true;
            }
            ui::virtual_studio_bar::VirtualStudioBarAction::DiscardAndClose => {
                studio.discard_active_virtual_studio(Some(&self.egui_ctx));
                ui_dirty_post_ui = true;
            }
        }
        if palette_open_vs && open_vs_node.is_none() {
            open_vs_node = studio.tabs.active().scene.selected_node;
            if open_vs_node.is_none() {
                studio.last_error =
                    Some("Select a node or group in the Scene Outliner first.".into());
                ui_dirty_post_ui = true;
            }
        }
        if let Some(nid) = open_vs_node {
            if let Err(err) = studio.open_virtual_studio_for_node(nid, Some(&self.egui_ctx)) {
                studio.last_error = Some(err);
            }
            ui_dirty_post_ui = true;
        }
        if top_actions.open_converter {
            studio.converter_dialog.open_batch_dialog();
            ui_dirty_post_ui = true;
        }
        match converter_action {
            ui::converter_dialog::ConverterAction::None => {}
            ui::converter_dialog::ConverterAction::BrowseFiles => {
                if !studio.jobs.browse_converter_files.is_busy() {
                    studio.jobs.browse_converter_files.spawn(|| {
                        rfd::FileDialog::new()
                            .set_title("Select Legacy .tessel (v1/v2) Files")
                            .add_filter("Legacy Tessel (.tessel)", &["tessel"])
                            .pick_files()
                    });
                }
            }
            ui::converter_dialog::ConverterAction::BrowseOutputDir => {
                if !studio.jobs.browse_converter_output_dir.is_busy() {
                    studio.jobs.browse_converter_output_dir.spawn(|| {
                        rfd::FileDialog::new()
                            .set_title("Select Converter Output Directory")
                            .pick_folder()
                    });
                }
            }
            ui::converter_dialog::ConverterAction::RunConversion => {
                if !studio.jobs.convert_legacy.is_busy()
                    && !studio.converter_dialog.source_paths.is_empty()
                {
                    let sources = studio.converter_dialog.source_paths.clone();
                    let output_dir = studio.converter_dialog.output_dir.clone();
                    let opts = studio.converter_dialog.to_conversion_options();
                    studio.converter_dialog.is_running = true;
                    studio.converter_dialog.results.clear();
                    studio.jobs.convert_legacy.spawn(move || {
                        sources
                            .into_iter()
                            .map(|src| {
                                let explicit_out = output_dir.as_ref().map(|dir| {
                                    let fname = src
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or("converted.tessel");
                                    dir.join(fname)
                                });
                                let result = tessel_io::convert_legacy_tessel(
                                    &src,
                                    explicit_out.as_deref(),
                                    &opts,
                                )
                                .map_err(|e| e.to_string());
                                ui::converter_dialog::ConverterFileOutcome {
                                    source_path: src,
                                    result,
                                }
                            })
                            .collect()
                    });
                    ui_dirty_post_ui = true;
                }
            }
            ui::converter_dialog::ConverterAction::OpenConverted(path) => {
                match load_project_or_detect_legacy(&path) {
                    Ok(bundle) => {
                        studio.open_loaded_bundle_in_gui(path, bundle, Some(&self.egui_ctx));
                        studio.converter_dialog.open = false;
                    }
                    Err(OpenBundleError::Other(err)) => {
                        studio.last_error = Some(format!("Open converted bundle failed: {err}"));
                    }
                    Err(OpenBundleError::Legacy { schema_version }) => {
                        studio
                            .converter_dialog
                            .open_for_legacy_file(path, schema_version);
                    }
                }
                ui_dirty_post_ui = true;
            }
        }
        if top_actions.open_settings {
            studio.settings_dialog.open = true;
        }
        if top_actions.open_welcome {
            studio.quick_start.error_message = None;
            studio.quick_start.has_recovery =
                studio.tabs.active().project_files.has_recovery_snapshot();
            studio.quick_start.open = true;
        }
        if top_actions.open_about {
            studio.about_open = true;
        }
        if top_actions.import_vox {
            if studio.jobs.import_vox.is_busy() {
                studio.last_error = Some("A VOX import dialog is already open.".into());
                ui_dirty_post_ui = true;
            } else {
                let origin_tab_id = studio.tabs.active_id();
                let origin_gen = studio.tabs.active().scene_generation;
                studio.jobs.import_vox.spawn(move || {
                    let path = rfd::FileDialog::new()
                        .add_filter("MagicaVoxel (.vox)", &["vox"])
                        .pick_file()?;
                    let res = (|| -> Result<(String, tessel_core::VoxelVolume, tessel_core::Palette), String> {
                        let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
                        if !meta.is_file() {
                            return Err("VOX import path must be a regular file".into());
                        }
                        if meta.len() > 64 * 1024 * 1024 {
                            return Err("VOX file exceeds 64 MiB safety limit".into());
                        }
                        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                        let (vol, palette) =
                            tessel_io::import_vox_bytes(&bytes).map_err(|e| e.to_string())?;
                        let name = path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Imported Voxel")
                            .to_string();
                        Ok((name, vol, palette))
                    })();
                    Some((origin_tab_id, origin_gen, path, res))
                });
            }
        }
        let studio_import_mesh_requested = top_actions.import_studio_mesh_module
            || (top_actions.import_mesh && studio.tabs.active().is_studio_workspace());
        if top_actions.import_studio_tessel_folder || studio_import_mesh_requested {
            if studio.jobs.import_studio_module.is_busy() {
                studio.last_error = Some("A studio module import dialog is already open.".into());
                ui_dirty_post_ui = true;
            } else {
                let pick_folder = top_actions.import_studio_tessel_folder;
                let origin_tab_id = studio.tabs.active_id();
                let origin_gen = studio.tabs.active().scene_generation;
                let scene_snapshot = studio.tabs.active().scene.clone();
                let placement = resolve_studio_import_placement(
                    &scene_snapshot,
                    &studio.outliner_rename.checked_groups,
                );
                let opts = tessel_io::ModuleImportOptions {
                    target: tessel_io::ModuleImportTarget::Studio,
                    placement,
                    ..tessel_io::ModuleImportOptions::default()
                };
                studio.jobs.import_studio_module.spawn(move || {
                    let path = if pick_folder {
                        rfd::FileDialog::new()
                            .set_title("Import Standalone .tessel Asset Folder")
                            .pick_folder()?
                    } else {
                        rfd::FileDialog::new()
                            .set_title("Import 3D Studio Module (.glb / .obj)")
                            .add_filter("3D Module (.glb, .obj)", &["glb", "obj"])
                            .pick_file()?
                    };
                    let res = tessel_io::prepare_module_import(&scene_snapshot, &path, &opts)
                        .map_err(|e| e.to_string());
                    Some((origin_tab_id, origin_gen, path, res))
                });
            }
        }
        if top_actions.import_mesh && !studio.tabs.active().is_studio_workspace() {
            if studio.jobs.import_mesh.is_busy() {
                studio.last_error = Some("A mesh import dialog is already open.".into());
                ui_dirty_post_ui = true;
            } else {
                let origin_tab_id = studio.tabs.active_id();
                let origin_gen = studio.tabs.active().scene_generation;
                let active_color = studio.tabs.active().scene.active_color;
                studio.jobs.import_mesh.spawn(move || {
                    let path = rfd::FileDialog::new()
                        .add_filter("3D Mesh (.obj, .glb)", &["obj", "glb"])
                        .pick_file()?;
                    let res = tessel_io::import_mesh_from_path(&path, active_color)
                        .map_err(|e| e.to_string());
                    Some((origin_tab_id, origin_gen, path, res))
                });
            }
        }
        if top_actions.open_mcp {
            studio.mcp_dialog.open = true;
        }
        if toggle_mcp_server {
            studio.toggle_live_mcp();
        }
        if rotate_mcp {
            match rotate_mcp_token(&studio.paths) {
                Ok(next) => {
                    studio.mcp_token = next.clone();
                    if let Some(handle) = studio.live_mcp.as_mut() {
                        handle.set_token(next);
                    }
                    studio.mcp_dialog.status_message =
                        Some("Rotated MCP token. Update your client config.".into());
                }
                Err(err) => {
                    tracing::warn!(error = %err, "Failed to rotate MCP token");
                    studio.last_error = Some(err.clone());
                    studio.mcp_dialog.status_message =
                        Some(format!("Token rotation failed: {err}"));
                }
            }
        }
        if top_actions.save_project || top_actions.save_as_project || save_and_quit {
            if studio.tabs.active().is_virtual_studio()
                && !top_actions.save_as_project
                && !save_and_quit
            {
                if let Err(err) = studio.commit_active_virtual_studio(Some(&self.egui_ctx)) {
                    studio.last_error = Some(err);
                }
                ui_dirty_post_ui = true;
            } else if studio.jobs.save_project.is_busy() {
                if save_and_quit {
                    studio.confirm_exit = true;
                }
                studio.last_error = Some("A save operation is already in progress.".into());
            } else {
                let thumb = self
                    .viewport_renderer
                    .capture_png_bytes(&self.device, &self.queue)
                    .map_err(|err| tracing::warn!("project thumbnail PNG capture failed: {err}"))
                    .ok();
                let force_save_as = top_actions.save_as_project && !save_and_quit;
                let active_tab = studio.tabs.active();
                let tab_id = active_tab.tab_id;
                let raw_current_path = if force_save_as {
                    None
                } else {
                    active_tab.project_files.current_path.clone()
                };
                // Refuse overwriting a legacy regular file directly; prompt Save As to create a v3 directory bundle.
                let current_path = raw_current_path.filter(|p| !p.exists() || p.is_dir());
                let kind =
                    crate::tabs::infer_bundle_kind(&active_tab.scene, current_path.as_deref());
                let scene_snapshot = active_tab.scene.clone();
                let generation = active_tab.scene_generation;
                studio.jobs.save_project.spawn(move || {
                    let target = match current_path {
                        Some(p) => Some(p),
                        None => {
                            let (filter_name, ext, default_name) = match kind {
                                tessel_io::BundleKind::Studio => (
                                    "Tessel Studio Bundle (.tesselstudio)",
                                    "tesselstudio",
                                    "untitled.tesselstudio",
                                ),
                                tessel_io::BundleKind::Asset => {
                                    ("Tessel Asset Bundle (.tessel)", "tessel", "untitled.tessel")
                                }
                            };
                            rfd::FileDialog::new()
                                .add_filter(filter_name, &[ext])
                                .set_file_name(default_name)
                                .save_file()
                                .map(|p| normalize_bundle_save_path(p, kind))
                        }
                    };
                    let Some(path) = target else {
                        return Some(SaveJobOutcome::Cancelled { save_and_quit });
                    };
                    let effective_kind =
                        crate::tabs::infer_bundle_kind(&scene_snapshot, Some(&path));
                    let revision = scene_snapshot.revision;
                    let result = save_scene_bundle_to_path(
                        &path,
                        effective_kind,
                        &scene_snapshot,
                        thumb.as_deref(),
                    )
                    .map(|_| ());
                    Some(SaveJobOutcome::Saved {
                        tab_id,
                        path,
                        kind: effective_kind,
                        revision,
                        generation,
                        save_and_quit,
                        result,
                    })
                });
            }
        }
        if top_actions.open_bundle_folder {
            if studio.jobs.open_project.is_busy() {
                studio.last_error = Some("A project open dialog is already open.".into());
                ui_dirty_post_ui = true;
            } else {
                studio.jobs.open_project.spawn(|| {
                    let path = rfd::FileDialog::new()
                        .set_title("Open Tessel Bundle Folder (.tessel / .tesselstudio)")
                        .pick_folder()?;
                    let res = load_project_or_detect_legacy(&path);
                    Some((path, res))
                });
            }
        }
        if top_actions.open_project {
            if studio.jobs.open_project.is_busy() {
                studio.last_error = Some("A project open dialog is already open.".into());
                ui_dirty_post_ui = true;
            } else {
                studio.jobs.open_project.spawn(|| {
                    let path = rfd::FileDialog::new()
                        .set_title("Open Legacy .tessel File (v1/v2)")
                        .add_filter("Tessel Project (.tessel)", &["tessel"])
                        .pick_file()?;
                    let res = load_project_or_detect_legacy(&path);
                    Some((path, res))
                });
            }
        }
        if rig_io.import_rig {
            if studio.jobs.import_rig.is_busy() {
                studio.last_error = Some("A rig import dialog is already open.".into());
                ui_dirty_post_ui = true;
            } else {
                let origin_tab_id = studio.tabs.active_id();
                let origin_gen = studio.tabs.active().scene_generation;
                studio.jobs.import_rig.spawn(move || {
                    let path = rfd::FileDialog::new()
                        .add_filter(
                            "Rig Template / GLB (*.tesselrig.json, *.json, *.glb)",
                            &["json", "glb"],
                        )
                        .pick_file()?;
                    let res = tessel_io::import_rig_from_path(&path).map_err(|e| e.to_string());
                    Some((origin_tab_id, origin_gen, path, res))
                });
            }
        }
        if rig_io.export_rig {
            if studio.jobs.export_rig.is_busy() {
                studio.last_error = Some("A rig export dialog is already open.".into());
                ui_dirty_post_ui = true;
            } else if let Some(rig) = studio.tabs.active().scene.character_rig.clone() {
                studio.jobs.export_rig.spawn(move || {
                    let path = rfd::FileDialog::new()
                        .add_filter("Tessel Rig Template (*.tesselrig.json)", &["json"])
                        .set_file_name("character.tesselrig.json")
                        .save_file()?;
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| s.strip_suffix(".tesselrig").unwrap_or(s))
                        .unwrap_or("character")
                        .to_string();
                    let res = tessel_io::export_rig_json_bytes(&rig, &stem)
                        .map_err(|e| e.to_string())
                        .and_then(|bytes| write_bytes_atomic(&path, &bytes));
                    Some((path, res))
                });
            } else {
                studio.last_error = Some("No character rig to export.".into());
                ui_dirty_post_ui = true;
            }
        }
        if let Some(kind) = studio.pending_new_project.take() {
            match create_project_scene(kind) {
                Ok((mut next_scene, next_history)) => {
                    studio.settings.apply_default_environment(&mut next_scene);
                    studio.replace_scene(next_scene, next_history, true);
                    let tab = studio.tabs.active_mut();
                    tab.bundle_kind = kind.bundle_kind();
                    tab.set_file_path(None);
                    tab.project_files.mark_baseline_revision(tab.scene.revision);
                    ui_dirty_post_ui = true;
                }
                Err(err) => {
                    tracing::error!("{err}");
                    studio.last_error = Some(err);
                    ui_dirty_post_ui = true;
                }
            }
        }
        if ui_dirty_post_ui {
            self.egui_ctx.request_repaint();
        }

        let desired_title = format_window_title(
            studio.tabs.active().project_files.current_path.as_deref(),
            studio.tabs.active().is_dirty(),
        );
        if desired_title != self.last_window_title {
            self.window.set_title(&desired_title);
            self.last_window_title = desired_title;
        }

        self.egui_state
            .handle_platform_output(&self.window, full_output.platform_output);

        if self
            .viewport_renderer
            .resize(&self.device, desired_viewport.0, desired_viewport.1)
        {
            self.egui_renderer.update_egui_texture_from_wgpu_texture(
                &self.device,
                self.viewport_renderer.color_view(),
                wgpu::FilterMode::Linear,
                self.viewport_texture_id,
            );
        }

        let autosave_paused = studio.quick_start.open && studio.quick_start.has_recovery;
        for tab in studio.tabs.tabs_mut() {
            tab.project_files.set_autosave_paused(autosave_paused);
            tab.project_files.tick_autosave(&tab.scene);
        }

        let show_3d_gizmo = ui::viewport::is_transform_gizmo_enabled(
            &studio.tabs.active().scene,
            studio.interaction_tool,
            studio.free_view,
            studio.tabs.active().render_preview,
            studio.show_transform_gizmo,
        );
        let gizmo_origin_override = {
            let tab = studio.tabs.active();
            let eff_gadget_vis = ui::viewport::effective_gadget_visibility(
                studio.gadget_visibility,
                tab.render_preview,
            );
            let can_show_3d = !tab.scene.is_view_renderer_locked()
                && tab.scene.active_mode != tessel_core::AppMode::Pixel;
            let cam_override = (can_show_3d && !tab.render_preview && eff_gadget_vis.camera)
                .then_some(studio.selected_showcase_camera)
                .flatten()
                .map(|handle| {
                    ui::viewport::showcase_camera_handle_world_pos(&tab.showcase_camera, handle)
                        .to_array()
                });
            let sun_override = (can_show_3d && eff_gadget_vis.sun)
                .then_some(studio.light_gizmo_selection.sun_handle)
                .flatten()
                .map(|handle| {
                    let scene_bounds = ui::viewport::scene_world_bounds(&tab.scene);
                    ui::viewport::sun_handle_world_pos(
                        &tab.camera_3d,
                        (tab.display_light_azimuth, tab.display_light_elevation),
                        scene_bounds,
                        handle,
                    )
                    .to_array()
                });
            let light_target_override =
                (can_show_3d && !tab.render_preview && studio.settings.ui_visibility.light_gizmos)
                    .then_some(studio.light_gizmo_selection.spot_rim_target)
                    .flatten()
                    .filter(|&lid| tab.scene.selected_node == Some(lid))
                    .and_then(|lid| ui::viewport::scene_light_target_world_pos(&tab.scene, lid))
                    .map(|p| p.to_array());
            cam_override.or(sun_override).or(light_target_override)
        };
        let walkthrough_capsule = {
            let vr = studio.tabs.active().scene.view_renderer;
            if vr.active
                && vr.active_helper == ViewRendererHelper::SpawnCharacterHelper
                && studio.walkthrough_camera_view
                    == ui::view_renderer_bar::WalkthroughCameraView::ThirdPerson
            {
                studio
                    .walkthrough_character
                    .map(|ch| WalkthroughCapsuleOverlay {
                        feet_position: ch.feet_position.to_array(),
                        height: ch.config.height,
                        radius: ch.config.radius,
                        yaw: ch.yaw,
                        grounded: ch.grounded,
                        blocked_by_wall: ch.blocked_by_wall,
                        visual: studio.walkthrough_helper_visual,
                        walk_phase: studio.walkthrough_walk_phase,
                        walk_blend: studio.walkthrough_walk_blend,
                    })
            } else {
                None
            }
        };
        self.viewport_renderer
            .set_overlay_camera(studio.tabs.active().camera_3d);
        self.viewport_renderer.set_gizmo_mode(studio.gizmo_mode);
        self.viewport_renderer
            .set_show_gizmo(show_3d_gizmo || gizmo_origin_override.is_some());
        self.viewport_renderer.set_show_light_gizmos(
            studio.settings.ui_visibility.light_gizmos && !studio.tabs.active().render_preview,
        );
        self.viewport_renderer
            .set_gizmo_origin_override(gizmo_origin_override);
        self.viewport_renderer.set_placement_ghost(placement_ghost);
        self.viewport_renderer
            .set_poly_face_handle(poly_face_handle);
        self.viewport_renderer
            .set_character_overlay(character_overlay);
        self.viewport_renderer
            .set_walkthrough_capsule(walkthrough_capsule);
        self.sync_cursor_lock(studio);
        studio.mcp_debouncer.flush();
        let ref_plane_root = active_reference_plane_root(
            studio.tabs.active(),
            &studio.settings.workspaces,
            &studio.export_dialog.output_dir,
        );
        self.viewport_renderer
            .set_reference_plane_root(ref_plane_root);
        {
            let tab = studio.tabs.active_mut();
            self.viewport_renderer.sync_scene_with_draft(
                &self.device,
                &self.queue,
                &tab.scene,
                hover_voxel,
                active_gizmo_axis,
                tab.scene.draft_mode,
            );
            tab.scene.dirty_viewport = false;
        }
        // MF5c / au-008: when GPU upload budget defers remaining dirty refs to the next frame,
        // automatically request an immediate repaint so progressive streaming drains seamlessly.
        let has_pending_gpu_rebuilds = self.viewport_renderer.has_pending_gpu_rebuilds();
        if has_pending_gpu_rebuilds {
            self.egui_ctx.request_repaint();
        }

        let egui_repaint = if ui_dirty_post_ui || has_pending_gpu_rebuilds {
            Duration::ZERO
        } else {
            full_output
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map(|v| v.repaint_delay)
                .unwrap_or(Duration::MAX)
        };
        let next_autosave = studio
            .tabs
            .tabs()
            .iter()
            .filter_map(|t| t.project_files.next_autosave_wakeup(t.scene.revision))
            .min();
        let any_jobs_busy = studio.jobs.any_busy()
            || studio
                .tabs
                .tabs()
                .iter()
                .any(|t| t.project_files.is_autosave_busy());
        let next_repaint = compute_next_repaint_delay(egui_repaint, any_jobs_busy, next_autosave);

        let frame = match self.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(&self.device, &self.surface_config);
                return Ok(RenderOutcome::SurfaceReconfigured);
            }
            Err(wgpu::SurfaceError::Timeout) => return Ok(RenderOutcome::Rendered(next_repaint)),
            Err(err) => return Err(RenderError::SurfaceTexture(err)),
        };

        let surface_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("tessel-frame-encoder"),
            });

        let pixels_per_point = full_output.pixels_per_point;
        {
            let tab = studio.tabs.active_mut();
            if tab.scene.active_mode == tessel_core::AppMode::Pixel
                && !tab.scene.is_view_renderer_locked()
            {
                let active_key = tab.scene.active_pixel_node().and_then(|nid| {
                    tab.scene
                        .pixel_canvases
                        .get(&nid)
                        .map(|c| (nid, c.width, c.height))
                });
                if active_key != tab.last_fitted_pixel_canvas {
                    if let Some((_nid, cw, ch)) = active_key {
                        let ppp = pixels_per_point.max(0.5);
                        let logical_vp = [
                            desired_viewport.0 as f32 / ppp,
                            desired_viewport.1 as f32 / ppp,
                        ];
                        if logical_vp[0] > 1.0 && logical_vp[1] > 1.0 {
                            tab.camera_2d.fit_canvas(logical_vp, (cw, ch));
                            tab.last_fitted_pixel_canvas = active_key;
                            self.egui_ctx.request_repaint();
                        }
                    } else {
                        tab.last_fitted_pixel_canvas = None;
                    }
                }
            } else {
                tab.last_fitted_pixel_canvas = None;
            }
            let is_voxel_vr = tab.scene.view_renderer.active
                && !tab.is_studio_workspace()
                && tab.scene.active_mode == tessel_core::AppMode::Voxel;
            let effective_draft_mode = if is_voxel_vr {
                !studio.view_renderer_look_dev.shadow_preview
            } else {
                tab.scene.draft_mode
            };
            self.viewport_renderer.render_with_options(
                &self.queue,
                &mut encoder,
                &tab.scene,
                &tab.camera_3d,
                &tab.camera_2d,
                pixels_per_point,
                tessel_render::ViewportRenderOptions {
                    render_preview: tab.render_preview,
                    draft_mode: effective_draft_mode,
                },
                tab.display_light_azimuth,
                tab.display_light_elevation,
            );
        }

        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.surface_config.width, self.surface_config.height],
            pixels_per_point,
        };

        let paint_jobs = self
            .egui_ctx
            .tessellate(full_output.shapes, pixels_per_point);

        for (id, image_delta) in &full_output.textures_delta.set {
            self.egui_renderer
                .update_texture(&self.device, &self.queue, *id, image_delta);
        }

        self.egui_renderer.update_buffers(
            &self.device,
            &self.queue,
            &mut encoder,
            &paint_jobs,
            &screen_descriptor,
        );

        {
            let render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-egui-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            self.egui_renderer.render(
                &mut render_pass.forget_lifetime(),
                &paint_jobs,
                &screen_descriptor,
            );
        }

        for id in &full_output.textures_delta.free {
            self.egui_renderer.free_texture(id);
        }

        self.queue.submit(Some(encoder.finish()));
        frame.present();
        Ok(RenderOutcome::Rendered(next_repaint))
    }
}

enum RenderOutcome {
    Rendered(Option<Duration>),
    SurfaceReconfigured,
}

const JOB_POLL_INTERVAL: Duration = Duration::from_millis(50);
const LIVE_MCP_POLL_INTERVAL: Duration = Duration::from_millis(100);
const MAX_GPU_RECOVERY_ATTEMPTS: u32 = 2;
const MAX_SURFACE_RECONFIG_IMMEDIATE: u32 = 3;
const MAX_SURFACE_RECONFIG_BEFORE_RECOVERY: u32 = 5;
const RENDER_ERROR_BACKOFF: Duration = Duration::from_millis(250);

/// Computes the next idle wakeup delay combining egui repaint requests, background jobs,
/// and pending autosave timers. Returns `None` when the event loop can sleep indefinitely.
fn compute_next_repaint_delay(
    egui_repaint: Duration,
    jobs_busy: bool,
    autosave_wakeup: Option<Duration>,
) -> Option<Duration> {
    let mut best: Option<Duration> = if egui_repaint == Duration::MAX {
        None
    } else {
        Some(egui_repaint)
    };
    if jobs_busy {
        best = Some(best.map_or(JOB_POLL_INTERVAL, |d| d.min(JOB_POLL_INTERVAL)));
    }
    if let Some(auto) = autosave_wakeup {
        best = Some(best.map_or(auto, |d| d.min(auto)));
    }
    best
}

/// Computes the earliest `about_to_wait` wakeup deadline from any pending UI/job repaint,
/// any pending debounced MCP flush, and the Live HTTP MCP poll interval.
fn compute_next_idle_wakeup(
    now: Instant,
    next_repaint_at: Option<Instant>,
    mcp_flush_at: Option<Instant>,
    live_mcp_active: bool,
) -> Option<Instant> {
    let mut earliest = next_repaint_at;
    if let Some(flush_at) = mcp_flush_at {
        earliest = Some(earliest.map_or(flush_at, |e| e.min(flush_at)));
    }
    if live_mcp_active {
        let mcp_poll_at = now + LIVE_MCP_POLL_INTERVAL;
        earliest = Some(earliest.map_or(mcp_poll_at, |e| e.min(mcp_poll_at)));
    }
    earliest
}

#[derive(Default)]
struct TesselApp {
    gpu: Option<GpuState>,
    studio: StudioState,
    fatal_error: Option<AppError>,
    next_repaint_at: Option<Instant>,
    consecutive_surface_reconfigs: u32,
    gpu_recovery_attempts: u32,
}

impl TesselApp {
    /// Drops the old `GpuState` (releasing its `wgpu::Surface` first) and recreates it,
    /// bounded by `MAX_GPU_RECOVERY_ATTEMPTS`. Exits the event loop if recovery fails.
    fn attempt_gpu_recovery(&mut self, event_loop: &ActiveEventLoop, cause: RenderError) {
        if self.gpu_recovery_attempts >= MAX_GPU_RECOVERY_ATTEMPTS {
            self.fatal_error = Some(AppError::Render(cause));
            event_loop.exit();
            return;
        }
        let Some(window) = self.gpu.as_ref().map(|g| Arc::clone(&g.window)) else {
            self.fatal_error = Some(AppError::Render(cause));
            event_loop.exit();
            return;
        };
        self.gpu_recovery_attempts += 1;
        tracing::warn!(
            "Attempting GPU device/surface recovery ({}/{})",
            self.gpu_recovery_attempts,
            MAX_GPU_RECOVERY_ATTEMPTS
        );
        // Drop old Surface & Device before creating a new Surface for the same Window.
        self.gpu = None;
        match GpuState::new(window) {
            Ok(recreated) => {
                recreated.window.request_redraw();
                self.gpu = Some(recreated);
                self.next_repaint_at = None;
                self.consecutive_surface_reconfigs = 0;
            }
            Err(recreate_err) => {
                tracing::error!("GPU recovery failed: {recreate_err}");
                self.fatal_error = Some(AppError::Render(recreate_err));
                event_loop.exit();
            }
        }
    }
}

impl ApplicationHandler for TesselApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }

        let mut attrs = Window::default_attributes()
            .with_title("Tessel")
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_min_inner_size(LogicalSize::new(800.0, 520.0));
        if let Some(icon) = crate::icon::load_window_icon() {
            attrs = attrs.with_window_icon(Some(icon));
        }

        match event_loop.create_window(attrs) {
            Ok(window) => {
                let window = Arc::new(window);
                match GpuState::new(window) {
                    Ok(gpu) => {
                        gpu.window.request_redraw();
                        self.gpu = Some(gpu);
                    }
                    Err(err) => {
                        self.fatal_error = Some(AppError::Render(err));
                        event_loop.exit();
                    }
                }
            }
            Err(err) => {
                tracing::error!("failed to create window: {err}");
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        if should_forward_window_event_to_egui(gpu.cursor_locked, &event) {
            let response = gpu.egui_state.on_window_event(&gpu.window, &event);
            if response.repaint {
                gpu.window.request_redraw();
            }
        }

        match event {
            WindowEvent::CloseRequested => {
                if self.studio.tabs.any_dirty() && !self.studio.quit_confirmed {
                    self.studio.confirm_exit = true;
                    gpu.window.request_redraw();
                } else {
                    event_loop.exit();
                }
            }
            WindowEvent::Focused(true) => {
                gpu.window_focused = true;
                gpu.sync_cursor_lock(&mut self.studio);
            }
            WindowEvent::Focused(false) => {
                gpu.window_focused = false;
                self.studio.walkthrough_pointer_lock = false;
                gpu.sync_cursor_lock(&mut self.studio);
                let mut had_drag =
                    self.studio.gizmo_drag.is_some() || self.studio.scene_gadget_drag.is_some();
                let tab = self.studio.tabs.active_mut();
                ui::viewport::cancel_gizmo_drag(&mut tab.scene, &mut self.studio.gizmo_drag);
                ui::viewport::cancel_scene_gadget_drag(
                    &mut tab.scene,
                    &mut tab.showcase_camera,
                    &mut self.studio.scene_gadget_drag,
                );
                had_drag |= ui::viewport::cancel_edit_marquee(&gpu.egui_ctx);
                had_drag |= ui::viewport::cancel_poly_tool_drag(&gpu.egui_ctx, &mut tab.scene);
                ui::flush_debounced_commands(&gpu.egui_ctx, &mut tab.history, &mut tab.scene);
                if had_drag {
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::Resized(size) => {
                gpu.resize_surface(size.width, size.height);
                gpu.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let render_res = gpu.render(&mut self.studio);
                if self.studio.quit_confirmed {
                    event_loop.exit();
                    return;
                }
                match render_res {
                    Ok(RenderOutcome::Rendered(repaint_after)) => {
                        self.consecutive_surface_reconfigs = 0;
                        self.gpu_recovery_attempts = 0;
                        match repaint_after {
                            Some(delay) if delay.is_zero() => {
                                self.next_repaint_at = None;
                                gpu.window.request_redraw();
                            }
                            Some(delay) => {
                                self.next_repaint_at = Instant::now().checked_add(delay);
                            }
                            None => {
                                self.next_repaint_at = None;
                            }
                        }
                    }
                    Ok(RenderOutcome::SurfaceReconfigured) => {
                        self.consecutive_surface_reconfigs =
                            self.consecutive_surface_reconfigs.saturating_add(1);
                        if self.consecutive_surface_reconfigs < MAX_SURFACE_RECONFIG_IMMEDIATE {
                            self.next_repaint_at = None;
                            gpu.window.request_redraw();
                        } else if self.consecutive_surface_reconfigs
                            < MAX_SURFACE_RECONFIG_BEFORE_RECOVERY
                        {
                            self.next_repaint_at = Instant::now().checked_add(RENDER_ERROR_BACKOFF);
                        } else {
                            tracing::error!(
                                "persistent surface reconfigure failure; recreating GPU"
                            );
                            self.attempt_gpu_recovery(
                                event_loop,
                                RenderError::SurfaceTexture(wgpu::SurfaceError::Lost),
                            );
                        }
                    }
                    Err(err) => {
                        tracing::error!("render error: {err}");
                        self.attempt_gpu_recovery(event_loop, err);
                    }
                }
            }
            _ => {}
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event {
            let vr = self.studio.tabs.active().scene.view_renderer;
            if gpu.cursor_locked
                && should_engage_first_person_pointer_lock(
                    vr.active,
                    vr.active_helper,
                    self.studio.walkthrough_camera_view,
                    self.studio.walkthrough_pointer_lock,
                    gpu.window_focused,
                    self.studio.any_blocking_modal_open(),
                )
            {
                let tab = self.studio.tabs.active_mut();
                tab.camera_3d_target = None;
                if ui::view_renderer_bar::apply_first_person_relative_mouse_look(
                    &mut tab.camera_3d,
                    self.studio.walkthrough_character.as_ref(),
                    dx,
                    dy,
                ) {
                    gpu.window.request_redraw();
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut request_redraw = false;

        if self.studio.live_mcp.is_some() {
            if let Some(gpu) = self.gpu.as_mut() {
                if gpu.poll_live_mcp(&mut self.studio, now).request_redraw {
                    request_redraw = true;
                }
            }
        }

        if self.studio.mcp_debouncer.is_due(now) {
            self.studio.mcp_debouncer.flush();
            request_redraw = true;
        }

        if let Some(deadline) = self.next_repaint_at {
            if now >= deadline {
                self.next_repaint_at = None;
                request_redraw = true;
            }
        }

        if request_redraw {
            event_loop.set_control_flow(ControlFlow::Wait);
            if let Some(gpu) = self.gpu.as_ref() {
                gpu.window.request_redraw();
            }
            return;
        }

        let earliest = compute_next_idle_wakeup(
            now,
            self.next_repaint_at,
            self.studio.mcp_debouncer.next_flush_at(),
            self.studio.live_mcp.is_some(),
        );

        match earliest {
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn resolve_studio_import_placement(
    scene: &SceneState,
    checked_groups: &std::collections::BTreeSet<tessel_core::NodeId>,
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

fn handle_dropped_files(ctx: &egui::Context, studio: &mut StudioState) -> bool {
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

    if studio.converter_dialog.open {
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
            studio.converter_dialog.add_source_paths(legacy_paths);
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
    let checked_groups = studio.outliner_rename.checked_groups.clone();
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
                        studio.last_error = Some(msg);
                    }
                    changed = true;
                }
                Err(err) => {
                    let msg = format!("Drop import failed ({}): {err}", path.display());
                    tracing::error!("{msg}");
                    studio.last_error = Some(msg);
                    changed = true;
                }
            }
        } else if path.is_file() && ext == "tessel" {
            studio.converter_dialog.add_source_paths(vec![path]);
            studio.converter_dialog.open_batch_dialog();
            changed = true;
        }
    }
    changed
}

fn apply_live_screenshot_preview_default(args: &mut serde_json::Value, render_preview: bool) {
    if !render_preview {
        return;
    }
    if let Some(obj) = args.as_object_mut() {
        if obj.get("preview").is_none_or(serde_json::Value::is_null) {
            obj.insert("preview".into(), serde_json::Value::Bool(true));
        }
    }
}

/// Advances walkthrough character gait phase (`radians`) and blend (`0..=1`) using Phase M5
/// Froude-number gait classification and distance-driven phase (`delta_phi = (v * dt) / L_stride`)
/// to eliminate foot sliding across Walk, Jog, and Sprint speeds (`§2.8`).
#[allow(clippy::too_many_arguments)]
fn advance_walkthrough_gait_state(
    current_phase_rad: f32,
    current_blend: f32,
    moved_dist: f32,
    dt: f32,
    grounded: bool,
    character_height_m: f32,
    walk_speed_mps: f32,
    gravity: f32,
) -> (f32, f32, tessel_core::math::GaitMode) {
    let leg_length_m = (character_height_m * 0.52).clamp(0.25, 2.5);
    let dt_safe = dt.max(1e-3);
    let speed = if grounded && moved_dist > 1e-4 {
        moved_dist / dt_safe
    } else {
        0.0
    };
    let mode = if grounded && moved_dist > 1e-4 {
        tessel_core::math::classify_gait_by_froude(speed, leg_length_m, gravity)
    } else {
        tessel_core::math::GaitMode::Idle
    };

    let is_moving = grounded && moved_dist > 1e-4 && mode != tessel_core::math::GaitMode::Idle;
    let next_phase_rad = if is_moving {
        let stride = tessel_core::math::rational_stride_length_m(
            tessel_core::math::AnatomySpecies::Humanoid,
            mode,
            leg_length_m,
        );
        let norm_prev = (current_phase_rad / std::f32::consts::TAU).rem_euclid(1.0);
        let norm_next =
            tessel_core::math::advance_distance_driven_phase(norm_prev, speed, dt_safe, stride);
        norm_next * std::f32::consts::TAU
    } else {
        current_phase_rad
    };

    let target_blend = if is_moving {
        let mode_gain = match mode {
            tessel_core::math::GaitMode::Idle => 0.0,
            tessel_core::math::GaitMode::Walk => 0.65,
            tessel_core::math::GaitMode::JogTrot => 0.85,
            tessel_core::math::GaitMode::SprintGallop => 1.0,
        };
        ((speed / walk_speed_mps.max(0.5)).clamp(0.35, 1.0) * mode_gain).clamp(0.30, 1.0)
    } else {
        0.0
    };

    let blend_alpha = (1.0 - (-12.0 * dt.max(0.0)).exp()).clamp(0.0, 1.0);
    let mut next_blend = current_blend + (target_blend - current_blend) * blend_alpha;
    if next_blend < 0.005 && target_blend == 0.0 {
        next_blend = 0.0;
    }

    (next_phase_rad, next_blend, mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_window_title_shows_filename_and_dirty_star() {
        assert_eq!(format_window_title(None, false), "Tessel — Untitled");
        assert_eq!(format_window_title(None, true), "Tessel — Untitled*");
        let path = std::path::Path::new("/tmp/hero.tessel");
        assert_eq!(
            format_window_title(Some(path), false),
            "Tessel — hero.tessel"
        );
        assert_eq!(
            format_window_title(Some(path), true),
            "Tessel — hero.tessel*"
        );
    }

    #[test]
    fn camera_tools_drive_viewport_state() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let mut cam = OrbitCamera::new();
        let mut scene_cam = OrbitCamera::default_showcase();
        assert!((cam.distance - 9.0).abs() < 1e-6);

        // Absolute zoom + readback.
        let res = handle_camera_tool_call(
            "camera_zoom",
            &serde_json::json!({ "distance": 3.0 }),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert!((res["camera"]["distance"].as_f64().unwrap() - 3.0).abs() < 1e-4);

        // Factor zoom in halves the distance.
        handle_camera_tool_call(
            "camera_zoom",
            &serde_json::json!({ "factor": 0.5 }),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert!((cam.distance - 1.5).abs() < 1e-4);

        // Look-at + orbit + pan move state observably.
        handle_camera_tool_call(
            "camera_look_at",
            &serde_json::json!({ "target": [1.0, 0.5, -2.0] }),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert_eq!(cam.target, glam::Vec3::new(1.0, 0.5, -2.0));
        let before = (cam.yaw, cam.pitch);
        handle_camera_tool_call(
            "camera_orbit",
            &serde_json::json!({ "dx": 40.0, "dy": -15.0 }),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert!((cam.yaw - before.0).abs() > 1e-6);
        assert!((cam.pitch - before.1).abs() > 1e-6);
        let target_before = cam.target;
        handle_camera_tool_call(
            "camera_pan",
            &serde_json::json!({ "dx": 30.0, "dy": 10.0 }),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert!((cam.target - target_before).length() > 1e-6);

        // Preset + reset restore defaults.
        handle_camera_tool_call(
            "camera_preset",
            &serde_json::json!({ "name": "front" }),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert!(cam.yaw.abs() < 1e-6);
        handle_camera_tool_call(
            "camera_reset",
            &serde_json::json!({}),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert!((cam.distance - 9.0).abs() < 1e-6);

        // Scene/projector camera routing + camera_set_pose + fov_deg.
        let pose_res = handle_camera_tool_call(
            "camera_set_pose",
            &serde_json::json!({
                "camera": "scene",
                "target": [0.0, 1.2, 0.0],
                "yaw_deg": 90.0,
                "pitch_deg": 20.0,
                "distance": 5.0,
                "fov_deg": 65.0
            }),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert_eq!(pose_res["target_camera"], "scene");
        assert!((scene_cam.yaw - 90.0_f32.to_radians()).abs() < 1e-5);
        assert!((scene_cam.distance - 5.0).abs() < 1e-5);
        assert!((scene_cam.fov_y_radians.to_degrees() - 65.0).abs() < 1e-3);
        // Viewport camera remained untouched.
        assert!((cam.distance - 9.0).abs() < 1e-6);

        // camera_focus frames an off-center object.
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "OffCenter".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 4.0,
                    material: tessel_core::PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let nid = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: nid,
                    transform: tessel_core::Transform {
                        translation: glam::Vec3::new(30.0, 2.0, -20.0),
                        ..Default::default()
                    },
                },
            )
            .unwrap();
        handle_camera_tool_call(
            "camera_focus",
            &serde_json::json!({}),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert!((cam.target - glam::Vec3::new(30.0, 4.0, -20.0)).length() < 1.0);
    }

    #[test]
    fn smooth_step_camera_and_light_converge() {
        let mut cam = OrbitCamera::new();
        let mut goal = OrbitCamera::new();
        goal.yaw = 2.4;
        goal.pitch = 0.8;
        goal.distance = 4.0;
        goal.target = glam::Vec3::new(1.0, 1.5, -0.5);
        let mut moving = true;
        for _ in 0..120 {
            moving = smooth_step_camera(&mut cam, goal, 0.016);
            if !moving {
                break;
            }
        }
        assert!(!moving);
        assert!((cam.distance - goal.distance).abs() < 1e-4);

        let mut az = 0.1_f32;
        let mut el = 0.4_f32;
        let mut light_moving = true;
        for _ in 0..120 {
            light_moving = smooth_step_light(&mut az, &mut el, 5.9, 1.1, 0.016);
            if !light_moving {
                break;
            }
        }
        assert!(!light_moving);
        assert!((el - 1.1).abs() < 1e-4);
    }

    #[test]
    fn q1_large_distance_smooth_step_and_zoom_converge_without_spin() {
        // Verify smooth_step_camera terminates cleanly at MAX_CAMERA_DISTANCE and large target.
        let mut cur = OrbitCamera::new();
        let mut goal = OrbitCamera::new();
        goal.target = glam::Vec3::new(600.0, 0.0, -600.0);
        goal.set_distance(tessel_render::MAX_CAMERA_DISTANCE);
        let mut steps = 0usize;
        while smooth_step_camera(&mut cur, goal, 0.016) && steps < 500 {
            steps += 1;
        }
        assert!(
            steps < 500,
            "smooth_step_camera must converge without ULP spin at distance=1000"
        );
        assert!((cur.distance - tessel_render::MAX_CAMERA_DISTANCE).abs() < 1e-4);
        assert!((cur.target - goal.target).length() < 1e-3);

        // Verify camera_zoom absolute distance jumps cleanly across full [0.25, 1000.0] range.
        let scene = SceneState::new();
        let mut cam = OrbitCamera::new();
        let mut scene_cam = OrbitCamera::default_showcase();
        cam.set_distance(tessel_render::MIN_CAMERA_DISTANCE);
        handle_camera_tool_call(
            "camera_zoom",
            &serde_json::json!({ "distance": 1000.0 }),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert!((cam.distance - 1000.0).abs() < 1e-4);

        handle_camera_tool_call(
            "camera_zoom",
            &serde_json::json!({ "distance": 0.25 }),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert!((cam.distance - 0.25).abs() < 1e-4);
    }

    #[test]
    fn camera_tools_reject_bad_input() {
        let scene = SceneState::new();
        let mut cam = OrbitCamera::new();
        let mut scene_cam = OrbitCamera::default_showcase();
        for (name, v) in [
            ("camera_zoom", serde_json::json!({})),
            ("camera_zoom", serde_json::json!({ "factor": -1.0 })),
            ("camera_zoom", serde_json::json!({ "distance": 0.0 })),
            ("camera_orbit", serde_json::json!({ "dx": 1.0 })),
            (
                "camera_look_at",
                serde_json::json!({ "target": [0.0, 0.0] }),
            ),
            (
                "camera_preset",
                serde_json::json!({ "name": "upside-down" }),
            ),
            ("camera_preset", serde_json::json!({})),
            ("camera_set_pose", serde_json::json!({})),
            ("camera_set_pose", serde_json::json!({ "distance": 0.0 })),
            ("camera_set_pose", serde_json::json!({ "telephoto": "yes" })),
            ("camera_set_pose", serde_json::json!({ "orthographic": 1 })),
            ("camera_set_pose", serde_json::json!({ "fov_deg": 5.0 })),
            ("camera_set_pose", serde_json::json!({ "fov_deg": 150.0 })),
            (
                "camera_set_pose",
                serde_json::json!({ "target": [1.0, 2.0, 3.0], "fov_deg": 5.0 }),
            ),
            ("camera_get", serde_json::json!({ "camera": "invalid" })),
            ("camera_get", serde_json::json!({ "camera": 123 })),
            ("camera_get", serde_json::json!({ "camera": true })),
            ("camera_nope", serde_json::json!({})),
        ] {
            assert!(
                handle_camera_tool_call(name, &v, &scene, &mut cam, &mut scene_cam).is_err(),
                "{name} should be rejected"
            );
        }
        // Failed calls (including partial failures) leave the camera untouched.
        assert!((cam.distance - 9.0).abs() < 1e-6);
        assert_eq!(cam.target, glam::Vec3::new(0.0, 0.8, 0.0));

        // Null optional fields in camera_set_pose are ignored cleanly; fov_deg overrides telephoto.
        handle_camera_tool_call(
            "camera_set_pose",
            &serde_json::json!({
                "target": null,
                "yaw_deg": null,
                "distance": null,
                "telephoto": true,
                "fov_deg": 75.0
            }),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        assert!((cam.fov_y_radians.to_degrees() - 75.0).abs() < 1e-3);

        // camera_focus on an empty scene resets "scene" camera to OrbitCamera::default_showcase().
        scene_cam.set_distance(50.0);
        handle_camera_tool_call(
            "camera_focus",
            &serde_json::json!({ "camera": "scene" }),
            &scene,
            &mut cam,
            &mut scene_cam,
        )
        .unwrap();
        let def_sc = OrbitCamera::default_showcase();
        assert!((scene_cam.distance - def_sc.distance).abs() < 1e-5);
        assert!((scene_cam.yaw - def_sc.yaw).abs() < 1e-5);
    }

    #[test]
    fn external_scene_replace_clears_project_path_and_bumps_generation() {
        let mut studio = StudioState::default();
        studio
            .tabs
            .active_mut()
            .set_file_path(Some(std::path::PathBuf::from("hero.tessel")));
        studio.tabs.active_mut().camera_3d_target = Some(OrbitCamera::new());
        let prev_gen = studio.tabs.active().scene_generation;
        studio.tabs.active_mut().scene = SceneState::new();
        studio.sync_after_external_scene_replace();
        assert!(studio.tabs.active().project_files.current_path.is_none());
        assert!(studio.tabs.active().file_path().is_none());
        assert_eq!(
            studio.tabs.active().scene_generation,
            prev_gen.wrapping_add(1)
        );
        assert!(studio.tabs.active().camera_3d_target.is_none());
    }

    #[test]
    fn compute_next_repaint_delay_sleeps_when_idle_and_honors_earliest_wakeup() {
        assert_eq!(compute_next_repaint_delay(Duration::MAX, false, None), None);
        assert_eq!(
            compute_next_repaint_delay(Duration::ZERO, true, Some(Duration::from_secs(5))),
            Some(Duration::ZERO)
        );
        assert_eq!(
            compute_next_repaint_delay(Duration::MAX, true, Some(Duration::from_secs(5))),
            Some(JOB_POLL_INTERVAL)
        );
        assert_eq!(
            compute_next_repaint_delay(Duration::MAX, false, Some(Duration::from_secs(3))),
            Some(Duration::from_secs(3))
        );
        assert_eq!(
            compute_next_repaint_delay(
                Duration::from_millis(25),
                true,
                Some(Duration::from_secs(3))
            ),
            Some(Duration::from_millis(25))
        );
    }

    #[test]
    fn create_project_scene_initializes_requested_mode() {
        let (pixel_scene, _) = create_project_scene(NewProjectKind::Pixel).unwrap();
        assert_eq!(pixel_scene.active_mode, tessel_core::AppMode::Pixel);
        assert!(pixel_scene.active_pixel_node().is_some());

        let (voxel_scene, _) = create_project_scene(NewProjectKind::Voxel).unwrap();
        assert_eq!(voxel_scene.active_mode, tessel_core::AppMode::Voxel);
        assert!(voxel_scene.active_voxel_node().is_some());

        let (lowpoly_scene, _) = create_project_scene(NewProjectKind::LowPoly).unwrap();
        assert_eq!(lowpoly_scene.active_mode, tessel_core::AppMode::LowPoly);
    }

    #[test]
    fn mode_switch_between_canvas_modes_starts_new_project_and_prompts_when_dirty() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let mut character_origin = NewProjectKind::Voxel;
        let mut pending = None;
        let mut pending_new_project = None;

        // 1. Empty clean Voxel scene switches immediately to a brand-new Pixel project.
        request_mode_switch(
            &mut scene,
            &mut history,
            &mut character_origin,
            &mut pending,
            &mut pending_new_project,
            false,
            false,
            tessel_core::AppMode::Pixel,
        )
        .unwrap();
        assert!(pending.is_none());
        assert_eq!(pending_new_project, Some(NewProjectKind::Pixel));

        // 2. Clean saved project (`has_saved_file == true`) still prompts before discarding.
        pending_new_project = None;
        request_mode_switch(
            &mut scene,
            &mut history,
            &mut character_origin,
            &mut pending,
            &mut pending_new_project,
            false,
            true,
            tessel_core::AppMode::LowPoly,
        )
        .unwrap();
        assert_eq!(
            pending,
            Some(PendingModeSwitch {
                target_kind: NewProjectKind::LowPoly
            })
        );
        assert!(pending_new_project.is_none());

        // 3. Empty LowPoly -> Character -> LowPoly stays in-project (never creates a new project),
        //    while LowPoly -> Character -> Voxel starts a new project.
        let (mut lp_scene, mut lp_history) = create_project_scene(NewProjectKind::LowPoly).unwrap();
        assert!(lp_scene.lowpoly_meshes.is_empty());
        let mut lp_origin = NewProjectKind::LowPoly;
        pending = None;
        pending_new_project = None;
        request_mode_switch(
            &mut lp_scene,
            &mut lp_history,
            &mut lp_origin,
            &mut pending,
            &mut pending_new_project,
            false,
            false,
            tessel_core::AppMode::Character,
        )
        .unwrap();
        assert_eq!(lp_scene.active_mode, tessel_core::AppMode::Character);
        assert_eq!(lp_origin, NewProjectKind::LowPoly);
        assert!(pending.is_none());
        assert!(pending_new_project.is_none());

        // Returning to LowPoly stays in-project even though LowPoly has 0 meshes.
        request_mode_switch(
            &mut lp_scene,
            &mut lp_history,
            &mut lp_origin,
            &mut pending,
            &mut pending_new_project,
            false,
            false,
            tessel_core::AppMode::LowPoly,
        )
        .unwrap();
        assert_eq!(lp_scene.active_mode, tessel_core::AppMode::LowPoly);
        assert!(pending.is_none());
        assert!(pending_new_project.is_none());

        // Re-enter Character from LowPoly, then switch to Voxel -> must start new project!
        request_mode_switch(
            &mut lp_scene,
            &mut lp_history,
            &mut lp_origin,
            &mut pending,
            &mut pending_new_project,
            false,
            false,
            tessel_core::AppMode::Character,
        )
        .unwrap();
        request_mode_switch(
            &mut lp_scene,
            &mut lp_history,
            &mut lp_origin,
            &mut pending,
            &mut pending_new_project,
            false,
            false,
            tessel_core::AppMode::Voxel,
        )
        .unwrap();
        assert_eq!(pending_new_project, Some(NewProjectKind::Voxel));

        // 4. Voxel -> Character -> Voxel stays in-project, while Voxel -> Character -> LowPoly prompts.
        let (mut vox_scene, mut vox_history) = create_project_scene(NewProjectKind::Voxel).unwrap();
        let mut vox_origin = NewProjectKind::Voxel;
        pending = None;
        pending_new_project = None;
        request_mode_switch(
            &mut vox_scene,
            &mut vox_history,
            &mut vox_origin,
            &mut pending,
            &mut pending_new_project,
            true,
            false,
            tessel_core::AppMode::Character,
        )
        .unwrap();
        assert_eq!(vox_scene.active_mode, tessel_core::AppMode::Character);
        assert_eq!(vox_origin, NewProjectKind::Voxel);

        // Character -> LowPoly (came from Voxel) prompts for new project.
        request_mode_switch(
            &mut vox_scene,
            &mut vox_history,
            &mut vox_origin,
            &mut pending,
            &mut pending_new_project,
            true,
            false,
            tessel_core::AppMode::LowPoly,
        )
        .unwrap();
        assert_eq!(
            pending,
            Some(PendingModeSwitch {
                target_kind: NewProjectKind::LowPoly
            })
        );
        assert_eq!(vox_scene.active_mode, tessel_core::AppMode::Character);

        // Character -> Voxel (came from Voxel) returns cleanly in-project without prompt.
        pending = None;
        request_mode_switch(
            &mut vox_scene,
            &mut vox_history,
            &mut vox_origin,
            &mut pending,
            &mut pending_new_project,
            true,
            false,
            tessel_core::AppMode::Voxel,
        )
        .unwrap();
        assert!(pending.is_none());
        assert!(pending_new_project.is_none());
        assert_eq!(vox_scene.active_mode, tessel_core::AppMode::Voxel);
    }

    #[test]
    fn replace_scene_bumps_generation_resets_render_preview_and_clears_recovery() {
        let mut studio = StudioState::default();
        let tmp_recovery = std::env::temp_dir().join("tessel_replace_scene_recovery_test.tessel");
        let _ = std::fs::write(&tmp_recovery, b"stale-autosave");
        studio.tabs.active_mut().project_files =
            crate::project_files::ProjectFileManager::with_recovery_path(tmp_recovery.clone());
        studio.quick_start.has_recovery =
            studio.tabs.active().project_files.has_recovery_snapshot();
        assert!(studio.quick_start.has_recovery);

        studio.tabs.active_mut().render_preview = true;
        studio.new_project_kind = NewProjectKind::Voxel;
        let prev_gen = studio.tabs.active().scene_generation;

        let (next_scene, next_history) = create_project_scene(NewProjectKind::LowPoly).unwrap();
        studio.replace_scene(next_scene, next_history, true);

        assert_eq!(
            studio.tabs.active().scene_generation,
            prev_gen.wrapping_add(1)
        );
        assert!(!studio.tabs.active().render_preview);
        assert_eq!(studio.new_project_kind, NewProjectKind::LowPoly);
        assert!(!tmp_recovery.exists());
        assert!(!studio.quick_start.has_recovery);
    }

    #[test]
    fn compute_next_idle_wakeup_honors_mcp_poll_and_debounce_deadline() {
        let now = Instant::now();
        assert_eq!(compute_next_idle_wakeup(now, None, None, false), None);

        let poll_deadline = compute_next_idle_wakeup(now, None, None, true).unwrap();
        assert_eq!(poll_deadline, now + LIVE_MCP_POLL_INTERVAL);

        let flush_sooner = now + Duration::from_millis(30);
        assert_eq!(
            compute_next_idle_wakeup(now, None, Some(flush_sooner), true),
            Some(flush_sooner)
        );

        let repaint_sooner = now + Duration::from_millis(10);
        assert_eq!(
            compute_next_idle_wakeup(now, Some(repaint_sooner), Some(flush_sooner), true),
            Some(repaint_sooner)
        );
    }

    #[test]
    fn live_screenshot_inherits_render_preview_unless_explicitly_overridden() {
        let mut omitted = serde_json::json!({ "width": 320, "height": 240 });
        apply_live_screenshot_preview_default(&mut omitted, true);
        assert_eq!(omitted["preview"], serde_json::json!(true));

        let mut null_preview = serde_json::json!({ "preview": null });
        apply_live_screenshot_preview_default(&mut null_preview, true);
        assert_eq!(null_preview["preview"], serde_json::json!(true));

        let mut explicit_false = serde_json::json!({ "preview": false });
        apply_live_screenshot_preview_default(&mut explicit_false, true);
        assert_eq!(explicit_false["preview"], serde_json::json!(false));

        let mut preview_off = serde_json::json!({ "width": 320 });
        apply_live_screenshot_preview_default(&mut preview_off, false);
        assert!(preview_off.get("preview").is_none());
    }

    #[test]
    fn camera_get_set_pose_and_apply_bookmark_return_framing_diagnostics() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "HeroCube".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 2.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SaveCameraBookmark {
                    bookmark: tessel_core::CameraBookmark {
                        name: "hero_shot".into(),
                        target: [0.0, 0.0, 0.0],
                        yaw: 0.5,
                        pitch: 0.25,
                        distance: 8.0,
                    },
                },
            )
            .unwrap();

        let mut vp_cam = OrbitCamera::new();
        let mut sc_cam = OrbitCamera::default_showcase();

        let got = handle_camera_tool_call(
            "camera_get",
            &serde_json::json!({ "node_name": "HeroCube" }),
            &scene,
            &mut vp_cam,
            &mut sc_cam,
        )
        .unwrap();
        assert_eq!(got["framing"]["target_kind"], "node");
        assert!(got["framing"]["recommended_distance"].as_f64().unwrap() > 0.25);

        // Apply bookmark must reset prior orthographic/telephoto mode back to default perspective
        vp_cam.set_orthographic(true);
        vp_cam.set_fov_degrees(22.0);
        let applied = handle_camera_tool_call(
            "camera_apply_bookmark",
            &serde_json::json!({ "name": "hero_shot" }),
            &scene,
            &mut vp_cam,
            &mut sc_cam,
        )
        .unwrap();
        assert_eq!(applied["bookmark"], "hero_shot");
        assert_eq!(applied["framing"]["fully_in_frustum"], true);
        assert!((vp_cam.distance - 8.0).abs() < 1e-4);
        assert!(!vp_cam.orthographic);
        assert!((vp_cam.fov_y_radians - OrbitCamera::DEFAULT_FOV_Y_RADIANS).abs() < 1e-4);

        // Conflicting node_id + node_name must fail cleanly
        let hero_id = scene.nodes.keys().next().unwrap().0;
        assert!(handle_camera_tool_call(
            "camera_get",
            &serde_json::json!({ "node_id": hero_id, "node_name": "WrongName" }),
            &scene,
            &mut vp_cam,
            &mut sc_cam,
        )
        .is_err());

        // Missing bookmark returns clear error
        assert!(handle_camera_tool_call(
            "camera_apply_bookmark",
            &serde_json::json!({ "name": "nonexistent" }),
            &scene,
            &mut vp_cam,
            &mut sc_cam,
        )
        .is_err());
    }

    #[test]
    fn w4_live_mcp_multi_workspace_isolation_load_to_gui_and_limit() {
        use std::io::{Read as _, Write as _};

        let base = std::env::temp_dir().join(format!("tessel_w4_app_live_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let default_exports = base.join("exports");
        let ws_a_dir = base.join("ws_a");
        let ws_b_dir = base.join("ws_b");
        let ws_c_dir = base.join("ws_c");
        let ws_d_dir = base.join("ws_d");
        for d in [&default_exports, &ws_a_dir, &ws_b_dir, &ws_c_dir, &ws_d_dir] {
            std::fs::create_dir_all(d).unwrap();
        }

        // Save a distinct .tessel file inside ws_a and ws_b
        let mut saved_a = SceneState::new();
        (Command::CreatePrimitiveMesh {
            name: "AlphaAsset".into(),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 1.0,
            material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
        })
        .apply(&mut saved_a)
        .unwrap();
        tessel_io::save_tessel_project_atomic(&ws_a_dir.join("alpha.tessel"), &saved_a).unwrap();

        let mut saved_b = SceneState::new();
        (Command::CreatePrimitiveMesh {
            name: "BetaAsset".into(),
            kind: tessel_core::PrimitiveKind::Sphere,
            size: 1.0,
            material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
        })
        .apply(&mut saved_b)
        .unwrap();
        tessel_io::save_tessel_project_atomic(&ws_b_dir.join("beta.tessel"), &saved_b).unwrap();

        let mut studio = StudioState::default();
        studio.export_dialog.output_dir = default_exports.clone();
        studio.settings.allowed_export_dir = default_exports.clone();
        studio.settings.workspaces.clear();

        // Enforce GUI max 3 active workspaces
        let ws_a = studio.settings.add_workspace(ws_a_dir.clone()).unwrap();
        let ws_b = studio.settings.add_workspace(ws_b_dir.clone()).unwrap();
        let _ws_c = studio.settings.add_workspace(ws_c_dir.clone()).unwrap();
        assert!(studio.settings.add_workspace(ws_d_dir.clone()).is_err());
        assert_eq!(
            studio.settings.workspaces.len(),
            tessel_io::MAX_ACTIVE_WORKSPACES
        );

        let handle = LiveMcpServerHandle::start_with_token(0, "tsl_w4_live_test".into()).unwrap();
        let port = handle.port;
        let token = handle.token.clone();
        studio.live_mcp = Some(handle);

        let send_http = |studio: &mut StudioState,
                         header_ws: Option<&str>,
                         body: serde_json::Value|
         -> serde_json::Value {
            let addr = format!("127.0.0.1:{port}");
            let tok = token.clone();
            let hdr_ws = header_ws.map(str::to_string);
            let body_str = body.to_string();
            let client = std::thread::spawn(move || {
                let mut s = std::net::TcpStream::connect(&addr).unwrap();
                let ws_line = hdr_ws
                    .map(|id| format!("X-Tessel-Workspace-Id: {id}\r\n"))
                    .unwrap_or_default();
                let req = format!(
                    "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {tok}\r\n{ws_line}Content-Length: {}\r\n\r\n{body_str}",
                    body_str.len()
                );
                s.write_all(req.as_bytes()).unwrap();
                let mut out = String::new();
                s.read_to_string(&mut out).unwrap();
                out
            });

            // Poll studio main loop until the request arrives and is processed.
            for _ in 0..200 {
                studio.poll_live_mcp(Instant::now(), (640, 480), 1.0, |job| {
                    job.reply_error(tessel_ai::AiError::RendererUnavailable("no gpu".into()));
                });
                if client.is_finished() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let raw = client.join().unwrap();
            let body_part = raw.split("\r\n\r\n").nth(1).unwrap();
            serde_json::from_str(body_part).unwrap()
        };

        let parse_res = |resp: &serde_json::Value| -> (bool, serde_json::Value) {
            let is_err = resp["result"]["isError"].as_bool().unwrap();
            let txt = resp["result"]["content"][0]["text"].as_str().unwrap();
            (is_err, serde_json::from_str(txt).unwrap())
        };

        // 1. Undefined workspace: workspace_load_to_gui is denied (WORKSPACE_REQUIRED),
        //    while default project_export writes to default_exports.
        let r_req = send_http(
            &mut studio,
            None,
            serde_json::json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "workspace_load_to_gui", "arguments": { "path": "alpha.tessel" } }
            }),
        );
        assert_eq!(parse_res(&r_req).1["code"], "WORKSPACE_REQUIRED");

        let r_def_exp = send_http(
            &mut studio,
            None,
            serde_json::json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "project_export", "arguments": { "filename": "starter.glb", "format": "glb" } }
            }),
        );
        assert!(!parse_res(&r_def_exp).0);
        assert!(default_exports.join("starter.glb").exists());

        // 1b. F-02 / API-02: Stateless MCP calls (initialize, workspace_verify) MUST NOT spawn phantom tabs
        let tabs_before_stateless = studio.tabs.len();
        let r_init = send_http(
            &mut studio,
            Some(&ws_a.id),
            serde_json::json!({ "jsonrpc": "2.0", "id": 101, "method": "initialize" }),
        );
        assert_eq!(r_init["result"]["export_dir"], ".");
        let r_ver = send_http(
            &mut studio,
            Some(&ws_a.id),
            serde_json::json!({
                "jsonrpc": "2.0", "id": 102, "method": "tools/call",
                "params": { "name": "workspace_verify", "arguments": {} }
            }),
        );
        assert!(!parse_res(&r_ver).0);
        assert!(parse_res(&r_ver).1.get("workspace_id").is_none());
        assert_eq!(
            studio.tabs.len(),
            tabs_before_stateless,
            "stateless workspace calls must not spawn phantom tabs"
        );

        // 2. ws_a mutates its isolated tab & loads alpha.tessel to GUI
        let r_load_a = send_http(
            &mut studio,
            Some(&ws_a.id),
            serde_json::json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "workspace_load_to_gui", "arguments": { "path": "alpha.tessel" } }
            }),
        );
        let (is_err, val_a) = parse_res(&r_load_a);
        assert!(!is_err, "ws_a load_to_gui failed: {val_a}");
        assert!(val_a.get("workspace_id").is_none());
        assert_eq!(val_a["path"], "alpha.tessel");
        assert!(!studio.quick_start.open);
        let tab_a_id = TabId(val_a["tab_id"].as_u64().unwrap());
        assert_eq!(studio.tabs.active_id(), tab_a_id);
        assert!(studio
            .tabs
            .by_id(tab_a_id)
            .unwrap()
            .scene
            .nodes
            .values()
            .any(|n| n.name == "AlphaAsset"));

        // 2b. F-06: project_save via MCP updates tab file_path and clears dirty state
        let r_save_a = send_http(
            &mut studio,
            Some(&ws_a.id),
            serde_json::json!({
                "jsonrpc": "2.0", "id": 103, "method": "tools/call",
                "params": { "name": "project_save", "arguments": { "filename": "alpha_saved.tessel" } }
            }),
        );
        let (save_err, save_val) = parse_res(&r_save_a);
        assert!(!save_err, "project_save failed: {save_val}");
        assert_eq!(save_val["output_path"], "alpha_saved.tessel");
        assert!(!studio.tabs.by_id(tab_a_id).unwrap().is_dirty());
        assert_eq!(
            studio.tabs.by_id(tab_a_id).unwrap().title(),
            "alpha_saved.tessel"
        );

        // 3. ws_b mutates its own isolated tab via mesh_create_primitive -> MUST NOT touch tab_a!
        let r_b_mut = send_http(
            &mut studio,
            Some(&ws_b.id),
            serde_json::json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": { "name": "mesh_create_primitive", "arguments": { "name": "OnlyInBeta", "kind": "cube" } }
            }),
        );
        assert!(!parse_res(&r_b_mut).0);
        // Active tab is still tab_a and does NOT contain OnlyInBeta!
        assert_eq!(studio.tabs.active_id(), tab_a_id);

        // 3b. F-09: tessel://viewport/preview on background ws_b tab returns accurate guidance
        let r_bg_prev = send_http(
            &mut studio,
            Some(&ws_b.id),
            serde_json::json!({
                "jsonrpc": "2.0", "id": 104, "method": "resources/read",
                "params": { "uri": "tessel://viewport/preview" }
            }),
        );
        assert!(
            r_bg_prev["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("background workspace tabs"),
            "unexpected background preview error: {r_bg_prev}"
        );
        assert!(!studio
            .tabs
            .by_id(tab_a_id)
            .unwrap()
            .scene
            .nodes
            .values()
            .any(|n| n.name == "OnlyInBeta"));

        // 4. ws_b loads beta.tessel into ws_b's tab -> tab_a stays 100% intact!
        let r_load_b = send_http(
            &mut studio,
            Some(&ws_b.id),
            serde_json::json!({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": { "name": "workspace_load_to_gui", "arguments": { "path": "beta.tessel" } }
            }),
        );
        let (is_err, val_b) = parse_res(&r_load_b);
        assert!(!is_err, "ws_b load_to_gui failed: {val_b}");
        let tab_b_id = TabId(val_b["tab_id"].as_u64().unwrap());
        assert_ne!(tab_a_id, tab_b_id);
        assert!(studio
            .tabs
            .by_id(tab_b_id)
            .unwrap()
            .scene
            .nodes
            .values()
            .any(|n| n.name == "BetaAsset"));
        assert!(studio
            .tabs
            .by_id(tab_a_id)
            .unwrap()
            .scene
            .nodes
            .values()
            .any(|n| n.name == "AlphaAsset"));

        // 5. Cross-workspace traversal via workspace_load_to_gui is denied (WORKSPACE_ACCESS_DENIED)
        let r_escape = send_http(
            &mut studio,
            Some(&ws_a.id),
            serde_json::json!({
                "jsonrpc": "2.0", "id": 6, "method": "tools/call",
                "params": { "name": "workspace_load_to_gui", "arguments": { "path": "../ws_b/beta.tessel" } }
            }),
        );
        assert_eq!(parse_res(&r_escape).1["code"], "WORKSPACE_ACCESS_DENIED");

        // 6. Revoking ws_a immediately rejects further requests with WORKSPACE_NOT_FOUND
        assert!(studio.settings.remove_workspace(&ws_a.id));
        studio.tabs.detach_workspace(&ws_a.id);
        let r_revoked = send_http(
            &mut studio,
            Some(&ws_a.id),
            serde_json::json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": { "name": "workspace_verify", "arguments": {} }
            }),
        );
        assert_eq!(parse_res(&r_revoked).1["code"], "WORKSPACE_NOT_FOUND");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn poll_live_mcp_dispatches_render_and_contended_read_chunk_without_blocking() {
        let mut studio = StudioState::default();
        let handle = LiveMcpServerHandle::start_with_token(0, "tok_x2".into()).unwrap();
        let port = handle.port;
        studio.live_mcp = Some(handle);

        // Hold the active tab's chunk store lock to simulate an in-flight offscreen screenshot.
        let held_store = Arc::clone(&studio.tabs.active().mcp_chunk_store);
        let held_guard = held_store.lock().unwrap();

        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 77,
            "method": "tools/call",
            "params": {
                "name": "viewport_screenshot_read_chunk",
                "arguments": { "job_id": "missing", "chunk_index": 0 }
            }
        })
        .to_string();
        let client = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            let req = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer tok_x2\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        });

        let mut dispatched: Vec<McpRenderJob> = Vec::new();
        let start = Instant::now();
        for _ in 0..100 {
            studio.poll_live_mcp(Instant::now(), (640, 480), 1.0, |job| dispatched.push(job));
            if !dispatched.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "poll_live_mcp must not block while mcp_chunk_store is locked"
        );
        assert_eq!(dispatched.len(), 1);
        assert!(matches!(dispatched[0], McpRenderJob::ReadChunk { .. }));

        // Release lock and fulfill the dispatched ReadChunk job.
        drop(held_guard);
        dispatched
            .pop()
            .unwrap()
            .reply_error(tessel_ai::AiError::InvalidArguments(
                "chunk not found".into(),
            ));
        let raw = client.join().unwrap();
        assert!(raw.contains("chunk not found"));
    }

    #[test]
    fn mf5c_open_detects_legacy_zip_and_roundtrips_modular_v3_bundles() {
        let base =
            std::env::temp_dir().join(format!("tessel_mf5c_bundle_io_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        // 1. Legacy v1/v2 ZIP .tessel file must trigger OpenBundleError::Legacy so Converter opens!
        let legacy_path = base.join("old_asset.tessel");
        let mut legacy_scene = SceneState::new();
        Command::CreatePrimitiveMesh {
            name: "LegacyCube".into(),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 1.0,
            material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
        }
        .apply(&mut legacy_scene)
        .unwrap();
        tessel_io::save_tessel_project_atomic(&legacy_path, &legacy_scene).unwrap();
        assert!(matches!(
            load_project_or_detect_legacy(&legacy_path),
            Err(OpenBundleError::Legacy { schema_version: 2 })
        ));

        // 2. Modular v3 .tesselstudio bundle saves and loads cleanly via app helpers.
        let mut studio_scene = SceneState::new();
        Command::CreatePrimitiveMesh {
            name: "HouseMesh".into(),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 2.0,
            material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
        }
        .apply(&mut studio_scene)
        .unwrap();
        let studio_path =
            normalize_bundle_save_path(base.join("town"), tessel_io::BundleKind::Studio);
        assert_eq!(
            studio_path.extension().and_then(|e| e.to_str()),
            Some("tesselstudio")
        );
        save_scene_bundle_to_path(
            &studio_path,
            tessel_io::BundleKind::Studio,
            &studio_scene,
            None,
        )
        .unwrap();
        let loaded = load_project_or_detect_legacy(&studio_path)
            .ok()
            .expect("modular v3 .tesselstudio bundle must load cleanly");
        assert_eq!(loaded.kind, tessel_io::BundleKind::Studio);
        assert!(tessel_core::validate_studio_hierarchy(&loaded.scene).is_ok());
        // 1 mesh + MainGroup anchor + ChildGroup anchor = 3 nodes.
        assert_eq!(loaded.scene.lowpoly_meshes.len(), 1);
        assert_eq!(loaded.scene.nodes.len(), 3);
        assert!(!loaded.scene.render_refs.is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mf5c_virtual_studio_roundtrip_commits_atomically_and_view_renderer_locks() {
        let mut studio = StudioState::default();
        let main_tab_id = studio.tabs.active_id();

        // Author a strict 3-level Studio scene with 2 separate groups: 'house/main' and 'tree/main'.
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let gp_house_main = tessel_core::GroupPath::studio_group("house").unwrap();
        let gp_house = gp_house_main.join("unit").unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: gp_house_main,
                    name: "house".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: tessel_core::Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: gp_house.clone(),
                    name: "unit".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: tessel_core::Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: gp_house.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "House".into(),
                        kind: tessel_core::PrimitiveKind::Cube,
                        size: 2.0,
                        material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            )
            .unwrap();
        let house_id = scene.selected_node.unwrap();

        let gp_tree_main = tessel_core::GroupPath::studio_group("tree").unwrap();
        let gp_tree = gp_tree_main.join("unit").unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: gp_tree_main,
                    name: "tree".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: tessel_core::Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: gp_tree.clone(),
                    name: "unit".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: tessel_core::Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: gp_tree.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "Tree".into(),
                        kind: tessel_core::PrimitiveKind::Cube,
                        size: 1.0,
                        material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            )
            .unwrap();
        // Reset dirty flags after setup.
        for e in scene.render_refs.values_mut() {
            e.dirty = false;
        }
        studio.replace_scene(scene, history, true);

        // Open 'house/unit' in Virtual Studio -> switches to isolated VS tab (ChildGroup anchor + House).
        let vs_id = studio.open_virtual_studio_for_node(house_id, None).unwrap();
        assert_eq!(studio.tabs.active_id(), vs_id);
        assert!(studio.tabs.active().is_virtual_studio());
        assert_eq!(studio.tabs.active().scene.nodes.len(), 2);

        // Step through Virtual Studio stages and edit the house node.
        {
            let tab = studio.tabs.active_mut();
            tessel_core::apply_virtual_studio_stage(
                &mut tab.scene,
                tessel_core::VirtualStudioStage::TexturingStudio,
            );
            tab.history
                .execute(
                    &mut tab.scene,
                    Command::RenameNode {
                        node_id: house_id,
                        name: "HouseEdited".into(),
                    },
                )
                .unwrap();
        }

        // Save & Close -> merges atomically into Main Studio with only 'house' marked dirty!
        let undo_before = studio.tabs.by_id(main_tab_id).unwrap().history.undo_len();
        studio.commit_active_virtual_studio(None).unwrap();
        assert_eq!(studio.tabs.active_id(), main_tab_id);
        assert!(!studio.tabs.active().is_virtual_studio());
        assert_eq!(
            studio.tabs.active().scene.nodes[&house_id].name,
            "HouseEdited"
        );
        assert!(studio.tabs.active().scene.render_refs[&gp_house].dirty);
        assert!(!studio.tabs.active().scene.render_refs[&gp_tree].dirty);
        assert_eq!(studio.tabs.active().history.undo_len(), undo_before + 1);

        // Entering View Renderer with SpawnCharacterHelper spawns capsule and enforces read-only lock.
        studio.set_view_renderer_mode(true, Some(ViewRendererHelper::SpawnCharacterHelper), None);
        assert!(studio.tabs.active().scene.is_view_renderer_locked());
        assert!(studio.walkthrough_character.is_some());
        assert!(studio.open_virtual_studio_for_node(house_id, None).is_err());

        // Exiting View Renderer clears capsule and unlocks authoring.
        studio.set_view_renderer_mode(false, None, None);
        assert!(!studio.tabs.active().scene.is_view_renderer_locked());
        assert!(studio.walkthrough_character.is_none());
    }

    #[test]
    fn so3_resolve_studio_import_placement_and_drag_drop_work() {
        let mut studio = StudioState::default();
        studio.tabs.active_mut().bundle_kind = tessel_io::BundleKind::Studio;

        // 1. Drag-and-drop legacy .tessel files into open Converter dialog.
        let tmp_dir = std::env::temp_dir().join(format!("tessel_so3_drop_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let legacy_a = tmp_dir.join("legacy_a.tessel");
        let legacy_b = tmp_dir.join("legacy_b.tessel");
        std::fs::write(&legacy_a, b"dummy").unwrap();
        std::fs::write(&legacy_b, b"dummy").unwrap();

        studio.converter_dialog.open_batch_dialog();
        let ctx = egui::Context::default();
        let mut raw_conv = egui::RawInput::default();
        raw_conv.dropped_files.push(egui::DroppedFile {
            path: Some(legacy_a.clone()),
            ..Default::default()
        });
        raw_conv.dropped_files.push(egui::DroppedFile {
            path: Some(legacy_b.clone()),
            ..Default::default()
        });
        let _ = ctx.run(raw_conv, |c| {
            assert!(handle_dropped_files(c, &mut studio));
        });
        assert_eq!(studio.converter_dialog.source_paths.len(), 2);
        studio.converter_dialog.open = false;

        // 2. Drag-and-drop .obj directly into TesselStudio viewport enforces MainGroup -> ChildGroup -> Object.
        let obj_path = tmp_dir.join("crate_prop.obj");
        std::fs::write(&obj_path, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();

        let mut raw_studio = egui::RawInput::default();
        raw_studio.dropped_files.push(egui::DroppedFile {
            path: Some(obj_path),
            ..Default::default()
        });
        let _ = ctx.run(raw_studio, |c| {
            assert!(handle_dropped_files(c, &mut studio));
        });
        assert!(studio.last_error.is_none());
        let main_gp = tessel_core::GroupPath::new("group-scenes/crate_prop").unwrap();
        let child_gp = tessel_core::GroupPath::new("group-scenes/crate_prop/crate_prop").unwrap();
        assert!(studio
            .tabs
            .active()
            .scene
            .render_refs
            .contains_key(&main_gp));
        assert!(studio
            .tabs
            .active()
            .scene
            .render_refs
            .contains_key(&child_gp));

        // 3. Checked Main Group resolves ChildOf(main_gp) when selected_node is None.
        let main_id = studio.tabs.active().scene.render_refs[&main_gp]
            .root_node_id
            .unwrap();
        studio.tabs.active_mut().scene.selected_node = None;
        studio.outliner_rename.checked_groups.insert(main_id);
        let placement = resolve_studio_import_placement(
            &studio.tabs.active().scene,
            &studio.outliner_rename.checked_groups,
        );
        assert_eq!(
            placement,
            tessel_io::ContextualGroupPlacement::ChildOf(main_gp)
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn m5_walkthrough_gait_froude_distance_driven_phase_transitions() {
        let dt = 0.1;
        let h = 1.75;
        let walk_speed = 3.6;
        let g = 9.81;

        // Walk speed (~1.4 m/s -> Fr < 0.5 -> Walk)
        let (p_walk, b_walk, m_walk) =
            advance_walkthrough_gait_state(0.0, 0.0, 0.14, dt, true, h, walk_speed, g);
        assert_eq!(m_walk, tessel_core::math::GaitMode::Walk);
        assert!(p_walk > 0.0 && p_walk < std::f32::consts::TAU);
        assert!(b_walk > 0.0);

        // Jog speed (~3.2 m/s -> 0.5 <= Fr < 2.0 -> JogTrot)
        let (p_jog, _, m_jog) =
            advance_walkthrough_gait_state(0.0, 0.0, 0.32, dt, true, h, walk_speed, g);
        assert_eq!(m_jog, tessel_core::math::GaitMode::JogTrot);
        assert!(p_jog > 0.0);

        // Sprint speed (~6.5 m/s -> Fr >= 2.0 -> SprintGallop)
        let (p_sprint, b_sprint, m_sprint) =
            advance_walkthrough_gait_state(0.0, 0.5, 0.65, dt, true, h, walk_speed, g);
        assert_eq!(m_sprint, tessel_core::math::GaitMode::SprintGallop);
        assert!(p_sprint > 0.0);
        assert!(b_sprint > 0.5);

        // Airborne stops phase advance and decays blend
        let (p_air, b_air, m_air) =
            advance_walkthrough_gait_state(1.2, 0.8, 0.4, dt, false, h, walk_speed, g);
        assert_eq!(m_air, tessel_core::math::GaitMode::Idle);
        assert!((p_air - 1.2).abs() < 1e-6);
        assert!(b_air < 0.8);

        // IM-30: Grounded micro-drift (moved_dist > 1e-4 but speed < 0.05 -> Idle) must NOT lock
        // target_blend to 0.30 or advance gait phase.
        let (p_idle, b_idle, m_idle) =
            advance_walkthrough_gait_state(0.5, 0.0, 0.001, dt, true, h, walk_speed, g);
        assert_eq!(m_idle, tessel_core::math::GaitMode::Idle);
        assert!((p_idle - 0.5).abs() < 1e-6);
        assert_eq!(b_idle, 0.0);
    }

    #[test]
    fn arp3_first_person_pointer_lock_guards_mode_helper_focus_and_modals() {
        use ui::view_renderer_bar::WalkthroughCameraView;

        assert!(should_engage_first_person_pointer_lock(
            true,
            ViewRendererHelper::SpawnCharacterHelper,
            WalkthroughCameraView::FirstPersonEye,
            true,
            true,
            false,
        ));
        // Any missing precondition fails closed (unlocks cursor).
        assert!(!should_engage_first_person_pointer_lock(
            false,
            ViewRendererHelper::SpawnCharacterHelper,
            WalkthroughCameraView::FirstPersonEye,
            true,
            true,
            false,
        ));
        assert!(!should_engage_first_person_pointer_lock(
            true,
            ViewRendererHelper::CameraWalkNoclip,
            WalkthroughCameraView::FirstPersonEye,
            true,
            true,
            false,
        ));
        assert!(!should_engage_first_person_pointer_lock(
            true,
            ViewRendererHelper::SpawnCharacterHelper,
            WalkthroughCameraView::ThirdPerson,
            true,
            true,
            false,
        ));
        assert!(!should_engage_first_person_pointer_lock(
            true,
            ViewRendererHelper::SpawnCharacterHelper,
            WalkthroughCameraView::FirstPersonEye,
            false,
            true,
            false,
        ));
        assert!(!should_engage_first_person_pointer_lock(
            true,
            ViewRendererHelper::SpawnCharacterHelper,
            WalkthroughCameraView::FirstPersonEye,
            true,
            false,
            false,
        ));
        assert!(!should_engage_first_person_pointer_lock(
            true,
            ViewRendererHelper::SpawnCharacterHelper,
            WalkthroughCameraView::FirstPersonEye,
            true,
            true,
            true,
        ));

        // While pointer lock is active, OS cursor/mouse events must not leak into egui widgets.
        let focus_ev = WindowEvent::Focused(false);
        assert!(should_forward_window_event_to_egui(true, &focus_ev));
        let wheel_ev = WindowEvent::MouseWheel {
            device_id: winit::event::DeviceId::dummy(),
            delta: winit::event::MouseScrollDelta::LineDelta(0.0, 1.0),
            phase: winit::event::TouchPhase::Moved,
        };
        assert!(!should_forward_window_event_to_egui(true, &wheel_ev));
        assert!(should_forward_window_event_to_egui(false, &wheel_ev));
    }

    #[test]
    fn pv4_pixel_standalone_toggles_2d_preview_not_3d_view_renderer() {
        let mut studio = StudioState::default();
        let (pixel_scene, pixel_history) =
            crate::tabs::create_project_scene(crate::tabs::NewProjectKind::Pixel).unwrap();
        studio.replace_scene(pixel_scene, pixel_history, false);
        assert!(!studio.tabs.active().is_studio_workspace());
        assert_eq!(
            studio.tabs.active().scene.active_mode,
            tessel_core::AppMode::Pixel
        );

        // Toggling preview in standalone Pixel opens 2D Pixel Preview and keeps 3D ViewRenderer off.
        studio.toggle_preview_or_view_renderer(None);
        assert!(studio.pixel_preview.open);
        assert!(!studio.tabs.active().scene.view_renderer.active);
        assert!(studio.walkthrough_character.is_none());

        // Toggling again closes 2D Pixel Preview.
        studio.toggle_preview_or_view_renderer(None);
        assert!(!studio.pixel_preview.open);
        assert!(!studio.tabs.active().scene.view_renderer.active);

        // In unified TesselStudio workspace, the same toggle enters 3D ViewRenderer (not 2D Preview).
        let (studio_scene, studio_history) =
            crate::tabs::create_project_scene(crate::tabs::NewProjectKind::TesselStudio).unwrap();
        studio.replace_scene(studio_scene, studio_history, true);
        studio.toggle_preview_or_view_renderer(None);
        assert!(!studio.pixel_preview.open);
        assert!(studio.tabs.active().scene.view_renderer.active);
        assert_eq!(
            studio.active_view_renderer_workspace_kind(),
            ui::view_renderer_bar::ViewRendererWorkspaceKind::Studio
        );
        assert_eq!(
            studio.walkthrough_helper_visual,
            WalkthroughHelperVisual::HumanClay
        );
    }

    #[test]
    fn pv4_voxel_standalone_view_renderer_auto_selects_voxel_character() {
        let mut studio = StudioState::default();
        let (voxel_scene, voxel_history) =
            crate::tabs::create_project_scene(crate::tabs::NewProjectKind::Voxel).unwrap();
        studio.replace_scene(voxel_scene, voxel_history, false);
        assert!(!studio.tabs.active().is_studio_workspace());
        assert_eq!(
            studio.tabs.active().scene.active_mode,
            tessel_core::AppMode::Voxel
        );

        // Pre-seed HumanClay to confirm entering Voxel View Renderer switches to VoxelCharacter.
        studio.walkthrough_helper_visual = WalkthroughHelperVisual::HumanClay;
        studio.toggle_preview_or_view_renderer(None);
        assert!(!studio.pixel_preview.open);
        assert!(studio.tabs.active().scene.view_renderer.active);
        assert_eq!(
            studio.active_view_renderer_workspace_kind(),
            ui::view_renderer_bar::ViewRendererWorkspaceKind::VoxelStandalone
        );
        assert_eq!(
            studio.walkthrough_helper_visual,
            WalkthroughHelperVisual::VoxelCharacter
        );

        // Even if HumanClay is forced while already active in VoxelStandalone, re-entering coerces to VoxelCharacter.
        studio.walkthrough_helper_visual = WalkthroughHelperVisual::HumanClay;
        studio.set_view_renderer_mode(true, Some(ViewRendererHelper::SpawnCharacterHelper), None);
        assert_eq!(
            studio.walkthrough_helper_visual,
            WalkthroughHelperVisual::VoxelCharacter
        );
        assert!(studio.walkthrough_character.is_some());
    }

    #[test]
    fn d23_01_stateless_tools_list_and_tools_resource_preserve_active_tab_tier_without_spawning_tab(
    ) {
        let mut studio = StudioState::default();
        let (lp_scene, lp_history) =
            crate::tabs::create_project_scene(crate::tabs::NewProjectKind::LowPoly).unwrap();
        studio.replace_scene(lp_scene, lp_history, false);
        assert_eq!(
            studio.tabs.active().scene.standalone_asset_type_file_lock(),
            Some(tessel_core::GroupTypeFile::LowPoly)
        );
        let tab_count_before = studio.tabs.len();

        let tab = studio
            .tabs
            .find_mcp_target_tab_mut(None)
            .expect("active default tab must match");
        let list_req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {}
        });
        let list_resp = tessel_ai::dispatch_mcp_message_with_options(
            &list_req,
            &mut tab.scene,
            &mut tab.history,
            &studio.export_dialog.output_dir,
            tessel_ai::McpDispatchOptions {
                preview_png: None,
                tool_modes: &studio.mcp_dialog.tool_modes,
                workspaces: &studio.settings.workspaces,
                header_workspace_id: None,
                is_background_tab: false,
                change_sessions: None,
                progress_tx: None,
            },
        )
        .unwrap();
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        let mesh_edit = tools
            .iter()
            .find(|t| t["name"] == "mesh_edit")
            .expect("mesh_edit tool present");
        let actions = mesh_edit["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert!(
            !actions.iter().any(|a| a == "sculpt_stroke"),
            "low-poly standalone tier lock must filter sculpt_stroke from tools/list"
        );

        let res_req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "resources/read",
            "params": { "uri": "tessel://tools/mesh_edit" }
        });
        let res_resp = tessel_ai::dispatch_mcp_message_with_options(
            &res_req,
            &mut tab.scene,
            &mut tab.history,
            &studio.export_dialog.output_dir,
            tessel_ai::McpDispatchOptions {
                preview_png: None,
                tool_modes: &studio.mcp_dialog.tool_modes,
                workspaces: &studio.settings.workspaces,
                header_workspace_id: None,
                is_background_tab: false,
                change_sessions: None,
                progress_tx: None,
            },
        )
        .unwrap();
        let text = res_resp["result"]["contents"][0]["text"].as_str().unwrap();
        assert!(!text.contains("sculpt_stroke"));
        assert_eq!(studio.tabs.len(), tab_count_before);
        // Unregistered workspace never matches or spawns a tab via find_mcp_target_tab_mut.
        assert!(studio
            .tabs
            .find_mcp_target_tab_mut(Some("ws_unknown"))
            .is_none());
        assert_eq!(studio.tabs.len(), tab_count_before);
    }

    #[test]
    fn camera_snap_syncs_both_directions_and_rejects_invalid_from() {
        let scene = SceneState::new();
        let mut viewport_cam = OrbitCamera::default();
        let mut scene_cam = OrbitCamera::default_showcase();
        scene_cam.target = glam::Vec3::new(1.5, 2.0, -3.5);
        scene_cam.yaw = 0.75;
        scene_cam.pitch = 2.4; // intentionally exceeds clamp limit
        scene_cam.set_distance(7.25);
        scene_cam.set_fov_degrees(38.0);
        scene_cam.set_orthographic(true);

        // 1. Default (missing `from`) snaps viewport_cam <- scene_cam and clamps pitch.
        let res_default = handle_camera_tool_call(
            "camera_snap",
            &serde_json::json!({}),
            &scene,
            &mut viewport_cam,
            &mut scene_cam,
        )
        .unwrap();
        assert_eq!(res_default["ok"], true);
        assert_eq!(res_default["from"], "scene");
        assert_eq!(res_default["target_camera"], "viewport");
        assert!(res_default.get("camera").is_some());
        assert!(res_default.get("viewport").is_some());
        assert!(res_default.get("scene").is_some());
        assert!(res_default.get("framing").is_some());
        assert!((viewport_cam.target - scene_cam.target).length() < 1e-5);
        assert!((viewport_cam.yaw - scene_cam.yaw).abs() < 1e-5);
        assert!((viewport_cam.pitch - 1.52).abs() < 1e-5);
        assert!((viewport_cam.distance - 7.25).abs() < 1e-5);
        assert!((viewport_cam.fov_y_radians - scene_cam.fov_y_radians).abs() < 1e-5);
        assert!(viewport_cam.orthographic);

        // 2. Explicit `from: "viewport"` snaps scene_cam <- viewport_cam.
        viewport_cam.target = glam::Vec3::new(-2.0, 0.5, 4.0);
        viewport_cam.yaw = -1.1;
        viewport_cam.pitch = -0.45;
        viewport_cam.set_distance(4.5);
        viewport_cam.set_fov_degrees(52.0);
        viewport_cam.set_orthographic(false);

        let res_vp = handle_camera_tool_call(
            "camera_snap",
            &serde_json::json!({ "from": "viewport" }),
            &scene,
            &mut viewport_cam,
            &mut scene_cam,
        )
        .unwrap();
        assert_eq!(res_vp["ok"], true);
        assert_eq!(res_vp["from"], "viewport");
        assert_eq!(res_vp["target_camera"], "scene");
        assert!((scene_cam.target - viewport_cam.target).length() < 1e-5);
        assert!((scene_cam.yaw - viewport_cam.yaw).abs() < 1e-5);
        assert!((scene_cam.pitch - viewport_cam.pitch).abs() < 1e-5);
        assert!((scene_cam.distance - 4.5).abs() < 1e-5);
        assert!((scene_cam.fov_y_radians - viewport_cam.fov_y_radians).abs() < 1e-5);
        assert!(!scene_cam.orthographic);

        // 3. Explicit null `from` defaults to `"scene"`.
        let res_null = handle_camera_tool_call(
            "camera_snap",
            &serde_json::json!({ "from": null }),
            &scene,
            &mut viewport_cam,
            &mut scene_cam,
        )
        .unwrap();
        assert_eq!(res_null["from"], "scene");
        assert_eq!(res_null["target_camera"], "viewport");

        // 3b. Spaces and tabs are trimmed/accepted to match `normalize_strict_enum_str` (`DP-19`).
        for (raw, expected_from) in [
            ("\t scene \t", "scene"),
            ("viewport\t", "viewport"),
            ("  SCENE  ", "scene"),
        ] {
            let res_ws = handle_camera_tool_call(
                "camera_snap",
                &serde_json::json!({ "from": raw }),
                &scene,
                &mut viewport_cam,
                &mut scene_cam,
            )
            .unwrap();
            assert_eq!(res_ws["from"], expected_from);
        }

        // 4. Invalid `from` values are strictly rejected.
        for bad in [
            serde_json::json!({ "from": "other" }),
            serde_json::json!({ "from": "" }),
            serde_json::json!({ "from": 123 }),
            serde_json::json!({ "from": true }),
            serde_json::json!({ "from": "scene\n" }),
            serde_json::json!({ "from": "scene\r" }),
            serde_json::json!({ "from": "\u{00A0}scene" }),
            serde_json::json!({ "from": "viewport\u{200B}" }),
            serde_json::json!({ "from": "\u{FEFF}scene" }),
        ] {
            assert!(
                handle_camera_tool_call(
                    "camera_snap",
                    &bad,
                    &scene,
                    &mut viewport_cam,
                    &mut scene_cam
                )
                .is_err(),
                "expected camera_snap to reject {bad}"
            );
        }
    }
}
