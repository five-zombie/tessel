use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use thiserror::Error;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use tessel_ai::LiveMcpServerHandle;
use tessel_core::{Command, HistoryStack, PixelCoord, SceneState};
use tessel_render::{CameraPreset, OrbitCamera, PixelCamera2D, RenderError, ViewportRenderer};

use crate::input::{handle_global_shortcuts, GlobalShortcutContext};
use crate::mcp_debounce::McpRedrawDebouncer;
use crate::project_files::ProjectFileManager;
use crate::settings::{
    load_api_key_from_keyring, load_or_create_mcp_token, rotate_mcp_token, AppPaths, AppSettings,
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
    scene: SceneState,
    history: HistoryStack,
    camera_3d: OrbitCamera,
    camera_3d_target: Option<OrbitCamera>,
    showcase_camera: OrbitCamera,
    showcase_camera_target: Option<OrbitCamera>,
    display_light_azimuth: f32,
    display_light_elevation: f32,
    camera_2d: PixelCamera2D,
    last_fitted_pixel_canvas: Option<(tessel_core::NodeId, u32, u32)>,
    pixel_drag_start: Option<PixelCoord>,
    gizmo_drag: Option<ui::viewport::GizmoDragState>,
    gizmo_mode: tessel_render::TransformGizmoMode,
    rotate_axis_mode: ui::viewport::RotateAxisMode,
    show_transform_gizmo: bool,
    outliner_rename: ui::inspector::OutlinerRenameState,
    scene_gadget_drag: Option<ui::viewport::SceneGadgetDrag>,
    gadget_visibility: ui::viewport::ViewportGadgetVisibility,
    interaction_tool: ui::viewport::ViewportInteractionTool,
    free_view: bool,
    pan_view: bool,
    walk_view: bool,
    render_preview: bool,
    export_dialog: ui::export_dialog::ExportDialogState,
    settings_dialog: ui::settings_dialog::SettingsDialogState,
    mcp_dialog: ui::mcp_dialog::McpDialogState,
    ai_state: ui::inspector::DirectAiUiState,
    command_palette: ui::command_palette::CommandPaletteState,
    quick_start: ui::quick_start::QuickStartState,
    about_open: bool,
    shortcuts_open: bool,
    confirm_new_project: bool,
    new_project_kind: NewProjectKind,
    character_origin: NewProjectKind,
    pending_new_project: Option<NewProjectKind>,
    pending_mode_switch: Option<PendingModeSwitch>,
    pending_quick_start_confirm: Option<ui::quick_start::QuickStartAction>,
    scene_generation: u64,
    confirm_exit: bool,
    quit_confirmed: bool,
    last_error: Option<String>,
    project_files: ProjectFileManager,
    paths: AppPaths,
    settings: AppSettings,
    mcp_token: String,
    live_mcp: Option<LiveMcpServerHandle>,
    mcp_debouncer: McpRedrawDebouncer,
    mcp_chunk_store: tessel_ai::ScreenshotChunkStore,
    jobs: BackgroundJobs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum NewProjectKind {
    Pixel,
    #[default]
    Voxel,
    LowPoly,
}

impl NewProjectKind {
    const ALL: [Self; 3] = [Self::Pixel, Self::Voxel, Self::LowPoly];

    fn from_app_mode(mode: tessel_core::AppMode) -> Option<Self> {
        match mode {
            tessel_core::AppMode::Pixel => Some(Self::Pixel),
            tessel_core::AppMode::Voxel => Some(Self::Voxel),
            tessel_core::AppMode::LowPoly => Some(Self::LowPoly),
            tessel_core::AppMode::Character => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Pixel => "Pixel",
            Self::Voxel => "Voxel",
            Self::LowPoly => "Low-Poly",
        }
    }
}

fn create_project_scene(kind: NewProjectKind) -> Result<(SceneState, HistoryStack), String> {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let cmd = match kind {
        NewProjectKind::Pixel => Command::Transaction(vec![
            Command::CreatePixelCanvas {
                name: "Sprite 32x32".into(),
                width: 32,
                height: 32,
            },
            Command::SetMode(tessel_core::AppMode::Pixel),
        ]),
        NewProjectKind::Voxel => Command::Transaction(vec![
            Command::CreateVoxelVolume {
                name: "Voxel Volume".into(),
            },
            Command::SetMode(tessel_core::AppMode::Voxel),
        ]),
        NewProjectKind::LowPoly => Command::SetMode(tessel_core::AppMode::LowPoly),
    };
    history
        .execute(&mut scene, cmd)
        .map_err(|e| format!("Failed to initialize {} project: {e}", kind.label()))?;
    Ok((scene, HistoryStack::new()))
}

fn create_character_project_scene() -> Result<(SceneState, HistoryStack), String> {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::Transaction(vec![
                Command::ApplyBipedRig,
                Command::SetMode(tessel_core::AppMode::Character),
            ]),
        )
        .map_err(|e| format!("Failed to initialize Character project: {e}"))?;
    Ok((scene, HistoryStack::new()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingModeSwitch {
    target_kind: NewProjectKind,
}

fn is_canvas_mode(mode: tessel_core::AppMode) -> bool {
    NewProjectKind::from_app_mode(mode).is_some()
}

fn infer_canvas_origin(scene: &SceneState) -> NewProjectKind {
    if let Some(kind) = NewProjectKind::from_app_mode(scene.active_mode) {
        return kind;
    }
    if !scene.lowpoly_meshes.is_empty() {
        NewProjectKind::LowPoly
    } else if scene.active_voxel_node().is_some() {
        NewProjectKind::Voxel
    } else if scene.active_pixel_node().is_some() {
        NewProjectKind::Pixel
    } else {
        NewProjectKind::LowPoly
    }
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
    if let Some(current_kind) = NewProjectKind::from_app_mode(scene.active_mode) {
        *character_origin = current_kind;
    }
    if let Some(target_kind) = NewProjectKind::from_app_mode(target_mode) {
        let must_start_new_project =
            is_canvas_mode(scene.active_mode) || target_kind != *character_origin;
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
        path: std::path::PathBuf,
        revision: u64,
        generation: u64,
        save_and_quit: bool,
        result: Result<(), String>,
    },
    Cancelled {
        save_and_quit: bool,
    },
}

type ImportMeshJobResult = Option<(
    std::path::PathBuf,
    Result<(String, tessel_core::LowPolyMesh), String>,
)>;
type ImportVoxJobResult = Option<(
    std::path::PathBuf,
    Result<(String, tessel_core::VoxelVolume, tessel_core::Palette), String>,
)>;
type OpenProjectJobResult = Option<(std::path::PathBuf, Result<SceneState, String>)>;
type ImportRigJobResult = Option<(
    std::path::PathBuf,
    Result<tessel_core::CharacterRig, String>,
)>;
type ExportRigJobResult = Option<(std::path::PathBuf, Result<(), String>)>;

#[derive(Default)]
struct BackgroundJobs {
    import_mesh: ui::AsyncJobSlot<ImportMeshJobResult>,
    import_vox: ui::AsyncJobSlot<ImportVoxJobResult>,
    open_project: ui::AsyncJobSlot<OpenProjectJobResult>,
    save_project: ui::AsyncJobSlot<Option<SaveJobOutcome>>,
    turntable_gif: ui::AsyncJobSlot<Result<String, String>>,
    sprite_sheet: ui::AsyncJobSlot<Result<String, String>>,
    import_rig: ui::AsyncJobSlot<ImportRigJobResult>,
    export_rig: ui::AsyncJobSlot<ExportRigJobResult>,
}

impl BackgroundJobs {
    fn any_busy(&self) -> bool {
        self.import_mesh.is_busy()
            || self.import_vox.is_busy()
            || self.open_project.is_busy()
            || self.save_project.is_busy()
            || self.turntable_gif.is_busy()
            || self.sprite_sheet.is_busy()
            || self.import_rig.is_busy()
            || self.export_rig.is_busy()
    }
}

fn write_bytes_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| "Invalid output path (missing filename)".to_string())?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!("{name}.{}.{seq}.tmp", std::process::id());
    let tmp_path = path.with_file_name(tmp_name);
    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    write_res.map_err(|e| e.to_string())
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

fn handle_camera_tool_call_with_aspect(
    tool_name: &str,
    args: &serde_json::Value,
    scene: &SceneState,
    viewport_cam: &mut OrbitCamera,
    scene_cam: &mut OrbitCamera,
    viewport_aspect: f32,
) -> Result<serde_json::Value, tessel_ai::AiError> {
    use tessel_ai::AiError;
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
    #[allow(clippy::too_many_arguments)]
    fn poll_live_mcp(
        &mut self,
        now: Instant,
        viewport_size: (u32, u32),
        mut capture_preview: impl FnMut(
            &mut SceneState,
            OrbitCamera,
            PixelCamera2D,
            bool,
            f32,
            f32,
            bool,
        ) -> Option<Vec<u8>>,
        mut capture_live_rgba: impl FnMut(
            &mut SceneState,
            OrbitCamera,
            PixelCamera2D,
            bool,
            f32,
            f32,
            bool,
        ) -> Option<(u32, u32, Vec<u8>)>,
        mut render_offscreen: impl FnMut(
            &str,
            &SceneState,
            &std::path::Path,
            &serde_json::Value,
            &mut tessel_ai::ScreenshotChunkStore,
            Option<&std::sync::mpsc::SyncSender<tessel_ai::McpProgressUpdate>>,
            Option<OrbitCamera>,
            &dyn Fn() -> bool,
        ) -> Result<serde_json::Value, tessel_ai::AiError>,
    ) -> McpPollOutcome {
        let mut outcome = McpPollOutcome::default();
        if self.live_mcp.is_none() {
            return outcome;
        }
        let (vp_w, vp_h) = viewport_size;
        let viewport_aspect = vp_w.max(1) as f32 / vp_h.max(1) as f32;
        let mut cached_preview: Option<Option<Vec<u8>>> = None;
        loop {
            let req = match self.live_mcp.as_ref().and_then(|h| h.rx.try_recv().ok()) {
                Some(r) => r,
                None => break,
            };
            if req.is_cancelled() {
                continue;
            }
            let wants_preview = req
                .payload
                .get("params")
                .and_then(|p| p.get("uri"))
                .and_then(|u| u.as_str())
                == Some("tessel://viewport/preview");
            let preview_bytes = if wants_preview {
                let flushed = self.mcp_debouncer.flush();
                if flushed {
                    outcome.request_redraw = true;
                }
                cached_preview
                    .get_or_insert_with(|| {
                        capture_preview(
                            &mut self.scene,
                            self.camera_3d,
                            self.camera_2d,
                            self.render_preview,
                            self.display_light_azimuth,
                            self.display_light_elevation,
                            flushed,
                        )
                    })
                    .as_deref()
            } else {
                None
            };
            let is_tools_call = req
                .payload
                .get("method")
                .and_then(serde_json::Value::as_str)
                == Some("tools/call");
            let call_name = if is_tools_call {
                req.payload
                    .get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
            } else {
                ""
            };
            let is_live_camera =
                call_name.starts_with("camera_") && call_name != "camera_list_bookmarks";
            let is_render_tool = matches!(
                call_name,
                "viewport_screenshot"
                    | "viewport_screenshot_grid"
                    | "viewport_render_bookmarks"
                    | "viewport_render_turntable_gif"
            );
            let is_live_intercept = is_live_camera
                || call_name == "viewport_set_preview"
                || call_name == "viewport_screenshot_read_chunk"
                || is_render_tool;
            let mode_denied_reply = if is_live_intercept {
                match tessel_ai::check_tool_mode_allowed(call_name, &self.mcp_dialog.tool_modes) {
                    Ok(()) => None,
                    Err(err) => {
                        let id = req
                            .payload
                            .get("id")
                            .cloned()
                            .unwrap_or(serde_json::Value::Null);
                        Some(Some(serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                                "isError": true
                            }
                        })))
                    }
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
                    let id = req
                        .payload
                        .get("id")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null);
                    Some(Some(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": "Invalid params: 'arguments' must be a JSON object" }
                    })))
                } else {
                    None
                }
            } else {
                None
            };
            let reply = if let Some(err_reply) = mode_denied_reply.or(invalid_args_reply) {
                err_reply
            } else if is_live_camera {
                let params = req
                    .payload
                    .get("params")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let id = req
                    .payload
                    .get("id")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let mut vp_goal = self.camera_3d_target.unwrap_or(self.camera_3d);
                let mut sc_goal = self.showcase_camera_target.unwrap_or(self.showcase_camera);
                let result = match handle_camera_tool_call_with_aspect(
                    call_name,
                    &args,
                    &self.scene,
                    &mut vp_goal,
                    &mut sc_goal,
                    viewport_aspect,
                ) {
                    Ok(val) => {
                        if call_name != "camera_get" {
                            if select_camera_target(&args).unwrap_or(false) {
                                self.showcase_camera_target = Some(sc_goal);
                            } else {
                                self.camera_3d_target = Some(vp_goal);
                            }
                            outcome.request_redraw = true;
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
                    "id": id,
                    "result": result,
                }))
            } else if call_name == "viewport_set_preview" {
                let id = req
                    .payload
                    .get("id")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let preview = req
                    .payload
                    .get("params")
                    .and_then(|p| p.get("arguments"))
                    .and_then(|a| a.get("preview"))
                    .and_then(serde_json::Value::as_bool);
                let result = match preview {
                    Some(p) => {
                        self.render_preview = p;
                        self.scene.dirty_viewport = true;
                        cached_preview = None;
                        outcome.request_redraw = true;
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
                    "id": id,
                    "result": result,
                }))
            } else if call_name == "viewport_screenshot_read_chunk" {
                let id = req
                    .payload
                    .get("id")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let args = req
                    .payload
                    .get("params")
                    .and_then(|p| p.get("arguments"))
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                let result = match self.mcp_chunk_store.execute_read_chunk(&args) {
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
                    "id": id,
                    "result": result,
                }))
            } else if is_render_tool {
                let flushed = self.mcp_debouncer.flush();
                if flushed {
                    outcome.request_redraw = true;
                }
                let id = req
                    .payload
                    .get("id")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let mut args = req
                    .payload
                    .get("params")
                    .and_then(|p| p.get("arguments"))
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                if call_name == "viewport_screenshot" {
                    apply_live_screenshot_preview_default(&mut args, self.render_preview);
                }
                let is_cancelled = || req.is_cancelled();
                let render_res = if call_name == "viewport_screenshot" {
                    match tessel_ai::headless::parse_screenshot_args(&args) {
                        Ok(parsed) => {
                            let live_fb_eligible = parsed
                                .prefers_live_framebuffer_for_scene(&self.scene)
                                && parsed.preview == self.render_preview
                                && self.camera_3d_target.is_none()
                                && vp_w >= 16
                                && vp_h >= 16
                                && (self.scene.active_mode != tessel_core::AppMode::Pixel
                                    || self.scene.active_pixel_node().is_some_and(|pid| {
                                        self.scene.pixel_canvases.get(&pid).is_some_and(|c| {
                                            self.last_fitted_pixel_canvas
                                                == Some((pid, c.width, c.height))
                                        })
                                    }));
                            if live_fb_eligible {
                                let force_render = flushed || self.scene.dirty_viewport;
                                if let Some((lw, lh, rgba)) = capture_live_rgba(
                                    &mut self.scene,
                                    self.camera_3d,
                                    self.camera_2d,
                                    self.render_preview,
                                    self.display_light_azimuth,
                                    self.display_light_elevation,
                                    force_render,
                                ) {
                                    tessel_ai::headless::encode_live_framebuffer_mcp_content(
                                        lw,
                                        lh,
                                        &rgba,
                                        &parsed,
                                        Some(&mut self.mcp_chunk_store),
                                    )
                                } else {
                                    let base_cam =
                                        Some(self.camera_3d_target.unwrap_or(self.camera_3d));
                                    render_offscreen(
                                        call_name,
                                        &self.scene,
                                        &self.export_dialog.output_dir,
                                        &args,
                                        &mut self.mcp_chunk_store,
                                        req.progress_tx.as_ref(),
                                        base_cam,
                                        &is_cancelled,
                                    )
                                }
                            } else {
                                let base_cam = if !parsed.has_camera_override {
                                    Some(self.camera_3d_target.unwrap_or(self.camera_3d))
                                } else {
                                    None
                                };
                                render_offscreen(
                                    call_name,
                                    &self.scene,
                                    &self.export_dialog.output_dir,
                                    &args,
                                    &mut self.mcp_chunk_store,
                                    req.progress_tx.as_ref(),
                                    base_cam,
                                    &is_cancelled,
                                )
                            }
                        }
                        Err(err) => Err(err),
                    }
                } else {
                    render_offscreen(
                        call_name,
                        &self.scene,
                        &self.export_dialog.output_dir,
                        &args,
                        &mut self.mcp_chunk_store,
                        req.progress_tx.as_ref(),
                        None,
                        &is_cancelled,
                    )
                };
                let result = match render_res {
                    Ok(val) => {
                        let content = if matches!(
                            call_name,
                            "viewport_screenshot"
                                | "viewport_screenshot_grid"
                                | "viewport_render_bookmarks"
                        ) {
                            val
                        } else {
                            serde_json::json!([{ "type": "text", "text": val.to_string() }])
                        };
                        serde_json::json!({
                            "content": content,
                            "isError": false
                        })
                    }
                    Err(err) => serde_json::json!({
                        "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                        "isError": true
                    }),
                };
                let _ = req.reply_tx.send(Some(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": result,
                })));
                // Yield back to the GUI event loop after 1 heavy render so frames/input stay responsive.
                outcome.request_redraw = true;
                break;
            } else {
                let prev_uid = self.scene.scene_uid();
                let prev_rev = self.scene.revision;
                let prev_dirty = self.scene.dirty_viewport;
                let resp = tessel_ai::dispatch_mcp_message_with_options(
                    &req.payload,
                    &mut self.scene,
                    &mut self.history,
                    &self.export_dialog.output_dir,
                    tessel_ai::McpDispatchOptions {
                        preview_png: preview_bytes,
                        tool_modes: &self.mcp_dialog.tool_modes,
                    },
                );
                if self.scene.scene_uid() != prev_uid {
                    self.sync_after_external_scene_replace();
                }
                let mutated = self.scene.revision != prev_rev
                    || self.scene.scene_uid() != prev_uid
                    || (!prev_dirty && self.scene.dirty_viewport);
                if mutated {
                    cached_preview = None;
                    if self.mcp_debouncer.record_mutation(now) {
                        outcome.request_redraw = true;
                    }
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

    /// Single authoritative scene replacement boundary: increments `scene_generation` to invalidate
    /// in-flight async save jobs, resets transient viewport/UI state, syncs `new_project_kind`,
    /// and optionally clears any stale autosave recovery snapshot.
    fn replace_scene(&mut self, scene: SceneState, history: HistoryStack, clear_recovery: bool) {
        self.scene = scene;
        self.history = history;
        self.scene_generation = self.scene_generation.wrapping_add(1);
        self.reset_transient_view_state();
        let origin = infer_canvas_origin(&self.scene);
        self.character_origin = origin;
        if let Some(kind) = NewProjectKind::from_app_mode(self.scene.active_mode) {
            self.new_project_kind = kind;
        }
        if clear_recovery {
            self.project_files.clear_recovery_snapshot();
            self.quick_start.has_recovery = self.project_files.has_recovery_snapshot();
        }
    }

    /// Reconciles `StudioState` after an external boundary (Live HTTP MCP or Direct AI
    /// `project_new` / `project_open`) replaced `self.scene` in place.
    fn sync_after_external_scene_replace(&mut self) {
        self.project_files.current_path = None;
        self.project_files
            .mark_baseline_revision(self.scene.revision);
        self.scene_generation = self.scene_generation.wrapping_add(1);
        self.reset_transient_view_state();
        self.character_origin = infer_canvas_origin(&self.scene);
        if let Some(kind) = NewProjectKind::from_app_mode(self.scene.active_mode) {
            self.new_project_kind = kind;
        }
        self.project_files.clear_recovery_snapshot();
        self.quick_start.has_recovery = self.project_files.has_recovery_snapshot();
    }

    /// Resets transient viewport/camera/drag/dialog states whenever a different scene is loaded.
    fn reset_transient_view_state(&mut self) {
        self.camera_3d.reset();
        self.camera_3d_target = None;
        self.showcase_camera = OrbitCamera::default_showcase();
        self.showcase_camera_target = None;
        self.display_light_azimuth = self.scene.light_azimuth;
        self.display_light_elevation = self.scene.light_elevation;
        self.camera_2d.reset();
        self.last_fitted_pixel_canvas = None;
        self.pixel_drag_start = None;
        self.gizmo_drag = None;
        self.gizmo_mode = tessel_render::TransformGizmoMode::Move;
        self.rotate_axis_mode = ui::viewport::RotateAxisMode::Free;
        self.show_transform_gizmo = true;
        self.outliner_rename.clear();
        self.scene_gadget_drag = None;
        self.interaction_tool = ui::viewport::ViewportInteractionTool::Select;
        self.free_view = true;
        self.pan_view = false;
        self.walk_view = false;
        self.render_preview = false;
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
        self.mcp_chunk_store.clear();
        self.scene.dirty_viewport = true;
    }

    fn any_blocking_modal_open(&self) -> bool {
        self.confirm_new_project
            || self.confirm_exit
            || self.pending_mode_switch.is_some()
            || self.pending_quick_start_confirm.is_some()
            || self.quick_start.open
            || self.shortcuts_open
            || self.about_open
            || self.command_palette.open
            || self.export_dialog.open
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
        let mut project_files = ProjectFileManager::with_recovery_path(paths.recovery_file.clone());
        let has_recovery = project_files.has_recovery_snapshot();

        let mut scene = SceneState::new();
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
        project_files.mark_baseline_revision(scene.revision);
        project_files.set_autosave_paused(has_recovery);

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

        let display_light_azimuth = scene.light_azimuth;
        let display_light_elevation = scene.light_elevation;

        Self {
            scene,
            history: HistoryStack::new(),
            camera_3d: OrbitCamera::new(),
            camera_3d_target: None,
            showcase_camera: OrbitCamera::default_showcase(),
            showcase_camera_target: None,
            display_light_azimuth,
            display_light_elevation,
            camera_2d: PixelCamera2D::new(),
            last_fitted_pixel_canvas: None,
            pixel_drag_start: None,
            gizmo_drag: None,
            gizmo_mode: tessel_render::TransformGizmoMode::Move,
            rotate_axis_mode: ui::viewport::RotateAxisMode::Free,
            show_transform_gizmo: true,
            outliner_rename: ui::inspector::OutlinerRenameState::default(),
            scene_gadget_drag: None,
            gadget_visibility: ui::viewport::ViewportGadgetVisibility::default(),
            interaction_tool: ui::viewport::ViewportInteractionTool::default(),
            free_view: true,
            pan_view: false,
            walk_view: false,
            render_preview: false,
            export_dialog,
            settings_dialog,
            mcp_dialog: ui::mcp_dialog::McpDialogState::default(),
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
            character_origin: NewProjectKind::default(),
            pending_new_project: None,
            pending_mode_switch: None,
            pending_quick_start_confirm: None,
            scene_generation: 0,
            confirm_exit: false,
            quit_confirmed: false,
            last_error: startup_error,
            project_files,
            paths,
            settings,
            mcp_token,
            live_mcp: None,
            mcp_debouncer: McpRedrawDebouncer::default(),
            mcp_chunk_store: tessel_ai::ScreenshotChunkStore::new(),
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
    offscreen_screenshot_renderer: Option<ViewportRenderer>,
    viewport_texture_id: egui::TextureId,
    last_window_title: String,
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
            offscreen_screenshot_renderer: None,
            viewport_texture_id,
            last_window_title: "Tessel".into(),
        })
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
        let device = &self.device;
        let queue = &self.queue;
        let main_vp = &mut self.viewport_renderer;
        let offscreen_vp = &mut self.offscreen_screenshot_renderer;
        let pixels_per_point = self.egui_ctx.pixels_per_point();
        let (vp_w, vp_h) = main_vp.size();
        let main_vp_cell = std::cell::RefCell::new(main_vp);
        let ensure_main_vp_rendered = |scene: &mut SceneState,
                                       camera_3d: OrbitCamera,
                                       camera_2d: PixelCamera2D,
                                       render_preview: bool,
                                       light_az: f32,
                                       light_el: f32,
                                       force_render: bool| {
            let mut vp = main_vp_cell.borrow_mut();
            if force_render || scene.dirty_viewport {
                vp.sync_scene_with_draft(device, queue, scene, None, None, scene.draft_mode);
                scene.dirty_viewport = false;
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("tessel-mcp-preview-flush"),
                });
                vp.render_with_options(
                    queue,
                    &mut encoder,
                    scene,
                    &camera_3d,
                    &camera_2d,
                    pixels_per_point,
                    tessel_render::ViewportRenderOptions {
                        render_preview,
                        draft_mode: scene.draft_mode,
                    },
                    light_az,
                    light_el,
                );
                queue.submit(std::iter::once(encoder.finish()));
            }
        };
        studio.poll_live_mcp(
            now,
            (vp_w, vp_h),
            |scene, camera_3d, camera_2d, render_preview, light_az, light_el, flushed| {
                ensure_main_vp_rendered(
                    scene,
                    camera_3d,
                    camera_2d,
                    render_preview,
                    light_az,
                    light_el,
                    flushed,
                );
                main_vp_cell
                    .borrow()
                    .capture_png_bytes(device, queue)
                    .map_err(|err| tracing::warn!("live MCP viewport PNG capture failed: {err}"))
                    .ok()
            },
            |scene, camera_3d, camera_2d, render_preview, light_az, light_el, force_render| {
                ensure_main_vp_rendered(
                    scene,
                    camera_3d,
                    camera_2d,
                    render_preview,
                    light_az,
                    light_el,
                    force_render,
                );
                main_vp_cell
                    .borrow()
                    .capture_rgba_bytes(device, queue)
                    .map_err(|err| tracing::warn!("live MCP viewport RGBA capture failed: {err}"))
                    .ok()
            },
            |tool, scene, export_dir, args, chunk_store, progress_tx, base_cam, is_cancelled| {
                let vp =
                    offscreen_vp.get_or_insert_with(|| ViewportRenderer::new(device, 640, 480));
                let emit_progress = |done: usize, total: usize, msg: &str| {
                    if let Some(ptx) = progress_tx {
                        let _ = ptx.try_send(tessel_ai::McpProgressUpdate {
                            progress: done as f64,
                            total: Some(total as f64),
                            message: Some(msg.to_string()),
                        });
                    }
                };
                match tool {
                    "viewport_screenshot" => {
                        tessel_ai::headless::render_screenshot_mcp_content_with_options(
                            vp,
                            device,
                            queue,
                            scene,
                            args,
                            Some(chunk_store),
                            base_cam,
                        )
                    }
                    "viewport_screenshot_grid" => {
                        tessel_ai::headless::render_screenshot_grid_mcp_content_cancellable(
                            vp,
                            device,
                            queue,
                            scene,
                            args,
                            Some(chunk_store),
                            emit_progress,
                            is_cancelled,
                        )
                    }
                    "viewport_render_bookmarks" => {
                        tessel_ai::headless::render_bookmarks_mcp_content_cancellable(
                            vp,
                            device,
                            queue,
                            scene,
                            export_dir,
                            args,
                            emit_progress,
                            is_cancelled,
                        )
                    }
                    _ => {
                        let parsed = tessel_ai::headless::parse_turntable_args(export_dir, args)?;
                        tessel_ai::headless::render_turntable_gif_with_progress_cancellable(
                            vp,
                            device,
                            queue,
                            scene,
                            &parsed,
                            emit_progress,
                            is_cancelled,
                        )
                    }
                }
            },
        )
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
        let mut quick_action = ui::quick_start::QuickStartAction::None;
        let mut top_actions = ui::top_bar::TopBarActions::default();
        let mut toggle_mcp_server = false;
        let mut rotate_mcp = false;
        let mut save_and_quit = false;
        let mut quick_action_confirmed = false;
        let mut export_action = ui::export_dialog::ExportAction::None;
        let mut rig_io = ui::RigIoRequests::default();

        let full_output = self.egui_ctx.run(raw_input, |ctx| {
            let scene_uid_key = egui::Id::new("tessel_last_scene_uid");
            let cur_uid = studio.scene.scene_uid();
            let prev_uid = ctx.data(|d| d.get_temp::<u64>(scene_uid_key));
            if prev_uid.is_some_and(|uid| uid != cur_uid) {
                ui::clear_rig_status(ctx);
                ui::clear_debounced_commands(ctx);
            }
            ctx.data_mut(|d| d.insert_temp(scene_uid_key, cur_uid));

            let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
            if let Some(goal) = studio.camera_3d_target {
                if smooth_step_camera(&mut studio.camera_3d, goal, dt) {
                    ctx.request_repaint();
                } else {
                    studio.camera_3d_target = None;
                }
            }
            if let Some(goal) = studio.showcase_camera_target {
                if smooth_step_camera(&mut studio.showcase_camera, goal, dt) {
                    ctx.request_repaint();
                } else {
                    studio.showcase_camera_target = None;
                }
            }
            if matches!(
                studio.scene_gadget_drag,
                Some(ui::viewport::SceneGadgetDrag::Sun { .. })
            ) {
                studio.display_light_azimuth = studio.scene.light_azimuth;
                studio.display_light_elevation = studio.scene.light_elevation;
            } else if smooth_step_light(
                &mut studio.display_light_azimuth,
                &mut studio.display_light_elevation,
                studio.scene.light_azimuth,
                studio.scene.light_elevation,
                dt,
            ) {
                ctx.request_repaint();
            }

            let mut requested_mode: Option<tessel_core::AppMode> = None;
            let modal_blocking_shortcuts = studio.any_blocking_modal_open();
            let other_modals_blocking_shortcuts_toggle = studio.confirm_new_project
                || studio.confirm_exit
                || studio.pending_mode_switch.is_some()
                || studio.pending_quick_start_confirm.is_some()
                || studio.quick_start.open
                || studio.about_open
                || studio.command_palette.open
                || studio.export_dialog.open
                || studio.settings_dialog.open
                || studio.mcp_dialog.open
                || studio.last_error.is_some();
            let other_modals_blocking_palette = studio.confirm_new_project
                || studio.confirm_exit
                || studio.pending_mode_switch.is_some()
                || studio.pending_quick_start_confirm.is_some()
                || studio.quick_start.open
                || studio.shortcuts_open
                || studio.about_open
                || studio.export_dialog.open
                || studio.settings_dialog.open
                || studio.mcp_dialog.open
                || studio.last_error.is_some();
            let vp_phys = self.viewport_renderer.size();
            let ppp_cur = ctx.pixels_per_point().max(0.5);
            let viewport_logical_size = [vp_phys.0 as f32 / ppp_cur, vp_phys.1 as f32 / ppp_cur];
            if studio.scene.active_mode == tessel_core::AppMode::Pixel {
                studio.walk_view = false;
            }
            if studio.walk_view
                && studio.scene.active_mode != tessel_core::AppMode::Pixel
                && !ctx.wants_keyboard_input()
                && !modal_blocking_shortcuts
                && studio.gizmo_drag.is_none()
                && studio.scene_gadget_drag.is_none()
            {
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    studio.walk_view = false;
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
                        studio.camera_3d_target = None;
                        studio.camera_3d.walk(forward * speed * dt, right * speed * dt);
                        ctx.request_repaint();
                    }
                }
            }
            if !modal_blocking_shortcuts
                && studio.gizmo_drag.is_none()
                && studio.scene_gadget_drag.is_none()
            {
                if let Some(err) = handle_global_shortcuts(
                    ctx,
                    GlobalShortcutContext {
                        scene: &mut studio.scene,
                        history: &mut studio.history,
                        camera_3d: &mut studio.camera_3d,
                        camera_3d_target: &mut studio.camera_3d_target,
                        camera_2d: &mut studio.camera_2d,
                        viewport_logical_size,
                        requested_mode: &mut requested_mode,
                    },
                ) {
                    tracing::error!("{err}");
                    studio.last_error = Some(err);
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
                    top_actions.open_project = true;
                }
                if ctx.input(|i| i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::I)) {
                    top_actions.import_mesh = true;
                }
                if ctx.input(|i| i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::N)) {
                    top_actions.new_project = true;
                }
            }
            let mcp_port = studio.live_mcp.as_ref().map(|h| h.port);
            let bar = ui::top_bar::show_top_bar(
                ctx,
                &mut studio.scene,
                &mut studio.history,
                self.software_fallback,
                &mut studio.export_dialog.open,
                mcp_port,
            );
            top_actions.open_mcp |= bar.open_mcp;
            top_actions.save_project |= bar.save_project;
            top_actions.save_as_project |= bar.save_as_project;
            top_actions.open_project |= bar.open_project;
            top_actions.new_project |= bar.new_project;
            top_actions.import_mesh |= bar.import_mesh;
            top_actions.import_vox |= bar.import_vox;
            top_actions.open_settings |= bar.open_settings;
            top_actions.open_welcome |= bar.open_welcome;
            top_actions.open_about |= bar.open_about;
            top_actions.open_shortcuts |= bar.open_shortcuts;
            if let Some(mode) = bar.request_mode_switch {
                requested_mode = Some(mode);
            }

            ui::status_bar::show_status_bar(
                ctx,
                &studio.scene,
                &studio.history,
                &studio.camera_3d,
                &studio.camera_2d,
                studio.free_view,
                studio.pan_view,
                studio.walk_view,
                studio.project_files.has_unsaved_changes(studio.scene.revision),
            );
            ui::timeline::show_timeline(ctx, &mut studio.scene, &mut studio.history);
            rig_io.merge(ui::toolbar::show_toolbar(
                ctx,
                &mut studio.scene,
                &mut studio.history,
                &mut studio.interaction_tool,
                &mut studio.free_view,
            ));
            let prev_uid_before_inspector = studio.scene.scene_uid();
            rig_io.merge(ui::inspector::show_inspector(
                ctx,
                &mut studio.scene,
                &mut studio.history,
                &mut studio.ai_state,
                &studio.export_dialog.output_dir,
                &studio.settings,
                ui::inspector::InspectorCameraRefs {
                    camera_3d: &mut studio.camera_3d,
                    camera_3d_target: &mut studio.camera_3d_target,
                    showcase_camera: &mut studio.showcase_camera,
                    showcase_camera_target: &mut studio.showcase_camera_target,
                },
                &mut studio.show_transform_gizmo,
                &mut studio.gizmo_mode,
                &mut studio.free_view,
                &mut studio.render_preview,
                &mut studio.interaction_tool,
                &mut studio.outliner_rename,
            ));
            if studio.scene.scene_uid() != prev_uid_before_inspector {
                studio.sync_after_external_scene_replace();
            }
            let (vp_size, hv, g_axis, p_ghost) = ui::viewport::show_viewport(
                ctx,
                self.viewport_texture_id,
                &mut studio.scene,
                &mut studio.history,
                &mut studio.camera_3d,
                &mut studio.camera_3d_target,
                &mut studio.showcase_camera,
                &mut studio.showcase_camera_target,
                (studio.display_light_azimuth, studio.display_light_elevation),
                &mut studio.camera_2d,
                &mut studio.pixel_drag_start,
                &mut studio.gizmo_drag,
                &mut studio.gizmo_mode,
                &mut studio.rotate_axis_mode,
                &mut studio.show_transform_gizmo,
                &mut studio.scene_gadget_drag,
                &mut studio.gadget_visibility,
                &mut studio.interaction_tool,
                &mut studio.free_view,
                &mut studio.pan_view,
                &mut studio.walk_view,
                &mut studio.render_preview,
            );
            desired_viewport = vp_size;
            hover_voxel = hv;
            active_gizmo_axis = g_axis;
            placement_ghost = p_ghost;
            export_action = ui::export_dialog::show_export_dialog(
                ctx,
                &studio.scene,
                &studio.camera_3d,
                &mut studio.export_dialog,
            );
            ui::settings_dialog::show_settings_dialog(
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
            ui::command_palette::show_command_palette(
                ctx,
                ui::command_palette::CommandPaletteContext {
                    state: &mut studio.command_palette,
                    scene: &mut studio.scene,
                    history: &mut studio.history,
                    camera_3d: &mut studio.camera_3d,
                    camera_3d_target: &mut studio.camera_3d_target,
                    camera_2d: &mut studio.camera_2d,
                    viewport_logical_size,
                    export_open: &mut studio.export_dialog.open,
                    import_mesh: &mut top_actions.import_mesh,
                    new_project: &mut top_actions.new_project,
                    requested_mode: &mut requested_mode,
                    free_view: &mut studio.free_view,
                    pan_view: &mut studio.pan_view,
                    walk_view: &mut studio.walk_view,
                },
            );
            if let Some(current_kind) = NewProjectKind::from_app_mode(studio.scene.active_mode) {
                studio.character_origin = current_kind;
            }
            if let Some(target_mode) = requested_mode {
                let has_unsaved = studio
                    .project_files
                    .has_unsaved_changes(studio.scene.revision);
                let has_saved_file = studio.project_files.current_path.is_some();
                if let Err(err) = request_mode_switch(
                    &mut studio.scene,
                    &mut studio.history,
                    &mut studio.character_origin,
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
                    let has_unsaved = studio
                        .project_files
                        .has_unsaved_changes(studio.scene.revision);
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
                    let has_unsaved = studio
                        .project_files
                        .has_unsaved_changes(studio.scene.revision);
                    egui::Window::new("New Project")
                        .open(&mut open)
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                        .fixed_size(egui::vec2(380.0, 165.0))
                        .show(ctx, |ui| {
                            ui.label(
                                egui::RichText::new("Select project type:")
                                    .strong()
                                    .size(12.0)
                                    .color(ui::theme::tokens::ON_SURFACE),
                            );
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                for kind in NewProjectKind::ALL {
                                    let selected = studio.new_project_kind == kind;
                                    if ui.selectable_label(selected, kind.label()).clicked() {
                                        studio.new_project_kind = kind;
                                    }
                                }
                            });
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
            if studio.confirm_exit {
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    studio.confirm_exit = false;
                } else {
                    let mut open = studio.confirm_exit;
                    egui::Window::new("Unsaved Changes")
                        .open(&mut open)
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                        .fixed_size(egui::vec2(380.0, 125.0))
                        .show(ctx, |ui| {
                            ui.label(
                                egui::RichText::new(
                                    "You have unsaved changes in this project. Would you like to save before closing Tessel?",
                                )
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
                                    save_and_quit = true;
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

        let mut ui_dirty_post_ui = false;
        let quick_action_needs_confirm = matches!(
            quick_action,
            ui::quick_start::QuickStartAction::OpenExample(_)
                | ui::quick_start::QuickStartAction::RecoverSession
                | ui::quick_start::QuickStartAction::OpenRecent(_)
        ) && studio
            .project_files
            .has_unsaved_changes(studio.scene.revision)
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
                            if let Some((target, yaw_deg, pitch_deg, distance)) =
                                example.camera_pose()
                            {
                                studio.camera_3d.target = glam::Vec3::from(target);
                                studio.camera_3d.yaw = yaw_deg.to_radians();
                                studio.camera_3d.pitch = pitch_deg.to_radians();
                                studio.camera_3d.set_distance(distance);
                            }
                            // Keep current_path = None so Ctrl+S always prompts Save As
                            // and never overwrites the original example file.
                            studio.project_files.current_path = None;
                            studio
                                .project_files
                                .mark_baseline_revision(studio.scene.revision);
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
                    match studio.project_files.load_recovery_snapshot() {
                        Ok(loaded) => {
                            studio.replace_scene(loaded, HistoryStack::new(), false);
                            studio.quick_start.has_recovery =
                                studio.project_files.has_recovery_snapshot();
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
                    match studio.project_files.load_from_path(path.clone()) {
                        Ok(loaded) => {
                            studio.replace_scene(loaded, HistoryStack::new(), false);
                            studio.settings.record_recent_project(path);
                            if let Err(err) = studio.settings.save(&studio.paths) {
                                tracing::error!("{err}");
                                studio.last_error = Some(err.to_string());
                            }
                            ui_dirty_post_ui = true;
                        }
                        Err(err) => {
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
                    let has_unsaved = studio
                        .project_files
                        .has_unsaved_changes(studio.scene.revision);
                    let has_saved_file = studio.project_files.current_path.is_some();
                    if has_unsaved || has_saved_file {
                        studio.pending_mode_switch = Some(PendingModeSwitch { target_kind });
                        ui_dirty_post_ui = true;
                    } else {
                        studio.pending_new_project = Some(target_kind);
                    }
                }
                ui::quick_start::QuickStartAction::NewCharacter => {
                    let has_unsaved = studio
                        .project_files
                        .has_unsaved_changes(studio.scene.revision);
                    let has_saved_file = studio.project_files.current_path.is_some();
                    if !has_unsaved && !has_saved_file {
                        match create_character_project_scene() {
                            Ok((next_scene, next_history)) => {
                                studio.replace_scene(next_scene, next_history, true);
                                studio.project_files.current_path = None;
                                studio
                                    .project_files
                                    .mark_baseline_revision(studio.scene.revision);
                                ui_dirty_post_ui = true;
                            }
                            Err(err) => {
                                tracing::error!("{err}");
                                studio.last_error = Some(err);
                                ui_dirty_post_ui = true;
                            }
                        }
                    } else if let Err(err) = ui::quick_start::apply_quick_start_preset(
                        &quick_action,
                        &mut studio.scene,
                        &mut studio.history,
                    ) {
                        studio.last_error = Some(err);
                        ui_dirty_post_ui = true;
                    } else {
                        ui_dirty_post_ui = true;
                    }
                }
                ui::quick_start::QuickStartAction::None => {}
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
            Ok(Some(Some((_path, res)))) => {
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
                        if let Err(err) = studio
                            .history
                            .execute(&mut studio.scene, Command::Transaction(cmds))
                        {
                            let msg = format!("Import .vox failed: {err}");
                            tracing::error!("{msg}");
                            studio.last_error = Some(msg);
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
        match studio.jobs.import_mesh.poll() {
            Ok(Some(Some((_path, res)))) => {
                match res {
                    Ok((name, mesh)) => {
                        if let Err(err) = studio.history.execute(
                            &mut studio.scene,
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
                    Ok(loaded) => {
                        let rev = loaded.revision;
                        studio.replace_scene(loaded, HistoryStack::new(), false);
                        studio.project_files.finish_open(path.clone(), rev);
                        studio.settings.record_recent_project(path);
                        if let Err(err) = studio.settings.save(&studio.paths) {
                            tracing::error!("{err}");
                            studio.last_error = Some(err.to_string());
                        }
                    }
                    Err(err) => {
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
        match studio.jobs.save_project.poll() {
            Ok(Some(Some(SaveJobOutcome::Saved {
                path,
                revision,
                generation,
                save_and_quit,
                result,
            }))) => {
                match result {
                    Ok(()) => {
                        let same_gen = generation == studio.scene_generation;
                        let up_to_date = same_gen && studio.scene.revision == revision;
                        if same_gen {
                            if up_to_date {
                                studio.project_files.finish_save(path.clone(), revision);
                                studio.quick_start.has_recovery =
                                    studio.project_files.has_recovery_snapshot();
                            } else {
                                studio.project_files.current_path = Some(path.clone());
                            }
                            studio.settings.record_recent_project(path);
                            if let Err(err) = studio.settings.save(&studio.paths) {
                                tracing::error!("{err}");
                                studio.last_error = Some(err.to_string());
                            }
                        }
                        if save_and_quit {
                            if up_to_date {
                                studio.quit_confirmed = true;
                            } else {
                                studio.confirm_exit = true;
                                studio.last_error = Some(
                                    "Scene was modified while saving; please save again before quitting."
                                        .into(),
                                );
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
            Ok(Some(Some((path, res)))) => {
                match res {
                    Ok(rig) => {
                        let bone_count = rig.bones.len();
                        let first_bone = rig.bones.first().map(|b| b.id);
                        if let Err(err) = studio.history.execute(
                            &mut studio.scene,
                            Command::SetCharacterRig { rig: Some(rig) },
                        ) {
                            let msg = format!("Import rig failed: {err}");
                            tracing::error!("{msg}");
                            studio.last_error = Some(msg);
                        } else {
                            if studio.scene.selected_bone.is_none_or(|bid| {
                                studio
                                    .scene
                                    .character_rig
                                    .as_ref()
                                    .is_none_or(|r| r.bone(bid).is_none())
                            }) {
                                studio.scene.selected_bone = first_bone;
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

        if let ui::export_dialog::ExportAction::SpriteSheet(target_path, sheet_opts) =
            &export_action
        {
            if studio.jobs.sprite_sheet.is_busy() {
                studio.export_dialog.status_message =
                    Some(Err("A sprite sheet export is already in progress.".into()));
            } else if let Some(pixel_id) = studio.scene.active_pixel_node() {
                if let Some(canvas) = studio.scene.pixel_canvases.get(&pixel_id).cloned() {
                    let palette = studio.scene.palette.clone();
                    let target = target_path.clone();
                    let opts = *sheet_opts;
                    studio.export_dialog.status_message =
                        Some(Ok("Exporting sprite sheet in background...".into()));
                    studio.jobs.sprite_sheet.spawn(move || {
                        let (png, meta) = tessel_io::export_sprite_sheet_bytes_with_options(
                            &canvas, &palette, opts,
                        )
                        .map_err(|e| e.to_string())?;
                        write_bytes_atomic(&target, &png)?;
                        Ok(format!(
                            "Saved {} ({} bytes, {} frames {}x{})",
                            target.display(),
                            png.len(),
                            meta.frames.len(),
                            meta.sheet_width,
                            meta.sheet_height
                        ))
                    });
                }
            }
        }
        if let ui::export_dialog::ExportAction::ViewportScreenshot(target_path) = &export_action {
            match self
                .viewport_renderer
                .capture_png_bytes(&self.device, &self.queue)
                .map_err(|e| format!("Viewport screenshot capture failed: {e}"))
                .and_then(|png| {
                    write_bytes_atomic(target_path, &png)?;
                    Ok(png.len())
                }) {
                Ok(bytes) => {
                    studio.export_dialog.status_message = Some(Ok(format!(
                        "Saved {} ({} bytes)",
                        target_path.display(),
                        bytes
                    )));
                }
                Err(err) => {
                    studio.export_dialog.status_message = Some(Err(err));
                }
            }
        }
        if let ui::export_dialog::ExportAction::TurntableGif(args) = export_action {
            if studio.jobs.turntable_gif.is_busy() {
                studio.export_dialog.status_message =
                    Some(Err("A turntable GIF render is already in progress.".into()));
            } else {
                let device = self.device.clone();
                let queue = self.queue.clone();
                let scene = studio.scene.clone();
                studio.export_dialog.status_message =
                    Some(Ok("Rendering turntable GIF in background...".into()));
                studio.jobs.turntable_gif.spawn(move || {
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

        if top_actions.open_settings {
            studio.settings_dialog.open = true;
        }
        if top_actions.open_welcome {
            studio.quick_start.error_message = None;
            studio.quick_start.has_recovery = studio.project_files.has_recovery_snapshot();
            studio.quick_start.open = true;
        }
        if top_actions.open_about {
            studio.about_open = true;
        }
        if top_actions.import_vox {
            studio.jobs.import_vox.spawn(move || {
                let path = rfd::FileDialog::new()
                    .add_filter("MagicaVoxel (.vox)", &["vox"])
                    .pick_file()?;
                let res = (|| -> Result<(String, tessel_core::VoxelVolume, tessel_core::Palette), String> {
                    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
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
                Some((path, res))
            });
        }
        if top_actions.import_mesh {
            let active_color = studio.scene.active_color;
            studio.jobs.import_mesh.spawn(move || {
                let path = rfd::FileDialog::new()
                    .add_filter("3D Mesh (.obj, .glb)", &["obj", "glb"])
                    .pick_file()?;
                let res = tessel_io::import_mesh_from_path(&path, active_color)
                    .map_err(|e| e.to_string());
                Some((path, res))
            });
        }
        if top_actions.open_mcp {
            studio.mcp_dialog.open = true;
        }
        if toggle_mcp_server {
            studio.toggle_live_mcp();
        }
        if rotate_mcp {
            let next = rotate_mcp_token(&studio.paths);
            studio.mcp_token = next.clone();
            if let Some(handle) = studio.live_mcp.as_mut() {
                handle.set_token(next);
            }
            studio.mcp_dialog.status_message =
                Some("Rotated MCP token. Update your client config.".into());
        }
        if top_actions.save_project || top_actions.save_as_project || save_and_quit {
            if studio.jobs.save_project.is_busy() {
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
                let current_path = if force_save_as {
                    None
                } else {
                    studio.project_files.current_path.clone()
                };
                let scene_snapshot = studio.scene.clone();
                let generation = studio.scene_generation;
                studio.jobs.save_project.spawn(move || {
                    let target = match current_path {
                        Some(p) => Some(p),
                        None => rfd::FileDialog::new()
                            .add_filter("Tessel Project", &["tessel"])
                            .set_file_name("untitled.tessel")
                            .save_file(),
                    };
                    let Some(path) = target else {
                        return Some(SaveJobOutcome::Cancelled { save_and_quit });
                    };
                    let revision = scene_snapshot.revision;
                    let result = tessel_io::save_tessel_project_with_thumbnail(
                        &path,
                        &scene_snapshot,
                        thumb.as_deref(),
                    )
                    .map_err(|e| e.to_string());
                    Some(SaveJobOutcome::Saved {
                        path,
                        revision,
                        generation,
                        save_and_quit,
                        result,
                    })
                });
            }
        }
        if top_actions.open_project {
            studio.jobs.open_project.spawn(|| {
                let path = rfd::FileDialog::new()
                    .add_filter("Tessel Project", &["tessel"])
                    .pick_file()?;
                let res = tessel_io::load_tessel_project(&path).map_err(|e| e.to_string());
                Some((path, res))
            });
        }
        if rig_io.import_rig {
            if studio.jobs.import_rig.is_busy() {
                studio.last_error = Some("A rig import dialog is already open.".into());
                ui_dirty_post_ui = true;
            } else {
                studio.jobs.import_rig.spawn(|| {
                    let path = rfd::FileDialog::new()
                        .add_filter(
                            "Rig Template / GLB (*.tesselrig.json, *.json, *.glb)",
                            &["json", "glb"],
                        )
                        .pick_file()?;
                    let res = tessel_io::import_rig_from_path(&path).map_err(|e| e.to_string());
                    Some((path, res))
                });
            }
        }
        if rig_io.export_rig {
            if studio.jobs.export_rig.is_busy() {
                studio.last_error = Some("A rig export dialog is already open.".into());
                ui_dirty_post_ui = true;
            } else if let Some(rig) = studio.scene.character_rig.clone() {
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
                Ok((next_scene, next_history)) => {
                    studio.replace_scene(next_scene, next_history, true);
                    studio.project_files.current_path = None;
                    studio
                        .project_files
                        .mark_baseline_revision(studio.scene.revision);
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
            studio.project_files.current_path.as_deref(),
            studio
                .project_files
                .has_unsaved_changes(studio.scene.revision),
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

        studio
            .project_files
            .set_autosave_paused(studio.quick_start.open && studio.quick_start.has_recovery);
        studio.project_files.tick_autosave(&studio.scene);

        let show_3d_gizmo = ui::viewport::is_transform_gizmo_enabled(
            &studio.scene,
            studio.interaction_tool,
            studio.free_view,
            studio.render_preview,
            studio.show_transform_gizmo,
        );
        self.viewport_renderer.set_gizmo_mode(studio.gizmo_mode);
        self.viewport_renderer.set_show_gizmo(show_3d_gizmo);
        self.viewport_renderer.set_placement_ghost(placement_ghost);
        studio.mcp_debouncer.flush();
        self.viewport_renderer.sync_scene_with_draft(
            &self.device,
            &self.queue,
            &studio.scene,
            hover_voxel,
            active_gizmo_axis,
            studio.scene.draft_mode,
        );
        studio.scene.dirty_viewport = false;

        let egui_repaint = if ui_dirty_post_ui {
            Duration::ZERO
        } else {
            full_output
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map(|v| v.repaint_delay)
                .unwrap_or(Duration::MAX)
        };
        let next_repaint = compute_next_repaint_delay(
            egui_repaint,
            studio.jobs.any_busy(),
            studio
                .project_files
                .next_autosave_wakeup(studio.scene.revision),
        );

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
        if studio.scene.active_mode == tessel_core::AppMode::Pixel {
            let active_key = studio.scene.active_pixel_node().and_then(|nid| {
                studio
                    .scene
                    .pixel_canvases
                    .get(&nid)
                    .map(|c| (nid, c.width, c.height))
            });
            if active_key != studio.last_fitted_pixel_canvas {
                if let Some((_nid, cw, ch)) = active_key {
                    let ppp = pixels_per_point.max(0.5);
                    let logical_vp = [
                        desired_viewport.0 as f32 / ppp,
                        desired_viewport.1 as f32 / ppp,
                    ];
                    if logical_vp[0] > 1.0 && logical_vp[1] > 1.0 {
                        studio.camera_2d.fit_canvas(logical_vp, (cw, ch));
                        studio.last_fitted_pixel_canvas = active_key;
                        self.egui_ctx.request_repaint();
                    }
                } else {
                    studio.last_fitted_pixel_canvas = None;
                }
            }
        } else {
            studio.last_fitted_pixel_canvas = None;
        }
        self.viewport_renderer.render_with_options(
            &self.queue,
            &mut encoder,
            &studio.scene,
            &studio.camera_3d,
            &studio.camera_2d,
            pixels_per_point,
            tessel_render::ViewportRenderOptions {
                render_preview: studio.render_preview,
                draft_mode: studio.scene.draft_mode,
            },
            studio.display_light_azimuth,
            studio.display_light_elevation,
        );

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

        let response = gpu.egui_state.on_window_event(&gpu.window, &event);
        if response.repaint {
            gpu.window.request_redraw();
        }

        match event {
            WindowEvent::CloseRequested => {
                if self
                    .studio
                    .project_files
                    .has_unsaved_changes(self.studio.scene.revision)
                    && !self.studio.quit_confirmed
                {
                    self.studio.confirm_exit = true;
                    gpu.window.request_redraw();
                } else {
                    event_loop.exit();
                }
            }
            WindowEvent::Focused(false) => {
                let had_drag =
                    self.studio.gizmo_drag.is_some() || self.studio.scene_gadget_drag.is_some();
                ui::viewport::cancel_gizmo_drag(
                    &mut self.studio.scene,
                    &mut self.studio.gizmo_drag,
                );
                ui::viewport::cancel_scene_gadget_drag(
                    &mut self.studio.scene,
                    &mut self.studio.showcase_camera,
                    &mut self.studio.scene_gadget_drag,
                );
                ui::flush_debounced_commands(
                    &gpu.egui_ctx,
                    &mut self.studio.history,
                    &mut self.studio.scene,
                );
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
        studio.project_files.current_path = Some(std::path::PathBuf::from("hero.tessel"));
        studio.camera_3d_target = Some(OrbitCamera::new());
        let prev_gen = studio.scene_generation;
        studio.scene = SceneState::new();
        studio.sync_after_external_scene_replace();
        assert!(studio.project_files.current_path.is_none());
        assert_eq!(studio.scene_generation, prev_gen.wrapping_add(1));
        assert!(studio.camera_3d_target.is_none());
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
        studio.project_files = ProjectFileManager::with_recovery_path(tmp_recovery.clone());
        studio.quick_start.has_recovery = studio.project_files.has_recovery_snapshot();
        assert!(studio.quick_start.has_recovery);

        studio.render_preview = true;
        studio.new_project_kind = NewProjectKind::Voxel;
        let prev_gen = studio.scene_generation;

        let (next_scene, next_history) = create_project_scene(NewProjectKind::LowPoly).unwrap();
        studio.replace_scene(next_scene, next_history, true);

        assert_eq!(studio.scene_generation, prev_gen.wrapping_add(1));
        assert!(!studio.render_preview);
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
}
