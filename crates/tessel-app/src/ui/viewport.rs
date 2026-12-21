use egui::{CornerRadius, Frame, Margin, Sense, Stroke};
use tessel_core::pixel::ops as pixel_ops;
use tessel_core::voxel::ops as voxel_ops;
use tessel_core::{
    AppMode, Command, EdgeId, FaceId, FrameIndex, HistoryStack, MeshEditMode, NodeId, PixelCoord,
    PixelEdit, PixelRect, PixelTool, SceneState, SubElementMode, Transform, VertexId, VoxelCoord,
    VoxelEdit, VoxelTool,
};
use tessel_render::overlay_pass::GIZMO_AXIS_LEN;
use tessel_render::{
    closest_point_on_axis, gizmo_world_axis_len, gizmo_world_origin_for_node, intersect_ray_plane,
    pick_move_gizmo, CameraPreset, CharacterViewportOverlay, GizmoAxis, OrbitCamera, PanAxisLock,
    PanBounds, PixelCamera2D, PlacementGhost, PolyFaceHandleOverlay, TransformGizmoMode,
    GIZMO_PLANE_MAX, GIZMO_PLANE_MIN, MAX_CAMERA_DISTANCE, MIN_CAMERA_DISTANCE,
};

use super::icons::{self, ToolIcon};
pub use super::rotate_gizmo::RotateAxisMode;
use super::rotate_gizmo::{
    compute_floating_rotate_transform, compute_floating_rotate_world_delta,
    draw_floating_rotate_disc, node_is_effectively_visible, node_world_rotation,
    parent_world_rotation, pressed_rotate_axis_key, show_rotate_axis_and_ruler_hud,
    transform_differs, RotateDragState, RotateOverlayState, ROTATE_DISC_RADIUS_PX,
};
use super::theme::tokens;

/// Interactive Low-Poly viewport modeling tool (`UX4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolyInteractiveTool {
    Extrude,
    Inset,
    Bevel,
    LoopCut,
}

impl PolyInteractiveTool {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Extrude => "Extrude",
            Self::Inset => "Inset",
            Self::Bevel => "Bevel",
            Self::LoopCut => "Loop Cut",
        }
    }
}

/// Explicit 3D viewport interaction mode separating object selection/transform
/// from mode-specific authoring and interactive primitive placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewportInteractionTool {
    /// Click objects to select & drag gizmo without triggering voxel/sculpt/paint edits.
    #[default]
    Select,
    /// Mode-specific authoring tool (voxel place/erase/paint, low-poly paint/sculpt).
    Edit,
    /// Interactive primitive placement with wireframe ghost preview raycast to surface/grid.
    PlacePrimitive(tessel_core::PrimitiveKind),
    /// Interactive Low-Poly viewport drag/preview tool (`Extrude`, `Inset`, `Bevel`, `LoopCut`) (`UX4`).
    PolyTool(PolyInteractiveTool),
}

/// Active sub-element Move drag state inside Low-Poly Edit Mode (`UX3`).
#[derive(Debug, Clone)]
pub struct SubElementMoveDrag {
    pub node_id: NodeId,
    pub axis: GizmoAxis,
    /// When `Some(fid)`, drag commits via `Command::TranslateMeshFace`; otherwise `Command::MoveMeshVertices`.
    pub single_face: Option<FaceId>,
    pub vertex_ids: Vec<usize>,
    pub initial_vertices: Vec<glam::Vec3>,
    pub start_world_pos: glam::Vec3,
    pub node_world_inv: glam::Mat4,
    pub start_axis_t: f32,
    pub start_plane_hit: glam::Vec3,
    pub last_local_delta: glam::Vec3,
    pub falloff_radius: Option<f32>,
    pub falloff_type: tessel_core::ProportionalFalloff,
    pub mirror_x: bool,
}

/// Active sub-element Rotate drag state inside Low-Poly Edit Mode (`UX3`).
#[derive(Debug, Clone)]
pub struct SubElementRotateDrag {
    pub node_id: NodeId,
    pub vertex_ids: Vec<usize>,
    pub initial_vertices: Vec<glam::Vec3>,
    pub anchor_vertices: Vec<glam::Vec3>,
    pub local_pivot: glam::Vec3,
    pub start_world_pos: glam::Vec3,
    pub node_world_rot: glam::Quat,
    pub anchor_pointer_pos: egui::Pos2,
    pub current_pointer_pos: egui::Pos2,
    pub rotate_axis: RotateAxisMode,
    pub current_delta_deg: f32,
    pub snap_active: bool,
    pub falloff_radius: Option<f32>,
    pub falloff_type: tessel_core::ProportionalFalloff,
    pub mirror_x: bool,
}

impl SubElementRotateDrag {
    pub fn overlay_state(&self) -> RotateOverlayState {
        RotateOverlayState {
            anchor_pointer_pos: self.anchor_pointer_pos,
            current_pointer_pos: self.current_pointer_pos,
            rotate_axis: self.rotate_axis,
            current_delta_deg: self.current_delta_deg,
            snap_active: self.snap_active,
        }
    }
}

/// Active sub-element Scale drag state inside Low-Poly Edit Mode (`UX3`).
#[derive(Debug, Clone)]
pub struct SubElementScaleDrag {
    pub node_id: NodeId,
    pub axis: GizmoAxis,
    pub vertex_ids: Vec<usize>,
    pub initial_vertices: Vec<glam::Vec3>,
    pub local_pivot: glam::Vec3,
    pub start_pointer_pos: egui::Pos2,
    pub drag_dir_2d: egui::Vec2,
    pub drag_norm_px: f32,
    pub current_scale: glam::Vec3,
    pub falloff_radius: Option<f32>,
    pub falloff_type: tessel_core::ProportionalFalloff,
    pub mirror_x: bool,
}

/// Active 3D transform gizmo drag state (separated cleanly by Object Mode vs Edit Mode).
#[derive(Debug, Clone)]
pub enum GizmoDragState {
    Move {
        node_id: NodeId,
        axis: GizmoAxis,
        start_transform: Transform,
        start_world_pos: glam::Vec3,
        parent_world_inv: glam::Mat4,
        start_axis_t: f32,
        start_plane_hit: glam::Vec3,
    },
    Rotate(RotateDragState),
    Scale {
        node_id: NodeId,
        axis: GizmoAxis,
        start_transform: Transform,
        start_pointer_pos: egui::Pos2,
        drag_dir_2d: egui::Vec2,
        drag_norm_px: f32,
    },
    SubElementMove(SubElementMoveDrag),
    SubElementRotate(SubElementRotateDrag),
    SubElementScale(SubElementScaleDrag),
}

impl GizmoDragState {
    pub fn node_id(&self) -> NodeId {
        match self {
            Self::Move { node_id, .. } | Self::Scale { node_id, .. } => *node_id,
            Self::Rotate(r) => r.node_id,
            Self::SubElementMove(d) => d.node_id,
            Self::SubElementRotate(d) => d.node_id,
            Self::SubElementScale(d) => d.node_id,
        }
    }

    pub fn mode(&self) -> TransformGizmoMode {
        match self {
            Self::Move { .. } | Self::SubElementMove(_) => TransformGizmoMode::Move,
            Self::Rotate(_) | Self::SubElementRotate(_) => TransformGizmoMode::Rotate,
            Self::Scale { .. } | Self::SubElementScale(_) => TransformGizmoMode::Scale,
        }
    }

    pub fn is_sub_element(&self) -> bool {
        matches!(
            self,
            Self::SubElementMove(_) | Self::SubElementRotate(_) | Self::SubElementScale(_)
        )
    }

    pub fn active_3d_axis(&self) -> Option<GizmoAxis> {
        match self {
            Self::Move { axis, .. } | Self::Scale { axis, .. } => Some(*axis),
            Self::SubElementMove(d) => Some(d.axis),
            Self::SubElementScale(d) => Some(d.axis),
            Self::Rotate(_) | Self::SubElementRotate(_) => None,
        }
    }

    pub fn rotate_overlay(&self) -> Option<RotateOverlayState> {
        match self {
            Self::Rotate(r) => Some(r.overlay_state()),
            Self::SubElementRotate(d) => Some(d.overlay_state()),
            Self::Move { .. }
            | Self::Scale { .. }
            | Self::SubElementMove(_)
            | Self::SubElementScale(_) => None,
        }
    }
}

/// Selected Move gizmo anchor when the viewport `showcase_camera` gadget is selected (`UX1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowcaseCameraHandle {
    /// Gizmo anchored at `showcase_camera.position()` — translates camera position & target together.
    Position,
    /// Gizmo anchored at `showcase_camera.target` — moves the look-at pivot while keeping eye fixed.
    Target,
}

/// Selected Move gizmo anchor when the viewport Sun / Key Light gadget is selected (`G5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SunGizmoHandle {
    /// Gizmo anchored at the Sun's world position — updates `(azimuth, elevation)` from `Origin - Target`.
    Origin,
    /// Gizmo anchored at the Sun's aim target — updates `(azimuth, elevation)` from `Origin - Target`.
    Target,
}

/// Active selection state for 3D light Origin/Target Move Gizmos (`G5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LightGizmoSelection {
    /// Selected Sun / Key Light 3D Move Gizmo handle (`Origin` or `Target`).
    pub sun_handle: Option<SunGizmoHandle>,
    /// When `Some(light_id)`, the 3D Move Gizmo is anchored at the aim target of a selected Spot/Rim `SceneLight`.
    pub spot_rim_target: Option<NodeId>,
}

/// Returns `true` for directional `SceneLight` kinds (`Spot`, `Rim`) that support a 3D Target handle (`G5`).
pub const fn scene_light_supports_target(kind: tessel_core::SceneLightKind) -> bool {
    matches!(
        kind,
        tessel_core::SceneLightKind::Spot | tessel_core::SceneLightKind::Rim
    )
}

/// Computes `(azimuth, elevation)` radians for the directional Sun from world `origin - target` (`G5`).
pub fn sun_angles_from_origin_target(origin: glam::Vec3, target: glam::Vec3) -> Option<(f32, f32)> {
    if !origin.is_finite() || !target.is_finite() {
        return None;
    }
    let v = origin - target;
    let len = v.length();
    if !len.is_finite() || len <= 1e-4 {
        return None;
    }
    let dir = v / len;
    let az = dir.x.atan2(dir.z).rem_euclid(std::f32::consts::TAU);
    let el = dir
        .y
        .clamp(-1.0, 1.0)
        .asin()
        .clamp(MIN_SUN_ELEVATION, MAX_SUN_ELEVATION);
    (az.is_finite() && el.is_finite()).then_some((az, el))
}

/// Returns the world-space anchor position for the selected [`SunGizmoHandle`] (`G5`).
pub fn sun_handle_world_pos(
    camera_3d: &OrbitCamera,
    display_light: (f32, f32),
    scene_bounds: Option<(glam::Vec3, glam::Vec3)>,
    handle: SunGizmoHandle,
) -> glam::Vec3 {
    match handle {
        SunGizmoHandle::Origin => light_world_position(
            camera_3d.target,
            display_light.0,
            display_light.1,
            sun_gizmo_radius(camera_3d, scene_bounds),
        ),
        SunGizmoHandle::Target => camera_3d.target,
    }
}

/// Applies a 3D Move Gizmo `world_delta` to the Sun's `Origin` or `Target` handle and returns
/// the updated `(azimuth, elevation)` radians (`G5`).
pub fn apply_sun_gizmo_world_delta(
    start_origin: glam::Vec3,
    start_target: glam::Vec3,
    handle: SunGizmoHandle,
    world_delta: glam::Vec3,
) -> Option<(f32, f32)> {
    if !world_delta.is_finite() {
        return None;
    }
    let clamped = world_delta.clamp_length_max(500.0);
    match handle {
        SunGizmoHandle::Origin => {
            sun_angles_from_origin_target(start_origin + clamped, start_target)
        }
        SunGizmoHandle::Target => {
            sun_angles_from_origin_target(start_origin, start_target + clamped)
        }
    }
}

/// Computes the world-space aim target handle position for a Spot or Rim `SceneLight` node (`G5`).
pub fn scene_light_target_world_pos(scene: &SceneState, node_id: NodeId) -> Option<glam::Vec3> {
    let light = scene.scene_lights.get(&node_id)?;
    if !scene_light_supports_target(light.kind)
        || !tessel_core::is_light_node_effectively_visible(scene, node_id)
    {
        return None;
    }
    let world_mat = tessel_core::light_node_world_matrix(scene, node_id);
    let origin = world_mat.transform_point3(glam::Vec3::ZERO);
    let dir = tessel_core::light_direction_from_world_matrix(world_mat);
    let dist = (light.range * 0.45).clamp(1.2, 12.0);
    let target = origin + dir * dist;
    target.is_finite().then_some(target)
}

/// Computes the updated local [`Transform`] for a Spot/Rim `SceneLight` node aimed from
/// `light_world_origin` toward `next_target_world` (`G5`).
pub fn compute_light_target_transform(
    start_transform: Transform,
    parent_world_rot: glam::Quat,
    light_world_origin: glam::Vec3,
    next_target_world: glam::Vec3,
) -> Option<Transform> {
    if !light_world_origin.is_finite() || !next_target_world.is_finite() {
        return None;
    }
    let aim = next_target_world - light_world_origin;
    let world_rot = tessel_core::quat_from_light_direction(aim).ok()?;
    let local_rot = (parent_world_rot.inverse() * world_rot).normalize();
    if !local_rot.is_finite() {
        return None;
    }
    let mut out = start_transform;
    out.rotation = local_rot;
    Some(out)
}

/// Returns the world-space anchor position for the selected [`ShowcaseCameraHandle`].
pub fn showcase_camera_handle_world_pos(
    showcase_camera: &OrbitCamera,
    handle: ShowcaseCameraHandle,
) -> glam::Vec3 {
    match handle {
        ShowcaseCameraHandle::Position => showcase_camera.position(),
        ShowcaseCameraHandle::Target => showcase_camera.target,
    }
}

/// Applies a world-space translation delta to `showcase_camera` from `start_camera` according to `handle`:
/// - [`ShowcaseCameraHandle::Position`]: translates both camera eye and target together (unlocks from `[0, 0, 0]`).
/// - [`ShowcaseCameraHandle::Target`]: moves `target` while keeping the camera's eye position fixed.
pub fn apply_showcase_camera_world_delta(
    showcase_camera: &mut OrbitCamera,
    start_camera: OrbitCamera,
    handle: ShowcaseCameraHandle,
    world_delta: glam::Vec3,
) {
    if !world_delta.is_finite() {
        return;
    }
    let clamped = world_delta.clamp_length_max(500.0);
    match handle {
        ShowcaseCameraHandle::Position => {
            *showcase_camera = start_camera;
            let next_target = start_camera.target + clamped;
            if next_target.is_finite() {
                showcase_camera.target = next_target;
            }
        }
        ShowcaseCameraHandle::Target => {
            let eye = start_camera.position();
            let next_target = start_camera.target + clamped;
            if !eye.is_finite() || !next_target.is_finite() {
                return;
            }
            let offset = eye - next_target;
            let dist = offset.length();
            if dist.is_finite() && dist >= MIN_CAMERA_DISTANCE {
                let dir = offset / dist;
                *showcase_camera = start_camera;
                showcase_camera.target = next_target;
                if dir.x.hypot(dir.z) > 1e-5 {
                    showcase_camera.yaw = dir.x.atan2(dir.z);
                }
                showcase_camera.pitch = dir.y.clamp(-1.0, 1.0).asin().clamp(-1.52, 1.52);
                showcase_camera.set_distance(dist.clamp(MIN_CAMERA_DISTANCE, MAX_CAMERA_DISTANCE));
            }
        }
    }
}

/// Computes the world-space translation delta along a single axis (`X`/`Y`/`Z`) or plane (`XY`/`XZ`/`YZ`).
pub fn compute_move_gizmo_world_delta(
    axis: GizmoAxis,
    ray_origin: glam::Vec3,
    ray_dir: glam::Vec3,
    start_world_pos: glam::Vec3,
    start_axis_t: f32,
    start_plane_hit: glam::Vec3,
) -> Option<glam::Vec3> {
    if let Some((normal, axis_u, axis_v)) = axis.plane_basis() {
        let cur_hit = intersect_ray_plane(ray_origin, ray_dir, start_world_pos, normal)?;
        let raw = cur_hit - start_plane_hit;
        let delta = axis_u * raw.dot(axis_u) + axis_v * raw.dot(axis_v);
        delta.is_finite().then(|| delta.clamp_length_max(500.0))
    } else {
        let (cur_t, _) = closest_point_on_axis(ray_origin, ray_dir, start_world_pos, axis.dir())?;
        let delta = axis.dir() * (cur_t - start_axis_t);
        delta.is_finite().then(|| delta.clamp_length_max(500.0))
    }
}

/// Interactive projection handles for a selected `DecalNode` in the 3D viewport (`UX2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecalGizmoHandle {
    /// Outward `+Z` normal tip handle for aiming the decal projection orientation.
    NormalTip,
    /// `+X` face-center handle for resizing `box_extents[0]` (width).
    ExtentX,
    /// `+Y` face-center handle for resizing `box_extents[1]` (height).
    ExtentY,
    /// `-Z` back-face handle for resizing `box_extents[2]` (projection depth).
    ExtentZ,
}

impl DecalGizmoHandle {
    pub const ALL: [Self; 4] = [Self::NormalTip, Self::ExtentX, Self::ExtentY, Self::ExtentZ];

    /// Local-space anchor position of this handle on a decal with half-extents `ext`.
    pub fn local_pos(self, ext: glam::Vec3) -> glam::Vec3 {
        match self {
            Self::NormalTip => glam::Vec3::new(0.0, 0.0, ext.z + 0.35),
            Self::ExtentX => glam::Vec3::new(ext.x, 0.0, 0.0),
            Self::ExtentY => glam::Vec3::new(0.0, ext.y, 0.0),
            Self::ExtentZ => glam::Vec3::new(0.0, 0.0, -ext.z),
        }
    }

    /// World-space anchor position of this handle.
    pub fn world_pos(self, world_mat: glam::Mat4, ext: [f32; 3]) -> glam::Vec3 {
        let e = glam::Vec3::from_array(ext).max(glam::Vec3::splat(0.01));
        world_mat.transform_point3(self.local_pos(e))
    }

    /// Local axis direction along which dragging this extent handle grows the extent.
    pub fn local_axis(self) -> Option<glam::Vec3> {
        match self {
            Self::NormalTip => None,
            Self::ExtentX => Some(glam::Vec3::X),
            Self::ExtentY => Some(glam::Vec3::Y),
            Self::ExtentZ => Some(glam::Vec3::NEG_Z),
        }
    }
}

/// Computes updated `box_extents` when dragging a `DecalGizmoHandle` along its local axis by `delta_t`.
pub fn compute_decal_extent_drag(
    start_extents: [f32; 3],
    handle: DecalGizmoHandle,
    delta_t: f32,
) -> [f32; 3] {
    if !delta_t.is_finite() {
        return start_extents;
    }
    let mut next = start_extents;
    match handle {
        DecalGizmoHandle::ExtentX => {
            next[0] = (start_extents[0] + delta_t).clamp(0.05, 50.0);
        }
        DecalGizmoHandle::ExtentY => {
            next[1] = (start_extents[1] + delta_t).clamp(0.05, 50.0);
        }
        DecalGizmoHandle::ExtentZ => {
            next[2] = (start_extents[2] + delta_t).clamp(0.02, 25.0);
        }
        DecalGizmoHandle::NormalTip => {}
    }
    next
}

/// Computes a roll-free decal rotation quaternion whose local `+Z` outward normal points from
/// `decal_world_origin` toward the ray intersection on the view plane passing through `decal_world_origin`.
pub fn compute_decal_normal_from_ray(
    decal_world_origin: glam::Vec3,
    ray_origin: glam::Vec3,
    ray_dir: glam::Vec3,
    camera_forward: glam::Vec3,
) -> Option<glam::Quat> {
    let plane_normal = camera_forward.normalize_or_zero();
    if plane_normal.length_squared() < 1e-6 {
        return None;
    }
    let hit = intersect_ray_plane(ray_origin, ray_dir, decal_world_origin, plane_normal)?;
    let aim = hit - decal_world_origin;
    if !aim.is_finite() || aim.length_squared() < 1e-4 {
        return None;
    }
    tessel_core::quat_from_decal_normal(aim.normalize()).ok()
}

#[derive(Debug, Clone, Copy)]
pub enum SceneGadgetDrag {
    Sun {
        start_azimuth: f32,
        start_elevation: f32,
    },
    SunGizmo {
        handle: SunGizmoHandle,
        axis: GizmoAxis,
        start_azimuth: f32,
        start_elevation: f32,
        start_origin: glam::Vec3,
        start_target: glam::Vec3,
        start_world_pos: glam::Vec3,
        start_axis_t: f32,
        start_plane_hit: glam::Vec3,
    },
    LightTargetGizmo {
        node_id: NodeId,
        axis: GizmoAxis,
        start_transform: Transform,
        parent_world_rot: glam::Quat,
        light_world_origin: glam::Vec3,
        start_target_world: glam::Vec3,
        start_axis_t: f32,
        start_plane_hit: glam::Vec3,
    },
    Camera {
        start_camera: OrbitCamera,
    },
    CameraGizmo {
        handle: ShowcaseCameraHandle,
        axis: GizmoAxis,
        start_camera: OrbitCamera,
        start_world_pos: glam::Vec3,
        start_axis_t: f32,
        start_plane_hit: glam::Vec3,
    },
    DecalHandle {
        node_id: NodeId,
        handle: DecalGizmoHandle,
        start_transform: Transform,
        start_box_extents: [f32; 3],
        start_axis_t: f32,
    },
}

impl SceneGadgetDrag {
    pub fn active_camera_gizmo_axis(self) -> Option<GizmoAxis> {
        match self {
            Self::CameraGizmo { axis, .. }
            | Self::SunGizmo { axis, .. }
            | Self::LightTargetGizmo { axis, .. } => Some(axis),
            Self::Sun { .. } | Self::Camera { .. } | Self::DecalHandle { .. } => None,
        }
    }
}

/// Per-gadget visibility toggles for the 3D viewport overlay (`camera` proxy & `sun` light).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportGadgetVisibility {
    pub camera: bool,
    pub sun: bool,
}

impl Default for ViewportGadgetVisibility {
    fn default() -> Self {
        Self {
            camera: true,
            sun: true,
        }
    }
}

/// Resolves effective viewport gadget visibility for the current `render_preview` state (`UX2`).
///
/// The `Camera` proxy gizmo hides during `render_preview`, while the `Sun` gizmo remains
/// independently toggleable via `visibility.sun` so users can adjust shadows & key light live.
pub fn effective_gadget_visibility(
    visibility: ViewportGadgetVisibility,
    render_preview: bool,
) -> ViewportGadgetVisibility {
    ViewportGadgetVisibility {
        camera: visibility.camera && !render_preview,
        sun: visibility.sun,
    }
}

/// Cancels an in-progress Object Mode or Edit Mode gizmo drag and restores pre-drag state
/// without recording any unrequested mutation or bumping `scene.revision`.
pub fn cancel_gizmo_drag(scene: &mut SceneState, gizmo_drag: &mut Option<GizmoDragState>) {
    match gizmo_drag.take() {
        Some(GizmoDragState::Move {
            node_id,
            start_transform,
            ..
        })
        | Some(GizmoDragState::Scale {
            node_id,
            start_transform,
            ..
        }) => {
            scene.preview_node_transform(node_id, start_transform);
        }
        Some(GizmoDragState::Rotate(r)) => {
            scene.preview_node_transform(r.node_id, r.initial_transform);
        }
        Some(GizmoDragState::SubElementMove(d)) => {
            scene.preview_mesh_vertices(d.node_id, &d.initial_vertices);
        }
        Some(GizmoDragState::SubElementRotate(d)) => {
            scene.preview_mesh_vertices(d.node_id, &d.initial_vertices);
        }
        Some(GizmoDragState::SubElementScale(d)) => {
            scene.preview_mesh_vertices(d.node_id, &d.initial_vertices);
        }
        None => {}
    }
}

/// Single authoritative gate deciding whether scene gadgets (`Sun` / `Showcase Camera`) are
/// interactive in the 3D viewport. Coexists with `free_view` navigation (`UX1`); in `render_preview`
/// only the Sun gadget stays active when `visibility.sun` is enabled (`UX2`).
fn is_scene_gadget_interaction_enabled(
    _free_view: bool,
    render_preview: bool,
    visibility: ViewportGadgetVisibility,
) -> bool {
    let eff = effective_gadget_visibility(visibility, render_preview);
    eff.camera || eff.sun
}

/// Single authoritative gate deciding whether the 3D transform gizmo (Move / Floating Rotate / Scale)
/// is active for the current viewport mode, tool state, and sidebar `Viewport Gizmo` checkbox.
/// Remains enabled alongside `free_view` navigation so camera navigation and gizmo editing never lock each other (`UX1`).
pub fn is_transform_gizmo_enabled(
    scene: &SceneState,
    interaction_tool: ViewportInteractionTool,
    _free_view: bool,
    render_preview: bool,
    show_viewport_gizmo: bool,
) -> bool {
    show_viewport_gizmo
        && !scene.is_view_renderer_locked()
        && scene.active_mode != AppMode::Pixel
        && !render_preview
        && interaction_tool == ViewportInteractionTool::Select
        && !(scene.active_mode == AppMode::Character && scene.weight_paint_mode)
}

/// Toggles [`PanAxisLock`] from unmodified `H` (Horizontal XZ) or `V` (Vertical Y) key presses.
/// Pressing the currently active axis key toggles back to [`PanAxisLock::Free`].
pub fn toggle_pan_axis_lock_from_key(
    pan_axis_lock: &mut PanAxisLock,
    pressed_h: bool,
    pressed_v: bool,
) -> bool {
    if pressed_h {
        *pan_axis_lock = if *pan_axis_lock == PanAxisLock::Horizontal {
            PanAxisLock::Free
        } else {
            PanAxisLock::Horizontal
        };
        true
    } else if pressed_v {
        *pan_axis_lock = if *pan_axis_lock == PanAxisLock::Vertical {
            PanAxisLock::Free
        } else {
            PanAxisLock::Vertical
        };
        true
    } else {
        false
    }
}

/// Processes 3D viewport ergonomic shortcuts (`UX1`):
/// - `W` / `E` / `R`: switch Move / Rotate / Scale gizmo (exiting `free_view` / `pan_view` / `render_preview`).
/// - `H` / `V` (when Pan View is active): toggle Horizontal XZ / Vertical Y pan axis lock.
/// - `Esc`: deselect Showcase Camera gizmo, or exit `free_view` / `pan_view` / `walk_view` back to `Select`.
#[allow(clippy::too_many_arguments)]
pub fn handle_viewport_navigation_shortcuts(
    ctx: &egui::Context,
    scene: &mut SceneState,
    gizmo_mode: &mut TransformGizmoMode,
    show_viewport_gizmo: &mut bool,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
    pan_view: &mut bool,
    pan_axis_lock: &mut PanAxisLock,
    walk_view: &mut bool,
    render_preview: &mut bool,
    selected_showcase_camera: &mut Option<ShowcaseCameraHandle>,
) -> bool {
    if ctx.wants_keyboard_input()
        || scene.is_view_renderer_locked()
        || scene.active_mode == AppMode::Pixel
    {
        return false;
    }

    let (
        esc,
        key_tab,
        key_w,
        key_e,
        key_r,
        key_h,
        key_v,
        key_o,
        key_a,
        key_m,
        key_b,
        key_q,
        key_c,
        key_p,
        key_g,
        key_i,
        key_x,
        key_y,
        key_z,
    ) = ctx.input(|i| {
        let plain =
            !i.modifiers.command && !i.modifiers.ctrl && !i.modifiers.alt && !i.modifiers.shift;
        (
            i.key_pressed(egui::Key::Escape),
            plain && i.key_pressed(egui::Key::Tab),
            plain && i.key_pressed(egui::Key::W),
            plain && i.key_pressed(egui::Key::E),
            plain && i.key_pressed(egui::Key::R),
            plain && i.key_pressed(egui::Key::H),
            plain && i.key_pressed(egui::Key::V),
            plain && i.key_pressed(egui::Key::O),
            plain && i.key_pressed(egui::Key::A),
            plain && i.key_pressed(egui::Key::M),
            plain && i.key_pressed(egui::Key::B),
            plain && i.key_pressed(egui::Key::Q),
            plain && i.key_pressed(egui::Key::C),
            plain && i.key_pressed(egui::Key::P),
            plain && i.key_pressed(egui::Key::G),
            plain && i.key_pressed(egui::Key::I),
            plain && i.key_pressed(egui::Key::X),
            plain && i.key_pressed(egui::Key::Y),
            plain && i.key_pressed(egui::Key::Z),
        )
    });

    if esc {
        if cancel_voxel_drag_sessions(ctx, scene) {
            return true;
        }
        if cancel_edit_marquee(ctx) {
            return true;
        }
        if cancel_poly_tool_drag(ctx, scene) {
            return true;
        }
        if matches!(*interaction_tool, ViewportInteractionTool::PolyTool(_)) {
            *interaction_tool = ViewportInteractionTool::Select;
            return true;
        }
        if selected_showcase_camera.is_some() {
            *selected_showcase_camera = None;
            return true;
        }
        if *walk_view || *free_view || *pan_view {
            *walk_view = false;
            *free_view = false;
            *pan_view = false;
            *pan_axis_lock = PanAxisLock::Free;
            return true;
        }
        if scene.is_mesh_edit_active() {
            if !scene
                .mesh_selection
                .is_empty_for_mode(scene.mesh_sub_element_mode)
            {
                scene.clear_mesh_selection_ui();
            } else {
                scene.set_mesh_edit_mode(MeshEditMode::Object);
            }
            return true;
        }
        return false;
    }

    if *walk_view {
        return false;
    }

    if key_tab && scene.active_mode == AppMode::LowPoly {
        cancel_edit_marquee(ctx);
        if scene.is_mesh_edit_active() {
            scene.set_mesh_edit_mode(MeshEditMode::Object);
            return true;
        } else if scene.set_mesh_edit_mode(MeshEditMode::Edit) {
            *show_viewport_gizmo = true;
            *free_view = false;
            *pan_view = false;
            *pan_axis_lock = PanAxisLock::Free;
            *render_preview = false;
            *selected_showcase_camera = None;
            *interaction_tool = ViewportInteractionTool::Select;
            return true;
        }
    }

    if scene.is_mesh_edit_active() {
        if key_b && !*free_view {
            cycle_edit_marquee_mode(ctx);
            *interaction_tool = ViewportInteractionTool::Select;
            return true;
        }
        if key_o {
            scene.proportional_edit_enabled = !scene.proportional_edit_enabled;
            scene.dirty_viewport = true;
            return true;
        }
        if key_a {
            scene.toggle_select_all_sub_elements_ui();
            return true;
        }
        if key_m {
            scene.lowpoly_mirror_x = !scene.lowpoly_mirror_x;
            scene.dirty_viewport = true;
            return true;
        }
    }

    if scene.active_mode == AppMode::Voxel {
        if key_q {
            cancel_voxel_drag_sessions(ctx, scene);
            *interaction_tool = ViewportInteractionTool::Select;
            *free_view = false;
            *pan_view = false;
            *pan_axis_lock = PanAxisLock::Free;
            return true;
        }
        let voxel_tool_choice = if key_b {
            Some(VoxelTool::Place)
        } else if key_c {
            Some(VoxelTool::Erase)
        } else if key_p {
            Some(VoxelTool::Paint)
        } else if key_g {
            Some(VoxelTool::BoxFill)
        } else if key_o {
            Some(VoxelTool::EllipsoidFill)
        } else if key_i {
            Some(VoxelTool::Eyedropper)
        } else {
            None
        };
        if let Some(tool) = voxel_tool_choice {
            cancel_voxel_drag_sessions(ctx, scene);
            scene.voxel_tool = tool;
            *interaction_tool = ViewportInteractionTool::Edit;
            *free_view = false;
            *pan_view = false;
            *pan_axis_lock = PanAxisLock::Free;
            return true;
        }
        let rotate_gizmo_active = *interaction_tool == ViewportInteractionTool::Select
            && *show_viewport_gizmo
            && *gizmo_mode == TransformGizmoMode::Rotate;
        if !rotate_gizmo_active {
            if key_x {
                scene.voxel_symmetry.x = !scene.voxel_symmetry.x;
                scene.dirty_viewport = true;
                return true;
            }
            if key_y {
                scene.voxel_symmetry.y = !scene.voxel_symmetry.y;
                scene.dirty_viewport = true;
                return true;
            }
            if key_z {
                scene.voxel_symmetry.z = !scene.voxel_symmetry.z;
                scene.dirty_viewport = true;
                return true;
            }
        }
    }

    if key_w {
        cancel_edit_marquee(ctx);
        activate_transform_gizmo(
            scene,
            show_viewport_gizmo,
            free_view,
            render_preview,
            interaction_tool,
        );
        *gizmo_mode = TransformGizmoMode::Move;
        *pan_view = false;
        *pan_axis_lock = PanAxisLock::Free;
        return true;
    }
    if key_e {
        cancel_edit_marquee(ctx);
        activate_transform_gizmo(
            scene,
            show_viewport_gizmo,
            free_view,
            render_preview,
            interaction_tool,
        );
        *gizmo_mode = TransformGizmoMode::Rotate;
        *pan_view = false;
        *pan_axis_lock = PanAxisLock::Free;
        *selected_showcase_camera = None;
        return true;
    }
    if key_r {
        cancel_edit_marquee(ctx);
        activate_transform_gizmo(
            scene,
            show_viewport_gizmo,
            free_view,
            render_preview,
            interaction_tool,
        );
        *gizmo_mode = TransformGizmoMode::Scale;
        *pan_view = false;
        *pan_axis_lock = PanAxisLock::Free;
        *selected_showcase_camera = None;
        return true;
    }

    if *free_view && *pan_view {
        return toggle_pan_axis_lock_from_key(pan_axis_lock, key_h, key_v);
    }

    false
}

/// Single authoritative helper for activating 3D transform gizmos from either the Inspector
/// sidebar or the top-right Viewport HUD. Clears `free_view`, `render_preview`, and any
/// conflicting paint/sculpt/weight-paint authoring modes.
pub fn activate_transform_gizmo(
    scene: &mut SceneState,
    show_viewport_gizmo: &mut bool,
    free_view: &mut bool,
    render_preview: &mut bool,
    interaction_tool: &mut ViewportInteractionTool,
) {
    *show_viewport_gizmo = true;
    *free_view = false;
    *render_preview = false;
    *interaction_tool = ViewportInteractionTool::Select;
    scene.lowpoly_paint_mode = false;
    scene.sculpt_mode = false;
    scene.weight_paint_mode = false;
}

/// Resolves the authoritative 3D Transform Gizmo world anchor (`G4`):
/// - In Low-Poly Edit Mode (`UX3`): centroid of selected sub-elements (`None` if 0 selected).
/// - For a `Group` node with visible children: center of the aggregated child world bounds.
/// - Otherwise: world origin of the visible `selected_node`.
pub fn active_gizmo_world_origin(scene: &SceneState) -> Option<glam::Vec3> {
    let node_id = scene.selected_node?;
    gizmo_world_origin_for_node(scene, node_id)
}

/// Cancels an in-progress scene gadget drag (Sun light, Spot/Rim target, or Showcase Camera) and restores its pre-drag state.
pub fn cancel_scene_gadget_drag(
    scene: &mut SceneState,
    showcase_camera: &mut OrbitCamera,
    scene_gadget_drag: &mut Option<SceneGadgetDrag>,
) {
    match scene_gadget_drag.take() {
        Some(SceneGadgetDrag::Sun {
            start_azimuth,
            start_elevation,
        })
        | Some(SceneGadgetDrag::SunGizmo {
            start_azimuth,
            start_elevation,
            ..
        }) => {
            scene.preview_lighting(start_azimuth, start_elevation);
        }
        Some(SceneGadgetDrag::LightTargetGizmo {
            node_id,
            start_transform,
            ..
        }) => {
            scene.preview_node_transform(node_id, start_transform);
        }
        Some(SceneGadgetDrag::Camera { start_camera })
        | Some(SceneGadgetDrag::CameraGizmo { start_camera, .. }) => {
            *showcase_camera = start_camera;
        }
        Some(SceneGadgetDrag::DecalHandle {
            node_id,
            start_transform,
            start_box_extents,
            ..
        }) => {
            scene.preview_node_transform(node_id, start_transform);
            if let Some(decal) = scene.decals.get_mut(&node_id) {
                decal.box_extents = start_box_extents;
                scene.dirty_viewport = true;
            }
        }
        None => {}
    }
}

/// Frame-level outputs returned by [`show_viewport`] (`ARP3`).
#[derive(Debug, Clone, Copy)]
pub struct ViewportFrameOutput {
    pub desired_size: (u32, u32),
    pub hover_voxel: Option<VoxelCoord>,
    pub active_gizmo_axis: Option<GizmoAxis>,
    pub placement_ghost: Option<PlacementGhost>,
    pub poly_face_handle: Option<PolyFaceHandleOverlay>,
    pub character_overlay: CharacterViewportOverlay,
}

/// Displays the offscreen wgpu viewport texture, routes 2D/3D viewport input,
/// renders the floating Zoom & Camera Preset HUD, and returns [`ViewportFrameOutput`].
#[allow(clippy::too_many_arguments)]
pub fn show_viewport(
    ctx: &egui::Context,
    texture_id: egui::TextureId,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera_3d: &mut OrbitCamera,
    camera_3d_target: &mut Option<OrbitCamera>,
    showcase_camera: &mut OrbitCamera,
    showcase_camera_target: &mut Option<OrbitCamera>,
    display_light: (f32, f32),
    camera_2d: &mut PixelCamera2D,
    pixel_drag_start: &mut Option<PixelCoord>,
    gizmo_drag: &mut Option<GizmoDragState>,
    gizmo_mode: &mut TransformGizmoMode,
    rotate_axis_mode: &mut RotateAxisMode,
    show_viewport_gizmo: &mut bool,
    scene_gadget_drag: &mut Option<SceneGadgetDrag>,
    selected_showcase_camera: &mut Option<ShowcaseCameraHandle>,
    light_gizmo_selection: &mut LightGizmoSelection,
    gadget_visibility: &mut ViewportGadgetVisibility,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
    pan_view: &mut bool,
    pan_axis_lock: &mut PanAxisLock,
    walk_view: &mut bool,
    render_preview: &mut bool,
    ui_vis: &crate::settings::UiVisibilitySettings,
    walkthrough_pointer_lock: bool,
) -> ViewportFrameOutput {
    let mut desired_size = (1, 1);
    let mut hover_voxel = None;
    let mut active_gizmo_axis = gizmo_drag
        .as_ref()
        .and_then(GizmoDragState::active_3d_axis)
        .or_else(|| scene_gadget_drag.and_then(SceneGadgetDrag::active_camera_gizmo_axis));
    let mut placement_ghost: Option<PlacementGhost> = None;
    let mut poly_face_handle: Option<PolyFaceHandleOverlay> = None;
    let mut character_overlay = CharacterViewportOverlay::default();
    let frame = Frame::NONE.fill(tokens::SURFACE).inner_margin(Margin::ZERO);

    egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
        let available = ui.available_size();
        let ppp = ctx.pixels_per_point();
        desired_size = (
            (available.x * ppp).round().max(1.0) as u32,
            (available.y * ppp).round().max(1.0) as u32,
        );

        let (rect, response) = ui.allocate_exact_size(available, Sense::click_and_drag());

        ui.painter().image(
            texture_id,
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );

        let view_locked = scene.is_view_renderer_locked();
        let is_pixel_2d = scene.active_mode == AppMode::Pixel && !view_locked;

        if (scene.active_mode != AppMode::LowPoly || view_locked)
            && matches!(
                *interaction_tool,
                ViewportInteractionTool::PlacePrimitive(_)
                    | ViewportInteractionTool::PolyTool(_)
            )
        {
            cancel_poly_tool_drag(ui.ctx(), scene);
            *interaction_tool = ViewportInteractionTool::Select;
        }
        if !matches!(*interaction_tool, ViewportInteractionTool::PolyTool(_)) || *free_view {
            cancel_poly_tool_drag(ui.ctx(), scene);
        }

        if !scene.is_mesh_edit_active()
            || view_locked
            || *free_view
            || matches!(*interaction_tool, ViewportInteractionTool::PolyTool(_))
        {
            cancel_edit_marquee(ui.ctx());
        }

        let mut at_pan_bounds = false;
        if is_pixel_2d {
            *pan_view = false;
            *pan_axis_lock = PanAxisLock::Free;
            *walk_view = false;
            *selected_showcase_camera = None;
            cancel_scene_gadget_drag(scene, showcase_camera, scene_gadget_drag);
            cancel_gizmo_drag(scene, gizmo_drag);
            active_gizmo_axis = None;
            handle_pixel_viewport_input(
                ui,
                rect,
                &response,
                scene,
                history,
                camera_2d,
                pixel_drag_start,
            );
        } else if view_locked {
            // View Renderer: 100% read-only lock — allow ONLY 3D orbit/look/zoom camera navigation.
            *pan_view = false;
            *pan_axis_lock = PanAxisLock::Free;
            *walk_view = false;
            *selected_showcase_camera = None;
            cancel_scene_gadget_drag(scene, showcase_camera, scene_gadget_drag);
            cancel_gizmo_drag(scene, gizmo_drag);
            active_gizmo_axis = None;
            if walkthrough_pointer_lock {
                draw_first_person_pointer_lock_overlay(ui, rect);
            } else {
                let scene_bounds = cached_scene_world_bounds(ui.ctx(), scene, false);
                let pan_bounds = PanBounds::from_scene_bounds(scene_bounds);
                handle_3d_viewport_input(
                    ui,
                    &response,
                    camera_3d,
                    camera_3d_target,
                    rect.height(),
                    pan_bounds,
                    PanAxisLock::Free,
                    true,
                    false,
                    true,
                );
            }
        } else {
            if !*free_view {
                *pan_view = false;
                *walk_view = false;
            }
            if *walk_view {
                *pan_view = false;
            }
            let eff_gadget_vis = effective_gadget_visibility(*gadget_visibility, *render_preview);
            if !eff_gadget_vis.camera {
                *selected_showcase_camera = None;
            }
            if !eff_gadget_vis.sun {
                light_gizmo_selection.sun_handle = None;
            }
            if *render_preview
                || !ui_vis.light_gizmos
                || selected_showcase_camera.is_some()
                || light_gizmo_selection.sun_handle.is_some()
                || light_gizmo_selection.spot_rim_target.is_some_and(|lid| {
                    scene.selected_node != Some(lid)
                        || scene_light_target_world_pos(scene, lid).is_none()
                })
            {
                light_gizmo_selection.spot_rim_target = None;
            }
            let scene_bounds = cached_scene_world_bounds(ui.ctx(), scene, gizmo_drag.is_some());
            let cam_gizmo_consumed = if !eff_gadget_vis.camera || selected_showcase_camera.is_none()
            {
                if matches!(scene_gadget_drag, Some(SceneGadgetDrag::CameraGizmo { .. })) {
                    cancel_scene_gadget_drag(scene, showcase_camera, scene_gadget_drag);
                }
                false
            } else if let Some(handle) = *selected_showcase_camera {
                handle_showcase_camera_gizmo_input(
                    rect,
                    &response,
                    camera_3d,
                    showcase_camera,
                    showcase_camera_target,
                    handle,
                    scene_gadget_drag,
                    &mut active_gizmo_axis,
                )
            } else {
                false
            };
            let sun_gizmo_consumed = if cam_gizmo_consumed
                || !eff_gadget_vis.sun
                || light_gizmo_selection.sun_handle.is_none()
            {
                if matches!(scene_gadget_drag, Some(SceneGadgetDrag::SunGizmo { .. })) {
                    cancel_scene_gadget_drag(scene, showcase_camera, scene_gadget_drag);
                }
                false
            } else if let Some(handle) = light_gizmo_selection.sun_handle {
                handle_sun_gizmo_input(
                    ui,
                    rect,
                    &response,
                    scene,
                    history,
                    camera_3d,
                    display_light,
                    scene_bounds,
                    handle,
                    scene_gadget_drag,
                    &mut active_gizmo_axis,
                )
            } else {
                false
            };
            let light_target_consumed = if cam_gizmo_consumed
                || sun_gizmo_consumed
                || *render_preview
                || !ui_vis.light_gizmos
                || selected_showcase_camera.is_some()
                || light_gizmo_selection.sun_handle.is_some()
            {
                if matches!(
                    scene_gadget_drag,
                    Some(SceneGadgetDrag::LightTargetGizmo { .. })
                ) {
                    cancel_scene_gadget_drag(scene, showcase_camera, scene_gadget_drag);
                }
                false
            } else {
                handle_scene_light_target_gizmo_input(
                    ui,
                    rect,
                    &response,
                    scene,
                    history,
                    camera_3d,
                    light_gizmo_selection,
                    scene_gadget_drag,
                    &mut active_gizmo_axis,
                )
            };
            let decal_gizmo_consumed = if cam_gizmo_consumed
                || sun_gizmo_consumed
                || light_target_consumed
                || *render_preview
                || selected_showcase_camera.is_some()
                || light_gizmo_selection.sun_handle.is_some()
                || light_gizmo_selection.spot_rim_target.is_some()
            {
                if matches!(scene_gadget_drag, Some(SceneGadgetDrag::DecalHandle { .. })) {
                    cancel_scene_gadget_drag(scene, showcase_camera, scene_gadget_drag);
                }
                false
            } else {
                handle_decal_gizmo_input(
                    ui,
                    rect,
                    &response,
                    scene,
                    history,
                    camera_3d,
                    scene_gadget_drag,
                )
            };
            let gadget_consumed = if cam_gizmo_consumed
                || sun_gizmo_consumed
                || light_target_consumed
                || decal_gizmo_consumed
            {
                true
            } else if !is_scene_gadget_interaction_enabled(
                *free_view,
                *render_preview,
                *gadget_visibility,
            ) {
                cancel_scene_gadget_drag(scene, showcase_camera, scene_gadget_drag);
                false
            } else {
                handle_scene_gadget_input(
                    ui,
                    rect,
                    &response,
                    scene,
                    history,
                    camera_3d,
                    camera_3d_target,
                    showcase_camera,
                    showcase_camera_target,
                    display_light,
                    scene_bounds,
                    scene_gadget_drag,
                    selected_showcase_camera,
                    light_gizmo_selection,
                    eff_gadget_vis,
                )
            };
            let custom_gadget_selected = selected_showcase_camera.is_some()
                || light_gizmo_selection.sun_handle.is_some()
                || light_gizmo_selection.spot_rim_target.is_some();
            let marquee_consumed = if !gadget_consumed
                && !*free_view
                && !*render_preview
                && !custom_gadget_selected
                && scene.is_mesh_edit_active()
                && !matches!(*interaction_tool, ViewportInteractionTool::PolyTool(_))
            {
                handle_edit_mode_marquee_input(ui.ctx(), rect, &response, scene, camera_3d)
            } else {
                false
            };
            let prop_ring_consumed = if !gadget_consumed
                && !marquee_consumed
                && !*free_view
                && !*render_preview
                && !custom_gadget_selected
                && scene.is_mesh_edit_active()
                && scene.proportional_edit_enabled
                && !matches!(*interaction_tool, ViewportInteractionTool::PolyTool(_))
            {
                handle_proportional_ring_gizmo_input(ui.ctx(), rect, &response, scene, camera_3d)
            } else {
                ui.ctx()
                    .data_mut(|d| d.remove_temp::<bool>(egui::Id::new(PROP_RING_DRAG_ID)));
                false
            };
            let gizmo_enabled = !custom_gadget_selected
                && !marquee_consumed
                && !prop_ring_consumed
                && is_transform_gizmo_enabled(
                    scene,
                    *interaction_tool,
                    *free_view,
                    *render_preview,
                    *show_viewport_gizmo,
                );
            let gizmo_consumed = if !gizmo_enabled || gadget_consumed {
                cancel_gizmo_drag(scene, gizmo_drag);
                if !custom_gadget_selected {
                    active_gizmo_axis = None;
                }
                false
            } else {
                handle_gizmo_drag_input(
                    rect,
                    &response,
                    scene,
                    history,
                    camera_3d,
                    gizmo_drag,
                    *gizmo_mode,
                    rotate_axis_mode,
                    &mut active_gizmo_axis,
                )
            };
            let any_gadget_consumed =
                gadget_consumed || marquee_consumed || prop_ring_consumed || gizmo_consumed;
            let allow_primary_orbit = *free_view && !any_gadget_consumed;
            let allow_scroll_zoom = !matches!(
                *interaction_tool,
                ViewportInteractionTool::PolyTool(PolyInteractiveTool::LoopCut)
            ) || *free_view;
            let pan_bounds = PanBounds::from_scene_bounds(scene_bounds);
            let active_pan_lock = if *free_view && *pan_view {
                *pan_axis_lock
            } else {
                PanAxisLock::Free
            };
            if !any_gadget_consumed {
                handle_3d_viewport_input(
                    ui,
                    &response,
                    camera_3d,
                    camera_3d_target,
                    rect.height(),
                    pan_bounds,
                    active_pan_lock,
                    allow_primary_orbit,
                    *free_view && *pan_view,
                    allow_scroll_zoom,
                );
            }
            at_pan_bounds = pan_bounds.is_at_boundary(camera_3d.target, 1e-2);

            if matches!(
                *interaction_tool,
                ViewportInteractionTool::PlacePrimitive(_)
            ) && (ui.ctx().input(|i| i.key_pressed(egui::Key::Escape))
                || (!any_gadget_consumed && response.clicked_by(egui::PointerButton::Secondary)))
            {
                *interaction_tool = ViewportInteractionTool::Select;
            }

            if !any_gadget_consumed
                && *free_view
                && *interaction_tool == ViewportInteractionTool::Select
                && response.clicked_by(egui::PointerButton::Primary)
            {
                *selected_showcase_camera = None;
                *light_gizmo_selection = LightGizmoSelection::default();
                if let Some(pointer) = response.interact_pointer_pos() {
                    let (additive, select_loop) =
                        ui.ctx().input(|i| (i.modifiers.shift, i.modifiers.alt));
                    if scene.is_mesh_edit_active() {
                        handle_edit_mode_sub_element_click(
                            scene,
                            camera_3d,
                            rect,
                            pointer,
                            additive,
                            select_loop,
                        );
                    } else {
                        let uv = [
                            (pointer.x - rect.min.x) / rect.width().max(1.0),
                            (pointer.y - rect.min.y) / rect.height().max(1.0),
                        ];
                        let aspect = rect.width() / rect.height().max(1.0);
                        let (orig, dir) = camera_3d.screen_ray(uv, aspect);
                        if let Some(badge_nid) = (!*render_preview)
                            .then(|| {
                                pick_viewport_light_or_decal_badge(
                                    scene,
                                    camera_3d,
                                    rect,
                                    pointer,
                                    ui_vis.light_gizmos,
                                )
                            })
                            .flatten()
                        {
                            if scene.selected_node != Some(badge_nid) {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::SelectNode(Some(badge_nid)),
                                );
                            }
                            scene.select_face_ui(None);
                        } else if scene.active_mode == AppMode::Character {
                            if let Some(rig) = &scene.character_rig {
                                let picked = rig.pick_bone(orig, dir, 0.16);
                                scene.select_bone_ui(picked);
                            }
                        } else if let Some((hit_nid, face_id)) =
                            pick_scene_node(scene, orig, dir, ui_vis.light_gizmos)
                        {
                            if scene.selected_node != Some(hit_nid) {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::SelectNode(Some(hit_nid)),
                                );
                            }
                            scene.select_face_ui(face_id);
                        } else {
                            scene.select_face_ui(None);
                        }
                    }
                }
            }

            if !any_gadget_consumed && !*free_view {
                if response.clicked_by(egui::PointerButton::Primary) {
                    *selected_showcase_camera = None;
                    *light_gizmo_selection = LightGizmoSelection::default();
                }
                if let ViewportInteractionTool::PlacePrimitive(kind) = *interaction_tool {
                    if let Some(pointer) = response
                        .hover_pos()
                        .or_else(|| response.interact_pointer_pos())
                    {
                        let uv = [
                            (pointer.x - rect.min.x) / rect.width().max(1.0),
                            (pointer.y - rect.min.y) / rect.height().max(1.0),
                        ];
                        let aspect = rect.width() / rect.height().max(1.0);
                        let (orig, dir) = camera_3d.screen_ray(uv, aspect);
                        if let Some(hit) = raycast_placement_point(scene, orig, dir) {
                            let half = 0.4_f32;
                            placement_ghost = Some(PlacementGhost {
                                position: hit.to_array(),
                                half_extents: [half, half, half],
                            });
                            if response.clicked_by(egui::PointerButton::Primary) {
                                place_primitive_at(ui.ctx(), scene, history, kind, hit);
                                let keep_placing = ui.ctx().input(|i| i.modifiers.shift);
                                if !keep_placing {
                                    *interaction_tool = ViewportInteractionTool::Select;
                                }
                            }
                        }
                    }
                } else if let ViewportInteractionTool::PolyTool(poly_tool) = *interaction_tool {
                    handle_poly_tool_input(
                        ui,
                        rect,
                        &response,
                        scene,
                        history,
                        camera_3d,
                        interaction_tool,
                        poly_tool,
                    );
                } else {
                    match scene.active_mode {
                        AppMode::Voxel => {
                            if *interaction_tool == ViewportInteractionTool::Edit {
                                hover_voxel =
                                    compute_hover_voxel(rect, &response, scene, camera_3d);
                                handle_voxel_sculpt_input(
                                    ui, rect, &response, scene, history, camera_3d,
                                );
                            } else if response.clicked_by(egui::PointerButton::Primary) {
                                if let Some(pointer) = response.interact_pointer_pos() {
                                    let uv = [
                                        (pointer.x - rect.min.x) / rect.width().max(1.0),
                                        (pointer.y - rect.min.y) / rect.height().max(1.0),
                                    ];
                                    let aspect = rect.width() / rect.height().max(1.0);
                                    let (orig, dir) = camera_3d.screen_ray(uv, aspect);
                                    if let Some(badge_nid) = (!*render_preview)
                                        .then(|| {
                                            pick_viewport_light_or_decal_badge(
                                                scene,
                                                camera_3d,
                                                rect,
                                                pointer,
                                                ui_vis.light_gizmos,
                                            )
                                        })
                                        .flatten()
                                    {
                                        if scene.selected_node != Some(badge_nid) {
                                            super::exec_history(
                                                ui.ctx(),
                                                history,
                                                scene,
                                                Command::SelectNode(Some(badge_nid)),
                                            );
                                        }
                                        scene.select_face_ui(None);
                                    } else if let Some((hit_nid, face_id)) =
                                        pick_scene_node(scene, orig, dir, ui_vis.light_gizmos)
                                    {
                                        if scene.selected_node != Some(hit_nid) {
                                            super::exec_history(
                                                ui.ctx(),
                                                history,
                                                scene,
                                                Command::SelectNode(Some(hit_nid)),
                                            );
                                        }
                                        scene.select_face_ui(face_id);
                                    }
                                }
                            }
                        }
                        AppMode::LowPoly => {
                            #[derive(Clone)]
                            struct SculptDragSession {
                                scene_uid: u64,
                                node_id: tessel_core::NodeId,
                                bvh: tessel_core::MeshBvh,
                                original_vertices: Vec<glam::Vec3>,
                                dirty: bool,
                            }
                            impl Default for SculptDragSession {
                                fn default() -> Self {
                                    Self {
                                        scene_uid: 0,
                                        node_id: tessel_core::NodeId(0),
                                        bvh: tessel_core::MeshBvh::default(),
                                        original_vertices: Vec::new(),
                                        dirty: false,
                                    }
                                }
                            }
                            let sculpt_session_id = egui::Id::new("lowpoly_sculpt_drag_session");
                            let is_select = *interaction_tool == ViewportInteractionTool::Select;
                            let sculpt_clicked = !is_select
                                && scene.sculpt_mode
                                && !scene.lowpoly_paint_mode
                                && response.clicked_by(egui::PointerButton::Primary);
                            let sculpt_dragging = !is_select
                                && scene.sculpt_mode
                                && !scene.lowpoly_paint_mode
                                && response.dragged_by(egui::PointerButton::Primary);
                            let sculpt_active = sculpt_clicked
                                || (sculpt_dragging && response.drag_delta().length_sq() > 0.0);
                            let paint_active = !is_select
                                && scene.lowpoly_paint_mode
                                && (response.clicked_by(egui::PointerButton::Primary)
                                    || response.dragged_by(egui::PointerButton::Primary));
                            let pick_active = (is_select
                                || (!scene.lowpoly_paint_mode && !scene.sculpt_mode))
                                && response.clicked_by(egui::PointerButton::Primary);
                            if sculpt_active || paint_active || pick_active {
                                if let Some(pointer) = response.interact_pointer_pos() {
                                    let uv = [
                                        (pointer.x - rect.min.x) / rect.width().max(1.0),
                                        (pointer.y - rect.min.y) / rect.height().max(1.0),
                                    ];
                                    let aspect = rect.width() / rect.height().max(1.0);
                                    let (orig, dir) = camera_3d.screen_ray(uv, aspect);
                                    if sculpt_active {
                                        if let Some(node_id) = scene.active_lowpoly_node() {
                                            let node_mat = scene.node_world_matrix(node_id);
                                            if let Some((inv, local_orig, local_dir)) =
                                                world_ray_to_local(node_mat, orig, dir)
                                            {
                                                let cur_uid = scene.scene_uid();
                                                let mut session = ui
                                                    .ctx()
                                                    .data_mut(|d| {
                                                        d.remove_temp::<SculptDragSession>(
                                                            sculpt_session_id,
                                                        )
                                                    })
                                                    .filter(|s| {
                                                        s.scene_uid == cur_uid
                                                            && s.node_id == node_id
                                                    });
                                                if session.is_none() {
                                                    if let Some(mesh) =
                                                        scene.lowpoly_meshes.get(&node_id)
                                                    {
                                                        session = Some(SculptDragSession {
                                                            scene_uid: cur_uid,
                                                            node_id,
                                                            bvh: tessel_core::MeshBvh::from_mesh(
                                                                mesh,
                                                            ),
                                                            original_vertices: mesh
                                                                .vertices
                                                                .clone(),
                                                            dirty: false,
                                                        });
                                                    }
                                                }
                                                if let Some(mut sess) = session {
                                                    if let Some(h) =
                                                        sess.bvh.raycast(local_orig, local_dir)
                                                    {
                                                        let d = response.drag_delta();
                                                        let scale = (camera_3d.distance * 0.004)
                                                            .max(0.002);
                                                        let cam_fwd = dir.normalize_or_zero();
                                                        let up_ref = if cam_fwd.y.abs() > 0.98 {
                                                            glam::Vec3::Z
                                                        } else {
                                                            glam::Vec3::Y
                                                        };
                                                        let cam_right = cam_fwd
                                                            .cross(up_ref)
                                                            .normalize_or_zero();
                                                        let cam_up = cam_right
                                                            .cross(cam_fwd)
                                                            .normalize_or_zero();
                                                        let world_drag = cam_right * (d.x * scale)
                                                            - cam_up * (d.y * scale);
                                                        let local_drag =
                                                            inv.transform_vector3(world_drag);
                                                        if let Some(mesh_arc) =
                                                            scene.lowpoly_meshes.get_mut(&node_id)
                                                        {
                                                            let prev =
                                                                tessel_core::apply_sculpt_stroke(
                                                                    tessel_core::LowPolyMesh::cow_mut(mesh_arc),
                                                                    tessel_core::SculptStrokeParams {
                                                                        brush: scene.sculpt_brush,
                                                                        center: h.point.to_array(),
                                                                        normal: h.normal.to_array(),
                                                                        drag_delta: local_drag
                                                                            .to_array(),
                                                                        radius: scene.sculpt_radius,
                                                                        strength: scene
                                                                            .sculpt_strength,
                                                                        mirror_x: scene
                                                                            .lowpoly_mirror_x,
                                                                        falloff: scene
                                                                            .sculpt_falloff,
                                                                    },
                                                                );
                                                            if !prev.is_empty() {
                                                                sess.dirty = true;
                                                                scene.mark_modified();
                                                            }
                                                        }
                                                    }
                                                    ui.ctx().data_mut(|d| {
                                                        d.insert_temp(sculpt_session_id, sess);
                                                    });
                                                }
                                            }
                                        }
                                    } else if paint_active {
                                        if let Some(node_id) = scene.active_lowpoly_node() {
                                            let node_mat = scene.node_world_matrix(node_id);
                                            if let Some((_, local_orig, local_dir)) =
                                                world_ray_to_local(node_mat, orig, dir)
                                            {
                                                let hit = scene
                                                    .lowpoly_meshes
                                                    .get(&node_id)
                                                    .and_then(|mesh| {
                                                        tessel_core::mesh::ops::raycast_mesh_hit(
                                                            mesh, local_orig, local_dir,
                                                        )
                                                    });
                                                if let Some(h) = hit {
                                                    let color = scene
                                                        .palette
                                                        .get(scene.active_color)
                                                        .map(|e| e.color)
                                                        .unwrap_or(tessel_core::Rgba8::rgb(
                                                            225, 226, 235,
                                                        ));
                                                    let brush = super::get_paint_brush_settings(ui.ctx());
                                                    if scene.lowpoly_mirror_x {
                                                        let mirror_uv = scene
                                                            .lowpoly_meshes
                                                            .get(&node_id)
                                                            .map(|mesh| {
                                                                let (min_b, max_b) = mesh.bounds();
                                                                let mp = glam::Vec3::new(
                                                                    -h.point.x, h.point.y,
                                                                    h.point.z,
                                                                );
                                                                let mn = glam::Vec3::new(
                                                                    -h.normal.x,
                                                                    h.normal.y,
                                                                    h.normal.z,
                                                                );
                                                                tessel_core::box_atlas_uv(
                                                                    mp, mn, min_b, max_b,
                                                                )
                                                            });
                                                        let mut cmds =
                                                            vec![Command::PaintMeshTexture {
                                                                node_id,
                                                                uv: h.uv,
                                                                radius_px: scene
                                                                    .lowpoly_brush_radius,
                                                                color,
                                                                falloff: brush.falloff,
                                                                hardness: brush.hardness,
                                                                opacity: brush.opacity,
                                                            }];
                                                        if let Some(muv) = mirror_uv {
                                                            cmds.push(Command::PaintMeshTexture {
                                                                node_id,
                                                                uv: muv,
                                                                radius_px: scene
                                                                    .lowpoly_brush_radius,
                                                                color,
                                                                falloff: brush.falloff,
                                                                hardness: brush.hardness,
                                                                opacity: brush.opacity,
                                                            });
                                                        }
                                                        super::exec_history(
                                                            ui.ctx(),
                                                            history,
                                                            scene,
                                                            Command::Transaction(cmds),
                                                        );
                                                    } else {
                                                        super::exec_history(
                                                            ui.ctx(),
                                                            history,
                                                            scene,
                                                            Command::PaintMeshTexture {
                                                                node_id,
                                                                uv: h.uv,
                                                                radius_px: scene
                                                                    .lowpoly_brush_radius,
                                                                color,
                                                                falloff: brush.falloff,
                                                                hardness: brush.hardness,
                                                                opacity: brush.opacity,
                                                            },
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    } else if scene.is_mesh_edit_active() {
                                        let (additive, select_loop) = ui
                                            .ctx()
                                            .input(|i| (i.modifiers.shift, i.modifiers.alt));
                                        handle_edit_mode_sub_element_click(
                                            scene,
                                            camera_3d,
                                            rect,
                                            pointer,
                                            additive,
                                            select_loop,
                                        );
                                    } else if let Some(badge_nid) = (!*render_preview)
                                        .then(|| {
                                            pick_viewport_light_or_decal_badge(
                                                scene,
                                                camera_3d,
                                                rect,
                                                pointer,
                                                ui_vis.light_gizmos,
                                            )
                                        })
                                        .flatten()
                                    {
                                        if scene.selected_node != Some(badge_nid) {
                                            super::exec_history(
                                                ui.ctx(),
                                                history,
                                                scene,
                                                Command::SelectNode(Some(badge_nid)),
                                            );
                                        }
                                        scene.select_face_ui(None);
                                    } else if let Some((hit_nid, face_id)) =
                                        pick_scene_node(scene, orig, dir, ui_vis.light_gizmos)
                                    {
                                        if scene.selected_node != Some(hit_nid) {
                                            super::exec_history(
                                                ui.ctx(),
                                                history,
                                                scene,
                                                Command::SelectNode(Some(hit_nid)),
                                            );
                                        }
                                        scene.select_face_ui(face_id);
                                    } else {
                                        scene.select_face_ui(None);
                                    }
                                }
                            }
                            if !sculpt_dragging {
                                if let Some(sess) = ui.ctx().data_mut(|d| {
                                    d.remove_temp::<SculptDragSession>(sculpt_session_id)
                                }) {
                                    if sess.dirty && sess.scene_uid == scene.scene_uid() {
                                        let updates: Vec<(usize, glam::Vec3)> = scene
                                            .lowpoly_meshes
                                            .get(&sess.node_id)
                                            .filter(|m| {
                                                m.vertices.len() == sess.original_vertices.len()
                                            })
                                            .map(|m| {
                                                m.vertices
                                                    .iter()
                                                    .enumerate()
                                                    .filter(|&(i, &pos)| {
                                                        pos != sess.original_vertices[i]
                                                    })
                                                    .map(|(i, &pos)| (i, pos))
                                                    .collect()
                                            })
                                            .unwrap_or_default();
                                        if !updates.is_empty() {
                                            if let Some(mesh_arc) =
                                                scene.lowpoly_meshes.get_mut(&sess.node_id)
                                            {
                                                let mesh = tessel_core::LowPolyMesh::cow_mut(mesh_arc);
                                                mesh.vertices = sess.original_vertices;
                                                mesh.mark_dirty();
                                            }
                                            super::exec_history(
                                                ui.ctx(),
                                                history,
                                                scene,
                                                Command::SetMeshVerticesBatch {
                                                    node_id: sess.node_id,
                                                    updates,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        AppMode::Character => {
                            let weight_paint_active = scene.weight_paint_mode
                                && (response.clicked_by(egui::PointerButton::Primary)
                                    || (response.dragged_by(egui::PointerButton::Primary)
                                        && response.drag_delta().length_sq() > 0.0));
                            let pick_bone_active = !scene.weight_paint_mode
                                && response.clicked_by(egui::PointerButton::Primary);
                            if weight_paint_active {
                                if let Some(pointer) = response.interact_pointer_pos() {
                                    let uv = [
                                        (pointer.x - rect.min.x) / rect.width().max(1.0),
                                        (pointer.y - rect.min.y) / rect.height().max(1.0),
                                    ];
                                    let aspect = rect.width() / rect.height().max(1.0);
                                    let (orig, dir) = camera_3d.screen_ray(uv, aspect);
                                    let target_bone = scene.selected_bone.or_else(|| {
                                        scene
                                            .character_rig
                                            .as_ref()
                                            .and_then(|r| r.bones.first().map(|b| b.id))
                                    });
                                    if let (Some(node_id), Some(bone_id)) =
                                        (scene.active_lowpoly_node(), target_bone)
                                    {
                                        let node_mat = scene.node_world_matrix(node_id);
                                        if node_mat.determinant().abs() > 1e-8 {
                                            let inv = node_mat.inverse();
                                            let local_orig = inv.transform_point3(orig);
                                            let local_dir =
                                                inv.transform_vector3(dir).normalize_or_zero();
                                            let hit = scene.lowpoly_meshes.get(&node_id).and_then(
                                                |mesh| {
                                                    tessel_core::mesh::ops::raycast_mesh_hit(
                                                        mesh, local_orig, local_dir,
                                                    )
                                                },
                                            );
                                            if let Some(h) = hit {
                                                if let Err(err) = history.execute(
                                                    scene,
                                                    Command::PaintMeshWeights {
                                                        node_id,
                                                        hit_point: h.point.to_array(),
                                                        radius: scene.weight_brush_radius,
                                                        bone_id,
                                                        strength: scene.weight_brush_strength,
                                                    },
                                                ) {
                                                    if err != tessel_core::CoreError::OutOfBounds {
                                                        tracing::warn!(
                                                            "weight paint stroke failed: {err}"
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            } else if pick_bone_active {
                                if let Some(pointer) = response.interact_pointer_pos() {
                                    let uv = [
                                        (pointer.x - rect.min.x) / rect.width().max(1.0),
                                        (pointer.y - rect.min.y) / rect.height().max(1.0),
                                    ];
                                    let aspect = rect.width() / rect.height().max(1.0);
                                    let (orig, dir) = camera_3d.screen_ray(uv, aspect);
                                    if let Some(badge_nid) = (!*render_preview)
                                        .then(|| {
                                            pick_viewport_light_or_decal_badge(
                                                scene,
                                                camera_3d,
                                                rect,
                                                pointer,
                                                ui_vis.light_gizmos,
                                            )
                                        })
                                        .flatten()
                                    {
                                        if scene.selected_node != Some(badge_nid) {
                                            super::exec_history(
                                                ui.ctx(),
                                                history,
                                                scene,
                                                Command::SelectNode(Some(badge_nid)),
                                            );
                                        }
                                        scene.select_face_ui(None);
                                    } else if let Some(rig) = &scene.character_rig {
                                        let picked = rig.pick_bone(orig, dir, 0.16);
                                        scene.select_bone_ui(picked);
                                    }
                                }
                            }
                        }
                        AppMode::Pixel => {}
                    }
                }
            }
        }

        let gizmo_world_origin = active_gizmo_world_origin(scene);
        let gizmo_visible = selected_showcase_camera.is_none()
            && light_gizmo_selection.sun_handle.is_none()
            && light_gizmo_selection.spot_rim_target.is_none()
            && is_transform_gizmo_enabled(
                scene,
                *interaction_tool,
                *free_view,
                *render_preview,
                *show_viewport_gizmo,
            )
            && gizmo_world_origin.is_some();
        let show_move_ui = gizmo_visible && *gizmo_mode == TransformGizmoMode::Move;
        let show_rotate_ui = gizmo_visible && *gizmo_mode == TransformGizmoMode::Rotate;
        let show_scale_ui = gizmo_visible && *gizmo_mode == TransformGizmoMode::Scale;

        if show_rotate_ui {
            show_rotate_axis_and_ruler_hud(
                ui,
                rect,
                rotate_axis_mode,
                gizmo_drag.as_ref().and_then(GizmoDragState::rotate_overlay),
            );
        }

        if !is_pixel_2d && !*render_preview && !view_locked {
            if scene.is_mesh_edit_active() {
                draw_edit_mode_sub_element_overlay(ui, rect, scene, camera_3d);
                if scene.proportional_edit_enabled {
                    draw_proportional_ring_gizmo_overlay(ui, rect, scene, camera_3d);
                }
                draw_edit_mode_marquee_overlay(ui, rect);
            }
            if let ViewportInteractionTool::PolyTool(poly_tool) = *interaction_tool {
                if !*free_view {
                    poly_face_handle =
                        compute_active_poly_face_handle(ui.ctx(), scene, poly_tool);
                    draw_poly_tool_overlay(
                        ui,
                        rect,
                        &response,
                        scene,
                        camera_3d,
                        poly_tool,
                        poly_face_handle,
                    );
                }
            }
            let selected_bounds = scene.selected_node.and_then(|id| {
                if gizmo_drag.is_some() {
                    return selected_node_world_bounds(scene, id);
                }
                let cache_key = (
                    scene.scene_uid(),
                    id,
                    scene.revision,
                    rig_bounds_cache_key(scene),
                );
                let cache_id = egui::Id::new("tessel_selected_bounds_cache");
                if let Some((cached_key, cached_bounds)) = ui.ctx().data(|d| {
                    d.get_temp::<(
                        (u64, NodeId, u64, (usize, u32, u32)),
                        Option<(glam::Vec3, glam::Vec3)>,
                    )>(cache_id)
                }) {
                    if cached_key == cache_key {
                        return cached_bounds;
                    }
                }
                let computed = selected_node_world_bounds(scene, id);
                ui.ctx()
                    .data_mut(|d| d.insert_temp(cache_id, (cache_key, computed)));
                computed
            });
            let selected_name = scene
                .selected_node
                .and_then(|id| scene.nodes.get(&id).map(|n| n.name.as_str()));
            if !scene.is_mesh_edit_active() {
                draw_selection_brackets(ui, rect, selected_bounds, selected_name, camera_3d);
            }
            if scene.active_mode == AppMode::Character {
                character_overlay = handle_character_viewport_ik_and_overlay(
                    ui,
                    rect,
                    scene,
                    history,
                    camera_3d,
                );
            }
            if scene.scene_animation.playing {
                if let Some(cam_kf) = scene.scene_animation.active_camera_pose {
                    camera_3d.target = glam::Vec3::from_array(cam_kf.target);
                    camera_3d.yaw = cam_kf.yaw;
                    camera_3d.pitch = cam_kf.pitch.clamp(-1.52, 1.52);
                    camera_3d.set_distance(
                        cam_kf
                            .distance
                            .clamp(MIN_CAMERA_DISTANCE, MAX_CAMERA_DISTANCE),
                    );
                }
            }
            if let Some(handle) = *selected_showcase_camera {
                if gadget_visibility.camera {
                    let cam_gizmo_origin =
                        showcase_camera_handle_world_pos(showcase_camera, handle);
                    draw_move_planar_handles_overlay(
                        ui,
                        rect,
                        cam_gizmo_origin,
                        camera_3d,
                        active_gizmo_axis,
                    );
                }
            } else if let Some(light_id) = light_gizmo_selection.spot_rim_target {
                if let Some(target_origin) = scene_light_target_world_pos(scene, light_id) {
                    draw_move_planar_handles_overlay(
                        ui,
                        rect,
                        target_origin,
                        camera_3d,
                        active_gizmo_axis,
                    );
                }
            } else if light_gizmo_selection.sun_handle.is_none() {
                if let Some(world_origin) = gizmo_world_origin {
                    if show_move_ui {
                        draw_move_planar_handles_overlay(
                            ui,
                            rect,
                            world_origin,
                            camera_3d,
                            active_gizmo_axis,
                        );
                    } else if show_rotate_ui {
                        draw_floating_rotate_disc(
                            ui,
                            rect,
                            &response,
                            world_origin,
                            camera_3d,
                            gizmo_drag.as_ref().and_then(GizmoDragState::rotate_overlay),
                            *rotate_axis_mode,
                        );
                    } else if show_scale_ui {
                        draw_scale_gizmo_overlay(
                            ui,
                            rect,
                            scene,
                            world_origin,
                            camera_3d,
                            active_gizmo_axis,
                            gizmo_drag.as_ref(),
                            selected_bounds,
                        );
                    }
                }
            }
            draw_scene_light_and_decal_badges(
                ui,
                rect,
                &response,
                scene,
                camera_3d,
                light_gizmo_selection.spot_rim_target,
                ui_vis.light_gizmos,
            );
            if selected_showcase_camera.is_none()
                && light_gizmo_selection.sun_handle.is_none()
                && light_gizmo_selection.spot_rim_target.is_none()
            {
                draw_selected_decal_handles(
                    ui,
                    rect,
                    &response,
                    scene,
                    camera_3d,
                    *scene_gadget_drag,
                );
            }
        }
        if !is_pixel_2d
            && !*render_preview
            && !view_locked
            && scene.active_mode == AppMode::Voxel
            && *interaction_tool == ViewportInteractionTool::Edit
        {
            draw_voxel_tool_ghost_overlay(ui, rect, &response, scene, camera_3d, hover_voxel);
        }
        if !is_pixel_2d
            && !*render_preview
            && !view_locked
            && scene.active_mode == AppMode::LowPoly
            && scene.active_lowpoly_node().is_some()
        {
            show_lowpoly_edit_mode_bar(
                ui,
                rect,
                scene,
                history,
                interaction_tool,
                show_viewport_gizmo,
                free_view,
            );
        }
        if !is_pixel_2d && !view_locked {
            let eff_gadget_vis = effective_gadget_visibility(*gadget_visibility, *render_preview);
            let scene_bounds = cached_scene_world_bounds(ui.ctx(), scene, gizmo_drag.is_some());
            if let Some(sun_handle) = light_gizmo_selection.sun_handle {
                if eff_gadget_vis.sun {
                    let sun_gizmo_origin =
                        sun_handle_world_pos(camera_3d, display_light, scene_bounds, sun_handle);
                    draw_move_planar_handles_overlay(
                        ui,
                        rect,
                        sun_gizmo_origin,
                        camera_3d,
                        active_gizmo_axis,
                    );
                }
            }
            draw_scene_gadgets(
                ui,
                rect,
                &response,
                display_light,
                camera_3d,
                showcase_camera,
                scene_bounds,
                *scene_gadget_drag,
                *selected_showcase_camera,
                light_gizmo_selection.sun_handle,
                eff_gadget_vis,
            );
        }

        if ui_vis.viewport_hud {
            show_viewport_hud(
                ui,
                rect,
                scene,
                history,
                camera_3d,
                camera_3d_target,
                showcase_camera,
                camera_2d,
                interaction_tool,
                gizmo_mode,
                show_viewport_gizmo,
                free_view,
                pan_view,
                walk_view,
                render_preview,
                gadget_visibility,
            );
        }
        if !is_pixel_2d && !view_locked && ui_vis.camera_helper_dock {
            show_camera_helper_dock(
                ui,
                rect,
                scene,
                history,
                camera_3d,
                interaction_tool,
                free_view,
                pan_view,
                pan_axis_lock,
                walk_view,
                *render_preview,
                show_rotate_ui,
                at_pan_bounds,
                selected_showcase_camera,
            );
        }
        if !is_pixel_2d && !*render_preview && !view_locked {
            draw_camera_compass(ui, rect, camera_3d);
        }
        if super::active_tab_is_studio_workspace(ui.ctx())
            && !view_locked
            && !super::is_converter_dialog_open(ui.ctx())
            && super::has_hovered_files(ui.ctx())
        {
            draw_studio_drop_hover_overlay(ui, rect);
        }
    });

    ViewportFrameOutput {
        desired_size,
        hover_voxel,
        active_gizmo_axis,
        placement_ghost,
        poly_face_handle,
        character_overlay,
    }
}

#[derive(Debug, Clone, Copy)]
struct IkHandleDragState {
    handle: u8, // 1 = target, 2 = pole
    plane_origin: glam::Vec3,
    plane_normal: glam::Vec3,
    start_world: glam::Vec3,
    start_hit: glam::Vec3,
}

fn discover_valid_ik_chain(
    rig: &tessel_core::CharacterRig,
    prefs: &super::CharacterViewportGizmoPrefs,
) -> Option<(
    tessel_core::BoneId,
    tessel_core::BoneId,
    tessel_core::BoneId,
)> {
    if let (Some(r), Some(m), Some(e)) = (prefs.ik_root, prefs.ik_mid, prefs.ik_end) {
        if rig.bone(r).is_some()
            && rig.bone(m).and_then(|b| b.parent) == Some(r)
            && rig.bone(e).and_then(|b| b.parent) == Some(m)
        {
            return Some((r, m, e));
        }
    }
    for b in &rig.bones {
        if let Some(mid_id) = b.parent {
            if let Some(mid_b) = rig.bone(mid_id) {
                if let Some(root_id) = mid_b.parent {
                    if rig.bone(root_id).is_some() {
                        return Some((root_id, mid_id, b.id));
                    }
                }
            }
        }
    }
    None
}

/// Interactive 3D 2-Bone IK Target & Pole handle dragging + Onion Skin / Motion Trail overlay wiring (`CH-06`).
fn handle_character_viewport_ik_and_overlay(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera: &OrbitCamera,
) -> CharacterViewportOverlay {
    let mut prefs = super::character_viewport_gizmo_prefs(ui.ctx(), scene.scene_uid());
    let mut overlay = CharacterViewportOverlay {
        onion_skin_enabled: prefs.onion_skin_enabled,
        onion_frames: prefs.onion_frames.clamp(1, 3),
        motion_trail_enabled: prefs.motion_trail_enabled,
        ..Default::default()
    };

    let Some(rig) = scene.character_rig.as_ref() else {
        return overlay;
    };
    if !prefs.ik_handles_enabled {
        return overlay;
    }
    let Some((root_id, mid_id, end_id)) = discover_valid_ik_chain(rig, &prefs) else {
        return overlay;
    };

    let world_mats = rig.world_pose_matrices();
    let mid_pos = world_mats
        .get(&mid_id)
        .map(|m| m.transform_point3(glam::Vec3::ZERO));
    let end_pos = world_mats
        .get(&end_id)
        .map(|m| m.transform_point3(glam::Vec3::ZERO));

    // Auto-seed handle positions to live bone pose when chain first activates.
    if prefs.ik_root != Some(root_id)
        || prefs.ik_mid != Some(mid_id)
        || prefs.ik_end != Some(end_id)
    {
        prefs.ik_root = Some(root_id);
        prefs.ik_mid = Some(mid_id);
        prefs.ik_end = Some(end_id);
        if let Some(ep) = end_pos {
            prefs.ik_target = ep.to_array();
        }
        if let Some(mp) = mid_pos {
            prefs.ik_pole = rig
                .chain_poles
                .get(&end_id)
                .copied()
                .unwrap_or(mp + glam::Vec3::Z * 0.45)
                .to_array();
        }
        super::set_character_viewport_gizmo_prefs(ui.ctx(), scene.scene_uid(), prefs);
    }

    let target_world = glam::Vec3::from_array(prefs.ik_target);
    let pole_world = glam::Vec3::from_array(prefs.ik_pole);

    overlay.ik_target = Some(prefs.ik_target);
    overlay.ik_pole = Some(prefs.ik_pole);
    overlay.ik_mid_joint = mid_pos.map(|v| v.to_array());
    overlay.ik_end_joint = end_pos.map(|v| v.to_array());

    let drag_id = egui::Id::new(("dp5_ik_viewport_drag", scene.scene_uid()));
    let mut drag_state: Option<IkHandleDragState> = ui.ctx().data(|d| d.get_temp(drag_id));

    let painter = ui.painter().with_clip_rect(rect);
    let mut pending_solve: Option<(glam::Vec3, glam::Vec3, bool, bool, bool)> = None;

    for (handle_idx, label, world_pt, color) in [
        (
            1u8,
            "IK",
            target_world,
            egui::Color32::from_rgb(62, 232, 248),
        ),
        (
            2u8,
            "Pole",
            pole_world,
            egui::Color32::from_rgb(242, 98, 232),
        ),
    ] {
        let Some(screen_pt) = project_world_point(world_pt, camera, rect) else {
            continue;
        };
        let handle_rect = egui::Rect::from_center_size(screen_pt, egui::vec2(26.0, 20.0));
        let h_resp = ui.interact(
            handle_rect,
            ui.make_persistent_id(("dp5_ik_handle_btn", scene.scene_uid(), handle_idx)),
            Sense::click_and_drag(),
        );
        let active = h_resp.hovered()
            || h_resp.dragged()
            || drag_state.is_some_and(|d| d.handle == handle_idx);
        if active {
            overlay.ik_active_handle = handle_idx;
        }
        let fill = if active {
            egui::Color32::from_rgba_unmultiplied(255, 235, 95, 225)
        } else {
            egui::Color32::from_rgba_unmultiplied(20, 24, 30, 195)
        };
        let ink = if active { egui::Color32::BLACK } else { color };
        painter.rect_filled(handle_rect, CornerRadius::same(4), fill);
        painter.rect_stroke(
            handle_rect,
            CornerRadius::same(4),
            Stroke::new(1.2_f32, color),
            egui::StrokeKind::Inside,
        );
        painter.text(
            handle_rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::monospace(9.5),
            ink,
        );

        let aspect = rect.width().max(1.0) / rect.height().max(1.0);
        if h_resp.drag_started() {
            if let Some(pos) = h_resp.interact_pointer_pos() {
                let nx = (pos.x - rect.left()) / rect.width().max(1.0);
                let ny = (pos.y - rect.top()) / rect.height().max(1.0);
                let (ray_o, ray_d) = camera.screen_ray([nx, ny], aspect);
                let cam_fwd = (camera.target - camera.position()).normalize_or_zero();
                let plane_n = if cam_fwd.length_squared() > 1e-5 {
                    cam_fwd
                } else {
                    glam::Vec3::Z
                };
                if let Some(hit) = intersect_ray_plane(ray_o, ray_d, world_pt, plane_n) {
                    drag_state = Some(IkHandleDragState {
                        handle: handle_idx,
                        plane_origin: world_pt,
                        plane_normal: plane_n,
                        start_world: world_pt,
                        start_hit: hit,
                    });
                }
            }
        }
        if h_resp.dragged() {
            if let (Some(ds), Some(pos)) = (
                drag_state.filter(|d| d.handle == handle_idx),
                h_resp.interact_pointer_pos(),
            ) {
                let nx = (pos.x - rect.left()) / rect.width().max(1.0);
                let ny = (pos.y - rect.top()) / rect.height().max(1.0);
                let (ray_o, ray_d) = camera.screen_ray([nx, ny], aspect);
                if let Some(hit) =
                    intersect_ray_plane(ray_o, ray_d, ds.plane_origin, ds.plane_normal)
                {
                    let delta = (hit - ds.start_hit).clamp_length_max(50.0);
                    let next_pt = ds.start_world + delta;
                    if next_pt.is_finite() {
                        if handle_idx == 1 {
                            prefs.ik_target = next_pt.to_array();
                        } else {
                            prefs.ik_pole = next_pt.to_array();
                        }
                        super::set_character_viewport_gizmo_prefs(
                            ui.ctx(),
                            scene.scene_uid(),
                            prefs,
                        );
                        pending_solve = Some((
                            glam::Vec3::from_array(prefs.ik_target),
                            glam::Vec3::from_array(prefs.ik_pole),
                            true,
                            true,
                            false,
                        ));
                    }
                }
            }
        }
        if h_resp.drag_stopped() && drag_state.is_some_and(|d| d.handle == handle_idx) {
            drag_state = None;
            pending_solve = Some((
                glam::Vec3::from_array(prefs.ik_target),
                glam::Vec3::from_array(prefs.ik_pole),
                false,
                false,
                true,
            ));
        }
    }

    ui.ctx().data_mut(|d| d.insert_temp(drag_id, drag_state));

    if let Some((target, pole, changed, dragged, stopped)) = pending_solve {
        super::commit_debounced_command(
            ui.ctx(),
            egui::Id::new(("dp5_ik_viewport_solve_debounce", scene.scene_uid())),
            history,
            scene,
            changed,
            dragged,
            stopped,
            |s| {
                s.character_rig
                    .clone()
                    .map(|r| Command::SetCharacterRig { rig: Some(r) })
            },
            Command::SolveTwoBoneIk {
                root_bone: root_id,
                mid_bone: mid_id,
                end_bone: end_id,
                target,
                pole,
            },
        );
        overlay.ik_target = Some(prefs.ik_target);
        overlay.ik_pole = Some(prefs.ik_pole);
    }

    overlay
}

fn draw_first_person_pointer_lock_overlay(ui: &egui::Ui, rect: egui::Rect) {
    let painter = ui.painter().with_clip_rect(rect);
    let center = rect.center();
    let arm = 7.0_f32;
    let gap = 3.0_f32;
    let stroke = Stroke::new(
        1.5_f32,
        egui::Color32::from_rgba_unmultiplied(245, 245, 250, 210),
    );
    let shadow = Stroke::new(
        3.0_f32,
        egui::Color32::from_rgba_unmultiplied(12, 14, 18, 150),
    );
    for (a, b) in [
        (center - egui::vec2(arm, 0.0), center - egui::vec2(gap, 0.0)),
        (center + egui::vec2(gap, 0.0), center + egui::vec2(arm, 0.0)),
        (center - egui::vec2(0.0, arm), center - egui::vec2(0.0, gap)),
        (center + egui::vec2(0.0, gap), center + egui::vec2(0.0, arm)),
    ] {
        painter.line_segment([a, b], shadow);
        painter.line_segment([a, b], stroke);
    }
    if rect.width() >= 280.0 && rect.height() >= 100.0 {
        let badge_center = egui::pos2(rect.center().x, rect.min.y + 22.0);
        let badge_rect = egui::Rect::from_center_size(badge_center, egui::vec2(266.0, 22.0));
        painter.rect_filled(
            badge_rect,
            CornerRadius::same(4),
            egui::Color32::from_rgba_unmultiplied(16, 19, 25, 215),
        );
        painter.rect_stroke(
            badge_rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, tokens::PRIMARY),
            egui::StrokeKind::Inside,
        );
        painter.text(
            badge_center,
            egui::Align2::CENTER_CENTER,
            "MOUSE LOOK LOCKED · Esc or L to unlock",
            egui::FontId::monospace(10.0),
            tokens::ON_SURFACE,
        );
    }
}

fn draw_studio_drop_hover_overlay(ui: &egui::Ui, rect: egui::Rect) {
    let painter = ui.painter_at(rect);
    let inset = rect.shrink(6.0);
    painter.rect(
        inset,
        egui::CornerRadius::same(8),
        tokens::PRIMARY.gamma_multiply(0.10),
        egui::Stroke::new(2.0_f32, tokens::PRIMARY),
        egui::StrokeKind::Inside,
    );
    let badge_text = "Drop .tessel / .glb / .obj to Import into TesselStudio";
    let galley = painter.layout_no_wrap(
        badge_text.to_string(),
        egui::FontId::proportional(13.0),
        tokens::ON_SURFACE,
    );
    let pad = egui::vec2(16.0, 9.0);
    let pill = egui::Rect::from_center_size(inset.center(), galley.size() + pad * 2.0);
    painter.rect(
        pill,
        egui::CornerRadius::same(6),
        tokens::SURFACE_HIGH.gamma_multiply(0.95),
        egui::Stroke::new(1.5_f32, tokens::PRIMARY),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        egui::pos2(
            pill.center().x - galley.size().x * 0.5,
            pill.center().y - galley.size().y * 0.5,
        ),
        galley,
        tokens::ON_SURFACE,
    );
}

fn world_ray_to_local(
    node_mat: glam::Mat4,
    orig: glam::Vec3,
    dir: glam::Vec3,
) -> Option<(glam::Mat4, glam::Vec3, glam::Vec3)> {
    let det = node_mat.determinant();
    if !det.is_finite() || det.abs() <= 1e-8 {
        return None;
    }
    let inv = node_mat.inverse();
    let local_orig = inv.transform_point3(orig);
    let local_dir = inv.transform_vector3(dir).normalize_or_zero();
    if !local_orig.is_finite() || !local_dir.is_finite() || local_dir.length_squared() < 1e-8 {
        return None;
    }
    Some((inv, local_orig, local_dir))
}

/// Raycasts a world-space ray against visible scene meshes/voxels and falls back to the `y = 0` ground plane.
pub fn raycast_placement_point(
    scene: &SceneState,
    orig: glam::Vec3,
    dir: glam::Vec3,
) -> Option<glam::Vec3> {
    let dir = dir.normalize_or_zero();
    if dir.length_squared() < 1e-8 {
        return None;
    }
    let mut best: Option<(f32, glam::Vec3)> = None;

    for (&nid, mesh) in &scene.lowpoly_meshes {
        if !node_is_effectively_visible(scene, nid) || mesh.faces.is_empty() {
            continue;
        }
        let mat = scene.node_world_matrix(nid);
        let Some((_, l_orig, l_dir)) = world_ray_to_local(mat, orig, dir) else {
            continue;
        };
        if let Some(h) = tessel_core::mesh::ops::raycast_mesh_hit(mesh, l_orig, l_dir) {
            let world_hit = mat.transform_point3(h.point);
            let dist_sq = (world_hit - orig).length_squared();
            if best.is_none_or(|(d, _)| dist_sq < d) {
                best = Some((dist_sq, world_hit));
            }
        }
    }

    for (&nid, vol) in &scene.voxel_volumes {
        if !node_is_effectively_visible(scene, nid) || vol.is_empty() {
            continue;
        }
        let mat = scene.node_world_matrix(nid);
        let Some((_, l_orig, l_dir)) = world_ray_to_local(mat, orig, dir) else {
            continue;
        };
        if let Some(hit) = voxel_ops::raycast_voxels(vol, l_orig, l_dir, scene.unit_scale, 256) {
            let s = scene.unit_scale;
            let place_c = hit.adjacent();
            let local_pt = glam::Vec3::new(
                (place_c.x as f32 + 0.5) * s,
                place_c.y as f32 * s,
                (place_c.z as f32 + 0.5) * s,
            );
            let world_hit = mat.transform_point3(local_pt);
            let dist_sq = (world_hit - orig).length_squared();
            if best.is_none_or(|(d, _)| dist_sq < d) {
                best = Some((dist_sq, world_hit));
            }
        }
    }

    if let Some((_, pt)) = best {
        return Some(pt);
    }

    // Fallback: ground plane y = 0.
    if dir.y.abs() > 1e-5 {
        let t = -orig.y / dir.y;
        if t > 0.0 && t.is_finite() {
            let p = orig + dir * t;
            if p.x.abs() <= 2048.0 && p.z.abs() <= 2048.0 {
                return Some(glam::Vec3::new(p.x, 0.0, p.z));
            }
        }
    }
    None
}

/// Ray-sphere intersection returning the nearest non-negative hit distance `t`.
pub fn intersect_ray_sphere(
    orig: glam::Vec3,
    dir: glam::Vec3,
    center: glam::Vec3,
    radius: f32,
) -> Option<f32> {
    if !radius.is_finite() || radius <= 0.0 {
        return None;
    }
    let oc = orig - center;
    let b = oc.dot(dir);
    let c = oc.length_squared() - radius * radius;
    let disc = b * b - c;
    if disc < 0.0 || !disc.is_finite() {
        return None;
    }
    let sqrt_d = disc.sqrt();
    let t0 = -b - sqrt_d;
    let t1 = -b + sqrt_d;
    if t0 >= 0.0 {
        Some(t0)
    } else if t1 >= 0.0 {
        Some(t1)
    } else {
        None
    }
}

/// Ray-AABB slab intersection returning the nearest non-negative hit distance `t`.
pub fn intersect_ray_aabb(
    orig: glam::Vec3,
    dir: glam::Vec3,
    min: glam::Vec3,
    max: glam::Vec3,
) -> Option<f32> {
    tessel_core::math::ray_aabb_distance(orig, dir, min, max, f32::INFINITY)
        .filter(|t| t.is_finite())
}

const VIEWPORT_BADGE_HIT_RADIUS_PX: f32 = 14.0;

/// Picks a visible `SceneLight` (when `include_lights` is `true`) or `DecalNode` screen-space badge (`UX2`, `ARP3`, `au-035`).
pub fn pick_viewport_light_or_decal_badge(
    scene: &SceneState,
    camera: &OrbitCamera,
    rect: egui::Rect,
    pointer: egui::Pos2,
    include_lights: bool,
) -> Option<NodeId> {
    let cam_pos = camera.position();
    let mut best: Option<(f32, f32, NodeId)> = None;

    if include_lights {
        for &light_id in scene.scene_lights.keys() {
            if !tessel_core::is_light_node_effectively_visible(scene, light_id) {
                continue;
            }
            let world_pos = tessel_core::light_node_world_matrix(scene, light_id)
                .transform_point3(glam::Vec3::ZERO);
            if let Some(sp) = project_world_point(world_pos, camera, rect) {
                let px_dist = pointer.distance(sp);
                if px_dist <= VIEWPORT_BADGE_HIT_RADIUS_PX {
                    let cam_dist_sq = (world_pos - cam_pos).length_squared();
                    if best.is_none_or(|(bp, bd, _)| {
                        px_dist < bp - 2.0 || ((px_dist - bp).abs() <= 2.0 && cam_dist_sq < bd)
                    }) {
                        best = Some((px_dist, cam_dist_sq, light_id));
                    }
                }
            }
        }
    }

    for &decal_id in scene.decals.keys() {
        if !tessel_core::is_decal_node_effectively_visible(scene, decal_id) {
            continue;
        }
        let world_pos = tessel_core::decal_node_world_matrix(scene, decal_id)
            .transform_point3(glam::Vec3::ZERO);
        if let Some(sp) = project_world_point(world_pos, camera, rect) {
            let px_dist = pointer.distance(sp);
            if px_dist <= VIEWPORT_BADGE_HIT_RADIUS_PX {
                let cam_dist_sq = (world_pos - cam_pos).length_squared();
                if best.is_none_or(|(bp, bd, _)| {
                    px_dist < bp - 2.0 || ((px_dist - bp).abs() <= 2.0 && cam_dist_sq < bd)
                }) {
                    best = Some((px_dist, cam_dist_sq, decal_id));
                }
            }
        }
    }

    best.map(|(_, _, nid)| nid)
}

/// Picks the closest visible `LowPolyMesh`, `VoxelVolume`, `SceneLight` (when `include_lights` is `true`), or `DecalNode` intersected by `(orig, dir)`.
pub fn pick_scene_node(
    scene: &SceneState,
    orig: glam::Vec3,
    dir: glam::Vec3,
    include_lights: bool,
) -> Option<(NodeId, Option<tessel_core::FaceId>)> {
    let dir = dir.normalize_or_zero();
    if dir.length_squared() < 1e-8 {
        return None;
    }
    let mut best: Option<(f32, NodeId, Option<tessel_core::FaceId>)> = None;

    for (&nid, mesh) in &scene.lowpoly_meshes {
        if !node_is_effectively_visible(scene, nid) || mesh.faces.is_empty() {
            continue;
        }
        let mat = scene.node_world_matrix(nid);
        let Some((_, l_orig, l_dir)) = world_ray_to_local(mat, orig, dir) else {
            continue;
        };
        if let Some(h) = tessel_core::mesh::ops::raycast_mesh_hit(mesh, l_orig, l_dir) {
            let world_hit = mat.transform_point3(h.point);
            let dist_sq = (world_hit - orig).length_squared();
            if best.is_none_or(|(d, _, _)| dist_sq < d) {
                best = Some((dist_sq, nid, Some(h.face_id)));
            }
        }
    }

    for (&nid, vol) in &scene.voxel_volumes {
        if !node_is_effectively_visible(scene, nid) || vol.is_empty() {
            continue;
        }
        let mat = scene.node_world_matrix(nid);
        let Some((_, l_orig, l_dir)) = world_ray_to_local(mat, orig, dir) else {
            continue;
        };
        if let Some(hit) = voxel_ops::raycast_voxels(vol, l_orig, l_dir, scene.unit_scale, 256) {
            let s = scene.unit_scale;
            let local_pt = glam::Vec3::new(
                (hit.voxel.x as f32 + 0.5) * s,
                (hit.voxel.y as f32 + 0.5) * s,
                (hit.voxel.z as f32 + 0.5) * s,
            );
            let world_hit = mat.transform_point3(local_pt);
            let dist_sq = (world_hit - orig).length_squared();
            if best.is_none_or(|(d, _, _)| dist_sq < d) {
                best = Some((dist_sq, nid, None));
            }
        }
    }

    if include_lights {
        for &light_id in scene.scene_lights.keys() {
            if !tessel_core::is_light_node_effectively_visible(scene, light_id) {
                continue;
            }
            let pos = tessel_core::light_node_world_matrix(scene, light_id)
                .transform_point3(glam::Vec3::ZERO);
            if !pos.is_finite() {
                continue;
            }
            if let Some(t) = intersect_ray_sphere(orig, dir, pos, 0.24) {
                let dist_sq = t * t;
                if best.is_none_or(|(d, _, _)| dist_sq < d) {
                    best = Some((dist_sq, light_id, None));
                }
            }
        }
    }

    for (&decal_id, decal) in &scene.decals {
        if !tessel_core::is_decal_node_effectively_visible(scene, decal_id) {
            continue;
        }
        let mat = tessel_core::decal_node_world_matrix(scene, decal_id);
        let Some((_, l_orig, l_dir)) = world_ray_to_local(mat, orig, dir) else {
            continue;
        };
        let ext = glam::Vec3::from_array(decal.box_extents).max(glam::Vec3::splat(0.04));
        if let Some(t_local) = intersect_ray_aabb(l_orig, l_dir, -ext, ext) {
            let world_hit = mat.transform_point3(l_orig + l_dir * t_local);
            let dist_sq = (world_hit - orig).length_squared();
            if best.is_none_or(|(d, _, _)| dist_sq < d) {
                best = Some((dist_sq, decal_id, None));
            }
        }
    }

    best.map(|(_, nid, fid)| (nid, fid))
}

fn place_primitive_at(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    kind: tessel_core::PrimitiveKind,
    world_pos: glam::Vec3,
) {
    let mesh = super::toolbar::build_toolbar_primitive_mesh(ctx, scene, kind, 0.8);
    let tier = super::toolbar::active_poly_tier(scene);
    let max_tris = tier.max_triangles_per_mesh();
    let tri_count = mesh.triangle_count();
    if max_tris > 0 && tri_count > max_tris {
        super::push_ui_error(
            ctx,
            format!(
                "{} primitive generates {} triangles, exceeding the {} tier limit of {} triangles per mesh. Lower segment count or upgrade the poly tier.",
                kind.label(),
                tri_count,
                tier.label(),
                max_tris
            ),
        );
        return;
    }
    let predicted_id = NodeId(scene.next_node_id());
    let import_cmd = Command::ImportLowPolyMesh {
        name: kind.label().into(),
        mesh: Box::new(mesh),
    };
    if world_pos.length_squared() > 1e-8 {
        let tx = tessel_core::Transform {
            translation: world_pos,
            ..Default::default()
        };
        super::exec_history(
            ctx,
            history,
            scene,
            Command::Transaction(vec![
                import_cmd,
                Command::SetNodeTransform {
                    node_id: predicted_id,
                    transform: tx,
                },
            ]),
        );
    } else {
        super::exec_history(ctx, history, scene, import_cmd);
    }
}

fn draw_camera_compass(ui: &egui::Ui, rect: egui::Rect, camera: &OrbitCamera) {
    let center = rect.left_bottom() + egui::vec2(44.0, -44.0);
    let radius = 26.0;
    let painter = ui.painter();

    painter.circle_filled(
        center,
        radius + 6.0,
        egui::Color32::from_rgba_unmultiplied(0x19, 0x1C, 0x22, 210),
    );
    painter.circle_stroke(
        center,
        radius + 6.0,
        Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
    );

    let view = glam::Mat4::look_at_rh(camera.position(), camera.target, glam::Vec3::Y);
    let axes = [
        ("X", glam::Vec3::X, egui::Color32::from_rgb(240, 82, 82)),
        ("Y", glam::Vec3::Y, egui::Color32::from_rgb(92, 220, 112)),
        ("Z", glam::Vec3::Z, egui::Color32::from_rgb(86, 152, 245)),
    ];

    let mut projected: Vec<(&str, glam::Vec3, egui::Color32)> = axes
        .into_iter()
        .map(|(label, dir, col)| (label, view.transform_vector3(dir), col))
        .collect();
    projected.sort_by(|a, b| a.1.z.total_cmp(&b.1.z));

    for (label, v, col) in projected {
        let end = center + egui::vec2(v.x * radius, -v.y * radius);
        painter.line_segment([center, end], Stroke::new(2.0_f32, col));
        painter.text(
            end + egui::vec2(v.x * 7.0, -v.y * 7.0),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::monospace(10.5),
            col,
        );
    }
}

const SCALE_HANDLE_HIT_RADIUS_PX: f32 = 12.0;

fn pick_scale_handle_screen(
    pos: egui::Pos2,
    world_origin: glam::Vec3,
    world_rot: glam::Quat,
    camera: &OrbitCamera,
    rect: egui::Rect,
) -> Option<GizmoAxis> {
    let axis_len = gizmo_world_axis_len(camera, world_origin);
    let mut best: Option<(GizmoAxis, f32)> = None;
    for axis in GizmoAxis::ALL {
        let tip_world = world_origin + (world_rot * axis.dir()) * axis_len;
        if let Some(tip_px) = project_world_point(tip_world, camera, rect) {
            let d = pos.distance(tip_px);
            if d <= SCALE_HANDLE_HIT_RADIUS_PX && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((axis, d));
            }
        }
    }
    best.map(|(a, _)| a)
}

fn pick_oriented_scale_shaft(
    ray_origin: glam::Vec3,
    ray_dir: glam::Vec3,
    world_origin: glam::Vec3,
    world_rot: glam::Quat,
    axis_len: f32,
    hit_tolerance: f32,
) -> Option<GizmoAxis> {
    let scale = (axis_len / GIZMO_AXIS_LEN).max(0.05);
    let mut best: Option<(GizmoAxis, f32)> = None;
    for axis in GizmoAxis::ALL {
        let dir = (world_rot * axis.dir()).normalize_or_zero();
        if let Some((t, dist)) = closest_point_on_axis(ray_origin, ray_dir, world_origin, dir) {
            if (0.08 * scale..=axis_len + 0.14 * scale).contains(&t)
                && dist <= hit_tolerance
                && best.is_none_or(|(_, bd)| dist < bd)
            {
                best = Some((axis, dist));
            }
        }
    }
    best.map(|(a, _)| a)
}

/// Computes a stable 2D screen-space drag direction and normalization length (in logical pixels)
/// for scaling along `world_axis_dir`, with a clean horizontal fallback when viewing axially.
fn scale_screen_drag_basis(
    world_origin: glam::Vec3,
    world_axis_dir: glam::Vec3,
    camera: &OrbitCamera,
    rect: egui::Rect,
) -> (egui::Vec2, f32) {
    let axis_len = gizmo_world_axis_len(camera, world_origin);
    if let (Some(o_px), Some(t_px)) = (
        project_world_point(world_origin, camera, rect),
        project_world_point(world_origin + world_axis_dir * axis_len, camera, rect),
    ) {
        let diff = t_px - o_px;
        let len = diff.length();
        if len > 6.0 && len.is_finite() {
            return (diff / len, len.max(48.0));
        }
    }
    (egui::vec2(1.0, 0.0), 96.0)
}

/// Renders crisp screen-space X/Y/Z square handles at the tips of the node's local scale axes
/// plus a live `W × H × D` / `Scale` badge (works for both Object Mode & Edit Mode sub-elements).
#[allow(clippy::too_many_arguments)]
fn draw_scale_gizmo_overlay(
    ui: &egui::Ui,
    rect: egui::Rect,
    scene: &SceneState,
    world_origin: glam::Vec3,
    camera: &OrbitCamera,
    active_axis: Option<GizmoAxis>,
    gizmo_drag: Option<&GizmoDragState>,
    selected_bounds: Option<(glam::Vec3, glam::Vec3)>,
) {
    if rect.width() <= 1.0 || rect.height() <= 1.0 || !world_origin.is_finite() {
        return;
    }
    let Some(node_id) = scene.selected_node else {
        return;
    };
    if !node_is_effectively_visible(scene, node_id) {
        return;
    }
    let Some(node) = scene.nodes.get(&node_id) else {
        return;
    };
    let world_rot = node_world_rotation(scene, node_id);
    let painter = ui.painter().with_clip_rect(rect);
    let highlight = egui::Color32::from_rgb(255, 235, 102);

    let axis_len = gizmo_world_axis_len(camera, world_origin);
    let axes = [
        (GizmoAxis::X, "X", egui::Color32::from_rgb(240, 82, 82)),
        (GizmoAxis::Y, "Y", egui::Color32::from_rgb(92, 220, 112)),
        (GizmoAxis::Z, "Z", egui::Color32::from_rgb(86, 152, 245)),
    ];
    for (axis, label, base_col) in axes {
        let tip_world = world_origin + (world_rot * axis.dir()) * axis_len;
        if let Some(tip_px) = project_world_point(tip_world, camera, rect) {
            let is_active = active_axis == Some(axis);
            let fill = if is_active { highlight } else { base_col };
            let box_size = if is_active { 12.0 } else { 10.0 };
            let handle_rect = egui::Rect::from_center_size(tip_px, egui::vec2(box_size, box_size));
            painter.rect_filled(handle_rect, CornerRadius::same(2), fill);
            painter.rect_stroke(
                handle_rect,
                CornerRadius::same(2),
                Stroke::new(1.2_f32, egui::Color32::from_rgb(20, 23, 29)),
                egui::StrokeKind::Outside,
            );
            painter.text(
                tip_px + egui::vec2(0.0, -11.0),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::monospace(9.5),
                fill,
            );
        }
    }

    let edit_active = scene.is_mesh_edit_active();
    let anchor = if edit_active {
        project_world_point(world_origin, camera, rect).map(|c| (egui::pos2(c.x, c.y + 32.0), None))
    } else {
        selected_bounds
            .and_then(|(wmin, wmax)| {
                let size = (wmax - wmin).abs();
                project_bounds_to_screen_rect(wmin, wmax, camera, rect)
                    .map(|sel| (egui::pos2(sel.center().x, sel.bottom() + 14.0), Some(size)))
            })
            .or_else(|| {
                project_world_point(world_origin, camera, rect)
                    .map(|c| (egui::pos2(c.x, c.y + 28.0), None))
            })
    };

    if let Some((raw_pos, world_size)) = anchor {
        let uniform = matches!(
            gizmo_drag,
            Some(GizmoDragState::Scale { .. } | GizmoDragState::SubElementScale(_))
        ) && ui.ctx().input(|i| i.modifiers.shift);
        let suffix = if uniform { " [Uniform]" } else { "" };
        let text = if let Some(GizmoDragState::SubElementScale(d)) = gizmo_drag {
            let s = d.current_scale;
            format!("Edit Scale {:.2}, {:.2}, {:.2}{suffix}", s.x, s.y, s.z)
        } else if edit_active {
            format!(
                "Edit Scale 1.00, 1.00, 1.00 ({} {})",
                scene
                    .mesh_selection
                    .count_for_mode(scene.mesh_sub_element_mode),
                scene.mesh_sub_element_mode.short_label()
            )
        } else {
            let s = node.transform.scale;
            match world_size {
                Some(sz) => format!(
                    "Size {:.2}×{:.2}×{:.2}m  Scale {:.2}, {:.2}, {:.2}{suffix}",
                    sz.x, sz.y, sz.z, s.x, s.y, s.z
                ),
                None => format!("Scale {:.2}, {:.2}, {:.2}{suffix}", s.x, s.y, s.z),
            }
        };
        let galley =
            painter.layout_no_wrap(text, egui::FontId::monospace(10.0), egui::Color32::WHITE);
        let pill_w = galley.size().x + 12.0;
        let pill_h = galley.size().y + 6.0;
        let half_x = (pill_w * 0.5).min(rect.width() * 0.5);
        let half_y = (pill_h * 0.5).min(rect.height() * 0.5);
        let badge_pos = egui::pos2(
            raw_pos.x.clamp(rect.left() + half_x, rect.right() - half_x),
            raw_pos.y.clamp(rect.top() + half_y, rect.bottom() - half_y),
        );
        let pill_rect = egui::Rect::from_center_size(badge_pos, egui::vec2(pill_w, pill_h));
        painter.rect_filled(
            pill_rect,
            CornerRadius::same(4),
            egui::Color32::from_rgba_unmultiplied(0x14, 0x17, 0x1D, 220),
        );
        painter.rect_stroke(
            pill_rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
            egui::StrokeKind::Inside,
        );
        painter.galley(
            pill_rect.center() - galley.size() * 0.5,
            galley,
            egui::Color32::WHITE,
        );
    }
}

/// Renders crisp semi-transparent screen-space filled quads for the Move gizmo's `XY`, `XZ`, `YZ`
/// planar drag handles over the 3D wireframe overlay (`UX1`).
fn draw_move_planar_handles_overlay(
    ui: &egui::Ui,
    rect: egui::Rect,
    world_origin: glam::Vec3,
    camera: &OrbitCamera,
    active_axis: Option<GizmoAxis>,
) {
    if rect.width() <= 1.0 || rect.height() <= 1.0 || !world_origin.is_finite() {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    let highlight = egui::Color32::from_rgb(255, 235, 102);
    let planes = [
        (
            GizmoAxis::XY,
            glam::Vec3::X,
            glam::Vec3::Y,
            egui::Color32::from_rgb(86, 152, 245),
        ),
        (
            GizmoAxis::XZ,
            glam::Vec3::X,
            glam::Vec3::Z,
            egui::Color32::from_rgb(92, 220, 112),
        ),
        (
            GizmoAxis::YZ,
            glam::Vec3::Y,
            glam::Vec3::Z,
            egui::Color32::from_rgb(240, 82, 82),
        ),
    ];

    let axis_len = gizmo_world_axis_len(camera, world_origin);
    let scale = (axis_len / GIZMO_AXIS_LEN).max(0.05);
    let p_min = GIZMO_PLANE_MIN * scale;
    let p_max = GIZMO_PLANE_MAX * scale;
    for (plane, u, v, base_col) in planes {
        let corners_3d = [
            world_origin + u * p_min + v * p_min,
            world_origin + u * p_max + v * p_min,
            world_origin + u * p_max + v * p_max,
            world_origin + u * p_min + v * p_max,
        ];
        let Some(p0) = project_world_point(corners_3d[0], camera, rect) else {
            continue;
        };
        let Some(p1) = project_world_point(corners_3d[1], camera, rect) else {
            continue;
        };
        let Some(p2) = project_world_point(corners_3d[2], camera, rect) else {
            continue;
        };
        let Some(p3) = project_world_point(corners_3d[3], camera, rect) else {
            continue;
        };
        let is_active = active_axis == Some(plane);
        let col = if is_active { highlight } else { base_col };
        let fill_alpha = if is_active { 120 } else { 48 };
        let stroke_alpha = if is_active { 245 } else { 185 };
        let fill = egui::Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), fill_alpha);
        let stroke = Stroke::new(
            if is_active { 1.8_f32 } else { 1.1_f32 },
            egui::Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), stroke_alpha),
        );
        painter.add(egui::Shape::convex_polygon(
            vec![p0, p1, p2, p3],
            fill,
            stroke,
        ));
    }
}

/// Computes the updated local `Transform` after dragging a Scale gizmo handle by normalized
/// screen distance `delta_t`. Preserves mirrored/negative scale signs and preserves exact aspect
/// ratio under `uniform` (`Shift`) clamping within `0.005..=100.0`.
pub fn compute_scale_gizmo_transform(
    start_transform: Transform,
    axis: GizmoAxis,
    delta_t: f32,
    uniform: bool,
) -> Transform {
    if !delta_t.is_finite() {
        return start_transform;
    }
    let scale_axis = |v: f32, factor: f32| -> f32 {
        let sign = if v < 0.0 { -1.0 } else { 1.0 };
        sign * (v.abs() * factor).clamp(0.005, 100.0)
    };
    let raw_factor = (1.0 + delta_t).clamp(0.05, 20.0);
    let mut out = start_transform;
    if uniform {
        let mags = [
            start_transform.scale.x.abs().max(1e-6),
            start_transform.scale.y.abs().max(1e-6),
            start_transform.scale.z.abs().max(1e-6),
        ];
        let min_f = mags.iter().map(|&m| 0.005 / m).fold(0.05_f32, f32::max);
        let max_f = mags.iter().map(|&m| 100.0 / m).fold(20.0_f32, f32::min);
        let eff_factor = if min_f <= max_f {
            raw_factor.clamp(min_f, max_f)
        } else {
            raw_factor
        };
        out.scale = glam::Vec3::new(
            scale_axis(start_transform.scale.x, eff_factor),
            scale_axis(start_transform.scale.y, eff_factor),
            scale_axis(start_transform.scale.z, eff_factor),
        );
    } else {
        match axis {
            GizmoAxis::X => out.scale.x = scale_axis(start_transform.scale.x, raw_factor),
            GizmoAxis::Y => out.scale.y = scale_axis(start_transform.scale.y, raw_factor),
            GizmoAxis::Z => out.scale.z = scale_axis(start_transform.scale.z, raw_factor),
            GizmoAxis::XY | GizmoAxis::XZ | GizmoAxis::YZ => {}
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn handle_gizmo_drag_input(
    rect: egui::Rect,
    response: &egui::Response,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera: &OrbitCamera,
    gizmo_drag: &mut Option<GizmoDragState>,
    gizmo_mode: TransformGizmoMode,
    rotate_axis_mode: &mut RotateAxisMode,
    active_axis: &mut Option<GizmoAxis>,
) -> bool {
    let Some(node_id) = scene.selected_node else {
        cancel_gizmo_drag(scene, gizmo_drag);
        *active_axis = None;
        return false;
    };
    let edit_active = scene.is_mesh_edit_active();
    if gizmo_drag.as_ref().is_some_and(|d| {
        d.node_id() != node_id || d.mode() != gizmo_mode || d.is_sub_element() != edit_active
    }) {
        cancel_gizmo_drag(scene, gizmo_drag);
        *active_axis = None;
    }
    let Some(node) = scene.nodes.get(&node_id) else {
        cancel_gizmo_drag(scene, gizmo_drag);
        *active_axis = None;
        return false;
    };
    if !node_is_effectively_visible(scene, node_id) {
        cancel_gizmo_drag(scene, gizmo_drag);
        *active_axis = None;
        return false;
    }
    let Some(world_origin) = active_gizmo_world_origin(scene) else {
        cancel_gizmo_drag(scene, gizmo_drag);
        *active_axis = None;
        return false;
    };
    let node_transform = node.transform;
    let parent_id = node.parent;
    let node_world_mat = scene.node_world_matrix(node_id);
    let node_world_rot = node_world_rotation(scene, node_id);

    // Allow unmodified X/Y/Z key press to toggle axis lock cleanly in Rotate mode.
    let axis_key_pressed = if gizmo_mode == TransformGizmoMode::Rotate {
        pressed_rotate_axis_key(&response.ctx)
    } else {
        None
    };
    if gizmo_drag.is_none() {
        if let Some(pressed_axis) = axis_key_pressed {
            *rotate_axis_mode = if *rotate_axis_mode == pressed_axis {
                RotateAxisMode::Free
            } else {
                pressed_axis
            };
        }
    }

    let pointer_ray = |pos: egui::Pos2| -> (glam::Vec3, glam::Vec3) {
        let uv = [
            (pos.x - rect.min.x) / rect.width().max(1.0),
            (pos.y - rect.min.y) / rect.height().max(1.0),
        ];
        let aspect = rect.width() / rect.height().max(1.0);
        camera.screen_ray(uv, aspect)
    };

    let gizmo_axis_len = gizmo_world_axis_len(camera, world_origin);
    let gizmo_hit_scale = (gizmo_axis_len / GIZMO_AXIS_LEN).max(0.05);

    if gizmo_drag.is_none() {
        *active_axis = match gizmo_mode {
            TransformGizmoMode::Move => response.hover_pos().and_then(|hover| {
                let (orig, dir) = pointer_ray(hover);
                pick_move_gizmo(
                    orig,
                    dir,
                    world_origin,
                    gizmo_axis_len,
                    0.14 * gizmo_hit_scale,
                )
            }),
            TransformGizmoMode::Scale => response.hover_pos().and_then(|hover| {
                pick_scale_handle_screen(hover, world_origin, node_world_rot, camera, rect).or_else(
                    || {
                        let (orig, dir) = pointer_ray(hover);
                        pick_oriented_scale_shaft(
                            orig,
                            dir,
                            world_origin,
                            node_world_rot,
                            gizmo_axis_len,
                            0.14 * gizmo_hit_scale,
                        )
                    },
                )
            }),
            TransformGizmoMode::Rotate => None,
        };
    }

    let alt_down = response.ctx.input(|i| i.modifiers.alt);

    // Plain click on any active gizmo handle without dragging is consumed by the gizmo
    // so it does not leak through to object / face / sub-element picking behind it.
    if gizmo_drag.is_none() && !alt_down && response.clicked_by(egui::PointerButton::Primary) {
        if let Some(pos) = response.interact_pointer_pos() {
            let hit = match gizmo_mode {
                TransformGizmoMode::Rotate => project_world_point(world_origin, camera, rect)
                    .is_some_and(|c| pos.distance(c) <= ROTATE_DISC_RADIUS_PX),
                TransformGizmoMode::Scale => {
                    pick_scale_handle_screen(pos, world_origin, node_world_rot, camera, rect)
                        .is_some()
                        || {
                            let (orig, dir) = pointer_ray(pos);
                            pick_oriented_scale_shaft(
                                orig,
                                dir,
                                world_origin,
                                node_world_rot,
                                gizmo_axis_len,
                                0.16 * gizmo_hit_scale,
                            )
                            .is_some()
                        }
                }
                TransformGizmoMode::Move => {
                    let (orig, dir) = pointer_ray(pos);
                    pick_move_gizmo(
                        orig,
                        dir,
                        world_origin,
                        gizmo_axis_len,
                        0.16 * gizmo_hit_scale,
                    )
                    .is_some()
                }
            };
            if hit {
                return true;
            }
        }
    }

    if !alt_down && response.drag_started_by(egui::PointerButton::Primary) {
        let start_pos = response
            .ctx
            .input(|i| i.pointer.press_origin())
            .or_else(|| response.interact_pointer_pos());
        if let Some(pos) = start_pos {
            if edit_active {
                let edit_setup = scene.lowpoly_meshes.get(&node_id).and_then(|mesh| {
                    let vertex_ids = scene
                        .mesh_selection
                        .resolved_vertex_indices(mesh, scene.mesh_sub_element_mode);
                    let local_pivot = scene
                        .mesh_selection
                        .local_centroid(mesh, scene.mesh_sub_element_mode)?;
                    if vertex_ids.is_empty() {
                        return None;
                    }
                    let falloff_radius = scene
                        .proportional_edit_enabled
                        .then(|| scene.proportional_edit_radius.clamp(0.05, 50.0));
                    let falloff_type = scene.proportional_edit_falloff;
                    let mirror_x = scene.lowpoly_mirror_x;
                    let faces = scene.mesh_selection.resolved_faces(mesh);
                    let single_face = if scene.mesh_sub_element_mode == SubElementMode::Face
                        && faces.len() == 1
                        && !mirror_x
                        && falloff_radius.is_none()
                    {
                        Some(faces[0])
                    } else {
                        None
                    };
                    Some((
                        vertex_ids,
                        mesh.vertices.clone(),
                        local_pivot,
                        single_face,
                        falloff_radius,
                        falloff_type,
                        mirror_x,
                    ))
                });
                if let Some((
                    vertex_ids,
                    initial_vertices,
                    local_pivot,
                    single_face,
                    falloff_radius,
                    falloff_type,
                    mirror_x,
                )) = edit_setup
                {
                    match gizmo_mode {
                        TransformGizmoMode::Move => {
                            let (orig, dir) = pointer_ray(pos);
                            if let Some(axis) = pick_move_gizmo(
                                orig,
                                dir,
                                world_origin,
                                gizmo_axis_len,
                                0.16 * gizmo_hit_scale,
                            ) {
                                let det = node_world_mat.determinant();
                                let node_world_inv = if det.is_finite() && det.abs() > 1e-8 {
                                    node_world_mat.inverse()
                                } else {
                                    glam::Mat4::IDENTITY
                                };
                                let start_anchor = if let Some((normal, _, _)) = axis.plane_basis()
                                {
                                    intersect_ray_plane(orig, dir, world_origin, normal)
                                        .map(|hit| (0.0_f32, hit))
                                } else {
                                    closest_point_on_axis(orig, dir, world_origin, axis.dir())
                                        .map(|(t, _)| (t, world_origin))
                                };
                                if let Some((start_t, start_plane_hit)) = start_anchor {
                                    *gizmo_drag =
                                        Some(GizmoDragState::SubElementMove(SubElementMoveDrag {
                                            node_id,
                                            axis,
                                            single_face,
                                            vertex_ids,
                                            initial_vertices,
                                            start_world_pos: world_origin,
                                            node_world_inv,
                                            start_axis_t: start_t,
                                            start_plane_hit,
                                            last_local_delta: glam::Vec3::ZERO,
                                            falloff_radius,
                                            falloff_type,
                                            mirror_x,
                                        }));
                                    *active_axis = Some(axis);
                                    return true;
                                }
                            }
                        }
                        TransformGizmoMode::Rotate => {
                            if let Some(disc_center) =
                                project_world_point(world_origin, camera, rect)
                            {
                                if pos.distance(disc_center) <= ROTATE_DISC_RADIUS_PX {
                                    let cur_pos = response.interact_pointer_pos().unwrap_or(pos);
                                    let snap = response.ctx.input(|i| i.modifiers.shift);
                                    *gizmo_drag = Some(GizmoDragState::SubElementRotate(
                                        SubElementRotateDrag {
                                            node_id,
                                            vertex_ids,
                                            anchor_vertices: initial_vertices.clone(),
                                            initial_vertices,
                                            local_pivot,
                                            start_world_pos: world_origin,
                                            node_world_rot,
                                            anchor_pointer_pos: pos,
                                            current_pointer_pos: cur_pos,
                                            rotate_axis: *rotate_axis_mode,
                                            current_delta_deg: 0.0,
                                            snap_active: snap,
                                            falloff_radius,
                                            falloff_type,
                                            mirror_x,
                                        },
                                    ));
                                    *active_axis = None;
                                    return true;
                                }
                            }
                        }
                        TransformGizmoMode::Scale => {
                            let (orig, dir) = pointer_ray(pos);
                            if let Some(axis) = pick_scale_handle_screen(
                                pos,
                                world_origin,
                                node_world_rot,
                                camera,
                                rect,
                            )
                            .or_else(|| {
                                pick_oriented_scale_shaft(
                                    orig,
                                    dir,
                                    world_origin,
                                    node_world_rot,
                                    gizmo_axis_len,
                                    0.16 * gizmo_hit_scale,
                                )
                            }) {
                                let axis_dir = (node_world_rot * axis.dir()).normalize_or_zero();
                                let (drag_dir_2d, drag_norm_px) =
                                    scale_screen_drag_basis(world_origin, axis_dir, camera, rect);
                                *gizmo_drag =
                                    Some(GizmoDragState::SubElementScale(SubElementScaleDrag {
                                        node_id,
                                        axis,
                                        vertex_ids,
                                        initial_vertices,
                                        local_pivot,
                                        start_pointer_pos: pos,
                                        drag_dir_2d,
                                        drag_norm_px,
                                        current_scale: glam::Vec3::ONE,
                                        falloff_radius,
                                        falloff_type,
                                        mirror_x,
                                    }));
                                *active_axis = Some(axis);
                                return true;
                            }
                        }
                    }
                }
            } else {
                match gizmo_mode {
                    TransformGizmoMode::Move => {
                        let (orig, dir) = pointer_ray(pos);
                        if let Some(axis) = pick_move_gizmo(
                            orig,
                            dir,
                            world_origin,
                            gizmo_axis_len,
                            0.16 * gizmo_hit_scale,
                        ) {
                            let parent_mat = parent_id
                                .map(|pid| scene.node_world_matrix(pid))
                                .unwrap_or(glam::Mat4::IDENTITY);
                            let parent_det = parent_mat.determinant();
                            let parent_world_inv =
                                if parent_det.is_finite() && parent_det.abs() > 1e-8 {
                                    parent_mat.inverse()
                                } else {
                                    glam::Mat4::IDENTITY
                                };
                            let start_anchor = if let Some((normal, _, _)) = axis.plane_basis() {
                                intersect_ray_plane(orig, dir, world_origin, normal)
                                    .map(|hit| (0.0_f32, hit))
                            } else {
                                closest_point_on_axis(orig, dir, world_origin, axis.dir())
                                    .map(|(t, _)| (t, world_origin))
                            };
                            if let Some((start_t, start_plane_hit)) = start_anchor {
                                *gizmo_drag = Some(GizmoDragState::Move {
                                    node_id,
                                    axis,
                                    start_transform: node_transform,
                                    start_world_pos: world_origin,
                                    parent_world_inv,
                                    start_axis_t: start_t,
                                    start_plane_hit,
                                });
                                *active_axis = Some(axis);
                                return true;
                            }
                        }
                    }
                    TransformGizmoMode::Rotate => {
                        if let Some(disc_center) = project_world_point(world_origin, camera, rect) {
                            if pos.distance(disc_center) <= ROTATE_DISC_RADIUS_PX {
                                let cur_pos = response.interact_pointer_pos().unwrap_or(pos);
                                let snap = response.ctx.input(|i| i.modifiers.shift);
                                let parent_world_rot = parent_world_rotation(scene, parent_id);
                                *gizmo_drag = Some(GizmoDragState::Rotate(RotateDragState {
                                    node_id,
                                    initial_transform: node_transform,
                                    anchor_transform: node_transform,
                                    start_world_pos: world_origin,
                                    parent_world_rot,
                                    anchor_pointer_pos: pos,
                                    current_pointer_pos: cur_pos,
                                    rotate_axis: *rotate_axis_mode,
                                    current_delta_deg: 0.0,
                                    snap_active: snap,
                                }));
                                *active_axis = None;
                                return true;
                            }
                        }
                    }
                    TransformGizmoMode::Scale => {
                        let (orig, dir) = pointer_ray(pos);
                        if let Some(axis) = pick_scale_handle_screen(
                            pos,
                            world_origin,
                            node_world_rot,
                            camera,
                            rect,
                        )
                        .or_else(|| {
                            pick_oriented_scale_shaft(
                                orig,
                                dir,
                                world_origin,
                                node_world_rot,
                                gizmo_axis_len,
                                0.16 * gizmo_hit_scale,
                            )
                        }) {
                            let axis_dir = (node_world_rot * axis.dir()).normalize_or_zero();
                            let (drag_dir_2d, drag_norm_px) =
                                scale_screen_drag_basis(world_origin, axis_dir, camera, rect);
                            *gizmo_drag = Some(GizmoDragState::Scale {
                                node_id,
                                axis,
                                start_transform: node_transform,
                                start_pointer_pos: pos,
                                drag_dir_2d,
                                drag_norm_px,
                            });
                            *active_axis = Some(axis);
                            return true;
                        }
                    }
                }
            }
        }
    }

    if let Some(mut drag) = gizmo_drag.take() {
        if response.ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            *gizmo_drag = Some(drag);
            cancel_gizmo_drag(scene, gizmo_drag);
            *active_axis = None;
            return true;
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                match &mut drag {
                    GizmoDragState::Move {
                        node_id,
                        axis,
                        start_transform,
                        start_world_pos,
                        parent_world_inv,
                        start_axis_t,
                        start_plane_hit,
                    } => {
                        let (orig, dir) = pointer_ray(pos);
                        if let Some(world_delta) = compute_move_gizmo_world_delta(
                            *axis,
                            orig,
                            dir,
                            *start_world_pos,
                            *start_axis_t,
                            *start_plane_hit,
                        ) {
                            let local_delta = parent_world_inv.transform_vector3(world_delta);
                            let mut preview_tx = *start_transform;
                            preview_tx.translation = start_transform.translation + local_delta;
                            scene.preview_node_transform(*node_id, preview_tx);
                        }
                    }
                    GizmoDragState::Rotate(r) => {
                        // Re-anchor cleanly on mid-drag X/Y/Z key press so there is zero jump
                        // and releasing the key never reverts the axis.
                        if let Some(pressed_axis) = axis_key_pressed {
                            let next_axis = if r.rotate_axis == pressed_axis {
                                RotateAxisMode::Free
                            } else {
                                pressed_axis
                            };
                            if let Some(cur_tx) = scene.nodes.get(&r.node_id).map(|n| n.transform) {
                                r.anchor_transform = cur_tx;
                            }
                            r.anchor_pointer_pos = pos;
                            r.rotate_axis = next_axis;
                            *rotate_axis_mode = next_axis;
                        }
                        let snap = response.ctx.input(|i| i.modifiers.shift);
                        let delta_px = pos - r.anchor_pointer_pos;
                        let (preview_tx, delta_deg) = compute_floating_rotate_transform(
                            r.anchor_transform,
                            r.parent_world_rot,
                            camera,
                            r.start_world_pos,
                            delta_px,
                            r.rotate_axis,
                            snap,
                        );
                        r.current_pointer_pos = pos;
                        r.current_delta_deg = delta_deg;
                        r.snap_active = snap;
                        scene.preview_node_transform(r.node_id, preview_tx);
                    }
                    GizmoDragState::Scale {
                        node_id,
                        axis,
                        start_transform,
                        start_pointer_pos,
                        drag_dir_2d,
                        drag_norm_px,
                    } => {
                        let delta_t = (pos - *start_pointer_pos).dot(*drag_dir_2d) / *drag_norm_px;
                        let uniform = response.ctx.input(|i| i.modifiers.shift);
                        let preview_tx = compute_scale_gizmo_transform(
                            *start_transform,
                            *axis,
                            delta_t,
                            uniform,
                        );
                        scene.preview_node_transform(*node_id, preview_tx);
                    }
                    GizmoDragState::SubElementMove(d) => {
                        if scene.proportional_edit_enabled {
                            let scroll_y = viewport_scroll_delta_y(&response.ctx);
                            if scroll_y.abs() > 0.01 {
                                let cur_r =
                                    d.falloff_radius.unwrap_or(scene.proportional_edit_radius);
                                let next_r =
                                    adjust_proportional_radius_from_scroll(cur_r, scroll_y);
                                d.falloff_radius = Some(next_r);
                                d.single_face = None;
                                scene.proportional_edit_radius = next_r;
                                scene.dirty_viewport = true;
                            }
                        }
                        let (orig, dir) = pointer_ray(pos);
                        if let Some(world_delta) = compute_move_gizmo_world_delta(
                            d.axis,
                            orig,
                            dir,
                            d.start_world_pos,
                            d.start_axis_t,
                            d.start_plane_hit,
                        ) {
                            let local_delta = d.node_world_inv.transform_vector3(world_delta);
                            if local_delta.is_finite() {
                                if let Ok((preview_verts, _, _)) =
                                    tessel_core::compute_moved_vertices_symmetric(
                                        &d.initial_vertices,
                                        &d.vertex_ids,
                                        local_delta,
                                        d.falloff_radius,
                                        d.falloff_type,
                                        d.mirror_x,
                                    )
                                {
                                    d.last_local_delta = local_delta;
                                    scene.preview_mesh_vertices(d.node_id, &preview_verts);
                                }
                            }
                        }
                    }
                    GizmoDragState::SubElementRotate(d) => {
                        if scene.proportional_edit_enabled {
                            let scroll_y = viewport_scroll_delta_y(&response.ctx);
                            if scroll_y.abs() > 0.01 {
                                let cur_r =
                                    d.falloff_radius.unwrap_or(scene.proportional_edit_radius);
                                let next_r =
                                    adjust_proportional_radius_from_scroll(cur_r, scroll_y);
                                d.falloff_radius = Some(next_r);
                                scene.proportional_edit_radius = next_r;
                                scene.dirty_viewport = true;
                            }
                        }
                        if let Some(pressed_axis) = axis_key_pressed {
                            let next_axis = if d.rotate_axis == pressed_axis {
                                RotateAxisMode::Free
                            } else {
                                pressed_axis
                            };
                            if let Some(cur_verts) = scene
                                .lowpoly_meshes
                                .get(&d.node_id)
                                .map(|m| m.vertices.clone())
                            {
                                d.anchor_vertices = cur_verts;
                            }
                            d.anchor_pointer_pos = pos;
                            d.rotate_axis = next_axis;
                            *rotate_axis_mode = next_axis;
                        }
                        let snap = response.ctx.input(|i| i.modifiers.shift);
                        let delta_px = pos - d.anchor_pointer_pos;
                        let (world_delta, delta_deg) = compute_floating_rotate_world_delta(
                            camera,
                            d.start_world_pos,
                            delta_px,
                            d.rotate_axis,
                            snap,
                        );
                        let local_rot =
                            d.node_world_rot.conjugate() * world_delta * d.node_world_rot;
                        d.current_pointer_pos = pos;
                        d.current_delta_deg = delta_deg;
                        d.snap_active = snap;
                        if let Ok((preview_verts, _, _)) =
                            tessel_core::compute_transformed_vertices_symmetric(
                                &d.anchor_vertices,
                                &d.vertex_ids,
                                d.local_pivot,
                                local_rot,
                                glam::Vec3::ONE,
                                d.falloff_radius,
                                d.falloff_type,
                                d.mirror_x,
                            )
                        {
                            scene.preview_mesh_vertices(d.node_id, &preview_verts);
                        }
                    }
                    GizmoDragState::SubElementScale(d) => {
                        if scene.proportional_edit_enabled {
                            let scroll_y = viewport_scroll_delta_y(&response.ctx);
                            if scroll_y.abs() > 0.01 {
                                let cur_r =
                                    d.falloff_radius.unwrap_or(scene.proportional_edit_radius);
                                let next_r =
                                    adjust_proportional_radius_from_scroll(cur_r, scroll_y);
                                d.falloff_radius = Some(next_r);
                                scene.proportional_edit_radius = next_r;
                                scene.dirty_viewport = true;
                            }
                        }
                        let delta_t =
                            (pos - d.start_pointer_pos).dot(d.drag_dir_2d) / d.drag_norm_px;
                        let uniform = response.ctx.input(|i| i.modifiers.shift);
                        let factor = (1.0 + delta_t).clamp(0.05, 20.0);
                        let scale_vec = if uniform {
                            glam::Vec3::splat(factor)
                        } else {
                            match d.axis {
                                GizmoAxis::X => glam::Vec3::new(factor, 1.0, 1.0),
                                GizmoAxis::Y => glam::Vec3::new(1.0, factor, 1.0),
                                GizmoAxis::Z => glam::Vec3::new(1.0, 1.0, factor),
                                GizmoAxis::XY | GizmoAxis::XZ | GizmoAxis::YZ => glam::Vec3::ONE,
                            }
                        };
                        d.current_scale = scale_vec;
                        if let Ok((preview_verts, _, _)) =
                            tessel_core::compute_transformed_vertices_symmetric(
                                &d.initial_vertices,
                                &d.vertex_ids,
                                d.local_pivot,
                                glam::Quat::IDENTITY,
                                scale_vec,
                                d.falloff_radius,
                                d.falloff_type,
                                d.mirror_x,
                            )
                        {
                            scene.preview_mesh_vertices(d.node_id, &preview_verts);
                        }
                    }
                }
            }
            *gizmo_drag = Some(drag);
            return true;
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            match drag {
                GizmoDragState::Move {
                    node_id,
                    start_transform,
                    ..
                }
                | GizmoDragState::Scale {
                    node_id,
                    start_transform,
                    ..
                } => {
                    if let Some(final_tx) = scene.nodes.get(&node_id).map(|n| n.transform) {
                        scene.preview_node_transform(node_id, start_transform);
                        if transform_differs(final_tx, start_transform) {
                            super::exec_history(
                                &response.ctx,
                                history,
                                scene,
                                Command::SetNodeTransform {
                                    node_id,
                                    transform: final_tx,
                                },
                            );
                        }
                    }
                }
                GizmoDragState::Rotate(r) => {
                    if let Some(final_tx) = scene.nodes.get(&r.node_id).map(|n| n.transform) {
                        scene.preview_node_transform(r.node_id, r.initial_transform);
                        if transform_differs(final_tx, r.initial_transform) {
                            super::exec_history(
                                &response.ctx,
                                history,
                                scene,
                                Command::SetNodeTransform {
                                    node_id: r.node_id,
                                    transform: final_tx,
                                },
                            );
                        }
                    }
                }
                GizmoDragState::SubElementMove(d) => {
                    scene.preview_mesh_vertices(d.node_id, &d.initial_vertices);
                    if d.last_local_delta.is_finite() && d.last_local_delta.length_squared() > 1e-10
                    {
                        let cmd = if let Some(face_id) = d.single_face {
                            Command::TranslateMeshFace {
                                node_id: d.node_id,
                                face_id,
                                delta: d.last_local_delta,
                            }
                        } else {
                            Command::MoveMeshVertices {
                                node_id: d.node_id,
                                vertex_ids: d.vertex_ids,
                                delta: d.last_local_delta,
                                falloff_radius: d.falloff_radius,
                                falloff_type: d.falloff_type,
                                mirror_x: d.mirror_x,
                            }
                        };
                        super::exec_history(&response.ctx, history, scene, cmd);
                    }
                }
                GizmoDragState::SubElementRotate(d) => {
                    let final_verts = scene
                        .lowpoly_meshes
                        .get(&d.node_id)
                        .map(|m| m.vertices.clone());
                    scene.preview_mesh_vertices(d.node_id, &d.initial_vertices);
                    if let Some(after) = final_verts {
                        let updates =
                            tessel_core::compute_mesh_vertex_updates(&d.initial_vertices, &after);
                        if !updates.is_empty() {
                            super::exec_history(
                                &response.ctx,
                                history,
                                scene,
                                Command::SetMeshVerticesBatch {
                                    node_id: d.node_id,
                                    updates,
                                },
                            );
                        }
                    }
                }
                GizmoDragState::SubElementScale(d) => {
                    let final_verts = scene
                        .lowpoly_meshes
                        .get(&d.node_id)
                        .map(|m| m.vertices.clone());
                    scene.preview_mesh_vertices(d.node_id, &d.initial_vertices);
                    if let Some(after) = final_verts {
                        let updates =
                            tessel_core::compute_mesh_vertex_updates(&d.initial_vertices, &after);
                        if !updates.is_empty() {
                            super::exec_history(
                                &response.ctx,
                                history,
                                scene,
                                Command::SetMeshVerticesBatch {
                                    node_id: d.node_id,
                                    updates,
                                },
                            );
                        }
                    }
                }
            }
            *active_axis = None;
            return true;
        }
        // Drag was interrupted without a normal stop (e.g. focus loss or modal); restore state.
        *gizmo_drag = Some(drag);
        cancel_gizmo_drag(scene, gizmo_drag);
        *active_axis = None;
    }

    false
}

/// Computes shortest 2D Euclidean distance from `p` to segment `[a, b]` and interpolation factor `t in [0, 1]`.
pub fn dist_point_to_segment_2d(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> (f32, f32) {
    let ab = b - a;
    let len_sq = ab.length_sq();
    if !len_sq.is_finite() || len_sq <= 1e-8 {
        return (p.distance(a), 0.0);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let closest = a + ab * t;
    (p.distance(closest), t)
}

/// Picks the closest visible vertex of `node_id` within `hit_radius_px` screen pixels (`UX3`),
/// strongly preferring unoccluded front-side vertices near the camera.
pub fn pick_mesh_vertex(
    scene: &SceneState,
    node_id: NodeId,
    camera: &OrbitCamera,
    rect: egui::Rect,
    pointer: egui::Pos2,
    hit_radius_px: f32,
) -> Option<VertexId> {
    let mesh = scene.lowpoly_meshes.get(&node_id)?;
    if mesh.vertices.is_empty() || rect.width() <= 1.0 || rect.height() <= 1.0 {
        return None;
    }
    let mat = scene.node_world_matrix(node_id);
    let cam_pos = camera.position();

    // Optional surface depth reference so front-facing vertices win over occluded back vertices.
    let uv = [
        (pointer.x - rect.min.x) / rect.width().max(1.0),
        (pointer.y - rect.min.y) / rect.height().max(1.0),
    ];
    let aspect = rect.width() / rect.height().max(1.0);
    let (orig, dir) = camera.screen_ray(uv, aspect);
    let surface_depth = world_ray_to_local(mat, orig, dir)
        .and_then(|(_, lo, ld)| tessel_core::mesh::ops::raycast_mesh_hit(mesh, lo, ld))
        .map(|h| (mat.transform_point3(h.point) - cam_pos).length());

    let (bmin, bmax) = mesh.bounds();
    let depth_eps = ((bmax - bmin).length() * 0.08).clamp(0.04, 0.5);

    let mut best_front: Option<(f32, f32, VertexId)> = None;
    let mut best_any: Option<(f32, f32, VertexId)> = None;

    for (vi, &lv) in mesh.vertices.iter().enumerate() {
        let wp = mat.transform_point3(lv);
        let Some(sp) = project_world_point(wp, camera, rect) else {
            continue;
        };
        let px_dist = pointer.distance(sp);
        if px_dist > hit_radius_px {
            continue;
        }
        let cam_dist = (wp - cam_pos).length();
        let is_better = |cur: Option<(f32, f32, VertexId)>| {
            cur.is_none_or(|(bp, bd, _)| {
                px_dist < bp - 2.5 || ((px_dist - bp).abs() <= 2.5 && cam_dist < bd)
            })
        };
        if is_better(best_any) {
            best_any = Some((px_dist, cam_dist, VertexId(vi)));
        }
        let unoccluded = surface_depth.is_none_or(|sd| cam_dist <= sd + depth_eps);
        if unoccluded && is_better(best_front) {
            best_front = Some((px_dist, cam_dist, VertexId(vi)));
        }
    }

    best_front.or(best_any).map(|(_, _, vid)| vid)
}

/// Picks the closest visible canonical edge of `node_id` within `hit_radius_px` screen pixels (`UX3`).
pub fn pick_mesh_edge(
    scene: &SceneState,
    node_id: NodeId,
    camera: &OrbitCamera,
    rect: egui::Rect,
    pointer: egui::Pos2,
    hit_radius_px: f32,
) -> Option<EdgeId> {
    let mesh = scene.lowpoly_meshes.get(&node_id)?;
    if mesh.vertices.is_empty() || rect.width() <= 1.0 || rect.height() <= 1.0 {
        return None;
    }
    let mat = scene.node_world_matrix(node_id);
    let cam_pos = camera.position();

    let uv = [
        (pointer.x - rect.min.x) / rect.width().max(1.0),
        (pointer.y - rect.min.y) / rect.height().max(1.0),
    ];
    let aspect = rect.width() / rect.height().max(1.0);
    let (orig, dir) = camera.screen_ray(uv, aspect);
    let surface_depth = world_ray_to_local(mat, orig, dir)
        .and_then(|(_, lo, ld)| tessel_core::mesh::ops::raycast_mesh_hit(mesh, lo, ld))
        .map(|h| (mat.transform_point3(h.point) - cam_pos).length());

    let (bmin, bmax) = mesh.bounds();
    let depth_eps = ((bmax - bmin).length() * 0.08).clamp(0.04, 0.5);

    let mut best_front: Option<(f32, f32, EdgeId)> = None;
    let mut best_any: Option<(f32, f32, EdgeId)> = None;

    for edge in tessel_core::mesh_unique_edges(mesh) {
        let wp_a = mat.transform_point3(mesh.vertices[edge.0]);
        let wp_b = mat.transform_point3(mesh.vertices[edge.1]);
        let (Some(sa), Some(sb)) = (
            project_world_point(wp_a, camera, rect),
            project_world_point(wp_b, camera, rect),
        ) else {
            continue;
        };
        let (px_dist, t) = dist_point_to_segment_2d(pointer, sa, sb);
        if px_dist > hit_radius_px {
            continue;
        }
        let sample_w = wp_a.lerp(wp_b, t);
        let cam_dist = (sample_w - cam_pos).length();
        let is_better = |cur: Option<(f32, f32, EdgeId)>| {
            cur.is_none_or(|(bp, bd, _)| {
                px_dist < bp - 2.0 || ((px_dist - bp).abs() <= 2.0 && cam_dist < bd)
            })
        };
        if is_better(best_any) {
            best_any = Some((px_dist, cam_dist, edge));
        }
        let unoccluded = surface_depth.is_none_or(|sd| cam_dist <= sd + depth_eps);
        if unoccluded && is_better(best_front) {
            best_front = Some((px_dist, cam_dist, edge));
        }
    }

    best_front.or(best_any).map(|(_, _, eid)| eid)
}

/// Raycasts `node_id` in local space and returns the hit [`FaceId`] (`UX3`).
pub fn pick_mesh_face(
    scene: &SceneState,
    node_id: NodeId,
    orig: glam::Vec3,
    dir: glam::Vec3,
) -> Option<FaceId> {
    let mesh = scene.lowpoly_meshes.get(&node_id)?;
    let mat = scene.node_world_matrix(node_id);
    let (_, lo, ld) = world_ray_to_local(mat, orig, dir)?;
    tessel_core::mesh::ops::raycast_mesh_hit(mesh, lo, ld).map(|h| h.face_id)
}

/// Marquee selection mode in Low-Poly Edit Mode (`ARP3`, `au-033`, key `B`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditMarqueeMode {
    Box,
    Lasso,
}

/// Completed 2D screen-space marquee region (`Box` rectangle or `Lasso` polygon).
#[derive(Debug, Clone)]
pub enum EditMarqueeRegion {
    Box(egui::Rect),
    Lasso(Vec<egui::Pos2>),
}

const EDIT_MARQUEE_STATE_ID: &str = "tessel_arp3_edit_marquee_state";
const MAX_LASSO_POINTS: usize = 512;

#[derive(Clone)]
struct EditMarqueeSession {
    mode: EditMarqueeMode,
    dragging: bool,
    start: egui::Pos2,
    current: egui::Pos2,
    lasso_points: Vec<egui::Pos2>,
}

fn active_edit_marquee_mode(ctx: &egui::Context) -> Option<EditMarqueeMode> {
    ctx.data(|d| {
        d.get_temp::<Option<EditMarqueeSession>>(egui::Id::new(EDIT_MARQUEE_STATE_ID))
            .flatten()
            .map(|s| s.mode)
    })
}

fn set_edit_marquee_mode(ctx: &egui::Context, mode: Option<EditMarqueeMode>) {
    let id = egui::Id::new(EDIT_MARQUEE_STATE_ID);
    match mode {
        Some(m) => {
            ctx.data_mut(|d| {
                d.insert_temp(
                    id,
                    Some(EditMarqueeSession {
                        mode: m,
                        dragging: false,
                        start: egui::Pos2::ZERO,
                        current: egui::Pos2::ZERO,
                        lasso_points: Vec::new(),
                    }),
                );
            });
        }
        None => {
            ctx.data_mut(|d| d.remove_temp::<Option<EditMarqueeSession>>(id));
        }
    }
}

/// Cycles Edit Mode marquee tool (`None -> Box -> Lasso -> None`) when key `B` is pressed (`ARP3`).
pub fn cycle_edit_marquee_mode(ctx: &egui::Context) -> Option<EditMarqueeMode> {
    let next = match active_edit_marquee_mode(ctx) {
        None => Some(EditMarqueeMode::Box),
        Some(EditMarqueeMode::Box) => Some(EditMarqueeMode::Lasso),
        Some(EditMarqueeMode::Lasso) => None,
    };
    set_edit_marquee_mode(ctx, next);
    next
}

/// Cancels any armed or in-progress Edit Mode marquee selection (`ARP3`).
pub fn cancel_edit_marquee(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| {
        d.remove_temp::<Option<EditMarqueeSession>>(egui::Id::new(EDIT_MARQUEE_STATE_ID))
    })
    .flatten()
    .is_some()
}

/// Standard even-odd ray-casting test for 2D point-in-polygon (`ARP3`, `au-033`).
pub fn point_in_polygon_2d(p: egui::Pos2, poly: &[egui::Pos2]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let pi = poly[i];
        let pj = poly[j];
        let crosses_y = (pi.y > p.y) != (pj.y > p.y);
        if crosses_y {
            let denom = pj.y - pi.y;
            if denom.abs() > 1e-8 {
                let x_hit = (pj.x - pi.x) * (p.y - pi.y) / denom + pi.x;
                if p.x < x_hit {
                    inside = !inside;
                }
            }
        }
        j = i;
    }
    inside
}

fn point_in_marquee_region(p: egui::Pos2, region: &EditMarqueeRegion) -> bool {
    match region {
        EditMarqueeRegion::Box(r) => r.contains(p),
        EditMarqueeRegion::Lasso(pts) => {
            if pts.len() >= 3 {
                point_in_polygon_2d(p, pts)
            } else if pts.len() == 2 {
                egui::Rect::from_two_pos(pts[0], pts[1]).contains(p)
            } else {
                false
            }
        }
    }
}

fn segments_intersect_2d(a: egui::Pos2, b: egui::Pos2, c: egui::Pos2, d: egui::Pos2) -> bool {
    let orient = |p: egui::Pos2, q: egui::Pos2, r: egui::Pos2| -> f32 {
        (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x)
    };
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    (o1 * o2 < 0.0) && (o3 * o4 < 0.0)
}

fn segment_hits_marquee_region(sa: egui::Pos2, sb: egui::Pos2, region: &EditMarqueeRegion) -> bool {
    if point_in_marquee_region(sa, region) || point_in_marquee_region(sb, region) {
        return true;
    }
    let mid = egui::pos2((sa.x + sb.x) * 0.5, (sa.y + sb.y) * 0.5);
    if point_in_marquee_region(mid, region) {
        return true;
    }
    match region {
        EditMarqueeRegion::Box(r) => {
            let corners = [
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
            ];
            (0..4).any(|i| segments_intersect_2d(sa, sb, corners[i], corners[(i + 1) % 4]))
        }
        EditMarqueeRegion::Lasso(pts) if pts.len() >= 3 => {
            (0..pts.len()).any(|i| segments_intersect_2d(sa, sb, pts[i], pts[(i + 1) % pts.len()]))
        }
        EditMarqueeRegion::Lasso(_) => false,
    }
}

/// Applies a screen-space marquee Box or Lasso selection to the active Edit Mode mesh (`ARP3`, `au-033`).
/// - `additive == true` (`Shift`): adds hits to current selection.
/// - `subtract == true` (`Ctrl/Cmd`): removes hits from current selection.
/// - Otherwise: replaces current selection with hits.
pub fn apply_edit_mode_marquee_selection(
    scene: &mut SceneState,
    camera: &OrbitCamera,
    rect: egui::Rect,
    region: &EditMarqueeRegion,
    additive: bool,
    subtract: bool,
) -> usize {
    let Some(node_id) = scene.edit_mode_mesh_node() else {
        return 0;
    };
    let Some(mesh) = scene.lowpoly_meshes.get(&node_id).cloned() else {
        return 0;
    };
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return 0;
    }
    let mat = scene.node_world_matrix(node_id);

    let hit_count = match scene.mesh_sub_element_mode {
        SubElementMode::Vertex => {
            let mut hits = Vec::new();
            for (vi, &lv) in mesh.vertices.iter().enumerate() {
                if let Some(sp) = project_world_point(mat.transform_point3(lv), camera, rect) {
                    if point_in_marquee_region(sp, region) {
                        hits.push(VertexId(vi));
                    }
                }
            }
            let count = hits.len();
            scene.mesh_selection.edges.clear();
            scene.mesh_selection.faces.clear();
            scene.mesh_selection.active_face = None;
            if subtract {
                for v in hits {
                    scene.mesh_selection.vertices.remove(&v);
                }
            } else {
                if !additive {
                    scene.mesh_selection.vertices.clear();
                }
                for v in hits {
                    scene.mesh_selection.vertices.insert(v);
                }
            }
            count
        }
        SubElementMode::Edge => {
            let mut hits = Vec::new();
            for edge in tessel_core::mesh_unique_edges(&mesh) {
                let (Some(sa), Some(sb)) = (
                    project_world_point(mat.transform_point3(mesh.vertices[edge.0]), camera, rect),
                    project_world_point(mat.transform_point3(mesh.vertices[edge.1]), camera, rect),
                ) else {
                    continue;
                };
                if segment_hits_marquee_region(sa, sb, region) {
                    hits.push(edge);
                }
            }
            let count = hits.len();
            scene.mesh_selection.vertices.clear();
            scene.mesh_selection.faces.clear();
            scene.mesh_selection.active_face = None;
            if subtract {
                for e in hits {
                    scene.mesh_selection.edges.remove(&e);
                }
            } else {
                if !additive {
                    scene.mesh_selection.edges.clear();
                }
                for e in hits {
                    scene.mesh_selection.edges.insert(e);
                }
            }
            count
        }
        SubElementMode::Face => {
            let mut hits = Vec::new();
            for (fi, face) in mesh.faces.iter().enumerate() {
                if face.vertices.len() < 3 {
                    continue;
                }
                let mut sum = glam::Vec3::ZERO;
                let mut cnt = 0usize;
                for &vi in &face.vertices {
                    if let Some(&v) = mesh.vertices.get(vi) {
                        sum += v;
                        cnt += 1;
                    }
                }
                if cnt == 0 {
                    continue;
                }
                let centroid_w = mat.transform_point3(sum / cnt as f32);
                if let Some(sp) = project_world_point(centroid_w, camera, rect) {
                    if point_in_marquee_region(sp, region) {
                        hits.push(FaceId(fi));
                    }
                }
            }
            let count = hits.len();
            scene.mesh_selection.vertices.clear();
            scene.mesh_selection.edges.clear();
            if subtract {
                for f in hits {
                    scene.mesh_selection.faces.remove(&f);
                }
                scene.mesh_selection.active_face =
                    scene.mesh_selection.faces.iter().next_back().copied();
            } else {
                if !additive {
                    scene.mesh_selection.faces.clear();
                }
                for f in hits {
                    scene.mesh_selection.faces.insert(f);
                }
                scene.mesh_selection.active_face =
                    scene.mesh_selection.faces.iter().next_back().copied();
            }
            count
        }
    };
    scene.dirty_viewport = true;
    hit_count
}

fn handle_edit_mode_marquee_input(
    ctx: &egui::Context,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &mut SceneState,
    camera: &OrbitCamera,
) -> bool {
    let id = egui::Id::new(EDIT_MARQUEE_STATE_ID);
    let Some(mut sess) = ctx
        .data_mut(|d| d.remove_temp::<Option<EditMarqueeSession>>(id))
        .flatten()
    else {
        return false;
    };

    if response.clicked_by(egui::PointerButton::Secondary) {
        return true;
    }

    let (primary_down, alt_down, shift, ctrl_or_cmd) = ctx.input(|i| {
        (
            i.pointer.primary_down(),
            i.modifiers.alt,
            i.modifiers.shift,
            i.modifiers.ctrl || i.modifiers.command,
        )
    });

    if sess.dragging {
        if primary_down {
            if let Some(pos) = ctx
                .input(|i| i.pointer.interact_pos())
                .or_else(|| response.interact_pointer_pos())
            {
                sess.current = pos;
                if sess.mode == EditMarqueeMode::Lasso && sess.lasso_points.len() < MAX_LASSO_POINTS
                {
                    let should_push = sess
                        .lasso_points
                        .last()
                        .is_none_or(|&last| last.distance(pos) >= 4.0);
                    if should_push {
                        sess.lasso_points.push(pos);
                    }
                }
            }
            ctx.data_mut(|d| d.insert_temp(id, Some(sess)));
            return true;
        }
        // Release: commit marquee selection and disarm marquee tool.
        let region = match sess.mode {
            EditMarqueeMode::Box => {
                EditMarqueeRegion::Box(egui::Rect::from_two_pos(sess.start, sess.current))
            }
            EditMarqueeMode::Lasso => EditMarqueeRegion::Lasso(sess.lasso_points),
        };
        apply_edit_mode_marquee_selection(scene, camera, rect, &region, shift, ctrl_or_cmd);
        return true;
    }

    if !alt_down && response.drag_started_by(egui::PointerButton::Primary) {
        if let Some(start) = ctx
            .input(|i| i.pointer.press_origin())
            .or_else(|| response.interact_pointer_pos())
        {
            sess.dragging = true;
            sess.start = start;
            sess.current = response.interact_pointer_pos().unwrap_or(start);
            sess.lasso_points.clear();
            if sess.mode == EditMarqueeMode::Lasso {
                sess.lasso_points.push(start);
                if sess.current.distance(start) >= 4.0 {
                    sess.lasso_points.push(sess.current);
                }
            }
            ctx.data_mut(|d| d.insert_temp(id, Some(sess)));
            return true;
        }
    }

    ctx.data_mut(|d| d.insert_temp(id, Some(sess)));
    // Keep marquee armed; absorb plain primary clicks so marquee stays active until drag or Esc.
    response.clicked_by(egui::PointerButton::Primary)
}

fn draw_edit_mode_marquee_overlay(ui: &egui::Ui, rect: egui::Rect) {
    let Some(sess) = ui.ctx().data(|d| {
        d.get_temp::<Option<EditMarqueeSession>>(egui::Id::new(EDIT_MARQUEE_STATE_ID))
            .flatten()
    }) else {
        return;
    };
    let painter = ui.painter().with_clip_rect(rect);
    let stroke_col = egui::Color32::from_rgb(0xFF, 0xB7, 0x80);
    let fill_col = egui::Color32::from_rgba_unmultiplied(0xE5, 0x8A, 0x3C, 42);

    if sess.dragging {
        match sess.mode {
            EditMarqueeMode::Box => {
                let r = egui::Rect::from_two_pos(sess.start, sess.current);
                painter.rect_filled(r, CornerRadius::ZERO, fill_col);
                painter.rect_stroke(
                    r,
                    CornerRadius::ZERO,
                    Stroke::new(1.5_f32, stroke_col),
                    egui::StrokeKind::Inside,
                );
            }
            EditMarqueeMode::Lasso => {
                if sess.lasso_points.len() >= 2 {
                    for w in sess.lasso_points.windows(2) {
                        painter.line_segment([w[0], w[1]], Stroke::new(1.8_f32, stroke_col));
                    }
                    if let (Some(&first), Some(&last)) =
                        (sess.lasso_points.first(), sess.lasso_points.last())
                    {
                        painter.line_segment(
                            [last, first],
                            Stroke::new(
                                1.1_f32,
                                egui::Color32::from_rgba_unmultiplied(0xFF, 0xB7, 0x80, 140),
                            ),
                        );
                    }
                }
            }
        }
    }

    if rect.width() >= 260.0 && rect.height() >= 100.0 {
        let mode_lbl = match sess.mode {
            EditMarqueeMode::Box => "BOX SELECT",
            EditMarqueeMode::Lasso => "LASSO SELECT",
        };
        let badge_pos = egui::pos2(rect.center().x, rect.min.y + 44.0);
        let badge_rect = egui::Rect::from_center_size(badge_pos, egui::vec2(290.0, 22.0));
        painter.rect_filled(
            badge_rect,
            CornerRadius::same(4),
            egui::Color32::from_rgba_unmultiplied(16, 19, 25, 220),
        );
        painter.rect_stroke(
            badge_rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, tokens::PRIMARY),
            egui::StrokeKind::Inside,
        );
        painter.text(
            badge_pos,
            egui::Align2::CENTER_CENTER,
            format!("{mode_lbl} · Drag · Shift:+ · Ctrl:- · B:Switch · Esc"),
            egui::FontId::monospace(9.5),
            stroke_col,
        );
    }
}

/// Computes a connected quad/boundary edge-loop passing through `seed` in both directions (`ARP3`, `au-033`).
/// Stops cleanly at non-valence-4 interior poles or non-boundary junctions.
pub fn compute_mesh_edge_loop(mesh: &tessel_core::LowPolyMesh, seed: EdgeId) -> Vec<EdgeId> {
    let vlen = mesh.vertices.len();
    let seed = EdgeId::new(seed.0, seed.1);
    if seed.0 == seed.1 || seed.0 >= vlen || seed.1 >= vlen {
        return Vec::new();
    }
    let mut edge_faces: std::collections::BTreeMap<EdgeId, Vec<usize>> =
        std::collections::BTreeMap::new();
    let mut vert_edges: std::collections::BTreeMap<usize, Vec<EdgeId>> =
        std::collections::BTreeMap::new();
    for (fi, face) in mesh.faces.iter().enumerate() {
        let n = face.vertices.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % n];
            if a == b || a >= vlen || b >= vlen {
                continue;
            }
            let e = EdgeId::new(a, b);
            let faces = edge_faces.entry(e).or_default();
            if !faces.contains(&fi) {
                faces.push(fi);
            }
            let va = vert_edges.entry(a).or_default();
            if !va.contains(&e) {
                va.push(e);
            }
            let vb = vert_edges.entry(b).or_default();
            if !vb.contains(&e) {
                vb.push(e);
            }
        }
    }
    if !edge_faces.contains_key(&seed) {
        return Vec::new();
    }

    let next_loop_edge = |prev_v: usize, curr_v: usize| -> Option<(EdgeId, usize)> {
        let cur_edge = EdgeId::new(prev_v, curr_v);
        let cur_faces = edge_faces.get(&cur_edge)?;
        let incident = vert_edges.get(&curr_v)?;
        if cur_faces.len() == 1 {
            // Boundary loop continuation: follow the unique other boundary edge at `curr_v`.
            let boundary_candidates: Vec<EdgeId> = incident
                .iter()
                .copied()
                .filter(|&e| e != cur_edge && edge_faces.get(&e).is_some_and(|fs| fs.len() == 1))
                .collect();
            if boundary_candidates.len() == 1 {
                let ne = boundary_candidates[0];
                let next_v = if ne.0 == curr_v { ne.1 } else { ne.0 };
                return Some((ne, next_v));
            }
            return None;
        }
        // Interior quad loop continuation: require regular valence-4 vertex and pick the
        // unique incident edge that shares NO face with `cur_edge`.
        if incident.len() != 4 {
            return None;
        }
        let mut opposite: Option<EdgeId> = None;
        for &cand in incident {
            if cand == cur_edge {
                continue;
            }
            let cand_faces = edge_faces.get(&cand)?;
            let shares_face = cand_faces.iter().any(|fi| cur_faces.contains(fi));
            if !shares_face {
                if opposite.is_some() {
                    return None;
                }
                opposite = Some(cand);
            }
        }
        let ne = opposite?;
        let next_v = if ne.0 == curr_v { ne.1 } else { ne.0 };
        Some((ne, next_v))
    };

    let mut visited = std::collections::BTreeSet::new();
    visited.insert(seed);

    for (start_prev, start_curr) in [(seed.0, seed.1), (seed.1, seed.0)] {
        let mut prev_v = start_prev;
        let mut curr_v = start_curr;
        while let Some((ne, next_v)) = next_loop_edge(prev_v, curr_v) {
            if !visited.insert(ne) {
                break;
            }
            prev_v = curr_v;
            curr_v = next_v;
        }
    }

    visited.into_iter().collect()
}

/// Computes a connected quad face-loop crossing `seed` and its opposite quad edges (`ARP3`, `au-033`).
pub fn compute_mesh_face_loop(mesh: &tessel_core::LowPolyMesh, seed: EdgeId) -> Vec<FaceId> {
    let vlen = mesh.vertices.len();
    let seed = EdgeId::new(seed.0, seed.1);
    if seed.0 == seed.1 || seed.0 >= vlen || seed.1 >= vlen {
        return Vec::new();
    }
    let mut edge_faces: std::collections::BTreeMap<EdgeId, Vec<usize>> =
        std::collections::BTreeMap::new();
    for (fi, face) in mesh.faces.iter().enumerate() {
        let n = face.vertices.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % n];
            if a != b && a < vlen && b < vlen {
                let entry = edge_faces.entry(EdgeId::new(a, b)).or_default();
                if !entry.contains(&fi) {
                    entry.push(fi);
                }
            }
        }
    }
    let Some(start_faces) = edge_faces.get(&seed) else {
        return Vec::new();
    };
    let mut visited = std::collections::BTreeSet::new();
    for &start_fi in start_faces {
        let mut cur_fi = start_fi;
        let mut entry_edge = seed;
        while let Some(face) = mesh.faces.get(cur_fi) {
            if face.vertices.len() != 4 || !visited.insert(FaceId(cur_fi)) {
                break;
            }
            let mut found_k = None;
            for k in 0..4 {
                let e = EdgeId::new(face.vertices[k], face.vertices[(k + 1) % 4]);
                if e == entry_edge {
                    found_k = Some(k);
                    break;
                }
            }
            let Some(k) = found_k else {
                break;
            };
            let opp_edge = EdgeId::new(face.vertices[(k + 2) % 4], face.vertices[(k + 3) % 4]);
            let Some(adj) = edge_faces.get(&opp_edge) else {
                break;
            };
            let Some(&next_fi) = adj.iter().find(|&&fi| fi != cur_fi) else {
                break;
            };
            cur_fi = next_fi;
            entry_edge = opp_edge;
        }
    }
    visited.into_iter().collect()
}

/// Routes a primary viewport click inside Low-Poly Edit Mode to Vertex, Edge, or Face selection
/// (supporting single selection, `Shift+Click` additive toggle, and `Alt+Click` edge-loop / face-loop selection) (`UX3`, `ARP3`).
pub fn handle_edit_mode_sub_element_click(
    scene: &mut SceneState,
    camera: &OrbitCamera,
    rect: egui::Rect,
    pointer: egui::Pos2,
    additive: bool,
    select_loop: bool,
) -> bool {
    let Some(node_id) = scene.edit_mode_mesh_node() else {
        return false;
    };
    if select_loop {
        if let Some(seed_edge) = pick_mesh_edge(scene, node_id, camera, rect, pointer, 12.0) {
            let Some(mesh) = scene.lowpoly_meshes.get(&node_id).cloned() else {
                return false;
            };
            match scene.mesh_sub_element_mode {
                SubElementMode::Edge => {
                    let loop_edges = compute_mesh_edge_loop(&mesh, seed_edge);
                    if !loop_edges.is_empty() {
                        scene.mesh_selection.vertices.clear();
                        scene.mesh_selection.faces.clear();
                        scene.mesh_selection.active_face = None;
                        if additive {
                            let all_selected = loop_edges
                                .iter()
                                .all(|e| scene.mesh_selection.edges.contains(e));
                            for e in loop_edges {
                                if all_selected {
                                    scene.mesh_selection.edges.remove(&e);
                                } else {
                                    scene.mesh_selection.edges.insert(e);
                                }
                            }
                        } else {
                            scene.mesh_selection.edges.clear();
                            for e in loop_edges {
                                scene.mesh_selection.edges.insert(e);
                            }
                        }
                        scene.dirty_viewport = true;
                        return true;
                    }
                }
                SubElementMode::Vertex => {
                    let loop_edges = compute_mesh_edge_loop(&mesh, seed_edge);
                    let mut loop_verts = std::collections::BTreeSet::new();
                    for e in loop_edges {
                        loop_verts.insert(VertexId(e.0));
                        loop_verts.insert(VertexId(e.1));
                    }
                    if !loop_verts.is_empty() {
                        scene.mesh_selection.edges.clear();
                        scene.mesh_selection.faces.clear();
                        scene.mesh_selection.active_face = None;
                        if additive {
                            let all_selected = loop_verts
                                .iter()
                                .all(|v| scene.mesh_selection.vertices.contains(v));
                            for v in loop_verts {
                                if all_selected {
                                    scene.mesh_selection.vertices.remove(&v);
                                } else {
                                    scene.mesh_selection.vertices.insert(v);
                                }
                            }
                        } else {
                            scene.mesh_selection.vertices.clear();
                            for v in loop_verts {
                                scene.mesh_selection.vertices.insert(v);
                            }
                        }
                        scene.dirty_viewport = true;
                        return true;
                    }
                }
                SubElementMode::Face => {
                    let loop_faces = compute_mesh_face_loop(&mesh, seed_edge);
                    if !loop_faces.is_empty() {
                        scene.mesh_selection.vertices.clear();
                        scene.mesh_selection.edges.clear();
                        if additive {
                            let all_selected = loop_faces
                                .iter()
                                .all(|f| scene.mesh_selection.faces.contains(f));
                            for f in loop_faces {
                                if all_selected {
                                    scene.mesh_selection.faces.remove(&f);
                                } else {
                                    scene.mesh_selection.faces.insert(f);
                                }
                            }
                        } else {
                            scene.mesh_selection.faces.clear();
                            for f in loop_faces {
                                scene.mesh_selection.faces.insert(f);
                            }
                        }
                        scene.mesh_selection.active_face =
                            scene.mesh_selection.faces.iter().next_back().copied();
                        scene.dirty_viewport = true;
                        return true;
                    }
                }
            }
        }
        return false;
    }
    match scene.mesh_sub_element_mode {
        SubElementMode::Vertex => {
            if let Some(vid) = pick_mesh_vertex(scene, node_id, camera, rect, pointer, 12.0) {
                scene.select_vertex_ui(vid, additive);
                return true;
            }
        }
        SubElementMode::Edge => {
            if let Some(eid) = pick_mesh_edge(scene, node_id, camera, rect, pointer, 10.0) {
                scene.select_edge_ui(eid, additive);
                return true;
            }
        }
        SubElementMode::Face => {
            let uv = [
                (pointer.x - rect.min.x) / rect.width().max(1.0),
                (pointer.y - rect.min.y) / rect.height().max(1.0),
            ];
            let aspect = rect.width() / rect.height().max(1.0);
            let (orig, dir) = camera.screen_ray(uv, aspect);
            if let Some(fid) = pick_mesh_face(scene, node_id, orig, dir) {
                scene.select_face_multi_ui(fid, additive);
                return true;
            }
        }
    }
    if !additive {
        scene.clear_mesh_selection_ui();
    }
    false
}

/// Renders crisp Tactile Precision Studio 2D screen-space highlights for Low-Poly Edit Mode (`UX3`):
/// - `Face`: translucent Signal Amber polygon fills + crisp amber border (and soft cyan mirror hints).
/// - `Edge`: bold Signal Amber line segments + cyan mirror hints.
/// - `Vertex`: sharp 2px-radius square vertex handles (muted steel unselected, Signal Amber selected, cyan mirrors).
fn draw_edit_mode_sub_element_overlay(
    ui: &egui::Ui,
    rect: egui::Rect,
    scene: &SceneState,
    camera: &OrbitCamera,
) {
    let Some(node_id) = scene.edit_mode_mesh_node() else {
        return;
    };
    let Some(mesh) = scene.lowpoly_meshes.get(&node_id) else {
        return;
    };
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let mat = scene.node_world_matrix(node_id);
    let painter = ui.painter().with_clip_rect(rect);
    let amber = egui::Color32::from_rgb(0xE5, 0x8A, 0x3C);
    let amber_bright = egui::Color32::from_rgb(0xFF, 0xB7, 0x80);
    let amber_fill = egui::Color32::from_rgba_unmultiplied(0xE5, 0x8A, 0x3C, 76);
    let mirror_cyan = egui::Color32::from_rgb(86, 210, 245);
    let mirror_fill = egui::Color32::from_rgba_unmultiplied(86, 210, 245, 38);
    let dark_outline = egui::Color32::from_rgb(0x11, 0x13, 0x17);

    match scene.mesh_sub_element_mode {
        SubElementMode::Face => {
            let selected_faces = scene.mesh_selection.resolved_faces(mesh);
            let draw_face = |fid: FaceId, fill: egui::Color32, stroke: Stroke| {
                let Some(face) = mesh.faces.get(fid.0) else {
                    return;
                };
                if face.vertices.len() < 3 {
                    return;
                }
                let mut pts: Vec<egui::Pos2> = Vec::with_capacity(face.vertices.len());
                for &vi in &face.vertices {
                    let Some(&lv) = mesh.vertices.get(vi) else {
                        return;
                    };
                    let Some(sp) = project_world_point(mat.transform_point3(lv), camera, rect)
                    else {
                        return;
                    };
                    pts.push(sp);
                }
                // Fan triangles handle both convex and slightly non-convex quad projections cleanly.
                for k in 1..(pts.len() - 1) {
                    painter.add(egui::Shape::convex_polygon(
                        vec![pts[0], pts[k], pts[k + 1]],
                        fill,
                        Stroke::NONE,
                    ));
                }
                for i in 0..pts.len() {
                    painter.line_segment([pts[i], pts[(i + 1) % pts.len()]], stroke);
                }
            };
            for &fid in &selected_faces {
                draw_face(fid, amber_fill, Stroke::new(1.8_f32, amber_bright));
            }
            if scene.lowpoly_mirror_x {
                for &fid in &selected_faces {
                    if let Some(mfid) = tessel_core::find_mirror_x_face(mesh, fid) {
                        if !scene.mesh_selection.faces.contains(&mfid) {
                            draw_face(mfid, mirror_fill, Stroke::new(1.2_f32, mirror_cyan));
                        }
                    }
                }
            }
        }
        SubElementMode::Edge => {
            let selected_edges = scene.mesh_selection.resolved_edges(mesh);
            for edge in &selected_edges {
                let (Some(sa), Some(sb)) = (
                    project_world_point(mat.transform_point3(mesh.vertices[edge.0]), camera, rect),
                    project_world_point(mat.transform_point3(mesh.vertices[edge.1]), camera, rect),
                ) else {
                    continue;
                };
                painter.line_segment([sa, sb], Stroke::new(2.6_f32, amber));
                for pt in [sa, sb] {
                    let r = egui::Rect::from_center_size(pt, egui::vec2(5.0, 5.0));
                    painter.rect_filled(r, CornerRadius::same(1), amber_bright);
                }
            }
            if scene.lowpoly_mirror_x {
                for edge in &selected_edges {
                    if let (Some(ma), Some(mb)) = (
                        tessel_core::find_mirror_x_vertex(mesh, edge.0),
                        tessel_core::find_mirror_x_vertex(mesh, edge.1),
                    ) {
                        let me = EdgeId::new(ma, mb);
                        if ma != mb && !scene.mesh_selection.edges.contains(&me) {
                            if let (Some(sa), Some(sb)) = (
                                project_world_point(
                                    mat.transform_point3(mesh.vertices[me.0]),
                                    camera,
                                    rect,
                                ),
                                project_world_point(
                                    mat.transform_point3(mesh.vertices[me.1]),
                                    camera,
                                    rect,
                                ),
                            ) {
                                painter.line_segment([sa, sb], Stroke::new(1.6_f32, mirror_cyan));
                            }
                        }
                    }
                }
            }
        }
        SubElementMode::Vertex => {
            let max_unselected = 1_024usize;
            let stride = (mesh.vertices.len() / max_unselected).max(1);
            let unselected_fill = egui::Color32::from_rgba_unmultiplied(0xC2, 0xC6, 0xD3, 195);
            for (vi, &lv) in mesh.vertices.iter().enumerate().step_by(stride) {
                if scene.mesh_selection.vertices.contains(&VertexId(vi)) {
                    continue;
                }
                if let Some(sp) = project_world_point(mat.transform_point3(lv), camera, rect) {
                    let r = egui::Rect::from_center_size(sp, egui::vec2(4.0, 4.0));
                    painter.rect_filled(r, CornerRadius::same(1), unselected_fill);
                }
            }
            if scene.lowpoly_mirror_x {
                for &vid in &scene.mesh_selection.vertices {
                    if let Some(mi) = tessel_core::find_mirror_x_vertex(mesh, vid.0) {
                        if !scene.mesh_selection.vertices.contains(&VertexId(mi)) {
                            if let Some(sp) = project_world_point(
                                mat.transform_point3(mesh.vertices[mi]),
                                camera,
                                rect,
                            ) {
                                let r = egui::Rect::from_center_size(sp, egui::vec2(6.5, 6.5));
                                painter.rect_filled(r, CornerRadius::same(1), mirror_cyan);
                                painter.rect_stroke(
                                    r,
                                    CornerRadius::same(1),
                                    Stroke::new(1.0_f32, dark_outline),
                                    egui::StrokeKind::Outside,
                                );
                            }
                        }
                    }
                }
            }
            for &vid in &scene.mesh_selection.vertices {
                if let Some(&lv) = mesh.vertices.get(vid.0) {
                    if let Some(sp) = project_world_point(mat.transform_point3(lv), camera, rect) {
                        let r = egui::Rect::from_center_size(sp, egui::vec2(7.5, 7.5));
                        painter.rect_filled(r, CornerRadius::same(2), amber);
                        painter.rect_stroke(
                            r,
                            CornerRadius::same(2),
                            Stroke::new(1.2_f32, dark_outline),
                            egui::StrokeKind::Outside,
                        );
                    }
                }
            }
        }
    }
}

/// Top-left Low-Poly Object / Edit Mode floating switcher bar (`UX3`).
#[allow(clippy::too_many_arguments)]
fn show_lowpoly_edit_mode_bar(
    ui: &egui::Ui,
    rect: egui::Rect,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    interaction_tool: &mut ViewportInteractionTool,
    show_viewport_gizmo: &mut bool,
    free_view: &mut bool,
) {
    if rect.width() < 260.0 || rect.height() < 120.0 {
        return;
    }
    let pos = rect.left_top() + egui::vec2(10.0, 10.0);
    let edit_active = scene.is_mesh_edit_active();
    egui::Area::new(egui::Id::new("tessel_lowpoly_edit_mode_bar"))
        .fixed_pos(pos)
        .show(ui.ctx(), |ui| {
            Frame::NONE
                .fill(tokens::SURFACE_LOW)
                .stroke(Stroke::new(
                    1.0_f32,
                    if edit_active {
                        tokens::PRIMARY
                    } else {
                        tokens::OUTLINE_VARIANT
                    },
                ))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(6, 3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if ui
                            .selectable_label(!edit_active, "Object")
                            .on_hover_text("Object Mode (Tab): transform whole objects")
                            .clicked()
                        {
                            scene.set_mesh_edit_mode(MeshEditMode::Object);
                        }
                        if ui
                            .selectable_label(edit_active, "Edit")
                            .on_hover_text(
                                "Edit Mode (Tab): select & transform Vertex / Edge / Face",
                            )
                            .clicked()
                        {
                            if scene
                                .selected_node
                                .is_none_or(|id| !scene.lowpoly_meshes.contains_key(&id))
                            {
                                if let Some(nid) = scene.active_lowpoly_node() {
                                    super::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::SelectNode(Some(nid)),
                                    );
                                }
                            }
                            if scene.set_mesh_edit_mode(MeshEditMode::Edit) {
                                *interaction_tool = ViewportInteractionTool::Select;
                                *show_viewport_gizmo = true;
                                *free_view = false;
                            }
                        }

                        if edit_active {
                            ui.separator();
                            for (idx, sub_mode) in SubElementMode::ALL.into_iter().enumerate() {
                                if ui
                                    .selectable_label(
                                        scene.mesh_sub_element_mode == sub_mode,
                                        sub_mode.short_label(),
                                    )
                                    .on_hover_text(format!(
                                        "{} Mode (Key {}) — Shift+Click to multi-select",
                                        sub_mode.label(),
                                        idx + 1
                                    ))
                                    .clicked()
                                {
                                    scene.set_sub_element_mode(sub_mode);
                                }
                            }
                            ui.separator();
                            if ui
                                .selectable_label(scene.lowpoly_mirror_x, "Sym X")
                                .on_hover_text(
                                    "Live X-symmetry during sub-element gizmo transforms",
                                )
                                .clicked()
                            {
                                scene.lowpoly_mirror_x = !scene.lowpoly_mirror_x;
                                scene.dirty_viewport = true;
                            }
                            if ui
                                .selectable_label(scene.proportional_edit_enabled, "Prop")
                                .on_hover_text("Proportional Editing falloff (Key O)")
                                .clicked()
                            {
                                scene.proportional_edit_enabled = !scene.proportional_edit_enabled;
                                scene.dirty_viewport = true;
                            }
                            if scene.proportional_edit_enabled {
                                let mut r = scene.proportional_edit_radius;
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut r)
                                            .speed(0.02)
                                            .range(0.05..=50.0)
                                            .prefix("R ")
                                            .fixed_decimals(2),
                                    )
                                    .on_hover_text("Proportional Editing radius (local units)")
                                    .changed()
                                {
                                    scene.proportional_edit_radius = r.clamp(0.05, 50.0);
                                    scene.dirty_viewport = true;
                                }
                            }
                            let count = scene
                                .mesh_selection
                                .count_for_mode(scene.mesh_sub_element_mode);
                            ui.label(
                                egui::RichText::new(format!(
                                    "{count} {}",
                                    scene.mesh_sub_element_mode.short_label()
                                ))
                                .monospace()
                                .size(10.0)
                                .color(if count > 0 {
                                    tokens::PRIMARY
                                } else {
                                    tokens::ON_SURFACE_VARIANT
                                }),
                            );
                            ui.separator();
                            let active_marquee = active_edit_marquee_mode(ui.ctx());
                            for (lbl, mode, tip) in [
                                (
                                    "Box",
                                    EditMarqueeMode::Box,
                                    "Marquee Box selection (Key B · Shift adds, Ctrl/Cmd subtracts)",
                                ),
                                (
                                    "Lasso",
                                    EditMarqueeMode::Lasso,
                                    "Marquee Lasso selection (Key B cycles · Shift adds, Ctrl/Cmd subtracts)",
                                ),
                            ] {
                                let is_on = active_marquee == Some(mode);
                                if ui.selectable_label(is_on, lbl).on_hover_text(tip).clicked() {
                                    if is_on {
                                        set_edit_marquee_mode(ui.ctx(), None);
                                    } else {
                                        cancel_poly_tool_drag(ui.ctx(), scene);
                                        *interaction_tool = ViewportInteractionTool::Select;
                                        *free_view = false;
                                        set_edit_marquee_mode(ui.ctx(), Some(mode));
                                    }
                                }
                            }
                            ui.separator();
                            for (lbl, tool, tip) in [
                                (
                                    "Ext",
                                    PolyInteractiveTool::Extrude,
                                    "Interactive Extrude (drag normal handle or viewport)",
                                ),
                                (
                                    "Ins",
                                    PolyInteractiveTool::Inset,
                                    "Interactive Inset (drag normal handle or viewport)",
                                ),
                                (
                                    "Bev",
                                    PolyInteractiveTool::Bevel,
                                    "Interactive Bevel (drag in viewport)",
                                ),
                                (
                                    "Cut",
                                    PolyInteractiveTool::LoopCut,
                                    "Interactive Loop Cut (scroll wheel for cuts, click/drag edge)",
                                ),
                            ] {
                                let active =
                                    *interaction_tool == ViewportInteractionTool::PolyTool(tool);
                                if ui
                                    .selectable_label(active, lbl)
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    cancel_edit_marquee(ui.ctx());
                                    cancel_poly_tool_drag(ui.ctx(), scene);
                                    *interaction_tool = if active {
                                        ViewportInteractionTool::Select
                                    } else {
                                        *free_view = false;
                                        ViewportInteractionTool::PolyTool(tool)
                                    };
                                }
                            }
                        }
                    });
                });
        });
}

const POLY_TOOL_DRAG_ID: &str = "tessel_ux4_poly_tool_drag";
const LOOP_CUT_UI_ID: &str = "tessel_ux4_loop_cut_ui";
const PROP_RING_DRAG_ID: &str = "tessel_ux4_prop_ring_drag";

#[derive(Clone)]
struct PolyToolDragState {
    scene_uid: u64,
    node_id: NodeId,
    tool: PolyInteractiveTool,
    original_mesh: std::sync::Arc<tessel_core::LowPolyMesh>,
    original_revision: u64,
    face_ids: Vec<FaceId>,
    mirror_x: bool,
    start_pointer_pos: egui::Pos2,
    extrude_screen_dir: egui::Vec2,
    current_value: f32,
    /// Only used for `LoopCut` interactive slide drag (`(v0, v1)` + `cuts`).
    loop_edge: Option<(usize, usize)>,
    loop_cuts: usize,
    /// Visual normal face handle anchor & normals (`ARP3`, `au-034`).
    from_normal_handle: bool,
    handle_origin_world: Option<glam::Vec3>,
    handle_normal_world: Option<glam::Vec3>,
    handle_local_normal: Option<glam::Vec3>,
}

fn viewport_scroll_delta_y(ctx: &egui::Context) -> f32 {
    // Use `raw_scroll_delta.y` (exact per-frame OS event delta) instead of `smooth_scroll_delta.y`
    // so discrete mouse-wheel notches never fire repeatedly across 10+ exponential decay frames (`A2-1`).
    ctx.input(|i| i.raw_scroll_delta.y)
}

/// Adjusts Proportional Editing radius smoothly from vertical scroll-wheel delta (`ARP3`, `au-033`).
pub fn adjust_proportional_radius_from_scroll(current_radius: f32, scroll_y: f32) -> f32 {
    let base = if current_radius.is_finite() {
        current_radius.clamp(0.05, 50.0)
    } else {
        1.0
    };
    if !scroll_y.is_finite() || scroll_y.abs() <= 0.01 {
        return base;
    }
    let steps = (scroll_y / 40.0).clamp(-4.0, 4.0);
    let factor = 1.12_f32.powf(steps);
    (base * factor).clamp(0.05, 50.0)
}

/// Steps Loop Cut parallel cut count (`1..=MAX_LOOP_CUTS`) using raw scroll deltas with trackpad accumulation (`ARP3`, `A2-1`).
pub fn step_loop_cut_scroll_accum(
    current_cuts: usize,
    scroll_accum: &mut f32,
    raw_scroll_y: f32,
) -> usize {
    let mut cuts = current_cuts.clamp(1, tessel_core::MAX_LOOP_CUTS);
    if !raw_scroll_y.is_finite() || raw_scroll_y.abs() <= 0.01 {
        return cuts;
    }
    if !scroll_accum.is_finite() {
        *scroll_accum = 0.0;
    }
    const DISCRETE_NOTCH_PX: f32 = 15.0;
    const TRACKPAD_STEP_PX: f32 = 20.0;
    if raw_scroll_y.abs() >= DISCRETE_NOTCH_PX {
        *scroll_accum = 0.0;
        if raw_scroll_y > 0.0 {
            cuts = (cuts + 1).min(tessel_core::MAX_LOOP_CUTS);
        } else {
            cuts = cuts.saturating_sub(1).max(1);
        }
        return cuts;
    }
    *scroll_accum += raw_scroll_y;
    while scroll_accum.abs() >= TRACKPAD_STEP_PX {
        if *scroll_accum > 0.0 {
            cuts = (cuts + 1).min(tessel_core::MAX_LOOP_CUTS);
            *scroll_accum -= TRACKPAD_STEP_PX;
        } else {
            cuts = cuts.saturating_sub(1).max(1);
            *scroll_accum += TRACKPAD_STEP_PX;
        }
    }
    cuts
}

/// Computes `(world_origin, world_unit_normal, local_unit_normal)` for `face_ids` on `node_id` (`ARP3`, `au-034`, `A2-3`).
pub fn compute_selected_faces_anchor_and_normals(
    scene: &SceneState,
    node_id: NodeId,
    face_ids: &[FaceId],
) -> Option<(glam::Vec3, glam::Vec3, glam::Vec3)> {
    let mesh = scene.lowpoly_meshes.get(&node_id)?;
    if face_ids.is_empty() {
        return None;
    }
    let mut sum_pos = glam::Vec3::ZERO;
    let mut sum_n = glam::Vec3::ZERO;
    let mut cnt = 0usize;
    for &fid in face_ids {
        let Some(f) = mesh.faces.get(fid.0) else {
            continue;
        };
        if f.vertices.len() < 3 {
            continue;
        }
        let (Some(&p0), Some(&p1), Some(&p2)) = (
            mesh.vertices.get(f.vertices[0]),
            mesh.vertices.get(f.vertices[1]),
            mesh.vertices.get(f.vertices[2]),
        ) else {
            continue;
        };
        let n = (p1 - p0).cross(p2 - p0).normalize_or_zero();
        let mut fc = glam::Vec3::ZERO;
        let mut fcnt = 0usize;
        for &vi in &f.vertices {
            if let Some(&v) = mesh.vertices.get(vi) {
                fc += v;
                fcnt += 1;
            }
        }
        if fcnt > 0 && n.length_squared() > 1e-6 {
            sum_pos += fc / (fcnt as f32);
            sum_n += n;
            cnt += 1;
        }
    }
    if cnt == 0 || sum_n.length_squared() < 1e-6 {
        return None;
    }
    let local_n = sum_n.normalize_or_zero();
    let mat = scene.node_world_matrix(node_id);
    let origin_w = mat.transform_point3(sum_pos / (cnt as f32));
    let normal_w = if mat.determinant().is_finite() && mat.determinant().abs() > 1e-8 {
        mat.inverse()
            .transpose()
            .transform_vector3(local_n)
            .normalize_or_zero()
    } else {
        mat.transform_vector3(local_n).normalize_or_zero()
    };
    if origin_w.is_finite()
        && normal_w.is_finite()
        && local_n.is_finite()
        && normal_w.length_squared() > 1e-6
    {
        Some((origin_w, normal_w, local_n))
    } else {
        None
    }
}

/// Computes the active 3D visual normal drag handle for `Extrude` or `Inset` (`ARP3`, `au-034`, `A2-3`).
pub fn compute_active_poly_face_handle(
    ctx: &egui::Context,
    scene: &SceneState,
    poly_tool: PolyInteractiveTool,
) -> Option<PolyFaceHandleOverlay> {
    if !matches!(
        poly_tool,
        PolyInteractiveTool::Extrude | PolyInteractiveTool::Inset
    ) {
        return None;
    }
    let is_inset = poly_tool == PolyInteractiveTool::Inset;
    let drag = ctx
        .data(|d| d.get_temp::<Option<PolyToolDragState>>(egui::Id::new(POLY_TOOL_DRAG_ID)))
        .flatten();
    if let Some(d) = drag {
        if d.scene_uid == scene.scene_uid() && d.tool == poly_tool {
            if let (Some(origin), Some(normal)) = (d.handle_origin_world, d.handle_normal_world) {
                let shifted = if !is_inset {
                    let world_disp = if let Some(local_n) = d.handle_local_normal {
                        scene
                            .node_world_matrix(d.node_id)
                            .transform_vector3(local_n * d.current_value)
                    } else {
                        normal * d.current_value
                    };
                    origin + world_disp
                } else {
                    origin
                };
                return Some(PolyFaceHandleOverlay {
                    origin: shifted.to_array(),
                    normal: normal.to_array(),
                    is_inset,
                    active: true,
                });
            }
        }
    }
    let node_id = scene.active_lowpoly_node()?;
    let mesh = scene.lowpoly_meshes.get(&node_id)?;
    let face_ids = scene.mesh_selection.resolved_faces(mesh);
    let (origin, normal, _) = compute_selected_faces_anchor_and_normals(scene, node_id, &face_ids)?;
    Some(PolyFaceHandleOverlay {
        origin: origin.to_array(),
        normal: normal.to_array(),
        is_inset,
        active: false,
    })
}

fn poly_face_handle_screen_segment(
    handle: PolyFaceHandleOverlay,
    camera: &OrbitCamera,
    rect: egui::Rect,
) -> Option<(egui::Pos2, egui::Pos2)> {
    let origin = glam::Vec3::from_array(handle.origin);
    let normal = glam::Vec3::from_array(handle.normal).normalize_or_zero();
    if !origin.is_finite() || !normal.is_finite() || normal.length_squared() < 1e-6 {
        return None;
    }
    let axis_len = gizmo_world_axis_len(camera, origin);
    let stem_len = if handle.is_inset {
        axis_len * 0.52
    } else {
        axis_len * 0.88
    };
    let tip = origin + normal * stem_len;
    let s0 = project_world_point(origin, camera, rect)?;
    let s1 = project_world_point(tip, camera, rect)?;
    Some((s0, s1))
}

fn compute_inset_handle_drag_factor(
    start: egui::Pos2,
    current: egui::Pos2,
    screen_dir: egui::Vec2,
    snap: bool,
) -> f32 {
    let d = egui::vec2(current.x - start.x, current.y - start.y);
    let dir = if screen_dir.length_sq() > 1e-4 {
        screen_dir.normalized()
    } else {
        egui::vec2(0.0, -1.0)
    };
    let inward = -d.dot(dir);
    let px = if inward > 0.0 {
        inward
    } else {
        d.length() * 0.7
    };
    let mut factor = (px * 0.0045).clamp(0.0, 0.92);
    if snap {
        factor = (factor / 0.05).round() * 0.05;
    }
    factor.clamp(0.0, 0.92)
}

type LoopCutCacheKey = (u64, NodeId, u64, (usize, usize), usize);

#[derive(Clone)]
struct LoopCutUiState {
    cuts: usize,
    scroll_accum: f32,
    hover_edge: Option<(usize, usize)>,
    cached_key: Option<LoopCutCacheKey>,
    cached_segments: Vec<(glam::Vec3, glam::Vec3)>,
}

impl Default for LoopCutUiState {
    fn default() -> Self {
        Self {
            cuts: 1,
            scroll_accum: 0.0,
            hover_edge: None,
            cached_key: None,
            cached_segments: Vec::new(),
        }
    }
}

/// Cancels any active interactive Poly Tool drag preview and restores the pre-drag mesh (`UX4`).
/// Returns `true` if an in-progress drag was cancelled.
pub fn cancel_poly_tool_drag(ctx: &egui::Context, scene: &mut SceneState) -> bool {
    let Some(drag) = ctx
        .data_mut(|d| d.remove_temp::<Option<PolyToolDragState>>(egui::Id::new(POLY_TOOL_DRAG_ID)))
        .flatten()
    else {
        return false;
    };
    if drag.scene_uid == scene.scene_uid() && scene.lowpoly_meshes.contains_key(&drag.node_id) {
        scene
            .lowpoly_meshes
            .insert(drag.node_id, drag.original_mesh);
        scene.mark_modified();
        scene.revision = drag.original_revision;
    }
    true
}

fn compute_extrude_drag_distance(
    start: egui::Pos2,
    current: egui::Pos2,
    screen_dir: egui::Vec2,
    cam_distance: f32,
    snap: bool,
) -> f32 {
    let delta = egui::vec2(current.x - start.x, current.y - start.y);
    let dir = if screen_dir.length_sq() > 1e-4 {
        screen_dir.normalized()
    } else {
        egui::vec2(0.0, -1.0)
    };
    let px = delta.dot(dir);
    let scale = (cam_distance.max(1.2) * 0.0045).clamp(0.002, 0.06);
    let mut dist = (px * scale).clamp(-4.0, 4.0);
    if snap {
        dist = (dist / 0.05).round() * 0.05;
    }
    dist
}

fn compute_inset_drag_factor(start: egui::Pos2, current: egui::Pos2, snap: bool) -> f32 {
    let px = (current.x - start.x) - (current.y - start.y);
    let mut factor = (px.abs() * 0.0035).clamp(0.0, 0.92);
    if snap {
        factor = (factor / 0.05).round() * 0.05;
    }
    factor.clamp(0.0, 0.92)
}

fn compute_bevel_drag_amount(start: egui::Pos2, current: egui::Pos2, snap: bool) -> f32 {
    let px = (current.x - start.x) - (current.y - start.y);
    let mut amount = (px.abs() * 0.0025).clamp(0.0, 0.45);
    if snap {
        amount = (amount / 0.05).round() * 0.05;
    }
    amount.clamp(0.0, 0.45)
}

fn compute_loop_cut_slide_factor(start: egui::Pos2, current: egui::Pos2, snap: bool) -> f32 {
    let px = current.x - start.x;
    let mut factor = (0.5 + px * 0.003).clamp(0.05, 0.95);
    if snap {
        factor = (factor / 0.05).round() * 0.05;
    }
    factor.clamp(0.05, 0.95)
}

fn proportional_ring_geometry(
    scene: &SceneState,
    camera: &OrbitCamera,
    rect: egui::Rect,
) -> Option<(egui::Pos2, f32, egui::Pos2, f32)> {
    let origin = scene.active_edit_gizmo_origin()?;
    let center_2d = project_world_point(origin, camera, rect)?;
    let (cam_right, _) = screen_basis_at_point(camera, origin);
    let unit_world = origin + cam_right;
    let unit_2d = project_world_point(unit_world, camera, rect)?;
    let px_per_unit = center_2d.distance(unit_2d).max(4.0);
    let max_px = (rect.width().min(rect.height()) * 0.45).max(24.0);
    let ring_px = (scene.proportional_edit_radius * px_per_unit).clamp(16.0, max_px);
    let handle_pos = center_2d + egui::vec2(ring_px, 0.0);
    Some((center_2d, ring_px, handle_pos, px_per_unit))
}

/// Handles dragging the viewport Proportional Editing radius ring rim handle (`UX4`, `au-023`).
fn handle_proportional_ring_gizmo_input(
    ctx: &egui::Context,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &mut SceneState,
    camera: &OrbitCamera,
) -> bool {
    let drag_id = egui::Id::new(PROP_RING_DRAG_ID);
    let Some((center_2d, _ring_px, handle_pos, px_per_unit)) =
        proportional_ring_geometry(scene, camera, rect)
    else {
        ctx.data_mut(|d| d.remove_temp::<bool>(drag_id));
        return false;
    };
    let dragging = ctx.data(|d| d.get_temp::<bool>(drag_id)).unwrap_or(false);
    let alt_down = ctx.input(|i| i.modifiers.alt);

    if dragging {
        if ctx.input(|i| i.pointer.primary_down()) {
            if let Some(ptr) = ctx.input(|i| i.pointer.interact_pos()) {
                let new_r = (ptr.distance(center_2d) / px_per_unit).clamp(0.05, 50.0);
                scene.proportional_edit_radius = new_r;
                scene.dirty_viewport = true;
            }
            return true;
        }
        ctx.data_mut(|d| d.remove_temp::<bool>(drag_id));
        return true;
    }

    if !alt_down && response.drag_started_by(egui::PointerButton::Primary) {
        let start_pos = ctx
            .input(|i| i.pointer.press_origin())
            .or_else(|| response.interact_pointer_pos());
        if let Some(pos) = start_pos {
            if pos.distance(handle_pos) <= 14.0 {
                ctx.data_mut(|d| d.insert_temp(drag_id, true));
                return true;
            }
        }
    }
    if !alt_down && response.clicked_by(egui::PointerButton::Primary) {
        if let Some(pos) = response.interact_pointer_pos() {
            if pos.distance(handle_pos) <= 14.0 {
                return true;
            }
        }
    }
    false
}

/// Draws the interactive screen-space Proportional Editing radius ring & draggable rim handle (`UX4`, `au-023`).
fn draw_proportional_ring_gizmo_overlay(
    ui: &egui::Ui,
    rect: egui::Rect,
    scene: &SceneState,
    camera: &OrbitCamera,
) {
    let Some((center_2d, ring_px, handle_pos, _)) = proportional_ring_geometry(scene, camera, rect)
    else {
        return;
    };
    let painter = ui.painter().with_clip_rect(rect);
    let dragging = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(egui::Id::new(PROP_RING_DRAG_ID)))
        .unwrap_or(false);
    let ring_col = if dragging {
        egui::Color32::from_rgb(0xFF, 0xB7, 0x80)
    } else {
        egui::Color32::from_rgba_unmultiplied(0xE5, 0x8A, 0x3C, 190)
    };
    painter.circle_stroke(center_2d, ring_px, Stroke::new(1.4_f32, ring_col));

    // Draggable diamond handle on the right rim of the proportional falloff circle.
    let r = 5.5_f32;
    let diamond = vec![
        handle_pos + egui::vec2(0.0, -r),
        handle_pos + egui::vec2(r, 0.0),
        handle_pos + egui::vec2(0.0, r),
        handle_pos + egui::vec2(-r, 0.0),
    ];
    painter.add(egui::Shape::convex_polygon(
        diamond,
        ring_col,
        Stroke::new(1.2_f32, egui::Color32::from_rgb(0x11, 0x13, 0x17)),
    ));
    painter.text(
        handle_pos + egui::vec2(9.0, 0.0),
        egui::Align2::LEFT_CENTER,
        format!("R {:.2}", scene.proportional_edit_radius),
        egui::FontId::monospace(10.0),
        ring_col,
    );
}

#[allow(clippy::too_many_arguments)]
fn handle_poly_tool_input(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera: &OrbitCamera,
    interaction_tool: &mut ViewportInteractionTool,
    poly_tool: PolyInteractiveTool,
) {
    let ctx = ui.ctx();
    let Some(node_id) = scene.active_lowpoly_node() else {
        cancel_poly_tool_drag(ctx, scene);
        return;
    };
    let drag_id = egui::Id::new(POLY_TOOL_DRAG_ID);
    let loop_id = egui::Id::new(LOOP_CUT_UI_ID);

    if response.clicked_by(egui::PointerButton::Secondary) {
        if !cancel_poly_tool_drag(ctx, scene) {
            *interaction_tool = ViewportInteractionTool::Select;
        }
        return;
    }

    let mut active_drag = ctx
        .data_mut(|d| d.remove_temp::<Option<PolyToolDragState>>(drag_id))
        .flatten();
    if let Some(ref d) = active_drag {
        if d.scene_uid != scene.scene_uid() || d.node_id != node_id || d.tool != poly_tool {
            if d.scene_uid == scene.scene_uid() && scene.lowpoly_meshes.contains_key(&d.node_id) {
                scene
                    .lowpoly_meshes
                    .insert(d.node_id, std::sync::Arc::clone(&d.original_mesh));
                scene.mark_modified();
                scene.revision = d.original_revision;
            }
            active_drag = None;
        }
    }

    let snap = ctx.input(|i| i.modifiers.shift);
    let primary_down = ctx.input(|i| i.pointer.primary_down());

    if let Some(mut drag) = active_drag {
        if primary_down {
            let cur_pos = ctx
                .input(|i| i.pointer.interact_pos())
                .unwrap_or(drag.start_pointer_pos);
            match drag.tool {
                PolyInteractiveTool::Extrude => {
                    let dist = compute_extrude_drag_distance(
                        drag.start_pointer_pos,
                        cur_pos,
                        drag.extrude_screen_dir,
                        camera.distance,
                        snap,
                    );
                    drag.current_value = dist;
                    if dist.abs() >= 1e-4 {
                        if let Ok((preview, _)) = tessel_core::extrude_faces_with_mirror_x(
                            &drag.original_mesh,
                            &drag.face_ids,
                            dist,
                            drag.mirror_x,
                        ) {
                            scene
                                .lowpoly_meshes
                                .insert(drag.node_id, std::sync::Arc::new(preview));
                            scene.mark_modified();
                            scene.revision = drag.original_revision;
                        }
                    } else {
                        scene
                            .lowpoly_meshes
                            .insert(drag.node_id, std::sync::Arc::clone(&drag.original_mesh));
                        scene.mark_modified();
                        scene.revision = drag.original_revision;
                    }
                }
                PolyInteractiveTool::Inset => {
                    let factor = if drag.from_normal_handle {
                        compute_inset_handle_drag_factor(
                            drag.start_pointer_pos,
                            cur_pos,
                            drag.extrude_screen_dir,
                            snap,
                        )
                    } else {
                        compute_inset_drag_factor(drag.start_pointer_pos, cur_pos, snap)
                    };
                    drag.current_value = factor;
                    if factor >= 0.01 {
                        if let Ok((preview, _)) = tessel_core::inset_faces_with_mirror_x(
                            &drag.original_mesh,
                            &drag.face_ids,
                            factor,
                            drag.mirror_x,
                        ) {
                            scene
                                .lowpoly_meshes
                                .insert(drag.node_id, std::sync::Arc::new(preview));
                            scene.mark_modified();
                            scene.revision = drag.original_revision;
                        }
                    } else {
                        scene
                            .lowpoly_meshes
                            .insert(drag.node_id, std::sync::Arc::clone(&drag.original_mesh));
                        scene.mark_modified();
                        scene.revision = drag.original_revision;
                    }
                }
                PolyInteractiveTool::Bevel => {
                    let amount = compute_bevel_drag_amount(drag.start_pointer_pos, cur_pos, snap);
                    drag.current_value = amount;
                    if amount >= 0.005 {
                        if let Ok(preview) =
                            tessel_core::mesh::ops::bevel_mesh(&drag.original_mesh, amount)
                        {
                            scene
                                .lowpoly_meshes
                                .insert(drag.node_id, std::sync::Arc::new(preview));
                            scene.mark_modified();
                            scene.revision = drag.original_revision;
                        }
                    } else {
                        scene
                            .lowpoly_meshes
                            .insert(drag.node_id, std::sync::Arc::clone(&drag.original_mesh));
                        scene.mark_modified();
                        scene.revision = drag.original_revision;
                    }
                }
                PolyInteractiveTool::LoopCut => {
                    let scroll_y = viewport_scroll_delta_y(ctx);
                    if scroll_y.abs() > 0.01 {
                        let mut lc_st = ctx
                            .data(|d| d.get_temp::<LoopCutUiState>(loop_id))
                            .unwrap_or_default();
                        let next_cuts = step_loop_cut_scroll_accum(
                            drag.loop_cuts,
                            &mut lc_st.scroll_accum,
                            scroll_y,
                        );
                        if next_cuts != drag.loop_cuts {
                            drag.loop_cuts = next_cuts;
                            lc_st.cuts = next_cuts;
                            lc_st.cached_key = None;
                        }
                        ctx.data_mut(|d| d.insert_temp(loop_id, lc_st));
                    }
                    let factor =
                        compute_loop_cut_slide_factor(drag.start_pointer_pos, cur_pos, snap);
                    drag.current_value = factor;
                    if let Some((e0, e1)) = drag.loop_edge {
                        let params = tessel_core::LoopCutParams {
                            target: tessel_core::LoopCutTarget::Edge(e0, e1),
                            cuts: drag.loop_cuts,
                            factor,
                        };
                        if let Ok(res) = tessel_core::loop_cut_mesh(&drag.original_mesh, &params) {
                            scene
                                .lowpoly_meshes
                                .insert(drag.node_id, std::sync::Arc::new(res.mesh));
                            scene.mark_modified();
                            scene.revision = drag.original_revision;
                        }
                    }
                }
            }
            ctx.data_mut(|d| d.insert_temp(drag_id, Some(drag)));
        } else {
            // Restore original mesh & revision before committing 1 atomic undoable command.
            let orig_tris = drag.original_mesh.triangle_count();
            scene
                .lowpoly_meshes
                .insert(drag.node_id, drag.original_mesh);
            scene.mark_modified();
            scene.revision = drag.original_revision;

            match drag.tool {
                PolyInteractiveTool::Extrude if drag.current_value.abs() >= 0.005 => {
                    let cmd = if drag.face_ids.len() > 1 || drag.mirror_x {
                        Command::ExtrudeMeshFaces {
                            node_id: drag.node_id,
                            face_ids: drag.face_ids,
                            distance: drag.current_value,
                            mirror_x: drag.mirror_x,
                        }
                    } else {
                        Command::ExtrudeMeshFace {
                            node_id: drag.node_id,
                            face_id: drag.face_ids.first().copied().unwrap_or(FaceId(0)),
                            distance: drag.current_value,
                        }
                    };
                    super::exec_history(ctx, history, scene, cmd);
                }
                PolyInteractiveTool::Inset if drag.current_value >= 0.02 => {
                    let cmd = if drag.face_ids.len() > 1 || drag.mirror_x {
                        Command::InsetMeshFaces {
                            node_id: drag.node_id,
                            face_ids: drag.face_ids,
                            factor: drag.current_value,
                            mirror_x: drag.mirror_x,
                        }
                    } else {
                        Command::InsetMeshFace {
                            node_id: drag.node_id,
                            face_id: drag.face_ids.first().copied().unwrap_or(FaceId(0)),
                            factor: drag.current_value,
                        }
                    };
                    super::exec_history(ctx, history, scene, cmd);
                }
                PolyInteractiveTool::Bevel if drag.current_value >= 0.01 => {
                    super::exec_history(
                        ctx,
                        history,
                        scene,
                        Command::BevelMesh {
                            node_id: drag.node_id,
                            amount: drag.current_value,
                        },
                    );
                    if let Some(m) = scene.lowpoly_meshes.get(&drag.node_id) {
                        let new_tris = m.triangle_count();
                        if new_tris >= tessel_core::DEFAULT_POLYGUARD_WARN_TRIANGLES
                            && new_tris > orig_tris
                        {
                            super::push_ui_warning(
                                ctx,
                                format!("Bevel increased mesh density to {new_tris} triangles."),
                                Some("Consider Decimate or lower bevel frequency if targeting mobile/web.".into()),
                            );
                        }
                    }
                }
                PolyInteractiveTool::LoopCut => {
                    if let Some((e0, e1)) = drag.loop_edge {
                        super::exec_history(
                            ctx,
                            history,
                            scene,
                            Command::LoopCutMesh {
                                node_id: drag.node_id,
                                params: tessel_core::LoopCutParams {
                                    target: tessel_core::LoopCutTarget::Edge(e0, e1),
                                    cuts: drag.loop_cuts,
                                    factor: drag.current_value,
                                },
                            },
                        );
                    }
                }
                _ => {}
            }
        }
        return;
    }

    if poly_tool == PolyInteractiveTool::LoopCut {
        let mut lc_st = ctx
            .data(|d| d.get_temp::<LoopCutUiState>(loop_id))
            .unwrap_or_default();
        if response.hovered() {
            let scroll_y = viewport_scroll_delta_y(ctx);
            if scroll_y.abs() > 0.01 {
                let next_cuts =
                    step_loop_cut_scroll_accum(lc_st.cuts, &mut lc_st.scroll_accum, scroll_y);
                if next_cuts != lc_st.cuts {
                    lc_st.cuts = next_cuts;
                    lc_st.cached_key = None;
                }
            }
        }
        if let Some(pointer) = response
            .hover_pos()
            .or_else(|| response.interact_pointer_pos())
        {
            let picked = pick_mesh_edge(scene, node_id, camera, rect, pointer, 16.0);
            lc_st.hover_edge = picked.map(|e| (e.0, e.1));
            if let Some((e0, e1)) = lc_st.hover_edge {
                let key = (
                    scene.scene_uid(),
                    node_id,
                    scene.revision,
                    (e0, e1),
                    lc_st.cuts,
                );
                if lc_st.cached_key != Some(key) {
                    lc_st.cached_key = Some(key);
                    lc_st.cached_segments.clear();
                    if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
                        let params = tessel_core::LoopCutParams {
                            target: tessel_core::LoopCutTarget::Edge(e0, e1),
                            cuts: lc_st.cuts,
                            factor: 0.5,
                        };
                        if let Ok(res) = tessel_core::loop_cut_mesh(mesh, &params) {
                            let orig_v = mesh.vertices.len();
                            let mat = scene.node_world_matrix(node_id);
                            for edge in tessel_core::mesh_unique_edges(&res.mesh) {
                                if edge.0 >= orig_v && edge.1 >= orig_v {
                                    let wa = mat.transform_point3(res.mesh.vertices[edge.0]);
                                    let wb = mat.transform_point3(res.mesh.vertices[edge.1]);
                                    lc_st.cached_segments.push((wa, wb));
                                }
                            }
                        }
                    }
                }
            } else {
                lc_st.cached_key = None;
                lc_st.cached_segments.clear();
            }
        }
        if response.clicked_by(egui::PointerButton::Primary) {
            if let Some((e0, e1)) = lc_st.hover_edge {
                super::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::LoopCutMesh {
                        node_id,
                        params: tessel_core::LoopCutParams {
                            target: tessel_core::LoopCutTarget::Edge(e0, e1),
                            cuts: lc_st.cuts,
                            factor: 0.5,
                        },
                    },
                );
                lc_st.cached_key = None;
            }
        } else if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(start_pos) = ctx
                .input(|i| i.pointer.press_origin())
                .or_else(|| response.interact_pointer_pos())
            {
                let edge = pick_mesh_edge(scene, node_id, camera, rect, start_pos, 16.0)
                    .map(|e| (e.0, e.1))
                    .or(lc_st.hover_edge);
                if let (Some((e0, e1)), Some(mesh_arc)) = (edge, scene.lowpoly_meshes.get(&node_id))
                {
                    ctx.data_mut(|d| {
                        d.insert_temp(
                            drag_id,
                            Some(PolyToolDragState {
                                scene_uid: scene.scene_uid(),
                                node_id,
                                tool: PolyInteractiveTool::LoopCut,
                                original_mesh: std::sync::Arc::clone(mesh_arc),
                                original_revision: scene.revision,
                                face_ids: Vec::new(),
                                mirror_x: false,
                                start_pointer_pos: start_pos,
                                extrude_screen_dir: egui::vec2(1.0, 0.0),
                                current_value: 0.5,
                                loop_edge: Some((e0, e1)),
                                loop_cuts: lc_st.cuts,
                                from_normal_handle: false,
                                handle_origin_world: None,
                                handle_normal_world: None,
                                handle_local_normal: None,
                            }),
                        );
                    });
                }
            }
        }
        ctx.data_mut(|d| d.insert_temp(loop_id, lc_st));
        return;
    }

    // Plain click on another face while Extrude / Inset is active switches (or Shift+Click toggles)
    // the selected face(s) so the normal drag handle immediately re-anchors there (`A2-3`).
    if matches!(
        poly_tool,
        PolyInteractiveTool::Extrude | PolyInteractiveTool::Inset
    ) && response.clicked_by(egui::PointerButton::Primary)
    {
        if let Some(pos) = response.interact_pointer_pos() {
            let on_handle = compute_active_poly_face_handle(ctx, scene, poly_tool)
                .and_then(|h| poly_face_handle_screen_segment(h, camera, rect))
                .is_some_and(|(s0, s1)| {
                    pos.distance(s1) <= 18.0 || dist_point_to_segment_2d(pos, s0, s1).0 <= 12.0
                });
            if !on_handle {
                let uv = [
                    (pos.x - rect.min.x) / rect.width().max(1.0),
                    (pos.y - rect.min.y) / rect.height().max(1.0),
                ];
                let aspect = rect.width() / rect.height().max(1.0);
                let (orig, dir) = camera.screen_ray(uv, aspect);
                if let Some(hit_fid) = pick_mesh_face(scene, node_id, orig, dir) {
                    if scene.is_mesh_edit_active() {
                        scene.select_face_multi_ui(hit_fid, snap);
                    } else {
                        scene.select_face_ui(Some(hit_fid));
                    }
                }
            }
        }
        return;
    }

    // Start interactive drag for Extrude / Inset / Bevel (supporting direct normal face handle drag).
    if response.drag_started_by(egui::PointerButton::Primary) {
        let Some(start_pos) = ctx
            .input(|i| i.pointer.press_origin())
            .or_else(|| response.interact_pointer_pos())
        else {
            return;
        };
        let Some(mesh_arc) = scene.lowpoly_meshes.get(&node_id).cloned() else {
            return;
        };
        let mut face_ids = scene.mesh_selection.resolved_faces(&mesh_arc);
        let mut from_normal_handle = false;
        if matches!(
            poly_tool,
            PolyInteractiveTool::Extrude | PolyInteractiveTool::Inset
        ) && !face_ids.is_empty()
        {
            if let Some(handle) = compute_active_poly_face_handle(ctx, scene, poly_tool) {
                if let Some((s0, s1)) = poly_face_handle_screen_segment(handle, camera, rect) {
                    let (seg_dist, _) = dist_point_to_segment_2d(start_pos, s0, s1);
                    if start_pos.distance(s1) <= 18.0 || seg_dist <= 12.0 {
                        from_normal_handle = true;
                    }
                }
            }
        }
        if !from_normal_handle
            && face_ids.is_empty()
            && matches!(
                poly_tool,
                PolyInteractiveTool::Extrude | PolyInteractiveTool::Inset
            )
        {
            let uv = [
                (start_pos.x - rect.min.x) / rect.width().max(1.0),
                (start_pos.y - rect.min.y) / rect.height().max(1.0),
            ];
            let aspect = rect.width() / rect.height().max(1.0);
            let (orig, dir) = camera.screen_ray(uv, aspect);
            if let Some(hit_fid) = pick_mesh_face(scene, node_id, orig, dir) {
                if scene.is_mesh_edit_active() {
                    scene.select_face_multi_ui(hit_fid, false);
                } else {
                    scene.select_face_ui(Some(hit_fid));
                }
                face_ids.push(hit_fid);
            } else if !mesh_arc.faces.is_empty() {
                face_ids.push(FaceId(0));
            }
        }

        // Compute screen-space face normal projection so Extrude/Inset drag intuitively along face normal.
        let mut extrude_screen_dir = egui::vec2(0.0, -1.0);
        let mut handle_origin_world = None;
        let mut handle_normal_world = None;
        let mut handle_local_normal = None;
        if matches!(
            poly_tool,
            PolyInteractiveTool::Extrude | PolyInteractiveTool::Inset
        ) && !face_ids.is_empty()
        {
            if let Some((c_world, n_world, local_n)) =
                compute_selected_faces_anchor_and_normals(scene, node_id, &face_ids)
            {
                handle_origin_world = Some(c_world);
                handle_normal_world = Some(n_world);
                handle_local_normal = Some(local_n);
                if let (Some(sc0), Some(sc1)) = (
                    project_world_point(c_world, camera, rect),
                    project_world_point(c_world + n_world * 0.5, camera, rect),
                ) {
                    let v = sc1 - sc0;
                    if v.length_sq() > 4.0 {
                        extrude_screen_dir = v.normalized();
                    }
                }
            }
        }

        ctx.data_mut(|d| {
            d.insert_temp(
                drag_id,
                Some(PolyToolDragState {
                    scene_uid: scene.scene_uid(),
                    node_id,
                    tool: poly_tool,
                    original_mesh: mesh_arc,
                    original_revision: scene.revision,
                    face_ids,
                    mirror_x: scene.lowpoly_mirror_x,
                    start_pointer_pos: start_pos,
                    extrude_screen_dir,
                    current_value: 0.0,
                    loop_edge: None,
                    loop_cuts: 1,
                    from_normal_handle,
                    handle_origin_world,
                    handle_normal_world,
                    handle_local_normal,
                }),
            );
        });
    }
}

/// Renders live Loop Cut edge-ring preview, 2D normal face drag handle, & floating Poly Tool HUD pill (`UX4`, `ARP3`).
fn draw_poly_tool_overlay(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &SceneState,
    camera: &OrbitCamera,
    poly_tool: PolyInteractiveTool,
    poly_face_handle: Option<PolyFaceHandleOverlay>,
) {
    let ctx = ui.ctx();
    let drag = ctx
        .data(|d| d.get_temp::<Option<PolyToolDragState>>(egui::Id::new(POLY_TOOL_DRAG_ID)))
        .flatten();

    if let Some(handle) = poly_face_handle {
        if let Some((s0, s1)) = poly_face_handle_screen_segment(handle, camera, rect) {
            let painter = ui.painter().with_clip_rect(rect);
            let hover = response.hover_pos();
            let hovered = hover.is_some_and(|h| {
                h.distance(s1) <= 18.0 || dist_point_to_segment_2d(h, s0, s1).0 <= 12.0
            });
            let active = handle.active || hovered;
            let accent = if active {
                egui::Color32::from_rgb(255, 224, 102)
            } else if handle.is_inset {
                egui::Color32::from_rgb(86, 210, 245)
            } else {
                egui::Color32::from_rgb(0xE5, 0x8A, 0x3C)
            };
            let dark_bg = egui::Color32::from_rgba_unmultiplied(18, 20, 26, 225);
            painter.line_segment(
                [s0, s1],
                Stroke::new(if active { 2.4_f32 } else { 1.8_f32 }, accent),
            );
            if handle.is_inset {
                let r = if active { 8.5 } else { 7.0 };
                let diamond = vec![
                    s1 + egui::vec2(0.0, -r),
                    s1 + egui::vec2(r, 0.0),
                    s1 + egui::vec2(0.0, r),
                    s1 + egui::vec2(-r, 0.0),
                ];
                painter.add(egui::Shape::convex_polygon(
                    diamond,
                    dark_bg,
                    Stroke::new(2.0_f32, accent),
                ));
            } else {
                let r = if active { 8.0 } else { 6.5 };
                painter.circle_filled(s1, r, dark_bg);
                painter.circle_stroke(s1, r, Stroke::new(2.0_f32, accent));
                painter.circle_filled(s1, 2.5, accent);
            }
            let tag = if handle.is_inset { "INSET" } else { "EXTRUDE" };
            painter.text(
                s1 + egui::vec2(12.0, 0.0),
                egui::Align2::LEFT_CENTER,
                tag,
                egui::FontId::monospace(9.5),
                accent,
            );
        }
    }

    if poly_tool == PolyInteractiveTool::LoopCut && drag.is_none() {
        if let Some(lc_st) =
            ctx.data(|d| d.get_temp::<LoopCutUiState>(egui::Id::new(LOOP_CUT_UI_ID)))
        {
            let painter = ui.painter().with_clip_rect(rect);
            let cyan = egui::Color32::from_rgb(86, 210, 245);
            for &(wa, wb) in &lc_st.cached_segments {
                if let (Some(sa), Some(sb)) = (
                    project_world_point(wa, camera, rect),
                    project_world_point(wb, camera, rect),
                ) {
                    painter.line_segment([sa, sb], Stroke::new(2.2_f32, cyan));
                }
            }
        }
    }

    if rect.width() < 260.0 || rect.height() < 120.0 {
        return;
    }
    let pill_pos = rect.center_top() + egui::vec2(-130.0, 42.0);
    egui::Area::new(egui::Id::new("tessel_ux4_poly_tool_pill"))
        .fixed_pos(pill_pos)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(tokens::SURFACE_LOW)
                .stroke(Stroke::new(1.0_f32, tokens::PRIMARY))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let sym = if scene.lowpoly_mirror_x {
                            " · Sym X"
                        } else {
                            ""
                        };
                        if let Some(ref d) = drag {
                            let val_txt = match d.tool {
                                PolyInteractiveTool::Extrude => {
                                    format!("Extrude: {:+.2}m{sym}", d.current_value)
                                }
                                PolyInteractiveTool::Inset => {
                                    format!("Inset: {:.2}{sym}", d.current_value)
                                }
                                PolyInteractiveTool::Bevel => {
                                    format!("Bevel: {:.2}", d.current_value)
                                }
                                PolyInteractiveTool::LoopCut => {
                                    format!("Loop Cut ({}x): {:.2}", d.loop_cuts, d.current_value)
                                }
                            };
                            ui.label(
                                egui::RichText::new(val_txt)
                                    .strong()
                                    .monospace()
                                    .size(11.0)
                                    .color(tokens::PRIMARY),
                            );
                            ui.label(
                                egui::RichText::new(
                                    "Release: Commit · Shift: Snap · Esc/RMB: Cancel",
                                )
                                .size(10.0)
                                .color(tokens::ON_SURFACE_VARIANT),
                            );
                        } else if poly_tool == PolyInteractiveTool::LoopCut {
                            let loop_id = egui::Id::new(LOOP_CUT_UI_ID);
                            let mut lc_st = ctx
                                .data(|d| d.get_temp::<LoopCutUiState>(loop_id))
                                .unwrap_or_default();
                            ui.label(
                                egui::RichText::new("Loop Cut")
                                    .strong()
                                    .monospace()
                                    .size(11.0)
                                    .color(tokens::PRIMARY),
                            );
                            if ui.small_button("-").clicked() && lc_st.cuts > 1 {
                                lc_st.cuts -= 1;
                                lc_st.cached_key = None;
                            }
                            ui.label(
                                egui::RichText::new(format!("{}x", lc_st.cuts))
                                    .monospace()
                                    .size(11.0),
                            );
                            if ui.small_button("+").clicked()
                                && lc_st.cuts < tessel_core::MAX_LOOP_CUTS
                            {
                                lc_st.cuts += 1;
                                lc_st.cached_key = None;
                            }
                            ctx.data_mut(|d| d.insert_temp(loop_id, lc_st));
                            ui.label(
                                egui::RichText::new("Scroll: Cuts · Click/Drag edge · Esc: Exit")
                                    .size(10.0)
                                    .color(tokens::ON_SURFACE_VARIANT),
                            );
                        } else {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{}{sym}: Drag normal handle or viewport · Esc/RMB: Exit",
                                    poly_tool.label()
                                ))
                                .monospace()
                                .size(10.5)
                                .color(tokens::PRIMARY),
                            );
                        }
                    });
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn show_viewport_hud(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera_3d: &mut OrbitCamera,
    camera_3d_target: &mut Option<OrbitCamera>,
    showcase_camera: &OrbitCamera,
    camera_2d: &mut PixelCamera2D,
    interaction_tool: &mut ViewportInteractionTool,
    gizmo_mode: &mut TransformGizmoMode,
    show_viewport_gizmo: &mut bool,
    free_view: &mut bool,
    pan_view: &mut bool,
    walk_view: &mut bool,
    render_preview: &mut bool,
    gadget_visibility: &mut ViewportGadgetVisibility,
) {
    let view_locked = scene.is_view_renderer_locked();
    let is_pixel_2d = scene.active_mode == AppMode::Pixel && !view_locked;
    let hud_pos = rect.right_top() + egui::vec2(-10.0, 10.0);
    let max_hud_width = (rect.width() - 28.0).max(180.0);
    egui::Area::new(egui::Id::new("tessel_viewport_hud"))
        .anchor(
            egui::Align2::RIGHT_TOP,
            egui::vec2(hud_pos.x - ui.ctx().screen_rect().right(), hud_pos.y),
        )
        .show(ui.ctx(), |ui| {
            Frame::NONE
                .fill(tokens::SURFACE_LOW)
                .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.set_max_width(max_hud_width);
                    ui.horizontal_wrapped(|ui| {
                        if icons::hud_icon_button(ui, ToolIcon::ZoomOut, "Zoom Out", false) {
                            if is_pixel_2d {
                                camera_2d.zoom_step(0.8);
                            } else {
                                *camera_3d_target = None;
                                camera_3d.zoom_step(1.2);
                            }
                        }
                        if icons::hud_icon_button(
                            ui,
                            ToolIcon::ResetCamera,
                            "Focus Selected / Scene (F) — Shift+click or Shift+F to Reset",
                            false,
                        ) {
                            if is_pixel_2d {
                                camera_2d.fit_active_canvas([rect.width(), rect.height()], scene);
                            } else if ui.input(|i| i.modifiers.shift) {
                                *camera_3d_target = Some(OrbitCamera::new());
                            } else {
                                let mut goal = *camera_3d;
                                focus_camera_on_selection_or_scene(scene, &mut goal);
                                *camera_3d_target = Some(goal);
                            }
                        }
                        if icons::hud_icon_button(ui, ToolIcon::ZoomIn, "Zoom In", false) {
                            if is_pixel_2d {
                                camera_2d.zoom_step(1.25);
                            } else {
                                *camera_3d_target = None;
                                camera_3d.zoom_step(0.82);
                            }
                        }

                        if !view_locked {
                            ui.separator();
                            let bg_btn = ui.menu_button(
                                egui::RichText::new(ToolIcon::Picture.glyph())
                                    .size(15.0)
                                    .color(tokens::ON_SURFACE),
                                |ui| {
                                    ui.set_min_width(240.0);
                                    ui.label(
                                        egui::RichText::new("Viewport Background")
                                            .strong()
                                            .size(11.5)
                                            .color(tokens::ON_SURFACE),
                                    );
                                    ui.add_space(4.0);
                                    super::show_background_controls(
                                        ui,
                                        scene,
                                        history,
                                        "viewport_hud_bg_debounce",
                                    );
                                },
                            );
                            let bg_tip = if is_pixel_2d {
                                "Viewport Background (Solid / Gradient / Checkerboard)"
                            } else {
                                "Viewport Background (Solid / Gradient / Checkerboard / Sky)"
                            };
                            bg_btn.response.on_hover_text(bg_tip);
                        }

                        if !is_pixel_2d {
                            if !view_locked {
                                ui.separator();
                                if icons::hud_icon_button(
                                    ui,
                                    ToolIcon::Select,
                                    "Move Gizmo (W): drag X/Y/Z arrows or XY/XZ/YZ planes",
                                    !*free_view
                                        && is_transform_gizmo_enabled(
                                            scene,
                                            *interaction_tool,
                                            *free_view,
                                            *render_preview,
                                            *show_viewport_gizmo,
                                        )
                                        && *gizmo_mode == TransformGizmoMode::Move,
                                ) {
                                    activate_transform_gizmo(
                                        scene,
                                        show_viewport_gizmo,
                                        free_view,
                                        render_preview,
                                        interaction_tool,
                                    );
                                    *pan_view = false;
                                    *walk_view = false;
                                    *gizmo_mode = TransformGizmoMode::Move;
                                }
                                if icons::hud_icon_button(
                                    ui,
                                    ToolIcon::RotateButton,
                                    "Rotate Gizmo (E): drag floating disc (Free / X / Y / Z, Shift snap 15°)",
                                    !*free_view
                                        && is_transform_gizmo_enabled(
                                            scene,
                                            *interaction_tool,
                                            *free_view,
                                            *render_preview,
                                            *show_viewport_gizmo,
                                        )
                                        && *gizmo_mode == TransformGizmoMode::Rotate,
                                ) {
                                    activate_transform_gizmo(
                                        scene,
                                        show_viewport_gizmo,
                                        free_view,
                                        render_preview,
                                        interaction_tool,
                                    );
                                    *pan_view = false;
                                    *walk_view = false;
                                    *gizmo_mode = TransformGizmoMode::Rotate;
                                }
                                if icons::hud_icon_button(
                                    ui,
                                    ToolIcon::ScaleButton,
                                    "Scale Gizmo (R): drag X/Y/Z handles to resize object (Shift for uniform)",
                                    !*free_view
                                        && is_transform_gizmo_enabled(
                                            scene,
                                            *interaction_tool,
                                            *free_view,
                                            *render_preview,
                                            *show_viewport_gizmo,
                                        )
                                        && *gizmo_mode == TransformGizmoMode::Scale,
                                ) {
                                    activate_transform_gizmo(
                                        scene,
                                        show_viewport_gizmo,
                                        free_view,
                                        render_preview,
                                        interaction_tool,
                                    );
                                    *pan_view = false;
                                    *walk_view = false;
                                    *gizmo_mode = TransformGizmoMode::Scale;
                                }
                                if let ViewportInteractionTool::PlacePrimitive(kind) =
                                    *interaction_tool
                                {
                                    if ui
                                        .button(
                                            egui::RichText::new(format!(
                                                "Placing {} (Esc)",
                                                kind.label()
                                            ))
                                            .size(10.5)
                                            .color(tokens::PRIMARY),
                                        )
                                        .on_hover_text(
                                            "Click viewport to place (Shift+click to repeat, Esc to cancel)",
                                        )
                                        .clicked()
                                    {
                                        *interaction_tool = ViewportInteractionTool::Select;
                                    }
                                }
                                if icons::hud_icon_button(
                                    ui,
                                    ToolIcon::Walk,
                                    "Camera Walk Mode: WASD / Arrow keys to walk, Shift to sprint, Drag to look, Esc to exit",
                                    *walk_view,
                                ) {
                                    *walk_view = !*walk_view;
                                    if *walk_view {
                                        *free_view = true;
                                        *pan_view = false;
                                        *interaction_tool = ViewportInteractionTool::Select;
                                        scene.lowpoly_paint_mode = false;
                                        scene.sculpt_mode = false;
                                        scene.weight_paint_mode = false;
                                    } else {
                                        *free_view = false;
                                    }
                                }
                                if icons::hud_icon_button(
                                    ui,
                                    ToolIcon::Preview,
                                    "Render Preview: hide grid, wireframe, gizmo, and compass (Sun gadget stays toggleable)",
                                    *render_preview,
                                ) {
                                    *render_preview = !*render_preview;
                                }
                            } else {
                                ui.separator();
                            }
                            let views_btn = ui.menu_button(
                                egui::RichText::new(ToolIcon::SceneCamera.glyph())
                                    .size(15.0)
                                    .color(tokens::ON_SURFACE),
                                |ui| {
                                    ui.set_min_width(175.0);
                                    for (icon, label, preset) in [
                                        (ToolIcon::ViewIso, "Iso View", CameraPreset::Iso),
                                        (ToolIcon::ViewFront, "Front View", CameraPreset::Front),
                                        (ToolIcon::ViewRight, "Right View", CameraPreset::Right),
                                        (ToolIcon::ViewTop, "Top View", CameraPreset::Top),
                                    ] {
                                        if ui
                                            .button(format!("{} {label}", icon.glyph()))
                                            .clicked()
                                        {
                                            let mut goal = camera_3d_target.unwrap_or(*camera_3d);
                                            goal.set_preset(preset);
                                            *camera_3d_target = Some(goal);
                                            ui.close_menu();
                                        }
                                    }
                                    if ui
                                        .button(format!(
                                            "{} Snap to Scene Camera",
                                            ToolIcon::SceneCamera.glyph()
                                        ))
                                        .clicked()
                                    {
                                        *camera_3d_target = Some(*showcase_camera);
                                        ui.close_menu();
                                    }
                                    if !view_locked {
                                        ui.separator();
                                        ui.checkbox(
                                            &mut gadget_visibility.camera,
                                            format!(
                                                "{} Camera Gizmo",
                                                ToolIcon::CameraGizmo.glyph()
                                            ),
                                        );
                                        ui.checkbox(
                                            &mut gadget_visibility.sun,
                                            format!("{} Sun Gizmo", ToolIcon::Sun.glyph()),
                                        );
                                    }
                                },
                            );
                            views_btn.response.on_hover_text("Camera Views & Gizmos");
                        }
                    });
                });
        });
}

fn compute_hover_voxel(
    rect: egui::Rect,
    response: &egui::Response,
    scene: &SceneState,
    camera: &OrbitCamera,
) -> Option<VoxelCoord> {
    let pointer = response.hover_pos()?;
    let node_id = scene.active_voxel_node()?;
    let volume = scene.voxel_volumes.get(&node_id)?;
    let uv = [
        (pointer.x - rect.min.x) / rect.width().max(1.0),
        (pointer.y - rect.min.y) / rect.height().max(1.0),
    ];
    let aspect = rect.width() / rect.height().max(1.0);
    let (ray_origin, ray_dir) = camera.screen_ray(uv, aspect);
    let (_, local_origin, local_dir) =
        world_ray_to_local(scene.node_world_matrix(node_id), ray_origin, ray_dir)?;
    let hit = voxel_ops::raycast_voxels(volume, local_origin, local_dir, scene.unit_scale, 256);
    match scene.voxel_tool {
        VoxelTool::Place | VoxelTool::BoxFill | VoxelTool::EllipsoidFill => {
            hit.map(|h| h.adjacent())
        }
        VoxelTool::Erase | VoxelTool::Paint | VoxelTool::Eyedropper => hit.map(|h| h.voxel),
    }
}

/// Frames the currently selected node (or full visible scene bounds) by moving `camera.target`
/// and fitting `camera.distance`. Falls back to `OrbitCamera::reset()` on an empty scene and
/// returns `true` when finite bounds were framed (`false` on empty fallback).
pub fn focus_camera_on_selection_or_scene(scene: &SceneState, camera: &mut OrbitCamera) -> bool {
    let bounds = scene
        .selected_node
        .and_then(|id| selected_node_geometry_bounds(scene, id, 0))
        .or_else(|| scene_world_bounds(scene));
    let Some((wmin, wmax)) = bounds.filter(|(a, b)| a.is_finite() && b.is_finite()) else {
        camera.reset();
        return false;
    };
    let center = (wmin + wmax) * 0.5;
    let radius = ((wmax - wmin) * 0.5).length().max(0.25);
    let safe_fov = if camera.fov_y_radians.is_finite() {
        camera.fov_y_radians
    } else {
        OrbitCamera::DEFAULT_FOV_Y_RADIANS
    };
    let half_fov = (safe_fov * 0.5).clamp(0.1, 1.4);
    let fit_dist = (radius / half_fov.sin()) * 1.35;
    if center.is_finite() && fit_dist.is_finite() {
        camera.target = center;
        camera.set_distance(fit_dist.max(0.5));
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn handle_3d_viewport_input(
    ui: &egui::Ui,
    response: &egui::Response,
    camera: &mut OrbitCamera,
    camera_target: &mut Option<OrbitCamera>,
    viewport_height_px: f32,
    pan_bounds: PanBounds,
    pan_axis_lock: PanAxisLock,
    allow_primary_orbit: bool,
    primary_pan_default: bool,
    allow_scroll_zoom: bool,
) {
    let middle_drag = response.dragged_by(egui::PointerButton::Middle);
    let primary_drag = response.dragged_by(egui::PointerButton::Primary)
        && (allow_primary_orbit || ui.input(|i| i.modifiers.alt));
    if response.dragged_by(egui::PointerButton::Secondary) || middle_drag || primary_drag {
        *camera_target = None;
        let delta = response.drag_delta();
        let shift = ui.input(|i| i.modifiers.shift);
        let use_pan =
            (primary_drag && allow_primary_orbit && primary_pan_default) || shift || middle_drag;
        if use_pan {
            camera.pan_bounded(
                delta.x,
                delta.y,
                viewport_height_px,
                pan_bounds,
                pan_axis_lock,
            );
        } else {
            camera.orbit(delta.x, delta.y);
        }
    }

    if allow_scroll_zoom && response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            *camera_target = None;
            camera.zoom(scroll);
        }
    }
}

/// Explicit navigation mode selected from the bottom-right Camera Helper Dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraHelperMode {
    FreePan,
    HorizontalPan,
    VerticalPan,
    Orbit,
}

/// Applies one of the 4 bottom-right Camera Helper Dock modes, clearing conflicting authoring modes.
pub fn apply_camera_helper_mode(
    scene: &mut SceneState,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
    pan_view: &mut bool,
    pan_axis_lock: &mut PanAxisLock,
    walk_view: &mut bool,
    mode: CameraHelperMode,
) {
    *free_view = true;
    *walk_view = false;
    *interaction_tool = ViewportInteractionTool::Select;
    scene.lowpoly_paint_mode = false;
    scene.sculpt_mode = false;
    scene.weight_paint_mode = false;
    match mode {
        CameraHelperMode::FreePan => {
            *pan_view = true;
            *pan_axis_lock = PanAxisLock::Free;
        }
        CameraHelperMode::HorizontalPan => {
            *pan_view = true;
            *pan_axis_lock = PanAxisLock::Horizontal;
        }
        CameraHelperMode::VerticalPan => {
            *pan_view = true;
            *pan_axis_lock = PanAxisLock::Vertical;
        }
        CameraHelperMode::Orbit => {
            *pan_view = false;
        }
    }
}

/// Renders the bottom-right floating Camera Helper Dock:
/// `[Hand (Bounded Free Pan), Horizontal-Arrow (XZ Pan), Vertical-Arrow (Y Pan), Rotate (Orbit)]`.
/// - Clicking an active mode toggles back to `Select` so users are never trapped in `free_view` (`UX1`).
/// - Displays an amber corner indicator + `BOUND` pill whenever `camera_3d.target` reaches [`PanBounds`] (`au-009`).
/// - Displays a compact `[Cam: Pos | Target | ×]` switcher when `showcase_camera` is selected (`UX1`).
///
/// Automatically shifts upward when the Rotate Axis & Ruler HUD is visible so they never overlap.
#[allow(clippy::too_many_arguments)]
fn show_camera_helper_dock(
    ui: &egui::Ui,
    rect: egui::Rect,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera_3d: &OrbitCamera,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
    pan_view: &mut bool,
    pan_axis_lock: &mut PanAxisLock,
    walk_view: &mut bool,
    render_preview: bool,
    rotate_hud_visible: bool,
    at_pan_bounds: bool,
    selected_showcase_camera: &mut Option<ShowcaseCameraHandle>,
) {
    if rect.width() < 240.0 || rect.height() < 100.0 {
        return;
    }
    let screen = ui.ctx().screen_rect();
    let y_offset = if rotate_hud_visible { -96.0 } else { -12.0 };
    let target = rect.right_bottom() + egui::vec2(-12.0, y_offset);

    let free_pan_active =
        *free_view && *pan_view && !*walk_view && *pan_axis_lock == PanAxisLock::Free;
    let horiz_pan_active =
        *free_view && *pan_view && !*walk_view && *pan_axis_lock == PanAxisLock::Horizontal;
    let vert_pan_active =
        *free_view && *pan_view && !*walk_view && *pan_axis_lock == PanAxisLock::Vertical;
    let orbit_active = *free_view && !*pan_view && !*walk_view;
    let bound_amber = egui::Color32::from_rgb(245, 178, 66);

    egui::Area::new(egui::Id::new("tessel_camera_helper_dock"))
        .anchor(
            egui::Align2::RIGHT_BOTTOM,
            egui::vec2(target.x - screen.right(), target.y - screen.bottom()),
        )
        .show(ui.ctx(), |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;

                if let Some(active_handle) = *selected_showcase_camera {
                    Frame::NONE
                        .fill(egui::Color32::from_rgba_unmultiplied(0x16, 0x22, 0x2C, 232))
                        .stroke(Stroke::new(1.0_f32, egui::Color32::from_rgb(92, 196, 255)))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(6, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(
                                    egui::RichText::new("CAM")
                                        .strong()
                                        .monospace()
                                        .size(10.0)
                                        .color(egui::Color32::from_rgb(92, 196, 255)),
                                );
                                if ui
                                    .selectable_label(
                                        active_handle == ShowcaseCameraHandle::Position,
                                        "Rig",
                                    )
                                    .on_hover_text(
                                        "Move Camera Position + Target together using 3D Move Gizmo",
                                    )
                                    .clicked()
                                {
                                    *selected_showcase_camera = Some(ShowcaseCameraHandle::Position);
                                }
                                if ui
                                    .selectable_label(
                                        active_handle == ShowcaseCameraHandle::Target,
                                        "Target",
                                    )
                                    .on_hover_text(
                                        "Move Camera Look-At Target pivot directly using 3D Move Gizmo",
                                    )
                                    .clicked()
                                {
                                    *selected_showcase_camera = Some(ShowcaseCameraHandle::Target);
                                }
                                if ui
                                    .small_button("×")
                                    .on_hover_text("Deselect Showcase Camera (Esc)")
                                    .clicked()
                                {
                                    *selected_showcase_camera = None;
                                }
                            });
                        });
                } else if !render_preview {
                    if let Some(decal_id) = scene.selected_node {
                        if tessel_core::is_decal_node_effectively_visible(scene, decal_id) {
                            if let Some(decal_snapshot) = scene.decals.get(&decal_id).cloned() {
                                Frame::NONE
                                    .fill(egui::Color32::from_rgba_unmultiplied(
                                        0x18, 0x24, 0x24, 232,
                                    ))
                                    .stroke(Stroke::new(
                                        1.0_f32,
                                        egui::Color32::from_rgb(89, 217, 184),
                                    ))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(6, 3))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 3.0;
                                            ui.label(
                                                egui::RichText::new("DECAL")
                                                    .strong()
                                                    .monospace()
                                                    .size(10.0)
                                                    .color(egui::Color32::from_rgb(89, 217, 184)),
                                            );
                                            let presets: [(&str, glam::Vec3); 6] = [
                                                ("+Y", glam::Vec3::Y),
                                                ("-Y", glam::Vec3::NEG_Y),
                                                ("+X", glam::Vec3::X),
                                                ("-X", glam::Vec3::NEG_X),
                                                ("+Z", glam::Vec3::Z),
                                                ("-Z", glam::Vec3::NEG_Z),
                                            ];
                                            for (lbl, nrm) in presets {
                                                if ui
                                                    .small_button(lbl)
                                                    .on_hover_text(format!(
                                                        "Align decal outward normal (+Z) to {lbl}"
                                                    ))
                                                    .clicked()
                                                {
                                                    if let (Some(node), Ok(rot)) = (
                                                        scene.nodes.get(&decal_id),
                                                        tessel_core::quat_from_decal_normal(nrm),
                                                    ) {
                                                        let mut tx = node.transform;
                                                        tx.rotation = rot;
                                                        super::exec_history(
                                                            ui.ctx(),
                                                            history,
                                                            scene,
                                                            Command::SetNodeTransform {
                                                                node_id: decal_id,
                                                                transform: tx,
                                                            },
                                                        );
                                                    }
                                                }
                                            }
                                            if ui
                                                .small_button("View")
                                                .on_hover_text(
                                                    "Align decal outward normal (+Z) toward current camera",
                                                )
                                                .clicked()
                                            {
                                                let cam_nrm = (camera_3d.position()
                                                    - camera_3d.target)
                                                    .normalize_or_zero();
                                                if let (Some(node), Ok(rot)) = (
                                                    scene.nodes.get(&decal_id),
                                                    tessel_core::quat_from_decal_normal(cam_nrm),
                                                ) {
                                                    let mut tx = node.transform;
                                                    tx.rotation = rot;
                                                    super::exec_history(
                                                        ui.ctx(),
                                                        history,
                                                        scene,
                                                        Command::SetNodeTransform {
                                                            node_id: decal_id,
                                                            transform: tx,
                                                        },
                                                    );
                                                }
                                            }
                                            ui.separator();
                                            let mut ext = decal_snapshot.box_extents;
                                            let mut ext_changed = false;
                                            for (idx, lbl, rng) in [
                                                (0usize, "W", 0.05..=50.0_f32),
                                                (1usize, "H", 0.05..=50.0_f32),
                                                (2usize, "D", 0.02..=25.0_f32),
                                            ] {
                                                ui.label(
                                                    egui::RichText::new(lbl)
                                                        .monospace()
                                                        .size(10.0)
                                                        .color(tokens::ON_SURFACE_VARIANT),
                                                );
                                                if ui
                                                    .add(
                                                        egui::DragValue::new(&mut ext[idx])
                                                            .speed(0.02)
                                                            .range(rng)
                                                            .fixed_decimals(2),
                                                    )
                                                    .changed()
                                                {
                                                    ext_changed = true;
                                                }
                                            }
                                            if ext_changed {
                                                let mut updated = decal_snapshot;
                                                updated.box_extents = ext;
                                                super::exec_history(
                                                    ui.ctx(),
                                                    history,
                                                    scene,
                                                    Command::UpdateDecalNode {
                                                        node_id: decal_id,
                                                        decal: updated,
                                                    },
                                                );
                                            }
                                        });
                                    });
                            }
                        }
                    }
                }

                let dock_stroke = if at_pan_bounds {
                    Stroke::new(1.4_f32, bound_amber)
                } else {
                    Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT)
                };
                let dock_resp = Frame::NONE
                    .fill(egui::Color32::from_rgba_unmultiplied(0x19, 0x1C, 0x22, 225))
                    .stroke(dock_stroke)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(5, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if icons::hud_icon_button(
                                ui,
                                ToolIcon::Hand,
                                "Bounded Free Pan (toggle): drag LMB within scene bounds, H/V locks axis",
                                free_pan_active,
                            ) {
                                if free_pan_active {
                                    *free_view = false;
                                    *pan_view = false;
                                    *pan_axis_lock = PanAxisLock::Free;
                                } else {
                                    apply_camera_helper_mode(
                                        scene,
                                        interaction_tool,
                                        free_view,
                                        pan_view,
                                        pan_axis_lock,
                                        walk_view,
                                        CameraHelperMode::FreePan,
                                    );
                                }
                            }
                            if icons::hud_icon_button(
                                ui,
                                ToolIcon::PanHorizontal,
                                "Horizontal XZ Pan (H): drag LMB across floor plane (Y locked)",
                                horiz_pan_active,
                            ) {
                                if horiz_pan_active {
                                    *free_view = false;
                                    *pan_view = false;
                                    *pan_axis_lock = PanAxisLock::Free;
                                } else {
                                    apply_camera_helper_mode(
                                        scene,
                                        interaction_tool,
                                        free_view,
                                        pan_view,
                                        pan_axis_lock,
                                        walk_view,
                                        CameraHelperMode::HorizontalPan,
                                    );
                                }
                            }
                            if icons::hud_icon_button(
                                ui,
                                ToolIcon::PanVertical,
                                "Vertical Y Pan (V): drag LMB up/down between floors (XZ locked)",
                                vert_pan_active,
                            ) {
                                if vert_pan_active {
                                    *free_view = false;
                                    *pan_view = false;
                                    *pan_axis_lock = PanAxisLock::Free;
                                } else {
                                    apply_camera_helper_mode(
                                        scene,
                                        interaction_tool,
                                        free_view,
                                        pan_view,
                                        pan_axis_lock,
                                        walk_view,
                                        CameraHelperMode::VerticalPan,
                                    );
                                }
                            }
                            if icons::hud_icon_button(
                                ui,
                                ToolIcon::Orbit,
                                "Camera Orbit (toggle): drag LMB to orbit (RMB always orbits)",
                                orbit_active,
                            ) {
                                if orbit_active {
                                    *free_view = false;
                                    *pan_view = false;
                                    *walk_view = false;
                                } else {
                                    apply_camera_helper_mode(
                                        scene,
                                        interaction_tool,
                                        free_view,
                                        pan_view,
                                        pan_axis_lock,
                                        walk_view,
                                        CameraHelperMode::Orbit,
                                    );
                                }
                            }
                            if at_pan_bounds {
                                ui.label(
                                    egui::RichText::new("BOUND")
                                        .strong()
                                        .monospace()
                                        .size(9.5)
                                        .color(bound_amber),
                                )
                                .on_hover_text(
                                    "Camera target reached PanBounds limit (press F to focus or Shift+F to reset)",
                                );
                            }
                        });
                    });
                if at_pan_bounds {
                    let corner = dock_resp.response.rect.right_top() + egui::vec2(-3.0, 3.0);
                    ui.painter().circle_filled(corner, 3.5, bound_amber);
                }
            });
        });
}

const PIXEL_SELECT_DRAG_ID: &str = "tessel_px3_pixel_select_drag";

#[derive(Clone, Copy)]
enum PixelSelectDrag {
    Marquee {
        anchor: PixelCoord,
        current: PixelCoord,
    },
    Move {
        src: PixelRect,
        grab_offset: (i32, i32),
        dest: PixelCoord,
    },
}

fn pixel_rect_to_screen(
    viewport_rect: egui::Rect,
    camera_2d: &PixelCamera2D,
    canvas_w: u32,
    canvas_h: u32,
    px_rect: PixelRect,
) -> egui::Rect {
    let zoom = if camera_2d.zoom.is_finite() {
        camera_2d.zoom.max(0.01)
    } else {
        1.0
    };
    let cx = viewport_rect.min.x + viewport_rect.width() * 0.5 + camera_2d.pan[0];
    let cy = viewport_rect.min.y + viewport_rect.height() * 0.5 + camera_2d.pan[1];
    let x0 = cx + (px_rect.x as f32 - canvas_w as f32 * 0.5) * zoom;
    let y0 = cy + (px_rect.y as f32 - canvas_h as f32 * 0.5) * zoom;
    let x1 = cx + ((px_rect.x + px_rect.width) as f32 - canvas_w as f32 * 0.5) * zoom;
    let y1 = cy + ((px_rect.y + px_rect.height) as f32 - canvas_h as f32 * 0.5) * zoom;
    egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
}

fn pointer_to_clamped_pixel_coord(
    viewport_rect: egui::Rect,
    camera_2d: &PixelCamera2D,
    canvas_w: u32,
    canvas_h: u32,
    pos: egui::Pos2,
) -> Option<PixelCoord> {
    if canvas_w == 0 || canvas_h == 0 {
        return None;
    }
    let zoom = if camera_2d.zoom.is_finite() {
        camera_2d.zoom.max(0.01)
    } else {
        1.0
    };
    let cx = viewport_rect.width() * 0.5 + camera_2d.pan[0];
    let cy = viewport_rect.height() * 0.5 + camera_2d.pan[1];
    let local_x = pos.x - viewport_rect.min.x;
    let local_y = pos.y - viewport_rect.min.y;
    let px = ((local_x - cx) / zoom + canvas_w as f32 * 0.5)
        .floor()
        .clamp(0.0, (canvas_w - 1) as f32) as u32;
    let py = ((local_y - cy) / zoom + canvas_h as f32 * 0.5)
        .floor()
        .clamp(0.0, (canvas_h - 1) as f32) as u32;
    Some(PixelCoord::new(px, py))
}

fn draw_pixel_marquee_overlay(
    painter: &egui::Painter,
    screen_rect: egui::Rect,
    accent: egui::Color32,
) {
    painter.rect_stroke(
        screen_rect,
        0.0_f32,
        egui::Stroke::new(2.5_f32, egui::Color32::from_rgba_unmultiplied(0, 0, 0, 190)),
        egui::StrokeKind::Outside,
    );
    painter.rect_stroke(
        screen_rect,
        0.0_f32,
        egui::Stroke::new(1.5_f32, accent),
        egui::StrokeKind::Inside,
    );
}

fn pixel_shape_points(
    tool: PixelTool,
    start: PixelCoord,
    end: PixelCoord,
    filled: bool,
) -> Vec<PixelCoord> {
    match tool {
        PixelTool::Line => pixel_ops::line_points(start, end),
        PixelTool::Rect => {
            if filled {
                pixel_ops::rect_filled_points(start, end)
            } else {
                pixel_ops::rect_outline_points(start, end)
            }
        }
        PixelTool::Circle => pixel_ops::ellipse_points(start, end, filled),
        _ => Vec::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_pixel_viewport_input(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera_2d: &mut PixelCamera2D,
    pixel_drag_start: &mut Option<PixelCoord>,
) {
    let painter = ui.painter().with_clip_rect(rect);

    if response.dragged_by(egui::PointerButton::Middle)
        || response.dragged_by(egui::PointerButton::Secondary)
    {
        let delta = response.drag_delta();
        camera_2d.pan[0] += delta.x;
        camera_2d.pan[1] += delta.y;
        return;
    }

    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            camera_2d.zoom_by(scroll);
        }
    }

    let Some(node_id) = scene.active_pixel_node() else {
        return;
    };
    let Some((canvas_w, canvas_h, active_frame, layer_id)) =
        scene.pixel_canvases.get(&node_id).and_then(|c| {
            c.current_frame()
                .and_then(|f| f.active_layer_id())
                .map(|lid| (c.width, c.height, c.active_frame, lid))
        })
    else {
        return;
    };

    // Clamp active selection if canvas was resized smaller.
    if let Some(sel) = scene.pixel_selection {
        scene.pixel_selection = sel.clamp_to(canvas_w, canvas_h);
    }

    let pointer_to_coord = |pos: egui::Pos2| -> Option<PixelCoord> {
        let local = [pos.x - rect.min.x, pos.y - rect.min.y];
        let viewport_size = [rect.width(), rect.height()];
        camera_2d
            .screen_to_canvas(local, viewport_size, (canvas_w, canvas_h))
            .map(|(px, py)| PixelCoord::new(px, py))
    };

    // Always render persistent active selection marquee on top of canvas.
    if let Some(sel) = scene.pixel_selection {
        let sr = pixel_rect_to_screen(rect, camera_2d, canvas_w, canvas_h, sel);
        draw_pixel_marquee_overlay(&painter, sr, egui::Color32::from_rgb(120, 225, 255));
    }

    // Cancel any active shape/selection drag on Esc or right-click.
    let cancel_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape))
        || response.clicked_by(egui::PointerButton::Secondary);
    let sel_drag_id = egui::Id::new(PIXEL_SELECT_DRAG_ID);
    if cancel_pressed {
        *pixel_drag_start = None;
        ui.ctx()
            .data_mut(|d| d.remove::<PixelSelectDrag>(sel_drag_id));
    }

    // Brush outline cursor preview when hovering with Pencil or Eraser.
    if matches!(scene.pixel_tool, PixelTool::Pencil | PixelTool::Eraser) {
        if let Some(hover_pos) = response.hover_pos() {
            if let Some(coord) = pointer_to_coord(hover_pos) {
                let pts = pixel_ops::brush_stamp_points(
                    coord,
                    scene.pixel_brush_size,
                    canvas_w,
                    canvas_h,
                );
                if let (Some(first), Some(last)) = (pts.first(), pts.last()) {
                    let b_rect = PixelRect::from_corners(*first, *last);
                    let sr = pixel_rect_to_screen(rect, camera_2d, canvas_w, canvas_h, b_rect);
                    painter.rect_stroke(
                        sr,
                        0.0_f32,
                        egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 180),
                        ),
                        egui::StrokeKind::Outside,
                    );
                }
            }
        }
    }

    // Marquee / Rect Selection tool (drag to select, drag inside selection to move).
    if scene.pixel_tool == PixelTool::Select {
        let active_drag: Option<PixelSelectDrag> = ui.ctx().data(|d| d.get_temp(sel_drag_id));
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                if let Some(coord) = pointer_to_coord(pos) {
                    let drag =
                        if let Some(sel) = scene.pixel_selection.filter(|s| s.contains(coord)) {
                            PixelSelectDrag::Move {
                                src: sel,
                                grab_offset: (
                                    coord.x as i32 - sel.x as i32,
                                    coord.y as i32 - sel.y as i32,
                                ),
                                dest: PixelCoord::new(sel.x, sel.y),
                            }
                        } else {
                            PixelSelectDrag::Marquee {
                                anchor: coord,
                                current: coord,
                            }
                        };
                    ui.ctx().data_mut(|d| d.insert_temp(sel_drag_id, drag));
                }
            }
            return;
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let (Some(mut drag), Some(pos)) = (active_drag, response.interact_pointer_pos()) {
                if let Some(coord) =
                    pointer_to_clamped_pixel_coord(rect, camera_2d, canvas_w, canvas_h, pos)
                {
                    match &mut drag {
                        PixelSelectDrag::Marquee { anchor, current } => {
                            *current = coord;
                            let preview_rect = PixelRect::from_corners(*anchor, *current);
                            let sr = pixel_rect_to_screen(
                                rect,
                                camera_2d,
                                canvas_w,
                                canvas_h,
                                preview_rect,
                            );
                            painter.rect_filled(
                                sr,
                                0.0,
                                egui::Color32::from_rgba_unmultiplied(120, 225, 255, 45),
                            );
                            draw_pixel_marquee_overlay(
                                &painter,
                                sr,
                                egui::Color32::from_rgb(255, 255, 255),
                            );
                        }
                        PixelSelectDrag::Move {
                            src,
                            grab_offset,
                            dest,
                        } => {
                            let dx = (coord.x as i32 - grab_offset.0)
                                .clamp(0, canvas_w.saturating_sub(1) as i32)
                                as u32;
                            let dy = (coord.y as i32 - grab_offset.1)
                                .clamp(0, canvas_h.saturating_sub(1) as i32)
                                as u32;
                            *dest = PixelCoord::new(dx, dy);
                            let moved_rect = PixelRect::new(dest.x, dest.y, src.width, src.height)
                                .clamp_to(canvas_w, canvas_h)
                                .unwrap_or(*src);
                            let sr = pixel_rect_to_screen(
                                rect, camera_2d, canvas_w, canvas_h, moved_rect,
                            );
                            painter.rect_filled(
                                sr,
                                0.0,
                                egui::Color32::from_rgba_unmultiplied(255, 210, 90, 55),
                            );
                            draw_pixel_marquee_overlay(
                                &painter,
                                sr,
                                egui::Color32::from_rgb(255, 210, 90),
                            );
                        }
                    }
                    ui.ctx().data_mut(|d| d.insert_temp(sel_drag_id, drag));
                }
            }
            return;
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            ui.ctx()
                .data_mut(|d| d.remove::<PixelSelectDrag>(sel_drag_id));
            if let Some(drag) = active_drag {
                match drag {
                    PixelSelectDrag::Marquee { anchor, current } => {
                        let end = response
                            .interact_pointer_pos()
                            .and_then(|p| {
                                pointer_to_clamped_pixel_coord(
                                    rect, camera_2d, canvas_w, canvas_h, p,
                                )
                            })
                            .unwrap_or(current);
                        scene.set_pixel_selection(
                            PixelRect::from_corners(anchor, end).clamp_to(canvas_w, canvas_h),
                        );
                    }
                    PixelSelectDrag::Move {
                        src,
                        grab_offset,
                        dest,
                    } => {
                        let final_dest = response
                            .interact_pointer_pos()
                            .and_then(|p| {
                                pointer_to_clamped_pixel_coord(
                                    rect, camera_2d, canvas_w, canvas_h, p,
                                )
                            })
                            .map(|c| {
                                PixelCoord::new(
                                    (c.x as i32 - grab_offset.0)
                                        .clamp(0, canvas_w.saturating_sub(1) as i32)
                                        as u32,
                                    (c.y as i32 - grab_offset.1)
                                        .clamp(0, canvas_h.saturating_sub(1) as i32)
                                        as u32,
                                )
                            })
                            .unwrap_or(dest);
                        if (final_dest.x != src.x || final_dest.y != src.y)
                            && super::exec_history_ok(
                                ui.ctx(),
                                history,
                                scene,
                                Command::MovePixelRect {
                                    node_id,
                                    frame: FrameIndex(active_frame),
                                    layer_id,
                                    src,
                                    dest: final_dest,
                                },
                            )
                        {
                            scene.set_pixel_selection(
                                PixelRect::new(final_dest.x, final_dest.y, src.width, src.height)
                                    .clamp_to(canvas_w, canvas_h),
                            );
                        }
                    }
                }
            }
            return;
        }
        if response.clicked_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                let inside = pointer_to_coord(pos)
                    .is_some_and(|c| scene.pixel_selection.is_some_and(|s| s.contains(c)));
                if !inside {
                    scene.set_pixel_selection(None);
                }
            }
        }
        return;
    }

    // Shape tools with live viewport preview (`Line`, `Rect`, `Circle`).
    if matches!(
        scene.pixel_tool,
        PixelTool::Line | PixelTool::Rect | PixelTool::Circle
    ) {
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                *pixel_drag_start = pointer_to_coord(pos);
            }
            return;
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let (Some(start), Some(pos)) = (*pixel_drag_start, response.interact_pointer_pos()) {
                if let Some(end) =
                    pointer_to_clamped_pixel_coord(rect, camera_2d, canvas_w, canvas_h, pos)
                {
                    let rgba = scene
                        .palette
                        .get(scene.active_color)
                        .map(|e| e.color)
                        .unwrap_or_else(|| tessel_core::Rgba8::rgba(255, 255, 255, 255));
                    let fill_col = egui::Color32::from_rgba_unmultiplied(
                        rgba.r,
                        rgba.g,
                        rgba.b,
                        rgba.a.clamp(120, 220),
                    );
                    let bounds = PixelRect::from_corners(start, end);
                    let too_large_for_per_pixel = scene.pixel_shape_filled && bounds.area() > 4096;
                    if too_large_for_per_pixel {
                        let sr = pixel_rect_to_screen(rect, camera_2d, canvas_w, canvas_h, bounds);
                        painter.rect_filled(sr, 0.0, fill_col.gamma_multiply(0.55));
                        draw_pixel_marquee_overlay(&painter, sr, fill_col);
                    } else {
                        let base_pts = pixel_shape_points(
                            scene.pixel_tool,
                            start,
                            end,
                            scene.pixel_shape_filled,
                        );
                        let mut preview_pts = std::collections::BTreeSet::new();
                        for p in base_pts {
                            for sym in pixel_ops::expand_symmetry(
                                p,
                                canvas_w,
                                canvas_h,
                                scene.pixel_symmetry,
                            ) {
                                preview_pts.insert(sym);
                            }
                        }
                        for p in preview_pts {
                            let sr = pixel_rect_to_screen(
                                rect,
                                camera_2d,
                                canvas_w,
                                canvas_h,
                                PixelRect::from_point(p),
                            );
                            painter.rect_filled(sr, 0.0, fill_col);
                        }
                    }
                }
            }
            return;
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            if let (Some(start), Some(pos)) =
                (pixel_drag_start.take(), response.interact_pointer_pos())
            {
                if let Some(end) =
                    pointer_to_clamped_pixel_coord(rect, camera_2d, canvas_w, canvas_h, pos)
                {
                    const MAX_UI_PIXEL_SHAPE_EDITS: usize = 16_384;
                    let bounds = PixelRect::from_corners(start, end);
                    let exceeds_filled_cap = scene.pixel_shape_filled
                        && match scene.pixel_tool {
                            PixelTool::Rect => bounds.area() > MAX_UI_PIXEL_SHAPE_EDITS as u64,
                            PixelTool::Circle => {
                                bounds.area() > (MAX_UI_PIXEL_SHAPE_EDITS as u64) * 2
                            }
                            _ => false,
                        };
                    if exceeds_filled_cap {
                        super::push_ui_error(
                            ui.ctx(),
                            format!(
                                "Pixel shape exceeds the {MAX_UI_PIXEL_SHAPE_EDITS}-pixel single-edit limit. Draw a smaller shape or use Bucket Fill."
                            ),
                        );
                        return;
                    }
                    let base_pts =
                        pixel_shape_points(scene.pixel_tool, start, end, scene.pixel_shape_filled);
                    if base_pts.len() > MAX_UI_PIXEL_SHAPE_EDITS {
                        super::push_ui_error(
                            ui.ctx(),
                            format!(
                                "Pixel shape ({} pixels) exceeds the {MAX_UI_PIXEL_SHAPE_EDITS}-pixel single-edit limit. Draw a smaller shape or use Bucket Fill.",
                                base_pts.len()
                            ),
                        );
                        return;
                    }
                    let mut unique = std::collections::BTreeSet::new();
                    for p in base_pts {
                        for sym in
                            pixel_ops::expand_symmetry(p, canvas_w, canvas_h, scene.pixel_symmetry)
                        {
                            if !unique.contains(&sym) && unique.len() >= MAX_UI_PIXEL_SHAPE_EDITS {
                                super::push_ui_error(
                                    ui.ctx(),
                                    format!(
                                        "Pixel shape with symmetry exceeds the {MAX_UI_PIXEL_SHAPE_EDITS}-pixel single-edit limit. Draw a smaller shape or disable symmetry."
                                    ),
                                );
                                return;
                            }
                            unique.insert(sym);
                        }
                    }
                    let edits: Vec<PixelEdit> = unique
                        .into_iter()
                        .map(|coord| PixelEdit {
                            coord,
                            color: Some(scene.active_color),
                        })
                        .collect();
                    if !edits.is_empty() {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::DrawPixels {
                                node_id,
                                frame: FrameIndex(active_frame),
                                layer_id,
                                edits,
                            },
                        );
                    }
                }
            }
            return;
        }
    }

    let primary_active = response.clicked_by(egui::PointerButton::Primary)
        || response.dragged_by(egui::PointerButton::Primary);
    if !primary_active {
        return;
    }

    let Some(pointer) = response.interact_pointer_pos() else {
        return;
    };
    let Some(coord) = pointer_to_coord(pointer) else {
        return;
    };

    let alt = ui.input(|i| i.modifiers.alt);
    if alt || scene.pixel_tool == PixelTool::Eyedropper {
        if let Some(sampled) = scene
            .pixel_canvases
            .get(&node_id)
            .and_then(|c| c.sample_active_pixel(coord))
        {
            scene.set_active_color(sampled);
        }
        return;
    }

    let edits = match scene.pixel_tool {
        PixelTool::Pencil | PixelTool::Line | PixelTool::Rect | PixelTool::Circle => {
            let brush_sz = if scene.pixel_tool == PixelTool::Pencil {
                scene.pixel_brush_size
            } else {
                1
            };
            let mut unique = std::collections::BTreeSet::new();
            for p in pixel_ops::brush_stamp_points(coord, brush_sz, canvas_w, canvas_h) {
                for c in pixel_ops::expand_symmetry(p, canvas_w, canvas_h, scene.pixel_symmetry) {
                    unique.insert(c);
                }
            }
            unique
                .into_iter()
                .map(|coord| PixelEdit {
                    coord,
                    color: Some(scene.active_color),
                })
                .collect::<Vec<_>>()
        }
        PixelTool::Eraser => {
            let mut unique = std::collections::BTreeSet::new();
            for p in
                pixel_ops::brush_stamp_points(coord, scene.pixel_brush_size, canvas_w, canvas_h)
            {
                for c in pixel_ops::expand_symmetry(p, canvas_w, canvas_h, scene.pixel_symmetry) {
                    unique.insert(c);
                }
            }
            unique
                .into_iter()
                .map(|coord| PixelEdit { coord, color: None })
                .collect::<Vec<_>>()
        }
        PixelTool::Fill => {
            if !response.clicked_by(egui::PointerButton::Primary) {
                return;
            }
            let already_same = scene
                .pixel_canvases
                .get(&node_id)
                .and_then(|c| c.frame(FrameIndex(active_frame)))
                .and_then(|f| f.layer(layer_id))
                .is_some_and(|layer| layer.get(coord) == Some(scene.active_color));
            if !already_same {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::FloodFillPixels {
                        node_id,
                        frame: FrameIndex(active_frame),
                        layer_id,
                        start: coord,
                        color: Some(scene.active_color),
                        global: scene.pixel_fill_global,
                    },
                );
            }
            return;
        }
        PixelTool::Eyedropper | PixelTool::Select => return,
    };

    if !edits.is_empty() {
        super::exec_history(
            ui.ctx(),
            history,
            scene,
            Command::DrawPixels {
                node_id,
                frame: FrameIndex(active_frame),
                layer_id,
                edits,
            },
        );
    }
}

const VOXEL_STROKE_SESSION_ID: &str = "tessel_dp3_voxel_stroke_session";
const VOXEL_BOX_DRAG_SESSION_ID: &str = "tessel_dp3_voxel_box_drag_session";
const MAX_VOXEL_SCULPT_COORD_ABS: i32 = tessel_core::MAX_VOXEL_COORD_ABS;

#[derive(Clone)]
struct VoxelDragStrokeSession {
    scene_uid: u64,
    node_id: NodeId,
    tool: VoxelTool,
    original_voxels: std::collections::BTreeMap<VoxelCoord, Option<tessel_core::PaletteIndex>>,
    applied_voxels: std::collections::BTreeMap<VoxelCoord, Option<tessel_core::PaletteIndex>>,
    stroke_coords: std::collections::BTreeSet<VoxelCoord>,
    place_plane: Option<(glam::Vec3, glam::Vec3)>,
}

impl Default for VoxelDragStrokeSession {
    fn default() -> Self {
        Self {
            scene_uid: 0,
            node_id: NodeId(0),
            tool: VoxelTool::Place,
            original_voxels: std::collections::BTreeMap::new(),
            applied_voxels: std::collections::BTreeMap::new(),
            stroke_coords: std::collections::BTreeSet::new(),
            place_plane: None,
        }
    }
}

#[derive(Clone, Copy)]
struct VoxelBoxDragSession {
    scene_uid: u64,
    node_id: NodeId,
    start: VoxelCoord,
    end: VoxelCoord,
    plane_y: i32,
    height_offset: i32,
    height_accum_px: f32,
    dragged: bool,
}

impl Default for VoxelBoxDragSession {
    fn default() -> Self {
        Self {
            scene_uid: 0,
            node_id: NodeId(0),
            start: VoxelCoord::new(0, 0, 0),
            end: VoxelCoord::new(0, 0, 0),
            plane_y: 0,
            height_offset: 0,
            height_accum_px: 0.0,
            dragged: false,
        }
    }
}

fn cancel_voxel_drag_sessions(ctx: &egui::Context, scene: &mut SceneState) -> bool {
    let stroke_id = egui::Id::new(VOXEL_STROKE_SESSION_ID);
    let box_id = egui::Id::new(VOXEL_BOX_DRAG_SESSION_ID);
    let mut cancelled = false;
    if let Some(session) = ctx.data_mut(|d| d.remove_temp::<VoxelDragStrokeSession>(stroke_id)) {
        if session.scene_uid == scene.scene_uid() {
            if let Some(vol) = scene.voxel_volumes.get_mut(&session.node_id) {
                for (coord, prev) in session.original_voxels {
                    vol.set(coord, prev);
                }
                scene.dirty_viewport = true;
            }
        }
        cancelled = true;
    }
    if ctx
        .data_mut(|d| d.remove_temp::<VoxelBoxDragSession>(box_id))
        .is_some()
    {
        cancelled = true;
    }
    cancelled
}

fn voxel_box_stamp_bounds(base: VoxelCoord, size: [u8; 3]) -> (VoxelCoord, VoxelCoord) {
    let sx = i32::from(size[0].clamp(1, 32));
    let sy = i32::from(size[1].clamp(1, 32));
    let sz = i32::from(size[2].clamp(1, 32));
    let min_x = base.x.saturating_sub((sx - 1) / 2);
    let min_y = base.y;
    let min_z = base.z.saturating_sub((sz - 1) / 2);
    (
        VoxelCoord::new(min_x, min_y, min_z),
        VoxelCoord::new(
            min_x.saturating_add(sx - 1),
            min_y.saturating_add(sy - 1),
            min_z.saturating_add(sz - 1),
        ),
    )
}

fn expand_voxel_box_with_symmetry(
    min: VoxelCoord,
    max: VoxelCoord,
    color: Option<tessel_core::PaletteIndex>,
    hollow: bool,
    sym: tessel_core::Symmetry3D,
) -> Vec<VoxelEdit> {
    let base_edits = voxel_ops::box_fill_edits(min, max, color, hollow);
    let mut seen = std::collections::BTreeSet::new();
    let mut edits = Vec::with_capacity(base_edits.len());
    for e in base_edits {
        for coord in voxel_ops::expand_symmetry_3d(e.coord, sym) {
            if coord.x.abs() <= MAX_VOXEL_SCULPT_COORD_ABS
                && coord.y.abs() <= MAX_VOXEL_SCULPT_COORD_ABS
                && coord.z.abs() <= MAX_VOXEL_SCULPT_COORD_ABS
                && seen.insert(coord)
            {
                if edits.len() >= tessel_core::MAX_VOXEL_OP_EDITS {
                    return edits;
                }
                edits.push(VoxelEdit {
                    coord,
                    color: e.color,
                });
            }
        }
    }
    edits
}

#[derive(Clone, Copy)]
struct LocalVoxelRay {
    ray_origin: glam::Vec3,
    node_mat: glam::Mat4,
    inv: glam::Mat4,
    local_origin: glam::Vec3,
    local_dir: glam::Vec3,
}

fn raycast_horizontal_voxel_plane(
    ray: LocalVoxelRay,
    camera: &OrbitCamera,
    unit_scale: f32,
    plane_voxel_y: i32,
) -> Option<VoxelCoord> {
    if ray.local_dir.y.abs() <= 1e-5 {
        return None;
    }
    let plane_y = plane_voxel_y as f32 * unit_scale;
    let t = (plane_y - ray.local_origin.y) / ray.local_dir.y;
    let (_, eff_far) = camera.effective_clip_planes();
    let max_t = if camera.orthographic {
        eff_far * 1.5
    } else {
        eff_far
    };
    if t <= 0.0 {
        return None;
    }
    let local_hit = ray.local_origin + ray.local_dir * t;
    let world_hit = ray.node_mat.transform_point3(local_hit);
    let world_dist = (world_hit - ray.ray_origin).length();
    if !world_dist.is_finite() || world_dist >= max_t {
        return None;
    }
    let p = local_hit / unit_scale;
    let ref_pt = ray.inv.transform_point3(camera.target) / unit_scale;
    if p.is_finite()
        && ref_pt.is_finite()
        && (p.x - ref_pt.x).abs() <= 512.0
        && (p.z - ref_pt.z).abs() <= 512.0
    {
        Some(VoxelCoord::new(
            p.x.floor() as i32,
            plane_voxel_y,
            p.z.floor() as i32,
        ))
    } else {
        None
    }
}

fn raycast_arbitrary_voxel_plane(
    local_origin: glam::Vec3,
    local_dir: glam::Vec3,
    plane_point: glam::Vec3,
    plane_normal: glam::Vec3,
    unit_scale: f32,
) -> Option<VoxelCoord> {
    let denom = local_dir.dot(plane_normal);
    if denom.abs() <= 1e-5 {
        return None;
    }
    let t = (plane_point - local_origin).dot(plane_normal) / denom;
    if !t.is_finite() || t <= 0.0 {
        return None;
    }
    let hit = (local_origin + local_dir * t) / unit_scale;
    if !hit.is_finite()
        || hit.x.abs() > MAX_VOXEL_SCULPT_COORD_ABS as f32
        || hit.y.abs() > MAX_VOXEL_SCULPT_COORD_ABS as f32
        || hit.z.abs() > MAX_VOXEL_SCULPT_COORD_ABS as f32
    {
        return None;
    }
    Some(VoxelCoord::new(
        hit.x.floor() as i32,
        hit.y.floor() as i32,
        hit.z.floor() as i32,
    ))
}

fn apply_voxel_stroke_sample(
    session: &mut VoxelDragStrokeSession,
    scene: &mut SceneState,
    base_coord: VoxelCoord,
    color: Option<tessel_core::PaletteIndex>,
) {
    let sym = scene.voxel_symmetry;
    let Some(vol) = scene.voxel_volumes.get_mut(&session.node_id) else {
        return;
    };
    let mut changed = false;
    for coord in voxel_ops::expand_symmetry_3d(base_coord, sym) {
        if coord.x.abs() > MAX_VOXEL_SCULPT_COORD_ABS
            || coord.y.abs() > MAX_VOXEL_SCULPT_COORD_ABS
            || coord.z.abs() > MAX_VOXEL_SCULPT_COORD_ABS
        {
            continue;
        }
        if !session.stroke_coords.insert(coord) {
            continue;
        }
        let prev = vol.get(coord);
        if prev == color {
            continue;
        }
        session.original_voxels.entry(coord).or_insert(prev);
        vol.set(coord, color);
        session.applied_voxels.insert(coord, color);
        changed = true;
    }
    if changed {
        scene.dirty_viewport = true;
    }
}

fn finish_voxel_stroke_session(
    ctx: &egui::Context,
    session: VoxelDragStrokeSession,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    if session.scene_uid != scene.scene_uid() || session.applied_voxels.is_empty() {
        return;
    }
    if let Some(vol) = scene.voxel_volumes.get_mut(&session.node_id) {
        for (coord, prev) in &session.original_voxels {
            vol.set(*coord, *prev);
        }
    }
    let edits: Vec<VoxelEdit> = session
        .applied_voxels
        .into_iter()
        .map(|(coord, color)| VoxelEdit { coord, color })
        .collect();
    super::exec_history(
        ctx,
        history,
        scene,
        Command::SetVoxels {
            node_id: session.node_id,
            edits,
        },
    );
}

fn handle_voxel_sculpt_input(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera: &OrbitCamera,
) {
    let ctx = ui.ctx();
    let alt = ui.input(|i| i.modifiers.alt);
    let shift = ui.input(|i| i.modifiers.shift);
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let stroke_id = egui::Id::new(VOXEL_STROKE_SESSION_ID);
    let box_id = egui::Id::new(VOXEL_BOX_DRAG_SESSION_ID);

    // Flush any active stroke if primary button was released outside drag_stopped or tool changed.
    let existing_stroke = ctx.data(|d| d.get_temp::<VoxelDragStrokeSession>(stroke_id));
    if let Some(session) = existing_stroke {
        if !primary_down
            || session.scene_uid != scene.scene_uid()
            || session.tool != scene.voxel_tool
        {
            ctx.data_mut(|d| d.remove_temp::<VoxelDragStrokeSession>(stroke_id));
            finish_voxel_stroke_session(ctx, session, scene, history);
        }
    }
    let existing_box = ctx.data(|d| d.get_temp::<VoxelBoxDragSession>(box_id));
    if let Some(session) = existing_box {
        if !primary_down
            || session.scene_uid != scene.scene_uid()
            || scene.voxel_tool != VoxelTool::BoxFill
        {
            ctx.data_mut(|d| d.remove_temp::<VoxelBoxDragSession>(box_id));
            if session.scene_uid == scene.scene_uid() && scene.voxel_tool == VoxelTool::BoxFill {
                let box_cfg = super::get_voxel_box_tool_settings(ctx);
                let (min, max) = if session.dragged {
                    (
                        VoxelCoord::new(
                            session.start.x.min(session.end.x),
                            session.start.y.min(session.end.y),
                            session.start.z.min(session.end.z),
                        ),
                        VoxelCoord::new(
                            session.start.x.max(session.end.x),
                            session.start.y.max(session.end.y),
                            session.start.z.max(session.end.z),
                        ),
                    )
                } else {
                    voxel_box_stamp_bounds(session.start, box_cfg.size)
                };
                let edits = expand_voxel_box_with_symmetry(
                    min,
                    max,
                    Some(scene.active_color),
                    box_cfg.hollow,
                    scene.voxel_symmetry,
                );
                if !edits.is_empty() {
                    super::exec_history(
                        ctx,
                        history,
                        scene,
                        Command::SetVoxels {
                            node_id: session.node_id,
                            edits,
                        },
                    );
                }
            }
        }
    }

    let Some(node_id) = scene.active_voxel_node() else {
        return;
    };
    if !scene.voxel_volumes.contains_key(&node_id) {
        return;
    }

    let pointer = response
        .interact_pointer_pos()
        .or_else(|| response.hover_pos());
    let Some(pointer) = pointer else {
        return;
    };

    let uv = [
        (pointer.x - rect.min.x) / rect.width().max(1.0),
        (pointer.y - rect.min.y) / rect.height().max(1.0),
    ];
    let aspect = rect.width() / rect.height().max(1.0);
    let (ray_origin, ray_dir) = camera.screen_ray(uv, aspect);
    let node_mat = scene.node_world_matrix(node_id);
    let Some((inv, local_origin, local_dir)) = world_ray_to_local(node_mat, ray_origin, ray_dir)
    else {
        return;
    };
    let local_ray = LocalVoxelRay {
        ray_origin,
        node_mat,
        inv,
        local_origin,
        local_dir,
    };

    let hit = scene.voxel_volumes.get(&node_id).and_then(|vol| {
        voxel_ops::raycast_voxels(vol, local_origin, local_dir, scene.unit_scale, 256)
    });

    // Eyedropper (Alt+Click or Eyedropper tool).
    if alt || scene.voxel_tool == VoxelTool::Eyedropper {
        if response.clicked_by(egui::PointerButton::Primary) {
            if let Some(h) = hit {
                if let Some(color) = scene
                    .voxel_volumes
                    .get(&node_id)
                    .and_then(|v| v.get(h.voxel))
                {
                    scene.active_color = color;
                }
            }
        }
        return;
    }

    // 1. BoxFill: supports both click-stamp (configured X/Y/Z + hollow + symmetry) and drag-to-box!
    if scene.voxel_tool == VoxelTool::BoxFill {
        if response.drag_started_by(egui::PointerButton::Primary) {
            let start = hit
                .map(|h| h.adjacent())
                .or_else(|| raycast_horizontal_voxel_plane(local_ray, camera, scene.unit_scale, 0));
            if let Some(start) = start {
                ctx.data_mut(|d| {
                    d.insert_temp(
                        box_id,
                        VoxelBoxDragSession {
                            scene_uid: scene.scene_uid(),
                            node_id,
                            start,
                            end: start,
                            plane_y: start.y,
                            height_offset: 0,
                            height_accum_px: 0.0,
                            dragged: false,
                        },
                    );
                });
            }
            return;
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(mut session) = ctx.data(|d| d.get_temp::<VoxelBoxDragSession>(box_id)) {
                if shift {
                    session.height_accum_px -= response.drag_delta().y;
                    let step = (session.height_accum_px / 14.0).trunc() as i32;
                    if step != 0 {
                        session.height_accum_px -= step as f32 * 14.0;
                        session.height_offset = (session.height_offset + step).clamp(-32, 32);
                        session.end.y = session.plane_y.saturating_add(session.height_offset);
                        session.dragged = session.end != session.start;
                    }
                } else if let Some(plane_pt) = raycast_horizontal_voxel_plane(
                    local_ray,
                    camera,
                    scene.unit_scale,
                    session.plane_y,
                ) {
                    session.end = VoxelCoord::new(
                        plane_pt.x,
                        session.plane_y.saturating_add(session.height_offset),
                        plane_pt.z,
                    );
                    session.dragged = session.end != session.start;
                }
                ctx.data_mut(|d| d.insert_temp(box_id, session));
            }
            return;
        }
        if response.clicked_by(egui::PointerButton::Primary) {
            let base = hit
                .map(|h| h.adjacent())
                .or_else(|| raycast_horizontal_voxel_plane(local_ray, camera, scene.unit_scale, 0));
            if let Some(base_coord) = base {
                let box_cfg = super::get_voxel_box_tool_settings(ctx);
                let (min, max) = voxel_box_stamp_bounds(base_coord, box_cfg.size);
                let edits = expand_voxel_box_with_symmetry(
                    min,
                    max,
                    Some(scene.active_color),
                    box_cfg.hollow,
                    scene.voxel_symmetry,
                );
                if !edits.is_empty() {
                    super::exec_history(ctx, history, scene, Command::SetVoxels { node_id, edits });
                }
            }
        }
        return;
    }

    // 2. EllipsoidFill: single-click stamp with symmetry (previewed by ghost overlay).
    if scene.voxel_tool == VoxelTool::EllipsoidFill {
        if !response.clicked_by(egui::PointerButton::Primary) {
            return;
        }
        let base_coord = hit
            .map(|h| h.adjacent())
            .or_else(|| raycast_horizontal_voxel_plane(local_ray, camera, scene.unit_scale, 0));
        let Some(base_coord) = base_coord else {
            return;
        };
        let r = i32::from(scene.voxel_ellipsoid_radius.clamp(1, 8));
        let rf = r as f32;
        let center = if let Some(h) = hit {
            VoxelCoord::new(
                h.voxel.x + h.normal.x * (r + 1),
                h.voxel.y + h.normal.y * (r + 1),
                h.voxel.z + h.normal.z * (r + 1),
            )
        } else {
            VoxelCoord::new(base_coord.x, base_coord.y + r, base_coord.z)
        };
        let base_edits =
            voxel_ops::ellipsoid_fill_edits(center, [rf, rf, rf], Some(scene.active_color));
        let mut seen = std::collections::BTreeSet::new();
        let mut edits = Vec::with_capacity(base_edits.len());
        for e in base_edits {
            for coord in voxel_ops::expand_symmetry_3d(e.coord, scene.voxel_symmetry) {
                if coord.x.abs() <= MAX_VOXEL_SCULPT_COORD_ABS
                    && coord.y.abs() <= MAX_VOXEL_SCULPT_COORD_ABS
                    && coord.z.abs() <= MAX_VOXEL_SCULPT_COORD_ABS
                    && seen.insert(coord)
                {
                    edits.push(VoxelEdit {
                        coord,
                        color: e.color,
                    });
                }
            }
        }
        if !edits.is_empty() {
            super::exec_history(ctx, history, scene, Command::SetVoxels { node_id, edits });
        }
        return;
    }

    // 3. Place / Erase / Paint: support BOTH click AND continuous primary drag stroke (1 Undo entry per stroke!).
    let tool = scene.voxel_tool;
    let color = match tool {
        VoxelTool::Place | VoxelTool::Paint => Some(scene.active_color),
        VoxelTool::Erase => None,
        _ => return,
    };

    if response.drag_started_by(egui::PointerButton::Primary) {
        let mut session = VoxelDragStrokeSession {
            scene_uid: scene.scene_uid(),
            node_id,
            tool,
            original_voxels: std::collections::BTreeMap::new(),
            applied_voxels: std::collections::BTreeMap::new(),
            stroke_coords: std::collections::BTreeSet::new(),
            place_plane: None,
        };
        let target = match tool {
            VoxelTool::Place => {
                if let Some(h) = hit {
                    let adj = h.adjacent();
                    let n = h.normal.as_vec3();
                    if n.length_squared() > 0.5 {
                        let center = (glam::Vec3::new(adj.x as f32, adj.y as f32, adj.z as f32)
                            + glam::Vec3::splat(0.5))
                            * scene.unit_scale;
                        session.place_plane = Some((center, n));
                    }
                    Some(adj)
                } else {
                    let g = raycast_horizontal_voxel_plane(local_ray, camera, scene.unit_scale, 0);
                    if let Some(c) = g {
                        session.place_plane = Some((
                            glam::Vec3::new(
                                (c.x as f32 + 0.5) * scene.unit_scale,
                                0.5 * scene.unit_scale,
                                (c.z as f32 + 0.5) * scene.unit_scale,
                            ),
                            glam::Vec3::Y,
                        ));
                    }
                    g
                }
            }
            VoxelTool::Erase | VoxelTool::Paint => hit.map(|h| h.voxel),
            _ => None,
        };
        if let Some(coord) = target {
            apply_voxel_stroke_sample(&mut session, scene, coord, color);
        }
        ctx.data_mut(|d| d.insert_temp(stroke_id, session));
        return;
    }

    if response.dragged_by(egui::PointerButton::Primary) {
        if let Some(mut session) = ctx.data(|d| d.get_temp::<VoxelDragStrokeSession>(stroke_id)) {
            let target = match tool {
                VoxelTool::Place => {
                    if let Some(h) = hit {
                        if !session.stroke_coords.contains(&h.voxel) {
                            Some(h.adjacent())
                        } else if let Some((pt, norm)) = session.place_plane {
                            raycast_arbitrary_voxel_plane(
                                local_origin,
                                local_dir,
                                pt,
                                norm,
                                scene.unit_scale,
                            )
                        } else {
                            None
                        }
                    } else if let Some((pt, norm)) = session.place_plane {
                        raycast_arbitrary_voxel_plane(
                            local_origin,
                            local_dir,
                            pt,
                            norm,
                            scene.unit_scale,
                        )
                    } else {
                        raycast_horizontal_voxel_plane(local_ray, camera, scene.unit_scale, 0)
                    }
                }
                VoxelTool::Erase | VoxelTool::Paint => hit.map(|h| h.voxel),
                _ => None,
            };
            if let Some(coord) = target {
                apply_voxel_stroke_sample(&mut session, scene, coord, color);
            }
            ctx.data_mut(|d| d.insert_temp(stroke_id, session));
        }
        return;
    }

    if response.clicked_by(egui::PointerButton::Primary) {
        let base_coord = match tool {
            VoxelTool::Place => hit
                .map(|h| h.adjacent())
                .or_else(|| raycast_horizontal_voxel_plane(local_ray, camera, scene.unit_scale, 0)),
            VoxelTool::Erase | VoxelTool::Paint => hit.map(|h| h.voxel),
            _ => None,
        };
        let Some(base_coord) = base_coord else {
            return;
        };
        let edits: Vec<VoxelEdit> = voxel_ops::expand_symmetry_3d(base_coord, scene.voxel_symmetry)
            .into_iter()
            .filter(|c| {
                c.x.abs() <= MAX_VOXEL_SCULPT_COORD_ABS
                    && c.y.abs() <= MAX_VOXEL_SCULPT_COORD_ABS
                    && c.z.abs() <= MAX_VOXEL_SCULPT_COORD_ABS
            })
            .map(|coord| VoxelEdit { coord, color })
            .collect();
        if !edits.is_empty() {
            super::exec_history(ctx, history, scene, Command::SetVoxels { node_id, edits });
        }
    }
}

fn draw_projected_wire_box(
    painter: &egui::Painter,
    world_mat: glam::Mat4,
    local_min: glam::Vec3,
    local_max: glam::Vec3,
    camera: &OrbitCamera,
    rect: egui::Rect,
    stroke: egui::Stroke,
) {
    let corners = [
        glam::Vec3::new(local_min.x, local_min.y, local_min.z),
        glam::Vec3::new(local_max.x, local_min.y, local_min.z),
        glam::Vec3::new(local_max.x, local_max.y, local_min.z),
        glam::Vec3::new(local_min.x, local_max.y, local_min.z),
        glam::Vec3::new(local_min.x, local_min.y, local_max.z),
        glam::Vec3::new(local_max.x, local_min.y, local_max.z),
        glam::Vec3::new(local_max.x, local_max.y, local_max.z),
        glam::Vec3::new(local_min.x, local_max.y, local_max.z),
    ];
    let projected: [Option<egui::Pos2>; 8] = std::array::from_fn(|i| {
        project_world_point(world_mat.transform_point3(corners[i]), camera, rect)
    });
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for (a, b) in EDGES {
        if let (Some(pa), Some(pb)) = (projected[a], projected[b]) {
            painter.line_segment([pa, pb], stroke);
        }
    }
}

fn draw_voxel_tool_ghost_overlay(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &SceneState,
    camera: &OrbitCamera,
    hover_voxel: Option<VoxelCoord>,
) {
    let Some(node_id) = scene.active_voxel_node() else {
        return;
    };
    let world_mat = scene.node_world_matrix(node_id);
    let s = scene.unit_scale;
    let painter = ui.painter().with_clip_rect(rect);
    let primary_stroke = egui::Stroke::new(
        1.6_f32,
        egui::Color32::from_rgba_unmultiplied(245, 165, 65, 220),
    );
    let sym_stroke = egui::Stroke::new(
        1.2_f32,
        egui::Color32::from_rgba_unmultiplied(90, 200, 245, 160),
    );

    let resolve_ground_hover = || -> Option<VoxelCoord> {
        let pointer = response.hover_pos()?;
        let uv = [
            (pointer.x - rect.min.x) / rect.width().max(1.0),
            (pointer.y - rect.min.y) / rect.height().max(1.0),
        ];
        let aspect = rect.width() / rect.height().max(1.0);
        let (orig, dir) = camera.screen_ray(uv, aspect);
        let (inv, local_origin, local_dir) = world_ray_to_local(world_mat, orig, dir)?;
        raycast_horizontal_voxel_plane(
            LocalVoxelRay {
                ray_origin: orig,
                node_mat: world_mat,
                inv,
                local_origin,
                local_dir,
            },
            camera,
            s,
            0,
        )
    };

    match scene.voxel_tool {
        VoxelTool::BoxFill => {
            let box_cfg = super::get_voxel_box_tool_settings(ui.ctx());
            let drag = ui
                .ctx()
                .data(|d| {
                    d.get_temp::<VoxelBoxDragSession>(egui::Id::new(VOXEL_BOX_DRAG_SESSION_ID))
                })
                .filter(|sess| sess.scene_uid == scene.scene_uid() && sess.node_id == node_id);
            let bounds = if let Some(sess) = drag {
                if sess.dragged {
                    Some((
                        VoxelCoord::new(
                            sess.start.x.min(sess.end.x),
                            sess.start.y.min(sess.end.y),
                            sess.start.z.min(sess.end.z),
                        ),
                        VoxelCoord::new(
                            sess.start.x.max(sess.end.x),
                            sess.start.y.max(sess.end.y),
                            sess.start.z.max(sess.end.z),
                        ),
                    ))
                } else {
                    Some(voxel_box_stamp_bounds(sess.start, box_cfg.size))
                }
            } else {
                hover_voxel
                    .or_else(resolve_ground_hover)
                    .map(|base| voxel_box_stamp_bounds(base, box_cfg.size))
            };
            let Some((mn, mx)) = bounds else {
                return;
            };
            let draw_box_voxel = |a: VoxelCoord, b: VoxelCoord, stroke: egui::Stroke| {
                let lo = glam::Vec3::new(
                    a.x.min(b.x) as f32 * s,
                    a.y.min(b.y) as f32 * s,
                    a.z.min(b.z) as f32 * s,
                );
                let hi = glam::Vec3::new(
                    (a.x.max(b.x) + 1) as f32 * s,
                    (a.y.max(b.y) + 1) as f32 * s,
                    (a.z.max(b.z) + 1) as f32 * s,
                );
                draw_projected_wire_box(&painter, world_mat, lo, hi, camera, rect, stroke);
            };
            draw_box_voxel(mn, mx, primary_stroke);
            // Draw symmetry mirror preview boxes.
            let sym = scene.voxel_symmetry;
            if sym.x || sym.y || sym.z {
                let mn_sym = voxel_ops::expand_symmetry_3d(mn, sym);
                let mx_sym = voxel_ops::expand_symmetry_3d(mx, sym);
                for i in 1..mn_sym.len().min(mx_sym.len()) {
                    draw_box_voxel(mn_sym[i], mx_sym[i], sym_stroke);
                }
            }
            // Show compact dimension badge near top corner of preview box.
            let dx = (mx.x - mn.x).abs() + 1;
            let dy = (mx.y - mn.y).abs() + 1;
            let dz = (mx.z - mn.z).abs() + 1;
            let top_world = world_mat.transform_point3(glam::Vec3::new(
                ((mn.x + mx.x) as f32 * 0.5 + 0.5) * s,
                (mx.y + 1) as f32 * s,
                ((mn.z + mx.z) as f32 * 0.5 + 0.5) * s,
            ));
            if let Some(pos) = project_world_point(top_world, camera, rect) {
                let tag = if box_cfg.hollow {
                    format!("{dx}×{dy}×{dz} Hollow")
                } else {
                    format!("{dx}×{dy}×{dz}")
                };
                painter.text(
                    pos - egui::vec2(0.0, 12.0),
                    egui::Align2::CENTER_BOTTOM,
                    tag,
                    egui::FontId::monospace(10.5),
                    egui::Color32::from_rgb(255, 224, 178),
                );
            }
        }
        VoxelTool::EllipsoidFill => {
            let Some(base) = hover_voxel.or_else(resolve_ground_hover) else {
                return;
            };
            let r = i32::from(scene.voxel_ellipsoid_radius.clamp(1, 8));
            let center = VoxelCoord::new(base.x, base.y + r, base.z);
            let draw_ellipsoid = |c: VoxelCoord, stroke: egui::Stroke| {
                let lc = glam::Vec3::new(c.x as f32 + 0.5, c.y as f32 + 0.5, c.z as f32 + 0.5) * s;
                let rad = (r as f32 + 0.5) * s;
                const SEGS: usize = 20;
                for plane in 0..3 {
                    let mut prev: Option<egui::Pos2> = None;
                    for i in 0..=SEGS {
                        let a = (i as f32 / SEGS as f32) * std::f32::consts::TAU;
                        let (ca, sa) = (a.cos() * rad, a.sin() * rad);
                        let off = match plane {
                            0 => glam::Vec3::new(ca, sa, 0.0),
                            1 => glam::Vec3::new(ca, 0.0, sa),
                            _ => glam::Vec3::new(0.0, ca, sa),
                        };
                        let pt =
                            project_world_point(world_mat.transform_point3(lc + off), camera, rect);
                        if let (Some(p0), Some(p1)) = (prev, pt) {
                            painter.line_segment([p0, p1], stroke);
                        }
                        prev = pt;
                    }
                }
            };
            draw_ellipsoid(center, primary_stroke);
            let sym = scene.voxel_symmetry;
            if sym.x || sym.y || sym.z {
                for mc in voxel_ops::expand_symmetry_3d(center, sym)
                    .into_iter()
                    .skip(1)
                {
                    draw_ellipsoid(mc, sym_stroke);
                }
            }
        }
        _ => {}
    }
}

/// Computes the world-space AABB `(min, max)` of `node_id` geometry (recursing into `Group`
/// children up to 16 hops). Returns `None` for hidden or empty nodes.
fn selected_node_geometry_bounds(
    scene: &SceneState,
    node_id: NodeId,
    depth: usize,
) -> Option<(glam::Vec3, glam::Vec3)> {
    if depth >= 16 || !node_is_effectively_visible(scene, node_id) {
        return None;
    }
    let node = scene.nodes.get(&node_id)?;
    if node.kind == tessel_core::NodeKind::Group {
        let mut wmin = glam::Vec3::splat(f32::INFINITY);
        let mut wmax = glam::Vec3::splat(f32::NEG_INFINITY);
        let mut any = false;
        for (&cid, cnode) in &scene.nodes {
            if cnode.parent == Some(node_id) {
                if let Some((cmin, cmax)) = selected_node_geometry_bounds(scene, cid, depth + 1) {
                    wmin = wmin.min(cmin);
                    wmax = wmax.max(cmax);
                    any = true;
                }
            }
        }
        return (any && wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax));
    }
    let base_mat = scene.node_world_matrix(node_id);
    let parent_override = scene
        .character_rig
        .as_ref()
        .and_then(|r| r.node_parent_overrides.get(&node_id).copied());
    let mat = match (parent_override, scene.character_rig.as_ref()) {
        (Some(ps_key), Some(rig)) => tessel_core::CharacterRig::compute_node_override_matrix(
            ps_key,
            base_mat,
            &rig.world_pose_matrices(),
            &rig.world_rest_matrices(),
        ),
        _ => base_mat,
    };
    if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
        if !mesh.vertices.is_empty() {
            let rest_mat = scene.node_rest_world_matrix(node_id);
            let skin_ctx = if parent_override.is_none() {
                scene
                    .character_rig
                    .as_ref()
                    .filter(|r| {
                        r.should_skin_node_with_kind(node_id, tessel_core::NodeKind::LowPolyMesh)
                    })
                    .and_then(|rig| {
                        let solver = tessel_core::AutoSkinSolver::from_rig(rig, 1.0)?;
                        let mats = solver.skin_matrices(rig);
                        let is_identity = mats
                            .iter()
                            .all(|m| m.abs_diff_eq(glam::Mat4::IDENTITY, 1e-4));
                        (!is_identity).then_some((solver, mats))
                    })
            } else {
                None
            };
            let active_morphs: Vec<(f32, &std::collections::BTreeMap<usize, glam::Vec3>)> = mesh
                .morphs
                .iter()
                .filter_map(|m| {
                    let w = scene
                        .effective_morph_weight(node_id, &m.name)
                        .unwrap_or(m.default_weight);
                    (w.abs() > 1e-5).then_some((w, &m.deltas))
                })
                .collect();
            if skin_ctx.is_some() || !active_morphs.is_empty() {
                let mut wmin = glam::Vec3::splat(f32::INFINITY);
                let mut wmax = glam::Vec3::splat(f32::NEG_INFINITY);
                for (vi, &v) in mesh.vertices.iter().enumerate() {
                    let mut lv = v;
                    for &(w, deltas) in &active_morphs {
                        if let Some(&delta) = deltas.get(&vi) {
                            lv += delta * w;
                        }
                    }
                    let mut wp = mat.transform_point3(lv);
                    if let Some((solver, skin_mats)) = &skin_ctx {
                        let w = mesh.skin_weights.get(&vi).copied().unwrap_or_else(|| {
                            let rest_wp = rest_mat.transform_point3(v);
                            solver.weights_for_vertex(Some(node_id), rest_wp)
                        });
                        let (sp, _) = solver.deform_point_normal(skin_mats, w, wp, glam::Vec3::Y);
                        wp = sp;
                    }
                    wmin = wmin.min(wp);
                    wmax = wmax.max(wp);
                }
                if wmin.is_finite() && wmax.is_finite() {
                    return Some((wmin, wmax));
                }
            }
            let (lmin, lmax) = mesh.bounds();
            let (wmin, wmax) = transform_aabb(mat, lmin, lmax);
            return (wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax));
        }
    }
    if let Some(vol) = scene.voxel_volumes.get(&node_id) {
        if !vol.is_empty() {
            let s = scene.unit_scale;
            if parent_override.is_none() {
                if let Some(rig) = scene.character_rig.as_ref().filter(|r| {
                    r.should_skin_node_with_kind(node_id, tessel_core::NodeKind::VoxelVolume)
                }) {
                    if let Some(solver) = tessel_core::AutoSkinSolver::from_rig(rig, 1.0) {
                        let skin_mats = solver.skin_matrices(rig);
                        let is_identity = skin_mats
                            .iter()
                            .all(|m| m.abs_diff_eq(glam::Mat4::IDENTITY, 1e-4));
                        if !is_identity {
                            let rest_mat = scene.node_rest_world_matrix(node_id);
                            let mut wmin = glam::Vec3::splat(f32::INFINITY);
                            let mut wmax = glam::Vec3::splat(f32::NEG_INFINITY);
                            let half = glam::Vec3::splat(s * 0.5);
                            for (coord, _) in vol.iter_voxels() {
                                let base = glam::Vec3::new(
                                    coord.x as f32 * s,
                                    coord.y as f32 * s,
                                    coord.z as f32 * s,
                                );
                                let center_local = base + half;
                                let rest_wp = rest_mat.transform_point3(center_local);
                                let w = solver.weights_for_vertex(Some(node_id), rest_wp);
                                for corner in [base, base + glam::Vec3::splat(s)] {
                                    let wp = mat.transform_point3(corner);
                                    let (sp, _) = solver.deform_point_normal(
                                        &skin_mats,
                                        w,
                                        wp,
                                        glam::Vec3::Y,
                                    );
                                    wmin = wmin.min(sp);
                                    wmax = wmax.max(sp);
                                }
                            }
                            if wmin.is_finite() && wmax.is_finite() {
                                return Some((wmin, wmax));
                            }
                        }
                    }
                }
            }
            let mut min_c = glam::IVec3::splat(i32::MAX);
            let mut max_c = glam::IVec3::splat(i32::MIN);
            for (coord, _) in vol.iter_voxels() {
                min_c = min_c.min(glam::IVec3::new(coord.x, coord.y, coord.z));
                max_c = max_c.max(glam::IVec3::new(coord.x, coord.y, coord.z));
            }
            let lmin = min_c.as_vec3() * s;
            let lmax = (max_c + glam::IVec3::ONE).as_vec3() * s;
            let (wmin, wmax) = transform_aabb(mat, lmin, lmax);
            return (wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax));
        }
    }
    None
}

/// Computes the world-space AABB `(min, max)` of `node_id` for selection brackets.
pub fn selected_node_world_bounds(
    scene: &SceneState,
    node_id: NodeId,
) -> Option<(glam::Vec3, glam::Vec3)> {
    if !node_is_effectively_visible(scene, node_id) {
        return None;
    }
    if let Some(bounds) = selected_node_geometry_bounds(scene, node_id, 0) {
        return Some(bounds);
    }
    if let Some(decal) = scene.decals.get(&node_id) {
        let mat = tessel_core::decal_node_world_matrix(scene, node_id);
        let ext = glam::Vec3::from_array(decal.box_extents).max(glam::Vec3::splat(0.01));
        let (wmin, wmax) = transform_aabb(mat, -ext, ext);
        if wmin.is_finite() && wmax.is_finite() {
            return Some((wmin, wmax));
        }
    }
    if scene.scene_lights.contains_key(&node_id) {
        let center =
            tessel_core::light_node_world_matrix(scene, node_id).transform_point3(glam::Vec3::ZERO);
        if center.is_finite() {
            return Some((
                center - glam::Vec3::splat(0.24),
                center + glam::Vec3::splat(0.24),
            ));
        }
    }
    let center = scene
        .node_world_matrix(node_id)
        .transform_point3(glam::Vec3::ZERO);
    center.is_finite().then_some((
        center - glam::Vec3::splat(0.25),
        center + glam::Vec3::splat(0.25),
    ))
}

fn transform_aabb(mat: glam::Mat4, min: glam::Vec3, max: glam::Vec3) -> (glam::Vec3, glam::Vec3) {
    tessel_core::math::transform_aabb_finite(mat, min, max).unwrap_or((
        glam::Vec3::splat(f32::INFINITY),
        glam::Vec3::splat(f32::NEG_INFINITY),
    ))
}

fn rig_bounds_cache_key(scene: &SceneState) -> (usize, u32, u32) {
    scene
        .character_rig
        .as_ref()
        .map(|r| {
            let dur_bits = r
                .animations
                .get(r.active_animation)
                .map(|c| c.duration_secs.to_bits())
                .unwrap_or(0);
            (r.active_animation, r.playback_time.to_bits(), dur_bits)
        })
        .unwrap_or((0, 0, 0))
}

/// Computes the combined world-space AABB `(min, max)` across all visible 3D nodes,
/// instanced meshes, and active character rig bones in `scene`.
pub fn scene_world_bounds(scene: &SceneState) -> Option<(glam::Vec3, glam::Vec3)> {
    let mut wmin = glam::Vec3::splat(f32::INFINITY);
    let mut wmax = glam::Vec3::splat(f32::NEG_INFINITY);
    let mut any = false;

    let mut expand = |bmin: glam::Vec3, bmax: glam::Vec3| {
        if bmin.is_finite() && bmax.is_finite() {
            wmin = wmin.min(bmin);
            wmax = wmax.max(bmax);
            any = true;
        }
    };

    for (&nid, node) in &scene.nodes {
        if !node_is_effectively_visible(scene, nid) {
            continue;
        }
        if matches!(
            node.kind,
            tessel_core::NodeKind::VoxelVolume | tessel_core::NodeKind::LowPolyMesh
        ) {
            if let Some((nmin, nmax)) = selected_node_geometry_bounds(scene, nid, 0) {
                expand(nmin, nmax);
                if let (Some(mesh), Some(instances)) = (
                    scene.lowpoly_meshes.get(&nid),
                    scene.mesh_instances.get(&nid),
                ) {
                    if !mesh.vertices.is_empty() {
                        let (lmin, lmax) = mesh.bounds();
                        let base_mat = scene.node_world_matrix(nid);
                        for inst in instances {
                            let inst_mat = glam::Mat4::from_scale_rotation_translation(
                                inst.scale,
                                inst.rotation,
                                inst.translation,
                            );
                            let (imin, imax) = transform_aabb(base_mat * inst_mat, lmin, lmax);
                            expand(imin, imax);
                        }
                    }
                }
            }
        }
    }

    if scene.active_mode == AppMode::Character {
        if let Some(rig) = scene.character_rig.as_ref() {
            for mat in rig.world_pose_matrices().values() {
                let p = mat.transform_point3(glam::Vec3::ZERO);
                expand(p, p);
            }
        }
    }

    any.then_some((wmin, wmax))
}

fn cached_scene_world_bounds(
    ctx: &egui::Context,
    scene: &SceneState,
    bypass_cache: bool,
) -> Option<(glam::Vec3, glam::Vec3)> {
    if bypass_cache {
        return scene_world_bounds(scene);
    }
    let cache_key = (
        scene.scene_uid(),
        scene.revision,
        rig_bounds_cache_key(scene),
    );
    let cache_id = egui::Id::new("tessel_scene_bounds_cache");
    if let Some((cached_key, cached_bounds)) = ctx.data(|d| {
        d.get_temp::<(
            (u64, u64, (usize, u32, u32)),
            Option<(glam::Vec3, glam::Vec3)>,
        )>(cache_id)
    }) {
        if cached_key == cache_key {
            return cached_bounds;
        }
    }
    let computed = scene_world_bounds(scene);
    ctx.data_mut(|d| d.insert_temp(cache_id, (cache_key, computed)));
    computed
}

/// Projects a world-space AABB into a padded 2D screen rectangle inside `viewport_rect`.
pub fn project_bounds_to_screen_rect(
    min: glam::Vec3,
    max: glam::Vec3,
    camera: &OrbitCamera,
    viewport_rect: egui::Rect,
) -> Option<egui::Rect> {
    let w = viewport_rect.width().max(1.0);
    let h = viewport_rect.height().max(1.0);
    let aspect = w / h;
    let vp = camera.view_proj(aspect);

    let mut smin = egui::pos2(f32::INFINITY, f32::INFINITY);
    let mut smax = egui::pos2(f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut any_visible = false;

    for dx in [min.x, max.x] {
        for dy in [min.y, max.y] {
            for dz in [min.z, max.z] {
                let clip = vp * glam::Vec4::new(dx, dy, dz, 1.0);
                if clip.w <= 1e-4 {
                    continue;
                }
                let ndc = clip.truncate() / clip.w;
                let sx = viewport_rect.left() + (ndc.x * 0.5 + 0.5) * w;
                let sy = viewport_rect.top() + (0.5 - ndc.y * 0.5) * h;
                smin.x = smin.x.min(sx);
                smin.y = smin.y.min(sy);
                smax.x = smax.x.max(sx);
                smax.y = smax.y.max(sy);
                any_visible = true;
            }
        }
    }
    if !any_visible {
        return None;
    }
    let rect = egui::Rect::from_min_max(smin, smax).expand(8.0);
    if !rect.intersects(viewport_rect) {
        return None;
    }
    Some(rect.intersect(viewport_rect))
}

fn draw_selection_brackets(
    ui: &egui::Ui,
    viewport_rect: egui::Rect,
    selected_bounds: Option<(glam::Vec3, glam::Vec3)>,
    selected_name: Option<&str>,
    camera: &OrbitCamera,
) {
    let Some((wmin, wmax)) = selected_bounds else {
        return;
    };
    let Some(sel) = project_bounds_to_screen_rect(wmin, wmax, camera, viewport_rect) else {
        return;
    };

    let painter = ui.painter_at(viewport_rect);
    let stroke = Stroke::new(2.2_f32, tokens::PRIMARY);
    let arm_x = (sel.width() * 0.22).clamp(8.0, 22.0);
    let arm_y = (sel.height() * 0.22).clamp(8.0, 22.0);

    // Left `[` bracket (top-left + bottom-left corners)
    let tl = sel.left_top();
    let bl = sel.left_bottom();
    painter.line_segment([tl, egui::pos2(tl.x + arm_x, tl.y)], stroke);
    painter.line_segment([tl, egui::pos2(tl.x, tl.y + arm_y)], stroke);
    painter.line_segment([bl, egui::pos2(bl.x + arm_x, bl.y)], stroke);
    painter.line_segment([bl, egui::pos2(bl.x, bl.y - arm_y)], stroke);

    // Right `]` bracket (top-right + bottom-right corners)
    let tr = sel.right_top();
    let br = sel.right_bottom();
    painter.line_segment([tr, egui::pos2(tr.x - arm_x, tr.y)], stroke);
    painter.line_segment([tr, egui::pos2(tr.x, tr.y + arm_y)], stroke);
    painter.line_segment([br, egui::pos2(br.x - arm_x, br.y)], stroke);
    painter.line_segment([br, egui::pos2(br.x, br.y - arm_y)], stroke);

    if let Some(name) = selected_name {
        let tag_pos = egui::pos2(tl.x + 2.0, (tl.y - 16.0).max(viewport_rect.top() + 4.0));
        painter.text(
            tag_pos,
            egui::Align2::LEFT_TOP,
            format!("[ {name} ]"),
            egui::FontId::monospace(10.5),
            tokens::PRIMARY,
        );
    }
}

const GADGET_HIT_RADIUS_PX: f32 = 18.0;
const MIN_SUN_ELEVATION: f32 = 0.12;
const MAX_SUN_ELEVATION: f32 = 1.50;

/// Computes the 3D world position of the interactive Sun gizmo orbiting `target`.
pub fn light_world_position(
    target: glam::Vec3,
    azimuth: f32,
    elevation: f32,
    radius: f32,
) -> glam::Vec3 {
    let cos_e = elevation.cos();
    let dir = glam::Vec3::new(
        cos_e * azimuth.sin(),
        elevation.sin(),
        cos_e * azimuth.cos(),
    )
    .normalize_or_zero();
    target + dir * radius
}

/// Projects a 3D world point into 2D screen coordinates inside `viewport_rect`.
/// Returns `None` if the point lies behind the camera near plane.
pub fn project_world_point(
    pt: glam::Vec3,
    camera: &OrbitCamera,
    viewport_rect: egui::Rect,
) -> Option<egui::Pos2> {
    let w = viewport_rect.width().max(1.0);
    let h = viewport_rect.height().max(1.0);
    let aspect = w / h;
    let clip = camera.view_proj(aspect) * glam::Vec4::new(pt.x, pt.y, pt.z, 1.0);
    if !clip.w.is_finite() || clip.w <= 1e-4 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    if !ndc.is_finite() || !(0.0..=1.0).contains(&ndc.z) {
        return None;
    }
    let sx = viewport_rect.left() + (ndc.x * 0.5 + 0.5) * w;
    let sy = viewport_rect.top() + (0.5 - ndc.y * 0.5) * h;
    Some(egui::pos2(sx, sy))
}

pub(super) fn screen_basis_at_point(
    camera: &OrbitCamera,
    world_pos: glam::Vec3,
) -> (glam::Vec3, glam::Vec3) {
    let forward = if camera.orthographic {
        (camera.target - camera.position()).normalize_or_zero()
    } else {
        let to_pt = world_pos - camera.position();
        if to_pt.length_squared() > 1e-6 {
            to_pt.normalize()
        } else {
            (camera.target - camera.position()).normalize_or_zero()
        }
    };
    let mut right = forward.cross(glam::Vec3::Y);
    if right.length_squared() < 1e-6 {
        right = glam::Vec3::X;
    } else {
        right = right.normalize();
    }
    let up = right.cross(forward).normalize_or_zero();
    (right, up)
}

/// Solves a damped 2x2 Jacobian step `(d_az, d_el)` so dragging along `delta_px`
/// moves the spherical gadget along the active `view_camera` screen basis at `world_pos`.
fn solve_spherical_screen_drag(
    az: f32,
    el: f32,
    world_pos: glam::Vec3,
    view_camera: &OrbitCamera,
    delta_px: egui::Vec2,
    sensitivity: f32,
) -> (f32, f32) {
    let (right, up) = screen_basis_at_point(view_camera, world_pos);
    let (sin_az, cos_az) = az.sin_cos();
    let (sin_el, cos_el) = el.sin_cos();

    // Unit tangent directions for +azimuth and +elevation on the orbit sphere.
    let cos_el_safe = if cos_el >= 0.0 {
        cos_el.max(0.05)
    } else {
        cos_el.min(-0.05)
    };
    let t_az = glam::Vec3::new(cos_el_safe * cos_az, 0.0, -cos_el_safe * sin_az);
    let t_el = glam::Vec3::new(-sin_el * sin_az, cos_el, -sin_el * cos_az);

    // Screen-space columns (x = right, y = down = -up).
    let j00 = t_az.dot(right);
    let j10 = -t_az.dot(up);
    let j01 = t_el.dot(right);
    let j11 = -t_el.dot(up);

    // Damped least-squares: (J^T J + lambda I)^-1 J^T * b
    let lambda = 0.08_f32;
    let a = j00 * j00 + j10 * j10 + lambda;
    let b = j00 * j01 + j10 * j11;
    let c = j01 * j01 + j11 * j11 + lambda;
    let det = a * c - b * b;

    let rhs_0 = j00 * delta_px.x + j10 * delta_px.y;
    let rhs_1 = j01 * delta_px.x + j11 * delta_px.y;

    let (d_az, d_el) = if det.abs() > 1e-6 {
        (
            (c * rhs_0 - b * rhs_1) / det * sensitivity,
            (-b * rhs_0 + a * rhs_1) / det * sensitivity,
        )
    } else {
        (rhs_0 * sensitivity, rhs_1 * sensitivity)
    };
    (az + d_az, el + d_el)
}

/// Applies pointer drag delta in screen pixels to `(light_azimuth, light_elevation)`
/// using the adaptive Sun gizmo radius computed from `scene_bounds`.
pub fn apply_sun_drag_delta(
    azimuth: f32,
    elevation: f32,
    delta_px: egui::Vec2,
    camera: &OrbitCamera,
    scene_bounds: Option<(glam::Vec3, glam::Vec3)>,
) -> (f32, f32) {
    let radius = sun_gizmo_radius(camera, scene_bounds);
    let sun_world = light_world_position(camera.target, azimuth, elevation, radius);
    let sensitivity = 0.011 * (camera.distance / radius.max(1.0)).clamp(0.35, 2.0);
    let (next_az, next_el) =
        solve_spherical_screen_drag(azimuth, elevation, sun_world, camera, delta_px, sensitivity);
    (
        next_az.rem_euclid(std::f32::consts::TAU),
        next_el.clamp(MIN_SUN_ELEVATION, MAX_SUN_ELEVATION),
    )
}

/// Applies pointer drag delta in screen pixels to `showcase_camera` relative to the
/// active viewport `view_camera` screen basis (`right` and `up`).
/// Plain drag moves the camera position freely in the viewport screen plane while keeping
/// `showcase_camera.target` anchored (updating `yaw`, `pitch`, and `distance`).
/// `pan_mode` (`Shift + Drag`) shifts `showcase_camera.target` together with the camera.
pub fn apply_camera_gizmo_drag_delta(
    showcase_camera: &mut OrbitCamera,
    view_camera: &OrbitCamera,
    delta_px: egui::Vec2,
    pan_mode: bool,
) {
    if !delta_px.x.is_finite() || !delta_px.y.is_finite() {
        return;
    }
    let pos = showcase_camera.position();
    let (right, up) = screen_basis_at_point(view_camera, pos);
    let view_dist = (pos - view_camera.position()).length().max(0.5);
    let world_delta = (right * delta_px.x - up * delta_px.y) * (view_dist * 0.0018);
    if !world_delta.is_finite() {
        return;
    }
    if pan_mode {
        showcase_camera.target += world_delta;
    } else {
        let next_pos = pos + world_delta;
        let offset = next_pos - showcase_camera.target;
        let next_dist = offset.length();
        if next_dist.is_finite() && next_dist > 1e-4 {
            let dir = offset / next_dist;
            if dir.x.hypot(dir.z) > 1e-5 {
                showcase_camera.yaw = dir.x.atan2(dir.z);
            }
            showcase_camera.pitch = dir.y.clamp(-1.0, 1.0).asin().clamp(-1.52, 1.52);
            showcase_camera.set_distance(next_dist);
        }
    }
}

/// Adjusts `showcase_camera.distance` from pointer drag in screen space relative to `view_camera`.
/// Dragging away from `showcase_camera.target` on screen increases distance; dragging toward
/// target decreases distance. Falls back to vertical drag (`-delta_px.y`) if projections overlap.
pub fn apply_camera_gizmo_distance_drag(
    showcase_camera: &mut OrbitCamera,
    view_camera: &OrbitCamera,
    delta_px: egui::Vec2,
    viewport_rect: egui::Rect,
) {
    if !delta_px.x.is_finite() || !delta_px.y.is_finite() {
        return;
    }
    let cam_2d = project_world_point(showcase_camera.position(), view_camera, viewport_rect);
    let tgt_2d = project_world_point(showcase_camera.target, view_camera, viewport_rect);
    let radial_dir = match (cam_2d, tgt_2d) {
        (Some(c), Some(t)) => {
            let diff = c - t;
            if diff.length_sq() > 9.0 {
                diff.normalized()
            } else {
                egui::vec2(0.0, -1.0)
            }
        }
        _ => egui::vec2(0.0, -1.0),
    };
    let radial_delta = delta_px.dot(radial_dir);
    let factor = (1.0 + radial_delta * 0.008).clamp(0.7, 1.3);
    showcase_camera.zoom_step(factor);
}

/// Computes an adaptive orbit radius for the Sun gizmo around `camera.target` so it scales
/// with `camera.distance` and stays outside `scene_bounds` even for large objects.
pub fn sun_gizmo_radius(
    camera: &OrbitCamera,
    scene_bounds: Option<(glam::Vec3, glam::Vec3)>,
) -> f32 {
    let min_outside = scene_bounds
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .map(|(bmin, bmax)| {
            let mut max_dist_sq = 0.0_f32;
            for dx in [bmin.x, bmax.x] {
                for dy in [bmin.y, bmax.y] {
                    for dz in [bmin.z, bmax.z] {
                        let corner = glam::Vec3::new(dx, dy, dz);
                        max_dist_sq = max_dist_sq.max((corner - camera.target).length_squared());
                    }
                }
            }
            max_dist_sq.sqrt() + 1.2
        })
        .unwrap_or(0.0);
    let (_, eff_far) = camera.effective_clip_planes();
    let max_allowed = (eff_far * 0.85).max(12.0);
    (camera.distance * 0.42)
        .max(min_outside)
        .clamp(2.2, max_allowed)
}

/// Handles 3D Move Gizmo (axis arrows + planar squares) picking and dragging when the
/// `showcase_camera` gadget (`Position` rig or `Target` pivot) is selected (`UX1`).
#[allow(clippy::too_many_arguments)]
fn handle_showcase_camera_gizmo_input(
    rect: egui::Rect,
    response: &egui::Response,
    view_camera: &OrbitCamera,
    showcase_camera: &mut OrbitCamera,
    showcase_camera_target: &mut Option<OrbitCamera>,
    handle: ShowcaseCameraHandle,
    gadget_drag: &mut Option<SceneGadgetDrag>,
    active_axis: &mut Option<GizmoAxis>,
) -> bool {
    let world_origin = showcase_camera_handle_world_pos(showcase_camera, handle);
    let gizmo_axis_len = gizmo_world_axis_len(view_camera, world_origin);
    let gizmo_hit_scale = (gizmo_axis_len / GIZMO_AXIS_LEN).max(0.05);
    let pointer_ray = |pos: egui::Pos2| -> (glam::Vec3, glam::Vec3) {
        let uv = [
            (pos.x - rect.min.x) / rect.width().max(1.0),
            (pos.y - rect.min.y) / rect.height().max(1.0),
        ];
        let aspect = rect.width() / rect.height().max(1.0);
        view_camera.screen_ray(uv, aspect)
    };

    if gadget_drag.is_none() {
        *active_axis = response.hover_pos().and_then(|hover| {
            let (orig, dir) = pointer_ray(hover);
            pick_move_gizmo(
                orig,
                dir,
                world_origin,
                gizmo_axis_len,
                0.14 * gizmo_hit_scale,
            )
        });
    }

    let alt_down = response.ctx.input(|i| i.modifiers.alt);
    if gadget_drag.is_none() && !alt_down && response.clicked_by(egui::PointerButton::Primary) {
        if let Some(pos) = response.interact_pointer_pos() {
            let (orig, dir) = pointer_ray(pos);
            if pick_move_gizmo(
                orig,
                dir,
                world_origin,
                gizmo_axis_len,
                0.16 * gizmo_hit_scale,
            )
            .is_some()
            {
                return true;
            }
        }
    }

    if gadget_drag.is_none() && !alt_down && response.drag_started_by(egui::PointerButton::Primary)
    {
        let start_pos = response
            .ctx
            .input(|i| i.pointer.press_origin())
            .or_else(|| response.interact_pointer_pos());
        if let Some(pos) = start_pos {
            let (orig, dir) = pointer_ray(pos);
            if let Some(axis) = pick_move_gizmo(
                orig,
                dir,
                world_origin,
                gizmo_axis_len,
                0.16 * gizmo_hit_scale,
            ) {
                let start_anchor = if let Some((normal, _, _)) = axis.plane_basis() {
                    intersect_ray_plane(orig, dir, world_origin, normal).map(|hit| (0.0_f32, hit))
                } else {
                    closest_point_on_axis(orig, dir, world_origin, axis.dir())
                        .map(|(t, _)| (t, world_origin))
                };
                if let Some((start_axis_t, start_plane_hit)) = start_anchor {
                    *showcase_camera_target = None;
                    *gadget_drag = Some(SceneGadgetDrag::CameraGizmo {
                        handle,
                        axis,
                        start_camera: *showcase_camera,
                        start_world_pos: world_origin,
                        start_axis_t,
                        start_plane_hit,
                    });
                    *active_axis = Some(axis);
                    return true;
                }
            }
        }
    }

    if let Some(SceneGadgetDrag::CameraGizmo {
        handle: drag_handle,
        axis,
        start_camera,
        start_world_pos,
        start_axis_t,
        start_plane_hit,
    }) = *gadget_drag
    {
        if response.ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            *showcase_camera = start_camera;
            *gadget_drag = None;
            *active_axis = None;
            return true;
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                let (orig, dir) = pointer_ray(pos);
                if let Some(world_delta) = compute_move_gizmo_world_delta(
                    axis,
                    orig,
                    dir,
                    start_world_pos,
                    start_axis_t,
                    start_plane_hit,
                ) {
                    *showcase_camera_target = None;
                    apply_showcase_camera_world_delta(
                        showcase_camera,
                        start_camera,
                        drag_handle,
                        world_delta,
                    );
                }
            }
            *active_axis = Some(axis);
            return true;
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            *gadget_drag = None;
            *active_axis = None;
            return true;
        }
        *showcase_camera = start_camera;
        *gadget_drag = None;
        *active_axis = None;
    }

    false
}

/// Handles 3D Move Gizmo (axis arrows + planar squares) picking and dragging when the
/// viewport Sun / Key Light gadget (`Origin` or `Target`) is selected (`G5`).
#[allow(clippy::too_many_arguments)]
fn handle_sun_gizmo_input(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    view_camera: &OrbitCamera,
    display_light: (f32, f32),
    scene_bounds: Option<(glam::Vec3, glam::Vec3)>,
    handle: SunGizmoHandle,
    gadget_drag: &mut Option<SceneGadgetDrag>,
    active_axis: &mut Option<GizmoAxis>,
) -> bool {
    let world_origin = sun_handle_world_pos(view_camera, display_light, scene_bounds, handle);
    let gizmo_axis_len = gizmo_world_axis_len(view_camera, world_origin);
    let gizmo_hit_scale = (gizmo_axis_len / GIZMO_AXIS_LEN).max(0.05);
    let pointer_ray = |pos: egui::Pos2| -> (glam::Vec3, glam::Vec3) {
        let uv = [
            (pos.x - rect.min.x) / rect.width().max(1.0),
            (pos.y - rect.min.y) / rect.height().max(1.0),
        ];
        let aspect = rect.width() / rect.height().max(1.0);
        view_camera.screen_ray(uv, aspect)
    };

    if gadget_drag.is_none() {
        *active_axis = response.hover_pos().and_then(|hover| {
            let (orig, dir) = pointer_ray(hover);
            pick_move_gizmo(
                orig,
                dir,
                world_origin,
                gizmo_axis_len,
                0.14 * gizmo_hit_scale,
            )
        });
    }

    let alt_down = response.ctx.input(|i| i.modifiers.alt);
    if gadget_drag.is_none() && !alt_down && response.clicked_by(egui::PointerButton::Primary) {
        if let Some(pos) = response.interact_pointer_pos() {
            let (orig, dir) = pointer_ray(pos);
            if pick_move_gizmo(
                orig,
                dir,
                world_origin,
                gizmo_axis_len,
                0.16 * gizmo_hit_scale,
            )
            .is_some()
            {
                return true;
            }
        }
    }

    if gadget_drag.is_none() && !alt_down && response.drag_started_by(egui::PointerButton::Primary)
    {
        let start_pos = response
            .ctx
            .input(|i| i.pointer.press_origin())
            .or_else(|| response.interact_pointer_pos());
        if let Some(pos) = start_pos {
            let (orig, dir) = pointer_ray(pos);
            if let Some(axis) = pick_move_gizmo(
                orig,
                dir,
                world_origin,
                gizmo_axis_len,
                0.16 * gizmo_hit_scale,
            ) {
                let start_anchor = if let Some((normal, _, _)) = axis.plane_basis() {
                    intersect_ray_plane(orig, dir, world_origin, normal).map(|hit| (0.0_f32, hit))
                } else {
                    closest_point_on_axis(orig, dir, world_origin, axis.dir())
                        .map(|(t, _)| (t, world_origin))
                };
                if let Some((start_axis_t, start_plane_hit)) = start_anchor {
                    let start_origin = sun_handle_world_pos(
                        view_camera,
                        display_light,
                        scene_bounds,
                        SunGizmoHandle::Origin,
                    );
                    let start_target = view_camera.target;
                    *gadget_drag = Some(SceneGadgetDrag::SunGizmo {
                        handle,
                        axis,
                        start_azimuth: scene.light_azimuth,
                        start_elevation: scene.light_elevation,
                        start_origin,
                        start_target,
                        start_world_pos: world_origin,
                        start_axis_t,
                        start_plane_hit,
                    });
                    *active_axis = Some(axis);
                    return true;
                }
            }
        }
    }

    if let Some(SceneGadgetDrag::SunGizmo {
        handle: drag_handle,
        axis,
        start_azimuth,
        start_elevation,
        start_origin,
        start_target,
        start_world_pos,
        start_axis_t,
        start_plane_hit,
    }) = *gadget_drag
    {
        if response.ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            scene.preview_lighting(start_azimuth, start_elevation);
            *gadget_drag = None;
            *active_axis = None;
            return true;
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                let (orig, dir) = pointer_ray(pos);
                if let Some(world_delta) = compute_move_gizmo_world_delta(
                    axis,
                    orig,
                    dir,
                    start_world_pos,
                    start_axis_t,
                    start_plane_hit,
                ) {
                    if let Some((az, el)) = apply_sun_gizmo_world_delta(
                        start_origin,
                        start_target,
                        drag_handle,
                        world_delta,
                    ) {
                        scene.preview_lighting(az, el);
                    }
                }
            }
            *active_axis = Some(axis);
            return true;
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            let final_az = scene.light_azimuth;
            let final_el = scene.light_elevation;
            scene.light_azimuth = start_azimuth;
            scene.light_elevation = start_elevation;
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SetLightDirection {
                    azimuth: final_az,
                    elevation: final_el,
                },
            );
            *gadget_drag = None;
            *active_axis = None;
            return true;
        }
        scene.preview_lighting(start_azimuth, start_elevation);
        *gadget_drag = None;
        *active_axis = None;
    }

    false
}

/// Handles Target handle selection and 3D Move Gizmo dragging for a selected Spot/Rim `SceneLight` (`G5`).
#[allow(clippy::too_many_arguments)]
fn handle_scene_light_target_gizmo_input(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera: &OrbitCamera,
    light_gizmo_selection: &mut LightGizmoSelection,
    gadget_drag: &mut Option<SceneGadgetDrag>,
    active_axis: &mut Option<GizmoAxis>,
) -> bool {
    let Some(light_id) = scene.selected_node else {
        light_gizmo_selection.spot_rim_target = None;
        return false;
    };
    let Some(target_world) = scene_light_target_world_pos(scene, light_id) else {
        light_gizmo_selection.spot_rim_target = None;
        return false;
    };
    let origin_world =
        tessel_core::light_node_world_matrix(scene, light_id).transform_point3(glam::Vec3::ZERO);

    let alt_down = response.ctx.input(|i| i.modifiers.alt);
    if gadget_drag.is_none() && !alt_down && response.clicked_by(egui::PointerButton::Primary) {
        if let Some(pos) = response.interact_pointer_pos() {
            if let Some(tp) = project_world_point(target_world, camera, rect) {
                if pos.distance(tp) <= GADGET_HIT_RADIUS_PX {
                    light_gizmo_selection.spot_rim_target = Some(light_id);
                    return true;
                }
            }
            if light_gizmo_selection.spot_rim_target == Some(light_id) {
                if let Some(op) = project_world_point(origin_world, camera, rect) {
                    if pos.distance(op) <= VIEWPORT_BADGE_HIT_RADIUS_PX {
                        light_gizmo_selection.spot_rim_target = None;
                        *active_axis = None;
                        return true;
                    }
                }
            }
        }
    }

    if light_gizmo_selection.spot_rim_target != Some(light_id) {
        return false;
    }

    let gizmo_axis_len = gizmo_world_axis_len(camera, target_world);
    let gizmo_hit_scale = (gizmo_axis_len / GIZMO_AXIS_LEN).max(0.05);
    let pointer_ray = |pos: egui::Pos2| -> (glam::Vec3, glam::Vec3) {
        let uv = [
            (pos.x - rect.min.x) / rect.width().max(1.0),
            (pos.y - rect.min.y) / rect.height().max(1.0),
        ];
        let aspect = rect.width() / rect.height().max(1.0);
        camera.screen_ray(uv, aspect)
    };

    if gadget_drag.is_none() {
        *active_axis = response.hover_pos().and_then(|hover| {
            let (orig, dir) = pointer_ray(hover);
            pick_move_gizmo(
                orig,
                dir,
                target_world,
                gizmo_axis_len,
                0.14 * gizmo_hit_scale,
            )
        });
    }

    if gadget_drag.is_none() && !alt_down && response.clicked_by(egui::PointerButton::Primary) {
        if let Some(pos) = response.interact_pointer_pos() {
            let (orig, dir) = pointer_ray(pos);
            if pick_move_gizmo(
                orig,
                dir,
                target_world,
                gizmo_axis_len,
                0.16 * gizmo_hit_scale,
            )
            .is_some()
            {
                return true;
            }
        }
    }

    if gadget_drag.is_none() && !alt_down && response.drag_started_by(egui::PointerButton::Primary)
    {
        let start_pos = response
            .ctx
            .input(|i| i.pointer.press_origin())
            .or_else(|| response.interact_pointer_pos());
        if let Some(pos) = start_pos {
            let (orig, dir) = pointer_ray(pos);
            if let Some(axis) = pick_move_gizmo(
                orig,
                dir,
                target_world,
                gizmo_axis_len,
                0.16 * gizmo_hit_scale,
            ) {
                let start_anchor = if let Some((normal, _, _)) = axis.plane_basis() {
                    intersect_ray_plane(orig, dir, target_world, normal).map(|hit| (0.0_f32, hit))
                } else {
                    closest_point_on_axis(orig, dir, target_world, axis.dir())
                        .map(|(t, _)| (t, target_world))
                };
                if let (Some((start_axis_t, start_plane_hit)), Some(node)) =
                    (start_anchor, scene.nodes.get(&light_id))
                {
                    let parent_world_rot = parent_world_rotation(scene, node.parent);
                    *gadget_drag = Some(SceneGadgetDrag::LightTargetGizmo {
                        node_id: light_id,
                        axis,
                        start_transform: node.transform,
                        parent_world_rot,
                        light_world_origin: origin_world,
                        start_target_world: target_world,
                        start_axis_t,
                        start_plane_hit,
                    });
                    *active_axis = Some(axis);
                    return true;
                }
            }
        }
    }

    if let Some(SceneGadgetDrag::LightTargetGizmo {
        node_id,
        axis,
        start_transform,
        parent_world_rot,
        light_world_origin,
        start_target_world,
        start_axis_t,
        start_plane_hit,
    }) = *gadget_drag
    {
        if response.ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            scene.preview_node_transform(node_id, start_transform);
            *gadget_drag = None;
            *active_axis = None;
            return true;
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                let (orig, dir) = pointer_ray(pos);
                if let Some(world_delta) = compute_move_gizmo_world_delta(
                    axis,
                    orig,
                    dir,
                    start_target_world,
                    start_axis_t,
                    start_plane_hit,
                ) {
                    if let Some(next_tx) = compute_light_target_transform(
                        start_transform,
                        parent_world_rot,
                        light_world_origin,
                        start_target_world + world_delta,
                    ) {
                        scene.preview_node_transform(node_id, next_tx);
                    }
                }
            }
            *active_axis = Some(axis);
            return true;
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            let final_tx = scene
                .nodes
                .get(&node_id)
                .map(|n| n.transform)
                .unwrap_or(start_transform);
            scene.preview_node_transform(node_id, start_transform);
            if transform_differs(start_transform, final_tx) {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetNodeTransform {
                        node_id,
                        transform: final_tx,
                    },
                );
            }
            *gadget_drag = None;
            *active_axis = None;
            return true;
        }
        scene.preview_node_transform(node_id, start_transform);
        *gadget_drag = None;
        *active_axis = None;
    }

    false
}

#[allow(clippy::too_many_arguments)]
fn handle_scene_gadget_input(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera_3d: &mut OrbitCamera,
    camera_3d_target: &mut Option<OrbitCamera>,
    showcase_camera: &mut OrbitCamera,
    showcase_camera_target: &mut Option<OrbitCamera>,
    display_light: (f32, f32),
    scene_bounds: Option<(glam::Vec3, glam::Vec3)>,
    gadget_drag: &mut Option<SceneGadgetDrag>,
    selected_showcase_camera: &mut Option<ShowcaseCameraHandle>,
    light_gizmo_selection: &mut LightGizmoSelection,
    visibility: ViewportGadgetVisibility,
) -> bool {
    cancel_hidden_scene_gadget_drag(scene, showcase_camera, gadget_drag, visibility);

    let sun_screen = if visibility.sun {
        let sun_world = light_world_position(
            camera_3d.target,
            display_light.0,
            display_light.1,
            sun_gizmo_radius(camera_3d, scene_bounds),
        );
        project_world_point(sun_world, camera_3d, rect)
    } else {
        None
    };
    let sun_target_screen = if visibility.sun && light_gizmo_selection.sun_handle.is_some() {
        project_world_point(camera_3d.target, camera_3d, rect)
    } else {
        None
    };
    let cam_screen = if visibility.camera {
        project_world_point(showcase_camera.position(), camera_3d, rect)
    } else {
        None
    };
    let cam_target_screen = if visibility.camera && selected_showcase_camera.is_some() {
        project_world_point(showcase_camera.target, camera_3d, rect)
    } else {
        None
    };

    let alt_down = ui.input(|i| i.modifiers.alt);
    if !alt_down && response.double_clicked_by(egui::PointerButton::Primary) {
        if let (Some(pos), Some(cs)) = (response.interact_pointer_pos(), cam_screen) {
            if pos.distance(cs) <= GADGET_HIT_RADIUS_PX {
                *camera_3d_target = Some(*showcase_camera);
                return true;
            }
        }
    }

    if gadget_drag.is_none() && !alt_down && response.clicked_by(egui::PointerButton::Primary) {
        if let Some(pos) = response.interact_pointer_pos() {
            if let Some(sts) = sun_target_screen {
                if pos.distance(sts) <= GADGET_HIT_RADIUS_PX {
                    *selected_showcase_camera = None;
                    light_gizmo_selection.spot_rim_target = None;
                    light_gizmo_selection.sun_handle = Some(SunGizmoHandle::Target);
                    return true;
                }
            }
            if let Some(ss) = sun_screen {
                if pos.distance(ss) <= GADGET_HIT_RADIUS_PX {
                    *selected_showcase_camera = None;
                    light_gizmo_selection.spot_rim_target = None;
                    light_gizmo_selection.sun_handle = Some(SunGizmoHandle::Origin);
                    return true;
                }
            }
            if let Some(ts) = cam_target_screen {
                if pos.distance(ts) <= GADGET_HIT_RADIUS_PX {
                    *light_gizmo_selection = LightGizmoSelection::default();
                    *selected_showcase_camera = Some(ShowcaseCameraHandle::Target);
                    return true;
                }
            }
            if let Some(cs) = cam_screen {
                if pos.distance(cs) <= GADGET_HIT_RADIUS_PX {
                    *light_gizmo_selection = LightGizmoSelection::default();
                    *selected_showcase_camera = Some(ShowcaseCameraHandle::Position);
                    return true;
                }
            }
        }
    }

    if gadget_drag.is_none() && !alt_down && response.drag_started_by(egui::PointerButton::Primary)
    {
        if let Some(pos) = response.interact_pointer_pos() {
            if let Some(ss) = sun_screen {
                if pos.distance(ss) <= GADGET_HIT_RADIUS_PX {
                    *selected_showcase_camera = None;
                    light_gizmo_selection.spot_rim_target = None;
                    light_gizmo_selection.sun_handle = Some(SunGizmoHandle::Origin);
                    *gadget_drag = Some(SceneGadgetDrag::Sun {
                        start_azimuth: scene.light_azimuth,
                        start_elevation: scene.light_elevation,
                    });
                    return true;
                }
            }
            if let Some(cs) = cam_screen {
                if pos.distance(cs) <= GADGET_HIT_RADIUS_PX {
                    *showcase_camera_target = None;
                    *light_gizmo_selection = LightGizmoSelection::default();
                    *selected_showcase_camera = Some(ShowcaseCameraHandle::Position);
                    *gadget_drag = Some(SceneGadgetDrag::Camera {
                        start_camera: *showcase_camera,
                    });
                    return true;
                }
            }
        }
    }

    if let Some(drag) = *gadget_drag {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel_scene_gadget_drag(scene, showcase_camera, gadget_drag);
            return true;
        }
        match drag {
            SceneGadgetDrag::Sun {
                start_azimuth,
                start_elevation,
            } => {
                if response.dragged_by(egui::PointerButton::Primary) {
                    let delta = response.drag_delta();
                    let (az, el) = apply_sun_drag_delta(
                        scene.light_azimuth,
                        scene.light_elevation,
                        delta,
                        camera_3d,
                        scene_bounds,
                    );
                    scene.preview_lighting(az, el);
                    return true;
                }
                if response.drag_stopped_by(egui::PointerButton::Primary) {
                    let final_az = scene.light_azimuth;
                    let final_el = scene.light_elevation;
                    scene.light_azimuth = start_azimuth;
                    scene.light_elevation = start_elevation;
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetLightDirection {
                            azimuth: final_az,
                            elevation: final_el,
                        },
                    );
                    *gadget_drag = None;
                    return true;
                }
                cancel_scene_gadget_drag(scene, showcase_camera, gadget_drag);
            }
            SceneGadgetDrag::Camera { .. } => {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll.abs() > 0.01 {
                    *showcase_camera_target = None;
                    showcase_camera.zoom(scroll);
                }
                if response.dragged_by(egui::PointerButton::Primary) {
                    *showcase_camera_target = None;
                    let delta = response.drag_delta();
                    let dolly_mode = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
                    let pan_mode = ui.input(|i| i.modifiers.shift);
                    if dolly_mode {
                        apply_camera_gizmo_distance_drag(showcase_camera, camera_3d, delta, rect);
                    } else {
                        apply_camera_gizmo_drag_delta(showcase_camera, camera_3d, delta, pan_mode);
                    }
                    return true;
                }
                if response.drag_stopped_by(egui::PointerButton::Primary) {
                    *gadget_drag = None;
                    return true;
                }
                *gadget_drag = None;
            }
            SceneGadgetDrag::CameraGizmo { .. }
            | SceneGadgetDrag::SunGizmo { .. }
            | SceneGadgetDrag::LightTargetGizmo { .. }
            | SceneGadgetDrag::DecalHandle { .. } => {}
        }
    }

    let hovering_cam = response.hovered()
        && response
            .hover_pos()
            .zip(cam_screen)
            .is_some_and(|(pos, cs)| pos.distance(cs) <= GADGET_HIT_RADIUS_PX);
    if hovering_cam {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            *showcase_camera_target = None;
            showcase_camera.zoom(scroll);
            return true;
        }
    }

    false
}

fn cancel_hidden_scene_gadget_drag(
    scene: &mut SceneState,
    showcase_camera: &mut OrbitCamera,
    gadget_drag: &mut Option<SceneGadgetDrag>,
    visibility: ViewportGadgetVisibility,
) {
    match *gadget_drag {
        Some(SceneGadgetDrag::Sun { .. } | SceneGadgetDrag::SunGizmo { .. }) if !visibility.sun => {
            cancel_scene_gadget_drag(scene, showcase_camera, gadget_drag);
        }
        Some(SceneGadgetDrag::Camera { .. } | SceneGadgetDrag::CameraGizmo { .. })
            if !visibility.camera =>
        {
            cancel_scene_gadget_drag(scene, showcase_camera, gadget_drag);
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_scene_gadgets(
    ui: &egui::Ui,
    viewport_rect: egui::Rect,
    response: &egui::Response,
    display_light: (f32, f32),
    camera_3d: &OrbitCamera,
    showcase_camera: &OrbitCamera,
    scene_bounds: Option<(glam::Vec3, glam::Vec3)>,
    active_drag: Option<SceneGadgetDrag>,
    selected_showcase_camera: Option<ShowcaseCameraHandle>,
    selected_sun_handle: Option<SunGizmoHandle>,
    visibility: ViewportGadgetVisibility,
) {
    if !visibility.sun && !visibility.camera {
        return;
    }
    let painter = ui.painter_at(viewport_rect);
    let hover = response.hover_pos();

    // 1. Draggable & Selectable Sun / Key Light gizmo (Origin + Target 3D Move Gizmo handles, `G5`)
    if visibility.sun {
        let sun_world = light_world_position(
            camera_3d.target,
            display_light.0,
            display_light.1,
            sun_gizmo_radius(camera_3d, scene_bounds),
        );
        let sun_selected = selected_sun_handle.is_some();
        let sun_gold = egui::Color32::from_rgb(255, 206, 84);
        let sun_target_amber = egui::Color32::from_rgb(255, 232, 128);
        if let Some(sun_pos) = project_world_point(sun_world, camera_3d, viewport_rect) {
            let sun_active = sun_selected
                || matches!(
                    active_drag,
                    Some(SceneGadgetDrag::Sun { .. } | SceneGadgetDrag::SunGizmo { .. })
                )
                || hover.is_some_and(|h| h.distance(sun_pos) <= GADGET_HIT_RADIUS_PX);
            let sun_ray_col = egui::Color32::from_rgba_unmultiplied(
                255,
                206,
                84,
                if sun_active { 185 } else { 95 },
            );
            if let Some(target_pos) =
                project_world_point(camera_3d.target, camera_3d, viewport_rect)
            {
                painter.line_segment([sun_pos, target_pos], Stroke::new(1.4_f32, sun_ray_col));
            }
            let origin_selected = selected_sun_handle == Some(SunGizmoHandle::Origin);
            let ring_col = if origin_selected {
                sun_target_amber
            } else {
                sun_gold
            };
            let fill = if sun_active {
                egui::Color32::from_rgba_unmultiplied(68, 52, 18, 235)
            } else {
                egui::Color32::from_rgba_unmultiplied(28, 30, 38, 215)
            };
            painter.circle_filled(sun_pos, 14.5, fill);
            painter.circle_stroke(
                sun_pos,
                14.5,
                Stroke::new(if sun_active { 2.2_f32 } else { 1.5_f32 }, ring_col),
            );
            painter.text(
                sun_pos,
                egui::Align2::CENTER_CENTER,
                ToolIcon::Sun.glyph(),
                egui::FontId::proportional(16.0),
                ring_col,
            );
            if sun_active {
                let caption = match selected_sun_handle {
                    Some(SunGizmoHandle::Origin) => format!(
                        "SUN ORIGIN {:.0}° / {:.0}° · drag gizmo / click Target",
                        display_light.0.to_degrees(),
                        display_light.1.to_degrees()
                    ),
                    Some(SunGizmoHandle::Target) => format!(
                        "SUN {:.0}° / {:.0}° · click Sun to move Origin",
                        display_light.0.to_degrees(),
                        display_light.1.to_degrees()
                    ),
                    None => format!(
                        "SUN {:.0}° / {:.0}° (click:gizmo / drag:orbit)",
                        display_light.0.to_degrees(),
                        display_light.1.to_degrees()
                    ),
                };
                painter.text(
                    sun_pos + egui::vec2(0.0, 21.0),
                    egui::Align2::CENTER_TOP,
                    caption,
                    egui::FontId::monospace(10.0),
                    ring_col,
                );
            }
        }
        if sun_selected {
            if let Some(target_pos) =
                project_world_point(camera_3d.target, camera_3d, viewport_rect)
            {
                let target_selected = selected_sun_handle == Some(SunGizmoHandle::Target);
                let target_hover =
                    hover.is_some_and(|h| h.distance(target_pos) <= GADGET_HIT_RADIUS_PX);
                let col = if target_selected || target_hover {
                    sun_target_amber
                } else {
                    sun_gold
                };
                let r = if target_selected { 9.5 } else { 7.5 };
                let diamond = vec![
                    target_pos + egui::vec2(0.0, -r),
                    target_pos + egui::vec2(r, 0.0),
                    target_pos + egui::vec2(0.0, r),
                    target_pos + egui::vec2(-r, 0.0),
                ];
                painter.add(egui::Shape::convex_polygon(
                    diamond,
                    egui::Color32::from_rgba_unmultiplied(
                        col.r(),
                        col.g(),
                        col.b(),
                        if target_selected { 95 } else { 42 },
                    ),
                    Stroke::new(if target_selected { 2.0_f32 } else { 1.4_f32 }, col),
                ));
                painter.text(
                    target_pos + egui::vec2(0.0, r + 9.0),
                    egui::Align2::CENTER_TOP,
                    if target_selected {
                        "SUN TARGET (drag gizmo)"
                    } else {
                        "SUN TARGET (click)"
                    },
                    egui::FontId::monospace(9.5),
                    col,
                );
            }
        }
    }

    // 2. Draggable & Selectable Camera / Projector proxy gizmo + frustum pyramid + Target pivot handle
    if visibility.camera {
        let cam_origin = showcase_camera.position();
        let cam_selected = selected_showcase_camera.is_some();
        let cam_cyan = egui::Color32::from_rgb(92, 196, 255);
        let target_gold = egui::Color32::from_rgb(255, 224, 102);

        if let Some(cam_pos) = project_world_point(cam_origin, camera_3d, viewport_rect) {
            let cam_active = cam_selected
                || matches!(
                    active_drag,
                    Some(SceneGadgetDrag::Camera { .. } | SceneGadgetDrag::CameraGizmo { .. })
                )
                || hover.is_some_and(|h| h.distance(cam_pos) <= GADGET_HIT_RADIUS_PX);
            let frustum_col = egui::Color32::from_rgba_unmultiplied(
                92,
                196,
                255,
                if cam_active { 210 } else { 120 },
            );

            let fwd = (showcase_camera.target - cam_origin).normalize_or_zero();
            let right = fwd.cross(glam::Vec3::Y).normalize_or_zero();
            let up = right.cross(fwd).normalize_or_zero();
            let frustum_center = cam_origin + fwd * 0.65;
            let hw = 0.24;
            let hh = 0.15;
            let corners_world = [
                frustum_center - right * hw + up * hh,
                frustum_center + right * hw + up * hh,
                frustum_center + right * hw - up * hh,
                frustum_center - right * hw - up * hh,
            ];
            let corners_2d: [Option<egui::Pos2>; 4] = [
                project_world_point(corners_world[0], camera_3d, viewport_rect),
                project_world_point(corners_world[1], camera_3d, viewport_rect),
                project_world_point(corners_world[2], camera_3d, viewport_rect),
                project_world_point(corners_world[3], camera_3d, viewport_rect),
            ];
            for c in corners_2d.into_iter().flatten() {
                painter.line_segment([cam_pos, c], Stroke::new(1.3_f32, frustum_col));
            }
            for i in 0..4 {
                if let (Some(a), Some(b)) = (corners_2d[i], corners_2d[(i + 1) % 4]) {
                    painter.line_segment([a, b], Stroke::new(1.3_f32, frustum_col));
                }
            }
            if let Some(target_pos) =
                project_world_point(showcase_camera.target, camera_3d, viewport_rect)
            {
                painter.line_segment(
                    [cam_pos, target_pos],
                    Stroke::new(
                        if cam_selected { 1.4_f32 } else { 1.0_f32 },
                        egui::Color32::from_rgba_unmultiplied(
                            92,
                            196,
                            255,
                            if cam_selected {
                                175
                            } else if cam_active {
                                125
                            } else {
                                55
                            },
                        ),
                    ),
                );
            }

            let pos_selected = selected_showcase_camera == Some(ShowcaseCameraHandle::Position);
            let ring_col = if pos_selected { target_gold } else { cam_cyan };
            let fill = if cam_active {
                egui::Color32::from_rgba_unmultiplied(20, 48, 68, 235)
            } else {
                egui::Color32::from_rgba_unmultiplied(28, 30, 38, 215)
            };
            painter.circle_filled(cam_pos, 14.5, fill);
            painter.circle_stroke(
                cam_pos,
                14.5,
                Stroke::new(if cam_active { 2.2_f32 } else { 1.5_f32 }, ring_col),
            );
            painter.text(
                cam_pos,
                egui::Align2::CENTER_CENTER,
                ToolIcon::SceneCamera.glyph(),
                egui::FontId::proportional(15.5),
                ring_col,
            );
            if cam_active {
                let caption = match selected_showcase_camera {
                    Some(ShowcaseCameraHandle::Position) => format!(
                        "CAM RIG ({:.1}, {:.1}, {:.1}) · drag gizmo / click Target",
                        cam_origin.x, cam_origin.y, cam_origin.z
                    ),
                    Some(ShowcaseCameraHandle::Target) => format!(
                        "CAM d={:.1} · click Cam to move Rig",
                        showcase_camera.distance
                    ),
                    None => format!(
                        "CAM d={:.1} (click:gizmo / drag:move / 2x click:view)",
                        showcase_camera.distance
                    ),
                };
                painter.text(
                    cam_pos + egui::vec2(0.0, 21.0),
                    egui::Align2::CENTER_TOP,
                    caption,
                    egui::FontId::monospace(10.0),
                    ring_col,
                );
            }
        }

        // Selectable Target Pivot diamond marker whenever Showcase Camera is selected.
        if cam_selected {
            if let Some(target_pos) =
                project_world_point(showcase_camera.target, camera_3d, viewport_rect)
            {
                let target_selected =
                    selected_showcase_camera == Some(ShowcaseCameraHandle::Target);
                let target_hover =
                    hover.is_some_and(|h| h.distance(target_pos) <= GADGET_HIT_RADIUS_PX);
                let col = if target_selected || target_hover {
                    target_gold
                } else {
                    cam_cyan
                };
                let r = if target_selected { 9.5 } else { 7.5 };
                let diamond = vec![
                    target_pos + egui::vec2(0.0, -r),
                    target_pos + egui::vec2(r, 0.0),
                    target_pos + egui::vec2(0.0, r),
                    target_pos + egui::vec2(-r, 0.0),
                ];
                painter.add(egui::Shape::convex_polygon(
                    diamond,
                    egui::Color32::from_rgba_unmultiplied(
                        col.r(),
                        col.g(),
                        col.b(),
                        if target_selected { 90 } else { 42 },
                    ),
                    Stroke::new(if target_selected { 2.0_f32 } else { 1.4_f32 }, col),
                ));
                let t = showcase_camera.target;
                painter.text(
                    target_pos + egui::vec2(0.0, r + 9.0),
                    egui::Align2::CENTER_TOP,
                    if target_selected {
                        format!("TARGET ({:.1}, {:.1}, {:.1})", t.x, t.y, t.z)
                    } else {
                        "TARGET (click)".to_string()
                    },
                    egui::FontId::monospace(9.5),
                    col,
                );
            }
        }
    }
}

const DECAL_HANDLE_HIT_RADIUS_PX: f32 = 12.0;

/// Handles direct viewport dragging of the selected `DecalNode`'s outward normal tip (`NormalTip`)
/// and half-extent handles (`ExtentX`, `ExtentY`, `ExtentZ`) (`UX2` / `au-020`).
#[allow(clippy::too_many_arguments)]
fn handle_decal_gizmo_input(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera: &OrbitCamera,
    gadget_drag: &mut Option<SceneGadgetDrag>,
) -> bool {
    let active_decal_drag = match *gadget_drag {
        Some(SceneGadgetDrag::DecalHandle { node_id, .. }) => Some(node_id),
        _ => None,
    };
    let Some(decal_id) = active_decal_drag.or(scene.selected_node) else {
        return false;
    };
    if !scene.decals.contains_key(&decal_id)
        || !tessel_core::is_decal_node_effectively_visible(scene, decal_id)
    {
        if matches!(gadget_drag, Some(SceneGadgetDrag::DecalHandle { .. })) {
            let mut dummy_cam = *camera;
            cancel_scene_gadget_drag(scene, &mut dummy_cam, gadget_drag);
        }
        return false;
    }

    let pointer_ray = |pos: egui::Pos2| -> (glam::Vec3, glam::Vec3) {
        let uv = [
            (pos.x - rect.min.x) / rect.width().max(1.0),
            (pos.y - rect.min.y) / rect.height().max(1.0),
        ];
        let aspect = rect.width() / rect.height().max(1.0);
        camera.screen_ray(uv, aspect)
    };

    let alt_down = ui.input(|i| i.modifiers.alt);

    if gadget_drag.is_none() && !alt_down && response.drag_started_by(egui::PointerButton::Primary)
    {
        if let (Some(pos), Some(node), Some(decal)) = (
            response.interact_pointer_pos(),
            scene.nodes.get(&decal_id),
            scene.decals.get(&decal_id),
        ) {
            let world_mat = tessel_core::decal_node_world_matrix(scene, decal_id);
            let mut hit_handle: Option<(f32, DecalGizmoHandle)> = None;
            for handle in DecalGizmoHandle::ALL {
                let wp = handle.world_pos(world_mat, decal.box_extents);
                if let Some(sp) = project_world_point(wp, camera, rect) {
                    let dist = pos.distance(sp);
                    if dist <= DECAL_HANDLE_HIT_RADIUS_PX
                        && hit_handle.is_none_or(|(best_d, _)| dist < best_d)
                    {
                        hit_handle = Some((dist, handle));
                    }
                }
            }
            if let Some((_, handle)) = hit_handle {
                let (orig, dir) = pointer_ray(pos);
                let origin_w = world_mat.transform_point3(glam::Vec3::ZERO);
                let start_axis_t = handle
                    .local_axis()
                    .and_then(|la| {
                        let wa = world_mat.transform_vector3(la).normalize_or_zero();
                        closest_point_on_axis(orig, dir, origin_w, wa).map(|(t, _)| t)
                    })
                    .unwrap_or(0.0);
                *gadget_drag = Some(SceneGadgetDrag::DecalHandle {
                    node_id: decal_id,
                    handle,
                    start_transform: node.transform,
                    start_box_extents: decal.box_extents,
                    start_axis_t,
                });
                return true;
            }
        }
    }

    if let Some(SceneGadgetDrag::DecalHandle {
        node_id,
        handle,
        start_transform,
        start_box_extents,
        start_axis_t,
    }) = *gadget_drag
    {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            let mut dummy_cam = *camera;
            cancel_scene_gadget_drag(scene, &mut dummy_cam, gadget_drag);
            return true;
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                let (orig, dir) = pointer_ray(pos);
                let world_mat = tessel_core::decal_node_world_matrix(scene, node_id);
                let origin_w = world_mat.transform_point3(glam::Vec3::ZERO);
                match handle {
                    DecalGizmoHandle::NormalTip => {
                        let cam_fwd = (camera.target - camera.position()).normalize_or_zero();
                        if let Some(world_rot) =
                            compute_decal_normal_from_ray(origin_w, orig, dir, cam_fwd)
                        {
                            let parent_rot = scene
                                .nodes
                                .get(&node_id)
                                .and_then(|n| n.parent)
                                .map(|pid| node_world_rotation(scene, pid))
                                .unwrap_or(glam::Quat::IDENTITY);
                            let local_rot = (parent_rot.inverse() * world_rot).normalize();
                            if local_rot.is_finite() {
                                let mut next_tx = start_transform;
                                next_tx.rotation = local_rot;
                                scene.preview_node_transform(node_id, next_tx);
                            }
                        }
                    }
                    DecalGizmoHandle::ExtentX
                    | DecalGizmoHandle::ExtentY
                    | DecalGizmoHandle::ExtentZ => {
                        if let Some(la) = handle.local_axis() {
                            let wa = world_mat.transform_vector3(la).normalize_or_zero();
                            if let Some((cur_t, _)) = closest_point_on_axis(orig, dir, origin_w, wa)
                            {
                                let next_ext = compute_decal_extent_drag(
                                    start_box_extents,
                                    handle,
                                    cur_t - start_axis_t,
                                );
                                if let Some(decal) = scene.decals.get_mut(&node_id) {
                                    decal.box_extents = next_ext;
                                    scene.dirty_viewport = true;
                                }
                            }
                        }
                    }
                }
            }
            return true;
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            match handle {
                DecalGizmoHandle::NormalTip => {
                    let final_tx = scene
                        .nodes
                        .get(&node_id)
                        .map(|n| n.transform)
                        .unwrap_or(start_transform);
                    scene.preview_node_transform(node_id, start_transform);
                    if final_tx != start_transform {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetNodeTransform {
                                node_id,
                                transform: final_tx,
                            },
                        );
                    }
                }
                DecalGizmoHandle::ExtentX
                | DecalGizmoHandle::ExtentY
                | DecalGizmoHandle::ExtentZ => {
                    let final_decal = scene.decals.get(&node_id).cloned();
                    if let Some(decal) = scene.decals.get_mut(&node_id) {
                        decal.box_extents = start_box_extents;
                        scene.dirty_viewport = true;
                    }
                    if let Some(updated) = final_decal {
                        if updated.box_extents != start_box_extents {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::UpdateDecalNode {
                                    node_id,
                                    decal: updated,
                                },
                            );
                        }
                    }
                }
            }
            *gadget_drag = None;
            return true;
        }
        let mut dummy_cam = *camera;
        cancel_scene_gadget_drag(scene, &mut dummy_cam, gadget_drag);
        return true;
    }

    false
}

/// Draws clickable screen-space icon badges for visible `SceneLight` (when `show_light_gizmos` is `true`) and `DecalNode` nodes (`UX2`, `ARP3`).
fn draw_scene_light_and_decal_badges(
    ui: &egui::Ui,
    viewport_rect: egui::Rect,
    response: &egui::Response,
    scene: &SceneState,
    camera: &OrbitCamera,
    selected_light_target: Option<NodeId>,
    show_light_gizmos: bool,
) {
    if (!show_light_gizmos || scene.scene_lights.is_empty()) && scene.decals.is_empty() {
        return;
    }
    let painter = ui.painter_at(viewport_rect);
    let hover = response.hover_pos();

    if show_light_gizmos {
        for (&light_id, light) in &scene.scene_lights {
            if !tessel_core::is_light_node_effectively_visible(scene, light_id) {
                continue;
            }
            let world_pos = tessel_core::light_node_world_matrix(scene, light_id)
                .transform_point3(glam::Vec3::ZERO);
            let Some(sp) = project_world_point(world_pos, camera, viewport_rect) else {
                continue;
            };
            let is_selected = scene.selected_node == Some(light_id);
            let is_hovered = hover.is_some_and(|h| h.distance(sp) <= VIEWPORT_BADGE_HIT_RADIUS_PX);
            let r_u8 = (light.color[0].clamp(0.25, 1.0) * 255.0) as u8;
            let g_u8 = (light.color[1].clamp(0.25, 1.0) * 255.0) as u8;
            let b_u8 = (light.color[2].clamp(0.25, 1.0) * 255.0) as u8;
            let alpha = if !light.enabled {
                115
            } else if is_selected || is_hovered {
                255
            } else {
                215
            };
            let tint = egui::Color32::from_rgba_unmultiplied(r_u8, g_u8, b_u8, alpha);
            let ring = if is_selected {
                egui::Color32::from_rgb(255, 224, 102)
            } else {
                tint
            };
            let radius = if is_selected || is_hovered {
                12.0
            } else {
                10.0
            };
            let fill = if is_selected {
                egui::Color32::from_rgba_unmultiplied(46, 38, 22, 232)
            } else {
                egui::Color32::from_rgba_unmultiplied(22, 24, 30, 205)
            };
            painter.circle_filled(sp, radius, fill);
            painter.circle_stroke(
                sp,
                radius,
                Stroke::new(if is_selected { 2.0_f32 } else { 1.3_f32 }, ring),
            );
            let tag = match light.kind {
                tessel_core::SceneLightKind::Point => "P",
                tessel_core::SceneLightKind::Spot => "S",
                tessel_core::SceneLightKind::Rim => "R",
            };
            painter.text(
                sp,
                egui::Align2::CENTER_CENTER,
                tag,
                egui::FontId::monospace(10.5),
                tint,
            );
            if is_selected || is_hovered {
                let name = scene
                    .nodes
                    .get(&light_id)
                    .map(|n| n.name.as_str())
                    .unwrap_or("Light");
                painter.text(
                    sp + egui::vec2(0.0, radius + 5.0),
                    egui::Align2::CENTER_TOP,
                    format!("{} ({}) {:.1}", name, light.kind.label(), light.intensity),
                    egui::FontId::monospace(9.5),
                    ring,
                );
            }
            if is_selected && scene_light_supports_target(light.kind) {
                if let Some(target_world) = scene_light_target_world_pos(scene, light_id) {
                    if let Some(tp) = project_world_point(target_world, camera, viewport_rect) {
                        let target_active = selected_light_target == Some(light_id);
                        let target_hover =
                            hover.is_some_and(|h| h.distance(tp) <= GADGET_HIT_RADIUS_PX);
                        let target_col = if target_active || target_hover {
                            egui::Color32::from_rgb(255, 224, 102)
                        } else {
                            tint
                        };
                        painter.line_segment(
                            [sp, tp],
                            Stroke::new(
                                if target_active { 1.6_f32 } else { 1.1_f32 },
                                egui::Color32::from_rgba_unmultiplied(
                                    target_col.r(),
                                    target_col.g(),
                                    target_col.b(),
                                    if target_active { 205 } else { 125 },
                                ),
                            ),
                        );
                        let dr = if target_active { 9.0 } else { 7.0 };
                        let diamond = vec![
                            tp + egui::vec2(0.0, -dr),
                            tp + egui::vec2(dr, 0.0),
                            tp + egui::vec2(0.0, dr),
                            tp + egui::vec2(-dr, 0.0),
                        ];
                        painter.add(egui::Shape::convex_polygon(
                            diamond,
                            egui::Color32::from_rgba_unmultiplied(
                                target_col.r(),
                                target_col.g(),
                                target_col.b(),
                                if target_active { 95 } else { 42 },
                            ),
                            Stroke::new(if target_active { 2.0_f32 } else { 1.4_f32 }, target_col),
                        ));
                        painter.text(
                            tp + egui::vec2(0.0, dr + 8.0),
                            egui::Align2::CENTER_TOP,
                            if target_active {
                                "LIGHT TARGET (drag gizmo)"
                            } else {
                                "TARGET (click)"
                            },
                            egui::FontId::monospace(9.5),
                            target_col,
                        );
                    }
                }
            }
        }
    }

    for (&decal_id, decal) in &scene.decals {
        if !tessel_core::is_decal_node_effectively_visible(scene, decal_id) {
            continue;
        }
        let world_pos = tessel_core::decal_node_world_matrix(scene, decal_id)
            .transform_point3(glam::Vec3::ZERO);
        let Some(sp) = project_world_point(world_pos, camera, viewport_rect) else {
            continue;
        };
        let is_selected = scene.selected_node == Some(decal_id);
        let is_hovered = hover.is_some_and(|h| h.distance(sp) <= VIEWPORT_BADGE_HIT_RADIUS_PX);
        let col = if is_selected {
            egui::Color32::from_rgb(245, 184, 66)
        } else if !decal.enabled {
            egui::Color32::from_rgba_unmultiplied(128, 136, 150, 140)
        } else {
            egui::Color32::from_rgb(89, 217, 184)
        };
        let r = if is_selected || is_hovered { 9.5 } else { 8.0 };
        let diamond = vec![
            egui::pos2(sp.x, sp.y - r),
            egui::pos2(sp.x + r, sp.y),
            egui::pos2(sp.x, sp.y + r),
            egui::pos2(sp.x - r, sp.y),
        ];
        painter.add(egui::Shape::convex_polygon(
            diamond,
            egui::Color32::from_rgba_unmultiplied(20, 26, 28, 215),
            Stroke::new(if is_selected { 2.0_f32 } else { 1.3_f32 }, col),
        ));
        painter.text(
            sp,
            egui::Align2::CENTER_CENTER,
            "D",
            egui::FontId::monospace(9.5),
            col,
        );
        if is_selected || is_hovered {
            let name = scene
                .nodes
                .get(&decal_id)
                .map(|n| n.name.as_str())
                .unwrap_or("Decal");
            painter.text(
                sp + egui::vec2(0.0, r + 5.0),
                egui::Align2::CENTER_TOP,
                format!("{} ({})", name, decal.preset.label()),
                egui::FontId::monospace(9.5),
                col,
            );
        }
    }
}

/// Draws interactive Normal & Extent (`W`/`H`/`D`) handles for the currently selected `DecalNode` (`UX2`).
fn draw_selected_decal_handles(
    ui: &egui::Ui,
    viewport_rect: egui::Rect,
    response: &egui::Response,
    scene: &SceneState,
    camera: &OrbitCamera,
    active_drag: Option<SceneGadgetDrag>,
) {
    let Some(decal_id) = scene.selected_node else {
        return;
    };
    let Some(decal) = scene.decals.get(&decal_id) else {
        return;
    };
    if !tessel_core::is_decal_node_effectively_visible(scene, decal_id) {
        return;
    }
    let world_mat = tessel_core::decal_node_world_matrix(scene, decal_id);
    let painter = ui.painter_at(viewport_rect);
    let hover = response.hover_pos();
    let dragging_handle = match active_drag {
        Some(SceneGadgetDrag::DecalHandle {
            node_id, handle, ..
        }) if node_id == decal_id => Some(handle),
        _ => None,
    };

    for handle in DecalGizmoHandle::ALL {
        let wp = handle.world_pos(world_mat, decal.box_extents);
        let Some(sp) = project_world_point(wp, camera, viewport_rect) else {
            continue;
        };
        let is_active = dragging_handle == Some(handle)
            || hover.is_some_and(|h| h.distance(sp) <= DECAL_HANDLE_HIT_RADIUS_PX);
        let (col, label) = match handle {
            DecalGizmoHandle::NormalTip => (egui::Color32::from_rgb(102, 230, 255), "N"),
            DecalGizmoHandle::ExtentX => (egui::Color32::from_rgb(245, 92, 92), "W"),
            DecalGizmoHandle::ExtentY => (egui::Color32::from_rgb(92, 232, 128), "H"),
            DecalGizmoHandle::ExtentZ => (egui::Color32::from_rgb(96, 196, 255), "D"),
        };
        let r = if is_active { 7.5 } else { 5.5 };
        if handle == DecalGizmoHandle::NormalTip {
            painter.circle_filled(
                sp,
                r,
                egui::Color32::from_rgba_unmultiplied(16, 36, 44, 235),
            );
            painter.circle_stroke(
                sp,
                r,
                Stroke::new(if is_active { 2.0_f32 } else { 1.4_f32 }, col),
            );
        } else {
            let hrect = egui::Rect::from_center_size(sp, egui::vec2(r * 2.0, r * 2.0));
            painter.rect_filled(
                hrect,
                CornerRadius::same(2),
                egui::Color32::from_rgba_unmultiplied(20, 22, 28, 230),
            );
            painter.rect_stroke(
                hrect,
                CornerRadius::same(2),
                Stroke::new(if is_active { 2.0_f32 } else { 1.4_f32 }, col),
                egui::StrokeKind::Middle,
            );
        }
        if is_active {
            let readout = match handle {
                DecalGizmoHandle::NormalTip => "NORMAL (drag)".to_string(),
                DecalGizmoHandle::ExtentX => format!("W {:.2}m", decal.box_extents[0]),
                DecalGizmoHandle::ExtentY => format!("H {:.2}m", decal.box_extents[1]),
                DecalGizmoHandle::ExtentZ => format!("D {:.2}m", decal.box_extents[2]),
            };
            painter.text(
                sp + egui::vec2(0.0, -(r + 6.0)),
                egui::Align2::CENTER_BOTTOM,
                readout,
                egui::FontId::monospace(9.5),
                col,
            );
        } else {
            painter.text(
                sp,
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::monospace(8.0),
                col,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_core::{PaletteIndex, PrimitiveKind};

    #[test]
    fn selection_brackets_compute_and_project_mesh_bounds() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "HeroCube".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let node_id = scene.selected_node.unwrap();
        let (wmin, wmax) = selected_node_world_bounds(&scene, node_id).unwrap();
        assert!(wmax.y > wmin.y);

        let cam = OrbitCamera::new();
        let vp = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let screen = project_bounds_to_screen_rect(wmin, wmax, &cam, vp).unwrap();
        assert!(screen.width() > 10.0 && screen.height() > 10.0);
        assert!(vp.contains_rect(screen));
    }

    #[test]
    fn light_world_position_matches_spherical_light_direction() {
        let target = glam::Vec3::new(0.0, 1.0, 0.0);
        let pos = light_world_position(target, 0.0, std::f32::consts::FRAC_PI_2, 4.0);
        assert!((pos - glam::Vec3::new(0.0, 5.0, 0.0)).length() < 1e-4);

        let side = light_world_position(glam::Vec3::ZERO, std::f32::consts::FRAC_PI_2, 0.0, 3.0);
        assert!((side - glam::Vec3::new(3.0, 0.0, 0.0)).length() < 1e-4);
    }

    #[test]
    fn apply_sun_drag_delta_updates_azimuth_and_clamps_elevation() {
        let cam = OrbitCamera::new();
        let (az, el) = apply_sun_drag_delta(0.5, 0.8, egui::vec2(10.0, -500.0), &cam, None);
        assert!((0.0..std::f32::consts::TAU).contains(&az));
        assert!((el - MAX_SUN_ELEVATION).abs() < 1e-5);

        let (_, el_low) = apply_sun_drag_delta(0.5, 0.4, egui::vec2(0.0, 500.0), &cam, None);
        assert!((el_low - MIN_SUN_ELEVATION).abs() < 1e-5);
    }

    #[test]
    fn sun_and_camera_gizmo_drag_follow_screen_view_across_camera_angles() {
        let vp = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut cam_front = OrbitCamera::new();
        cam_front.yaw = 0.0;
        cam_front.pitch = 0.25;
        let mut cam_back = OrbitCamera::new();
        cam_back.yaw = std::f32::consts::PI;
        cam_back.pitch = 0.25;
        let mut cam_side = OrbitCamera::new();
        cam_side.yaw = std::f32::consts::FRAC_PI_2;
        cam_side.pitch = 0.25;

        for view_cam in [cam_front, cam_back, cam_side] {
            // Sun drag right (+x) moves projected sun right (+x) on screen; drag down (+y) moves down (+y).
            let az0 = 0.6;
            let el0 = 0.7;
            let r = sun_gizmo_radius(&view_cam, None);
            let s0 = project_world_point(
                light_world_position(view_cam.target, az0, el0, r),
                &view_cam,
                vp,
            )
            .unwrap();
            let (az_r, el_r) =
                apply_sun_drag_delta(az0, el0, egui::vec2(12.0, 0.0), &view_cam, None);
            let sr = project_world_point(
                light_world_position(view_cam.target, az_r, el_r, r),
                &view_cam,
                vp,
            )
            .unwrap();
            assert!(
                sr.x > s0.x,
                "sun drag right should move screen x right for yaw={}",
                view_cam.yaw
            );

            let (az_d, el_d) =
                apply_sun_drag_delta(az0, el0, egui::vec2(0.0, 12.0), &view_cam, None);
            let sd = project_world_point(
                light_world_position(view_cam.target, az_d, el_d, r),
                &view_cam,
                vp,
            )
            .unwrap();
            assert!(
                sd.y > s0.y,
                "sun drag down should move screen y down for yaw={}",
                view_cam.yaw
            );

            // Showcase camera drag right/down (both orbit and shift-pan) follows screen cursor.
            let mut sc_orbit = OrbitCamera::new();
            sc_orbit.yaw = -0.5;
            sc_orbit.pitch = 0.4;
            let c0 = project_world_point(sc_orbit.position(), &view_cam, vp).unwrap();
            let mut sc_right = sc_orbit;
            apply_camera_gizmo_drag_delta(&mut sc_right, &view_cam, egui::vec2(14.0, 0.0), false);
            let cr = project_world_point(sc_right.position(), &view_cam, vp).unwrap();
            assert!(
                cr.x > c0.x,
                "camera orbit drag right should move screen x right for yaw={}",
                view_cam.yaw
            );

            let mut sc_down = sc_orbit;
            apply_camera_gizmo_drag_delta(&mut sc_down, &view_cam, egui::vec2(0.0, 14.0), false);
            let cd = project_world_point(sc_down.position(), &view_cam, vp).unwrap();
            assert!(
                cd.y > c0.y,
                "camera orbit drag down should move screen y down for yaw={}",
                view_cam.yaw
            );

            let mut sc_pan = sc_orbit;
            apply_camera_gizmo_drag_delta(&mut sc_pan, &view_cam, egui::vec2(20.0, 10.0), true);
            let cp = project_world_point(sc_pan.position(), &view_cam, vp).unwrap();
            assert!(cp.x > c0.x && cp.y > c0.y);
        }
    }

    #[test]
    fn sun_gizmo_radius_scales_outside_large_scene_bounds() {
        let mut cam = OrbitCamera::new();
        cam.distance = 60.0;
        let small_r = sun_gizmo_radius(&cam, None);
        assert!(small_r > 5.5, "expected no 5.5 cap, got {small_r}");

        let large_bounds = Some((
            glam::Vec3::new(-20.0, 0.0, -20.0),
            glam::Vec3::new(20.0, 30.0, 20.0),
        ));
        let large_r = sun_gizmo_radius(&cam, large_bounds);
        let max_corner = glam::Vec3::new(20.0, 30.0, 20.0);
        let min_expected = (max_corner - cam.target).length() + 1.0;
        assert!(
            large_r > min_expected,
            "sun radius {large_r} must clear large scene bounds ({min_expected})"
        );
    }

    #[test]
    fn camera_gizmo_distance_drag_moves_showcase_camera_closer_and_further() {
        let vp = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut view_cam = OrbitCamera::new();
        view_cam.yaw = 0.0;
        view_cam.pitch = 0.2;
        view_cam.distance = 30.0;

        let mut sc = OrbitCamera::new();
        sc.yaw = std::f32::consts::FRAC_PI_2;
        sc.pitch = 0.0;
        sc.distance = 4.2;

        let cam_2d = project_world_point(sc.position(), &view_cam, vp).unwrap();
        let tgt_2d = project_world_point(sc.target, &view_cam, vp).unwrap();
        let away_dir = (cam_2d - tgt_2d).normalized();

        let d0 = sc.distance;
        apply_camera_gizmo_distance_drag(&mut sc, &view_cam, away_dir * 30.0, vp);
        assert!(
            sc.distance > d0,
            "dragging away from target should increase showcase_camera.distance"
        );
        let d_far = sc.distance;
        apply_camera_gizmo_distance_drag(&mut sc, &view_cam, -away_dir * 30.0, vp);
        assert!(
            sc.distance < d_far,
            "dragging toward target should decrease showcase_camera.distance"
        );
    }

    #[test]
    fn camera_gizmo_plain_drag_pulls_camera_away_from_object() {
        let mut view_cam = OrbitCamera::new();
        view_cam.yaw = 0.0;
        view_cam.pitch = 0.0;
        view_cam.distance = 30.0;

        let mut sc = OrbitCamera::new();
        sc.target = glam::Vec3::ZERO;
        sc.yaw = std::f32::consts::FRAC_PI_2;
        sc.pitch = 0.0;
        sc.distance = 4.2;

        // Dragging right in screen space moves the camera outward along +X, increasing distance.
        apply_camera_gizmo_drag_delta(&mut sc, &view_cam, egui::vec2(200.0, 0.0), false);
        assert!(
            sc.distance > 10.0,
            "plain drag outward should move showcase_camera away from object, got {}",
            sc.distance
        );
        assert!(
            (sc.target - glam::Vec3::ZERO).length() < 1e-5,
            "plain drag should keep showcase_camera.target anchored on object"
        );
    }

    #[test]
    fn scene_gadget_interaction_coexists_with_free_view_and_keeps_sun_in_preview() {
        let both = ViewportGadgetVisibility {
            camera: true,
            sun: true,
        };
        let sun_only = ViewportGadgetVisibility {
            camera: false,
            sun: true,
        };
        let cam_only = ViewportGadgetVisibility {
            camera: true,
            sun: false,
        };
        let none = ViewportGadgetVisibility {
            camera: false,
            sun: false,
        };

        // Outside render_preview: both camera and sun are preserved.
        assert_eq!(effective_gadget_visibility(both, false), both);
        assert!(is_scene_gadget_interaction_enabled(false, false, both));
        assert!(is_scene_gadget_interaction_enabled(true, false, both));

        // Inside render_preview (UX2): camera hides, sun stays independently toggleable.
        assert_eq!(effective_gadget_visibility(both, true), sun_only);
        assert!(is_scene_gadget_interaction_enabled(false, true, both));
        assert!(is_scene_gadget_interaction_enabled(true, true, sun_only));
        assert!(!is_scene_gadget_interaction_enabled(false, true, cam_only));
        assert!(!is_scene_gadget_interaction_enabled(true, true, none));
    }

    #[test]
    fn focus_camera_frames_off_center_selected_object() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "FarProp".into(),
                    kind: PrimitiveKind::Cube,
                    size: 4.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let node_id = scene.selected_node.unwrap();
        let tx = Transform {
            translation: glam::Vec3::new(35.0, 4.0, -25.0),
            ..Default::default()
        };
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id,
                    transform: tx,
                },
            )
            .unwrap();

        let mut cam = OrbitCamera::new();
        focus_camera_on_selection_or_scene(&scene, &mut cam);
        assert!(
            (cam.target - glam::Vec3::new(35.0, 6.0, -25.0)).length() < 1.0,
            "camera target should move to off-center object center, got {:?}",
            cam.target
        );
        assert!(cam.distance > 4.0);
    }

    #[test]
    fn project_world_point_projects_in_front_and_rejects_behind() {
        let cam = OrbitCamera::new();
        let vp = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let center = project_world_point(cam.target, &cam, vp).unwrap();
        assert!((center.x - 400.0).abs() < 2.0);
        assert!((center.y - 300.0).abs() < 2.0);

        let behind = cam.position() + (cam.position() - cam.target).normalize() * 2.0;
        assert!(project_world_point(behind, &cam, vp).is_none());
    }

    #[test]
    fn project_world_point_and_bounds_match_orthographic_camera() {
        let mut cam = OrbitCamera::new();
        cam.orthographic = true;
        cam.distance = 8.0;
        let vp = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));

        let center = project_world_point(cam.target, &cam, vp).unwrap();
        assert!((center.x - 400.0).abs() < 2.0);
        assert!((center.y - 300.0).abs() < 2.0);

        // In orthographic projection, a point offset perpendicular to view does not scale with depth.
        let p_near = cam.target + glam::Vec3::new(0.0, 1.0, 0.0);
        let s_ortho = project_world_point(p_near, &cam, vp).unwrap();
        let rect = project_bounds_to_screen_rect(
            cam.target - glam::Vec3::splat(0.5),
            cam.target + glam::Vec3::splat(0.5),
            &cam,
            vp,
        )
        .unwrap();
        assert!(rect.contains(center));
        assert!(s_ortho.y < center.y);
    }

    #[test]
    fn cancel_gizmo_and_sun_drag_restores_initial_values() {
        let mut scene = SceneState::new();
        Command::CreateVoxelVolume { name: "Box".into() }
            .apply(&mut scene)
            .unwrap();
        let node_id = scene.active_voxel_node().unwrap();
        let start_tx = scene.nodes.get(&node_id).unwrap().transform;
        let start_rev = scene.revision;

        // Simulate mid-drag node mutation followed by cancel.
        scene.nodes.get_mut(&node_id).unwrap().transform.translation =
            glam::Vec3::new(3.0, 2.0, -1.0);
        let mut gizmo_drag = Some(GizmoDragState::Move {
            node_id,
            axis: GizmoAxis::X,
            start_transform: start_tx,
            start_world_pos: glam::Vec3::ZERO,
            parent_world_inv: glam::Mat4::IDENTITY,
            start_axis_t: 0.0,
            start_plane_hit: glam::Vec3::ZERO,
        });
        cancel_gizmo_drag(&mut scene, &mut gizmo_drag);
        assert!(gizmo_drag.is_none());
        assert_eq!(scene.nodes.get(&node_id).unwrap().transform, start_tx);
        assert_eq!(scene.revision, start_rev);
        assert!(scene.dirty_viewport);

        // Simulate mid-drag Sun mutation followed by cancel.
        let orig_az = scene.light_azimuth;
        let orig_el = scene.light_elevation;
        scene.light_azimuth = 2.5;
        scene.light_elevation = 0.3;
        scene.dirty_viewport = false;
        let mut showcase_cam = OrbitCamera::new();
        let mut gadget_drag = Some(SceneGadgetDrag::Sun {
            start_azimuth: orig_az,
            start_elevation: orig_el,
        });
        cancel_scene_gadget_drag(&mut scene, &mut showcase_cam, &mut gadget_drag);
        assert!(gadget_drag.is_none());
        assert!((scene.light_azimuth - orig_az).abs() < 1e-6);
        assert!((scene.light_elevation - orig_el).abs() < 1e-6);
        assert_eq!(scene.revision, start_rev);
        assert!(scene.dirty_viewport);
    }

    #[test]
    fn hiding_gadget_cancels_only_hidden_drag() {
        let mut scene = SceneState::new();
        let orig_az = scene.light_azimuth;
        let orig_el = scene.light_elevation;
        let orig_cam = OrbitCamera::new();
        let mut showcase_cam = orig_cam;

        scene.light_azimuth = 2.0;
        let mut drag = Some(SceneGadgetDrag::Sun {
            start_azimuth: orig_az,
            start_elevation: orig_el,
        });
        cancel_hidden_scene_gadget_drag(
            &mut scene,
            &mut showcase_cam,
            &mut drag,
            ViewportGadgetVisibility {
                camera: false,
                sun: true,
            },
        );
        assert!(drag.is_some());

        cancel_hidden_scene_gadget_drag(
            &mut scene,
            &mut showcase_cam,
            &mut drag,
            ViewportGadgetVisibility {
                camera: true,
                sun: false,
            },
        );
        assert!(drag.is_none());
        assert!((scene.light_azimuth - orig_az).abs() < 1e-6);

        showcase_cam.distance = 45.0;
        let mut cam_drag = Some(SceneGadgetDrag::Camera {
            start_camera: orig_cam,
        });
        cancel_hidden_scene_gadget_drag(
            &mut scene,
            &mut showcase_cam,
            &mut cam_drag,
            ViewportGadgetVisibility {
                camera: false,
                sun: true,
            },
        );
        assert!(cam_drag.is_none());
        assert!((showcase_cam.distance - orig_cam.distance).abs() < 1e-6);
    }

    #[test]
    fn raycast_placement_hits_ground_and_mesh_surface() {
        let mut scene = SceneState::new();
        // Downward ray hits y = 0 ground plane at (2, 0, -1).
        let pt = raycast_placement_point(
            &scene,
            glam::Vec3::new(2.0, 5.0, -1.0),
            glam::Vec3::new(0.0, -1.0, 0.0),
        )
        .unwrap();
        assert!((pt - glam::Vec3::new(2.0, 0.0, -1.0)).length() < 1e-4);

        // Upward ray misses ground plane.
        assert!(raycast_placement_point(
            &scene,
            glam::Vec3::new(0.0, 2.0, 0.0),
            glam::Vec3::new(0.0, 1.0, 0.0),
        )
        .is_none());

        // Adding a cube at origin causes downward ray at (0, 5, 0) to land on top of cube (y > 0.5).
        Command::CreatePrimitiveMesh {
            name: "Cube".into(),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 1.0,
            material: scene.active_color,
        }
        .apply(&mut scene)
        .unwrap();
        let top_hit = raycast_placement_point(
            &scene,
            glam::Vec3::new(0.0, 5.0, 0.0),
            glam::Vec3::new(0.0, -1.0, 0.0),
        )
        .unwrap();
        assert!(top_hit.y > 0.5, "expected hit on cube top, got {top_hit:?}");
    }

    #[test]
    fn pick_scene_node_selects_voxel_and_mesh_objects() {
        let mut scene = SceneState::new();
        Command::CreateVoxelVolume { name: "Vox".into() }
            .apply(&mut scene)
            .unwrap();
        let vox_id = scene.active_voxel_node().unwrap();
        Command::SetVoxels {
            node_id: vox_id,
            edits: vec![VoxelEdit {
                coord: VoxelCoord::new(0, 0, 0),
                color: Some(scene.active_color),
            }],
        }
        .apply(&mut scene)
        .unwrap();

        let (picked, face) = pick_scene_node(
            &scene,
            glam::Vec3::new(0.05, 2.0, 0.05),
            glam::Vec3::new(0.0, -1.0, 0.0),
            true,
        )
        .unwrap();
        assert_eq!(picked, vox_id);
        assert!(face.is_none());
    }

    #[test]
    fn scale_gizmo_transform_handles_axis_uniform_clamp_and_nan() {
        let start = Transform::default();

        // Per-axis X scale by +0.5 -> scale.x = 1.5, Y/Z unchanged.
        let tx_x = compute_scale_gizmo_transform(start, GizmoAxis::X, 0.5, false);
        assert!((tx_x.scale.x - 1.5).abs() < 1e-4);
        assert!((tx_x.scale.y - 1.0).abs() < 1e-4);
        assert!((tx_x.scale.z - 1.0).abs() < 1e-4);

        // Uniform Shift scale by +1.0 -> all axes doubled.
        let tx_u = compute_scale_gizmo_transform(start, GizmoAxis::Y, 1.0, true);
        assert!((tx_u.scale - glam::Vec3::splat(2.0)).length() < 1e-4);

        // Extreme negative drag clamps safely above zero (never flips negative).
        let tx_min = compute_scale_gizmo_transform(start, GizmoAxis::Z, -50.0, false);
        assert!(tx_min.scale.z >= 0.005);

        // Mirrored (negative) scale preserves its sign.
        let mut mirrored = start;
        mirrored.scale = glam::Vec3::new(-2.0, 1.0, 1.0);
        let tx_mir = compute_scale_gizmo_transform(mirrored, GizmoAxis::X, 0.5, false);
        assert!(
            (tx_mir.scale.x + 3.0).abs() < 1e-4,
            "got {:?}",
            tx_mir.scale
        );

        // Uniform clamping preserves exact aspect ratio on non-uniform scales.
        let mut non_uniform = start;
        non_uniform.scale = glam::Vec3::new(10.0, 20.0, 50.0);
        let tx_clamped = compute_scale_gizmo_transform(non_uniform, GizmoAxis::X, 5.0, true);
        assert!((tx_clamped.scale.z - 100.0).abs() < 1e-3);
        assert!((tx_clamped.scale.x / tx_clamped.scale.z - 0.2).abs() < 1e-4);
        assert!((tx_clamped.scale.y / tx_clamped.scale.z - 0.4).abs() < 1e-4);

        // Non-finite delta returns start transform untouched.
        let tx_nan = compute_scale_gizmo_transform(start, GizmoAxis::X, f32::NAN, false);
        assert_eq!(tx_nan, start);
    }

    #[test]
    fn g1_selected_node_world_bounds_skips_skinning_for_unrigged_node() {
        let mut scene = SceneState::new();
        Command::CreatePrimitiveMesh {
            name: "StaticProp".into(),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 1.0,
            material: scene.active_color,
        }
        .apply(&mut scene)
        .unwrap();
        let node_id = scene.selected_node.unwrap();
        let rest_bounds = selected_node_world_bounds(&scene, node_id).unwrap();

        Command::ApplyBipedRig.apply(&mut scene).unwrap();
        let root_id = scene.character_rig.as_ref().unwrap().bones[0].id;
        Command::SetBoneTranslation {
            bone_id: root_id,
            translation: glam::Vec3::new(0.0, 10.0, 0.0),
        }
        .apply(&mut scene)
        .unwrap();

        let skinned_bounds = selected_node_world_bounds(&scene, node_id).unwrap();
        assert!(
            skinned_bounds.0.y > rest_bounds.0.y + 5.0,
            "skinned node bounds should follow root bone translation"
        );

        Command::SetNodeRigSkinned {
            node_id,
            skinned: false,
        }
        .apply(&mut scene)
        .unwrap();
        let unrigged_bounds = selected_node_world_bounds(&scene, node_id).unwrap();
        assert!(
            (unrigged_bounds.0 - rest_bounds.0).length() < 1e-4
                && (unrigged_bounds.1 - rest_bounds.1).length() < 1e-4,
            "unrigged node bounds must stay at rest transform"
        );

        // VoxelVolume bounds must also follow skinning when rigged and stay at rest when unrigged.
        Command::CreateVoxelVolume {
            name: "VoxHero".into(),
        }
        .apply(&mut scene)
        .unwrap();
        let vox_id = scene.active_voxel_node().unwrap();
        Command::SetVoxels {
            node_id: vox_id,
            edits: vec![VoxelEdit {
                coord: VoxelCoord::new(0, 8, 0),
                color: Some(scene.active_color),
            }],
        }
        .apply(&mut scene)
        .unwrap();
        // RV-01: Unbound VoxelVolume defaults to static/rigid segment workflow (not auto-skinned).
        let vox_default = selected_node_world_bounds(&scene, vox_id).unwrap();
        assert!(
            vox_default.0.y < 1.5,
            "unbound voxel bounds must stay at rest transform by default (RV-01)"
        );
        // Rigid binding activates bone transform cleanly.
        Command::BindNodeToBone {
            node_id: vox_id,
            bone_id: Some(root_id),
        }
        .apply(&mut scene)
        .unwrap();
        let vox_rigid = selected_node_world_bounds(&scene, vox_id).unwrap();
        assert!(
            vox_rigid.0.y > 5.0,
            "rigidly-bound voxel bounds should follow root bone translation"
        );
        Command::BindNodeToBone {
            node_id: vox_id,
            bone_id: None,
        }
        .apply(&mut scene)
        .unwrap();
        // Explicit opt-in smooth skinning follows root bone translation; opting out restores rest.
        Command::SetNodeRigSkinned {
            node_id: vox_id,
            skinned: true,
        }
        .apply(&mut scene)
        .unwrap();
        let vox_skinned = selected_node_world_bounds(&scene, vox_id).unwrap();
        assert!(
            vox_skinned.0.y > 5.0,
            "opt-in smooth-skinned voxel bounds should follow root bone translation"
        );
        Command::SetNodeRigSkinned {
            node_id: vox_id,
            skinned: false,
        }
        .apply(&mut scene)
        .unwrap();
        let vox_unrigged = selected_node_world_bounds(&scene, vox_id).unwrap();
        assert!(
            vox_unrigged.0.y < 1.5,
            "unrigged voxel bounds must stay at rest transform"
        );
    }

    #[test]
    fn hidden_parent_group_blocks_picking_and_focus_frames_group_children() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "Props".into(),
                    transform: Transform::default(),
                    parent: None,
                },
            )
            .unwrap();
        let group_id = scene.selected_node.unwrap();

        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "CubeChild".into(),
                    kind: PrimitiveKind::Cube,
                    size: 2.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let child_id = scene.selected_node.unwrap();
        let tx = Transform {
            translation: glam::Vec3::new(12.0, 1.0, 0.0),
            ..Default::default()
        };
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: child_id,
                    transform: tx,
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: child_id,
                    parent: Some(group_id),
                },
            )
            .unwrap();

        // Focusing while Group is selected frames the Group's child bounds.
        history
            .execute(&mut scene, Command::SelectNode(Some(group_id)))
            .unwrap();
        let mut cam = OrbitCamera::new();
        focus_camera_on_selection_or_scene(&scene, &mut cam);
        assert!((cam.target.x - 12.0).abs() < 0.1);

        // Hiding the parent Group hides the child from pick_scene_node & bounds.
        history
            .execute(
                &mut scene,
                Command::SetNodeVisibility {
                    node_id: group_id,
                    visible: false,
                },
            )
            .unwrap();
        assert!(selected_node_world_bounds(&scene, child_id).is_none());
        assert!(pick_scene_node(
            &scene,
            glam::Vec3::new(12.0, 10.0, 0.0),
            glam::Vec3::new(0.0, -1.0, 0.0),
            true,
        )
        .is_none());
    }

    #[test]
    fn world_ray_to_local_rejects_singular_matrix_and_anisotropic_uniform_scale_moves() {
        let singular = glam::Mat4::from_scale(glam::Vec3::new(0.0, 1.0, 1.0));
        assert!(world_ray_to_local(singular, glam::Vec3::ZERO, glam::Vec3::Z).is_none());

        let tx = Transform {
            scale: glam::Vec3::new(0.001, 25.0, 1.0),
            ..Default::default()
        };
        let scaled = compute_scale_gizmo_transform(tx, GizmoAxis::X, 0.5, true);
        assert!(scaled.scale.y > tx.scale.y);
    }

    #[test]
    fn camera_helper_dock_switches_pan_axis_and_orbit_modes_and_paints_cleanly() {
        let mut scene = SceneState::new();
        scene.lowpoly_paint_mode = true;
        scene.sculpt_mode = true;
        scene.weight_paint_mode = true;
        let mut tool = ViewportInteractionTool::Edit;
        let mut free_view = false;
        let mut pan_view = false;
        let mut pan_axis_lock = PanAxisLock::Free;
        let mut walk_view = true;

        apply_camera_helper_mode(
            &mut scene,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_axis_lock,
            &mut walk_view,
            CameraHelperMode::HorizontalPan,
        );
        assert!(free_view && pan_view && !walk_view);
        assert_eq!(pan_axis_lock, PanAxisLock::Horizontal);
        assert_eq!(tool, ViewportInteractionTool::Select);
        assert!(!scene.lowpoly_paint_mode && !scene.sculpt_mode && !scene.weight_paint_mode);

        apply_camera_helper_mode(
            &mut scene,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_axis_lock,
            &mut walk_view,
            CameraHelperMode::VerticalPan,
        );
        assert!(free_view && pan_view && !walk_view);
        assert_eq!(pan_axis_lock, PanAxisLock::Vertical);

        apply_camera_helper_mode(
            &mut scene,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_axis_lock,
            &mut walk_view,
            CameraHelperMode::FreePan,
        );
        assert!(free_view && pan_view && !walk_view);
        assert_eq!(pan_axis_lock, PanAxisLock::Free);

        apply_camera_helper_mode(
            &mut scene,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_axis_lock,
            &mut walk_view,
            CameraHelperMode::Orbit,
        );
        assert!(free_view && !pan_view && !walk_view);

        // Headless egui smoke test: dock paints without panic both with and without rotate HUD.
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(800.0, 600.0),
            )),
            ..Default::default()
        };
        let mut history = HistoryStack::new();
        let cam = OrbitCamera::new();
        for rotate_hud_visible in [false, true] {
            for at_pan_bounds in [false, true] {
                let mut sel_cam = at_pan_bounds.then_some(ShowcaseCameraHandle::Position);
                let _ = ctx.run(raw.clone(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let rect = ui.max_rect();
                        show_camera_helper_dock(
                            ui,
                            rect,
                            &mut scene,
                            &mut history,
                            &cam,
                            &mut tool,
                            &mut free_view,
                            &mut pan_view,
                            &mut pan_axis_lock,
                            &mut walk_view,
                            false,
                            rotate_hud_visible,
                            at_pan_bounds,
                            &mut sel_cam,
                        );
                    });
                });
            }
        }
    }

    #[test]
    fn ux1_camera_gizmo_coexistence_wer_shortcuts_pan_locks_and_planar_move() {
        let mut scene = SceneState::new();
        scene.active_mode = AppMode::LowPoly;
        // Gizmo stays enabled alongside free_view so camera navigation and gizmos coexist.
        assert!(is_transform_gizmo_enabled(
            &scene,
            ViewportInteractionTool::Select,
            true,
            false,
            true
        ));
        assert!(!is_transform_gizmo_enabled(
            &scene,
            ViewportInteractionTool::Select,
            false,
            true,
            true
        ));

        // Planar Move delta along XZ constrains Y strictly to 0.
        let origin = glam::Vec3::new(1.0, 2.0, 3.0);
        let start_hit = origin + glam::Vec3::new(0.3, 0.0, 0.3);
        let delta_xz = compute_move_gizmo_world_delta(
            GizmoAxis::XZ,
            origin + glam::Vec3::new(2.3, 5.0, -1.7),
            glam::Vec3::NEG_Y,
            origin,
            0.0,
            start_hit,
        )
        .unwrap();
        assert!((delta_xz.x - 2.0).abs() < 1e-4);
        assert!(delta_xz.y.abs() < 1e-5);
        assert!((delta_xz.z + 2.0).abs() < 1e-4);

        // Showcase camera Position handle translates both position & target together;
        // Target handle moves pivot while keeping eye position fixed.
        let start_cam = OrbitCamera::default_showcase();
        let start_eye = start_cam.position();
        let mut cam_pos_move = start_cam;
        apply_showcase_camera_world_delta(
            &mut cam_pos_move,
            start_cam,
            ShowcaseCameraHandle::Position,
            glam::Vec3::new(3.0, 1.0, -2.0),
        );
        assert!(
            (cam_pos_move.target - (start_cam.target + glam::Vec3::new(3.0, 1.0, -2.0))).length()
                < 1e-4
        );
        assert!(
            (cam_pos_move.position() - (start_eye + glam::Vec3::new(3.0, 1.0, -2.0))).length()
                < 1e-4
        );

        let mut cam_tgt_move = start_cam;
        apply_showcase_camera_world_delta(
            &mut cam_tgt_move,
            start_cam,
            ShowcaseCameraHandle::Target,
            glam::Vec3::new(1.5, 0.5, 0.0),
        );
        assert!(
            (cam_tgt_move.target - (start_cam.target + glam::Vec3::new(1.5, 0.5, 0.0))).length()
                < 1e-4
        );
        assert!(
            (cam_tgt_move.position() - start_eye).length() < 1e-3,
            "Target handle must keep camera eye fixed"
        );

        // H / V pan axis lock toggling.
        let mut lock = PanAxisLock::Free;
        assert!(toggle_pan_axis_lock_from_key(&mut lock, true, false));
        assert_eq!(lock, PanAxisLock::Horizontal);
        assert!(toggle_pan_axis_lock_from_key(&mut lock, true, false));
        assert_eq!(lock, PanAxisLock::Free);
        assert!(toggle_pan_axis_lock_from_key(&mut lock, false, true));
        assert_eq!(lock, PanAxisLock::Vertical);
        assert!(toggle_pan_axis_lock_from_key(&mut lock, false, true));
        assert_eq!(lock, PanAxisLock::Free);

        // W / E / R shortcuts switch Move / Rotate / Scale and exit free_view / pan_view;
        // H / V work during Pan mode; Esc exits camera selection and free_view cleanly.
        let ctx = egui::Context::default();
        let mut gizmo_mode = TransformGizmoMode::Move;
        let mut show_gizmo = false;
        let mut tool = ViewportInteractionTool::Edit;
        let mut free_view = true;
        let mut pan_view = true;
        let mut pan_lock = PanAxisLock::Free;
        let mut walk_view = false;
        let mut render_preview = true;
        let mut sel_cam = Some(ShowcaseCameraHandle::Position);

        let press_key = |key: egui::Key| egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };

        // H in Pan mode switches pan_lock to Horizontal.
        let _ = ctx.run(press_key(egui::Key::H), |ctx| {
            assert!(handle_viewport_navigation_shortcuts(
                ctx,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert_eq!(pan_lock, PanAxisLock::Horizontal);

        // E switches to Rotate gizmo and clears free_view / pan_view / render_preview / sel_cam.
        let _ = ctx.run(press_key(egui::Key::E), |ctx| {
            assert!(handle_viewport_navigation_shortcuts(
                ctx,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert_eq!(gizmo_mode, TransformGizmoMode::Rotate);
        assert!(show_gizmo && !free_view && !pan_view && !render_preview);
        assert!(sel_cam.is_none());

        // R switches to Scale; W switches back to Move.
        let _ = ctx.run(press_key(egui::Key::R), |ctx| {
            assert!(handle_viewport_navigation_shortcuts(
                ctx,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert_eq!(gizmo_mode, TransformGizmoMode::Scale);

        let _ = ctx.run(press_key(egui::Key::W), |ctx| {
            assert!(handle_viewport_navigation_shortcuts(
                ctx,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert_eq!(gizmo_mode, TransformGizmoMode::Move);

        // Esc deselects showcase camera first, then exits free_view on next press.
        sel_cam = Some(ShowcaseCameraHandle::Target);
        free_view = true;
        let _ = ctx.run(press_key(egui::Key::Escape), |ctx| {
            assert!(handle_viewport_navigation_shortcuts(
                ctx,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert!(sel_cam.is_none());
        assert!(free_view);
        let _ = ctx.run(press_key(egui::Key::Escape), |ctx| {
            assert!(handle_viewport_navigation_shortcuts(
                ctx,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert!(!free_view);
    }

    #[test]
    fn ux2_scene_light_and_decal_raycast_picking_bounds_and_quick_edit_gizmo() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        // 1. Add a Spot light at (2, 1, 0) and verify 3D raycast picking + bounds.
        history
            .execute(
                &mut scene,
                Command::AddLightNode {
                    name: "KeySpot".into(),
                    light: tessel_core::SceneLight::default_for_kind(
                        tessel_core::SceneLightKind::Spot,
                    ),
                    transform: Transform {
                        translation: glam::Vec3::new(2.0, 1.0, 0.0),
                        ..Transform::default()
                    },
                    parent: None,
                },
            )
            .unwrap();
        let light_id = scene.selected_node.unwrap();

        let hit_light = pick_scene_node(
            &scene,
            glam::Vec3::new(2.0, 1.0, 5.0),
            glam::Vec3::NEG_Z,
            true,
        );
        assert_eq!(hit_light, Some((light_id, None)));
        let (lmin, lmax) = selected_node_world_bounds(&scene, light_id).unwrap();
        assert!((lmin - glam::Vec3::new(1.76, 0.76, -0.24)).length() < 1e-4);
        assert!((lmax - glam::Vec3::new(2.24, 1.24, 0.24)).length() < 1e-4);

        // Hidden light must not be picked.
        scene.nodes.get_mut(&light_id).unwrap().visible = false;
        assert_eq!(
            pick_scene_node(
                &scene,
                glam::Vec3::new(2.0, 1.0, 5.0),
                glam::Vec3::NEG_Z,
                true,
            ),
            None
        );
        scene.nodes.get_mut(&light_id).unwrap().visible = true;

        // 2. Add a DecalNode at (-2, 1, 0) and verify 3D OBB raycast picking + bounds.
        history
            .execute(
                &mut scene,
                Command::AddDecalNode {
                    name: "WallCrack".into(),
                    decal: tessel_core::DecalNode {
                        box_extents: [0.6, 0.4, 0.2],
                        ..tessel_core::DecalNode::default()
                    },
                    transform: Transform {
                        translation: glam::Vec3::new(-2.0, 1.0, 0.0),
                        ..Transform::default()
                    },
                    parent: None,
                },
            )
            .unwrap();
        let decal_id = scene.selected_node.unwrap();

        let hit_decal = pick_scene_node(
            &scene,
            glam::Vec3::new(-2.0, 1.0, 4.0),
            glam::Vec3::NEG_Z,
            true,
        );
        assert_eq!(hit_decal, Some((decal_id, None)));
        let (dmin, dmax) = selected_node_world_bounds(&scene, decal_id).unwrap();
        assert!((dmin - glam::Vec3::new(-2.6, 0.6, -0.2)).length() < 1e-4);
        assert!((dmax - glam::Vec3::new(-1.4, 1.4, 0.2)).length() < 1e-4);

        // 3. Decal quick-edit extent drag math & clamping.
        let ext_x = compute_decal_extent_drag([0.6, 0.4, 0.2], DecalGizmoHandle::ExtentX, 0.35);
        assert!((ext_x[0] - 0.95).abs() < 1e-5 && (ext_x[1] - 0.4).abs() < 1e-5);
        let ext_y = compute_decal_extent_drag([0.6, 0.4, 0.2], DecalGizmoHandle::ExtentY, -10.0);
        assert!((ext_y[1] - 0.05).abs() < 1e-5);
        let ext_z = compute_decal_extent_drag([0.6, 0.4, 0.2], DecalGizmoHandle::ExtentZ, 0.5);
        assert!((ext_z[2] - 0.7).abs() < 1e-5);

        // 4. Decal normal aim ray computes valid quaternion aligned to dragged direction.
        let q = compute_decal_normal_from_ray(
            glam::Vec3::ZERO,
            glam::Vec3::new(0.0, 2.0, 5.0),
            glam::Vec3::NEG_Z,
            glam::Vec3::NEG_Z,
        )
        .expect("normal ray hit");
        let outward = (q * glam::Vec3::Z).normalize();
        assert!(
            (outward - glam::Vec3::Y).length() < 1e-4,
            "outward +Z normal should align with +Y, got {outward:?}"
        );

        // 5. Cancelling a DecalHandle drag restores both Transform and box_extents cleanly.
        let orig_tx = scene.nodes.get(&decal_id).unwrap().transform;
        let orig_ext = scene.decals.get(&decal_id).unwrap().box_extents;
        scene.preview_node_transform(
            decal_id,
            Transform {
                rotation: q,
                ..orig_tx
            },
        );
        scene.decals.get_mut(&decal_id).unwrap().box_extents = [2.0, 2.0, 1.0];
        let mut drag = Some(SceneGadgetDrag::DecalHandle {
            node_id: decal_id,
            handle: DecalGizmoHandle::ExtentX,
            start_transform: orig_tx,
            start_box_extents: orig_ext,
            start_axis_t: 0.6,
        });
        let mut sc = OrbitCamera::new();
        cancel_scene_gadget_drag(&mut scene, &mut sc, &mut drag);
        assert!(drag.is_none());
        assert_eq!(scene.nodes.get(&decal_id).unwrap().transform, orig_tx);
        assert_eq!(scene.decals.get(&decal_id).unwrap().box_extents, orig_ext);
    }

    #[test]
    fn ux3_edit_mode_sub_element_picking_shortcuts_and_gizmo_transforms() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "EditCube".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 2.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let nid = scene.selected_node.unwrap();

        let ctx = egui::Context::default();
        let mut gizmo_mode = TransformGizmoMode::Move;
        let mut show_gizmo = false;
        let mut tool = ViewportInteractionTool::Select;
        let mut free_view = false;
        let mut pan_view = false;
        let mut pan_lock = PanAxisLock::Free;
        let mut walk_view = false;
        let mut render_preview = false;
        let mut sel_cam = None;

        let press = |key: egui::Key| egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };

        // 1. Tab toggles Object Mode -> Edit Mode and enables gizmo.
        assert!(!scene.is_mesh_edit_active());
        let _ = ctx.run(press(egui::Key::Tab), |ctx| {
            assert!(handle_viewport_navigation_shortcuts(
                ctx,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert!(scene.is_mesh_edit_active());
        assert!(show_gizmo);
        assert!(
            active_gizmo_world_origin(&scene).is_none(),
            "gizmo must hide when 0 sub-elements are selected in Edit Mode"
        );

        // 2. O toggles Proportional Editing, A toggles Select All / Clear.
        let _ = ctx.run(press(egui::Key::O), |ctx| {
            assert!(handle_viewport_navigation_shortcuts(
                ctx,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert!(scene.proportional_edit_enabled);
        let _ = ctx.run(press(egui::Key::A), |ctx| {
            assert!(handle_viewport_navigation_shortcuts(
                ctx,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert_eq!(scene.mesh_selection.faces.len(), 6);
        assert!(active_gizmo_world_origin(&scene).is_some());

        // Esc clears selection first, second Esc exits Edit Mode -> Object Mode.
        let _ = ctx.run(press(egui::Key::Escape), |ctx| {
            assert!(handle_viewport_navigation_shortcuts(
                ctx,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert!(scene.is_mesh_edit_active());
        assert!(scene.mesh_selection.faces.is_empty());

        let _ = ctx.run(press(egui::Key::Escape), |ctx| {
            assert!(handle_viewport_navigation_shortcuts(
                ctx,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert!(!scene.is_mesh_edit_active());

        // 3. Re-enter Edit Mode and verify screen-space Vertex, Edge, & Face picking + Shift multi-select.
        assert!(scene.set_mesh_edit_mode(MeshEditMode::Edit));
        let mut cam = OrbitCamera::new();
        cam.target = glam::Vec3::new(0.0, 1.0, 0.0);
        cam.yaw = 0.45;
        cam.pitch = 0.35;
        cam.set_distance(5.0);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));

        // Vertex picking + Shift+Click multi-select
        scene.set_sub_element_mode(SubElementMode::Vertex);
        let mesh_snap = scene.lowpoly_meshes[&nid].clone();
        let v0_px = project_world_point(mesh_snap.vertices[0], &cam, rect).unwrap();
        let v1_px = project_world_point(mesh_snap.vertices[1], &cam, rect).unwrap();
        assert!(handle_edit_mode_sub_element_click(
            &mut scene, &cam, rect, v0_px, false, false
        ));
        assert_eq!(scene.mesh_selection.vertices.len(), 1);
        assert!(handle_edit_mode_sub_element_click(
            &mut scene, &cam, rect, v1_px, true, false
        ));
        assert_eq!(scene.mesh_selection.vertices.len(), 2);

        // Edge picking
        scene.set_sub_element_mode(SubElementMode::Edge);
        let first_edge = tessel_core::mesh_unique_edges(&mesh_snap)[0];
        let mid_world = (mesh_snap.vertices[first_edge.0] + mesh_snap.vertices[first_edge.1]) * 0.5;
        let mid_px = project_world_point(mid_world, &cam, rect).unwrap();
        assert!(handle_edit_mode_sub_element_click(
            &mut scene, &cam, rect, mid_px, false, false
        ));
        assert_eq!(scene.mesh_selection.edges.len(), 1);

        // Face picking via raycast
        scene.set_sub_element_mode(SubElementMode::Face);
        let picked_face = pick_mesh_face(
            &scene,
            nid,
            glam::Vec3::new(0.0, 1.0, 6.0),
            glam::Vec3::NEG_Z,
        )
        .expect("front face hit");
        scene.select_face_multi_ui(picked_face, false);
        assert!(active_gizmo_world_origin(&scene).is_some());

        // 4. Cancelling SubElementMove drag restores initial vertices with zero revision bump.
        let initial_verts = scene.lowpoly_meshes[&nid].vertices.clone();
        let rev_before = scene.revision;
        let (previewed, _, _) = tessel_core::compute_moved_vertices_symmetric(
            &initial_verts,
            &[0, 1],
            glam::Vec3::new(0.0, 0.5, 0.0),
            None,
            tessel_core::ProportionalFalloff::Smooth,
            false,
        )
        .unwrap();
        scene.preview_mesh_vertices(nid, &previewed);
        assert!((scene.lowpoly_meshes[&nid].vertices[0].y - previewed[0].y).abs() < 1e-5);
        assert_eq!(scene.revision, rev_before);

        let mut drag = Some(GizmoDragState::SubElementMove(SubElementMoveDrag {
            node_id: nid,
            axis: GizmoAxis::Y,
            single_face: Some(picked_face),
            vertex_ids: vec![0, 1],
            initial_vertices: initial_verts.clone(),
            start_world_pos: glam::Vec3::ZERO,
            node_world_inv: glam::Mat4::IDENTITY,
            start_axis_t: 0.0,
            start_plane_hit: glam::Vec3::ZERO,
            last_local_delta: glam::Vec3::new(0.0, 0.5, 0.0),
            falloff_radius: None,
            falloff_type: tessel_core::ProportionalFalloff::Smooth,
            mirror_x: false,
        }));
        cancel_gizmo_drag(&mut scene, &mut drag);
        assert!(drag.is_none());
        assert_eq!(scene.lowpoly_meshes[&nid].vertices, initial_verts);
        assert_eq!(scene.revision, rev_before);
    }

    #[test]
    fn ux4_interactive_poly_tool_drag_preview_commit_cancel_and_prop_ring() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "Ux4Box".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let nid = scene.selected_node.unwrap();
        let orig_faces = scene.lowpoly_meshes[&nid].faces.len();

        // 1. M shortcut toggles Live Mirror-X in Edit Mode, and Esc exits PolyTool.
        assert!(scene.set_mesh_edit_mode(MeshEditMode::Edit));
        scene.set_sub_element_mode(SubElementMode::Face);
        scene.select_face_multi_ui(FaceId(0), false);
        assert!(!scene.lowpoly_mirror_x);

        let ctx = egui::Context::default();
        let mut gizmo_mode = TransformGizmoMode::Move;
        let mut show_gizmo = true;
        let mut tool = ViewportInteractionTool::PolyTool(PolyInteractiveTool::Extrude);
        let mut free_view = false;
        let mut pan_view = false;
        let mut pan_lock = PanAxisLock::Free;
        let mut walk_view = false;
        let mut render_preview = false;
        let mut sel_cam = None;

        let key_input = |key: egui::Key| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = ctx.run(key_input(egui::Key::M), |c| {
            assert!(handle_viewport_navigation_shortcuts(
                c,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert!(scene.lowpoly_mirror_x);

        // 2. Active PolyToolDragState live-previews on mesh and cancels cleanly on Esc without touching history.
        let rev_before = scene.revision;
        let undo_before = history.undo_len();
        let orig_mesh = scene.lowpoly_meshes[&nid].clone();
        ctx.data_mut(|d| {
            d.insert_temp(
                egui::Id::new(POLY_TOOL_DRAG_ID),
                Some(PolyToolDragState {
                    scene_uid: scene.scene_uid(),
                    node_id: nid,
                    tool: PolyInteractiveTool::Extrude,
                    original_mesh: orig_mesh.clone(),
                    original_revision: rev_before,
                    face_ids: vec![FaceId(0)],
                    mirror_x: false,
                    start_pointer_pos: egui::pos2(400.0, 300.0),
                    extrude_screen_dir: egui::vec2(0.0, -1.0),
                    current_value: 0.4,
                    loop_edge: None,
                    loop_cuts: 1,
                    from_normal_handle: false,
                    handle_origin_world: None,
                    handle_normal_world: None,
                    handle_local_normal: None,
                }),
            );
        });
        let (previewed, _) =
            tessel_core::extrude_faces_with_mirror_x(&orig_mesh, &[FaceId(0)], 0.4, false).unwrap();
        scene
            .lowpoly_meshes
            .insert(nid, std::sync::Arc::new(previewed));
        assert!(scene.lowpoly_meshes[&nid].faces.len() > orig_faces);

        let _ = ctx.run(key_input(egui::Key::Escape), |c| {
            assert!(handle_viewport_navigation_shortcuts(
                c,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut sel_cam,
            ));
        });
        assert_eq!(scene.lowpoly_meshes[&nid].faces.len(), orig_faces);
        assert_eq!(scene.revision, rev_before);
        assert_eq!(history.undo_len(), undo_before);

        // 3. Snap & parameter helpers behave deterministically across Extrude, Inset, Bevel, LoopCut.
        let dist = compute_extrude_drag_distance(
            egui::pos2(100.0, 200.0),
            egui::pos2(100.0, 120.0),
            egui::vec2(0.0, -1.0),
            5.0,
            true,
        );
        assert!(dist > 0.0 && ((dist / 0.05).round() * 0.05 - dist).abs() < 1e-5);
        assert!(
            compute_inset_drag_factor(egui::pos2(0.0, 0.0), egui::pos2(100.0, 0.0), true) >= 0.25
        );
        assert!(
            compute_bevel_drag_amount(egui::pos2(0.0, 0.0), egui::pos2(80.0, 0.0), true) >= 0.15
        );
        assert!(
            compute_loop_cut_slide_factor(egui::pos2(100.0, 0.0), egui::pos2(150.0, 0.0), false)
                > 0.5
        );

        // 4. Proportional ring geometry & rim drag resize `proportional_edit_radius` cleanly.
        scene.proportional_edit_enabled = true;
        scene.proportional_edit_radius = 0.75;
        let cam = OrbitCamera::new();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let (center_2d, ring_px, handle_pos, px_per_unit) =
            proportional_ring_geometry(&scene, &cam, rect).expect("prop ring");
        assert!(ring_px >= 16.0);
        assert!(handle_pos.x > center_2d.x);
        assert!(px_per_unit > 0.0);

        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(rect),
                events: vec![
                    egui::Event::PointerButton {
                        pos: handle_pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerMoved(handle_pos + egui::vec2(45.0, 0.0)),
                ],
                ..Default::default()
            },
            |c| {
                c.data_mut(|d| d.insert_temp(egui::Id::new(PROP_RING_DRAG_ID), true));
                egui::CentralPanel::default().show(c, |ui| {
                    let resp = ui.allocate_rect(rect, egui::Sense::click_and_drag());
                    assert!(handle_proportional_ring_gizmo_input(
                        ui.ctx(),
                        rect,
                        &resp,
                        &mut scene,
                        &cam
                    ));
                    draw_proportional_ring_gizmo_overlay(ui, rect, &scene, &cam);
                });
            },
        );
        assert!(scene.proportional_edit_radius > 0.75);
    }

    #[test]
    fn group_gizmo_origin_anchors_at_child_bounds_center_and_empty_group_falls_back() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "PropsGroup".to_string(),
                    transform: Transform::default(),
                    parent: None,
                },
            )
            .expect("create group");
        let group_id = scene.selected_node.expect("group id");

        // Empty group falls back to its own local origin [0, 0, 0].
        scene.selected_node = Some(group_id);
        let empty_origin = active_gizmo_world_origin(&scene).expect("empty group origin");
        assert!(empty_origin.abs_diff_eq(glam::Vec3::ZERO, 1e-4));

        // Add a child mesh located far away at [50, 0, 50] under the Group at [0, 0, 0].
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "FarCube".to_string(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 2.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .expect("create cube");
        let child_id = scene.selected_node.expect("child id");
        history
            .execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: child_id,
                    parent: Some(group_id),
                },
            )
            .expect("parent child");
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: child_id,
                    transform: Transform {
                        translation: glam::Vec3::new(50.0, 0.0, 50.0),
                        rotation: glam::Quat::IDENTITY,
                        scale: glam::Vec3::ONE,
                    },
                },
            )
            .expect("move child");

        scene.selected_node = Some(group_id);
        let (bmin, bmax) = selected_node_world_bounds(&scene, group_id).expect("group bounds");
        let expected_center = (bmin + bmax) * 0.5;
        let group_origin = active_gizmo_world_origin(&scene).expect("group gizmo origin");
        assert!(
            group_origin.abs_diff_eq(expected_center, 1e-4),
            "expected group gizmo at child bounds center {expected_center:?}, got {group_origin:?}"
        );
        assert!(
            group_origin.x > 48.0 && group_origin.z > 48.0,
            "group gizmo should be near [50, _, 50], got {group_origin:?}"
        );
    }

    #[test]
    fn sun_origin_and_target_gizmo_drag_updates_azimuth_and_elevation() {
        let mut cam = OrbitCamera::new();
        cam.target = glam::Vec3::new(2.0, 1.0, -3.0);
        let init_az = 0.8_f32;
        let init_el = 0.7_f32;
        let start_origin =
            sun_handle_world_pos(&cam, (init_az, init_el), None, SunGizmoHandle::Origin);
        let start_target =
            sun_handle_world_pos(&cam, (init_az, init_el), None, SunGizmoHandle::Target);
        assert!(start_target.abs_diff_eq(cam.target, 1e-5));

        // Round-trip at zero delta preserves azimuth & elevation.
        let (rt_az, rt_el) = apply_sun_gizmo_world_delta(
            start_origin,
            start_target,
            SunGizmoHandle::Origin,
            glam::Vec3::ZERO,
        )
        .expect("zero delta");
        assert!((rt_az - init_az).abs() < 1e-4);
        assert!((rt_el - init_el).abs() < 1e-4);

        // Moving Origin upward (+Y) increases elevation.
        let (_, higher_el) = apply_sun_gizmo_world_delta(
            start_origin,
            start_target,
            SunGizmoHandle::Origin,
            glam::Vec3::new(0.0, 3.0, 0.0),
        )
        .expect("origin +Y");
        assert!(higher_el > init_el && higher_el <= MAX_SUN_ELEVATION);

        // Moving Target upward (+Y) lowers Origin-Target vector, decreasing elevation.
        let (_, lower_el) = apply_sun_gizmo_world_delta(
            start_origin,
            start_target,
            SunGizmoHandle::Target,
            glam::Vec3::new(0.0, 2.0, 0.0),
        )
        .expect("target +Y");
        assert!(lower_el < init_el && lower_el >= MIN_SUN_ELEVATION);
    }

    #[test]
    fn spot_and_rim_light_target_gizmo_drag_updates_light_rotation() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let down_rot = tessel_core::quat_from_light_direction(glam::Vec3::NEG_Y).expect("down rot");
        history
            .execute(
                &mut scene,
                Command::AddLightNode {
                    name: "KeySpot".to_string(),
                    light: tessel_core::SceneLight {
                        kind: tessel_core::SceneLightKind::Spot,
                        range: 10.0,
                        ..tessel_core::SceneLight::default()
                    },
                    transform: Transform {
                        translation: glam::Vec3::new(0.0, 4.0, 0.0),
                        rotation: down_rot,
                        scale: glam::Vec3::ONE,
                    },
                    parent: None,
                },
            )
            .expect("create spot");
        let spot_id = scene.selected_node.expect("spot id");
        history
            .execute(
                &mut scene,
                Command::AddLightNode {
                    name: "FillPoint".to_string(),
                    light: tessel_core::SceneLight {
                        kind: tessel_core::SceneLightKind::Point,
                        ..tessel_core::SceneLight::default()
                    },
                    transform: Transform {
                        translation: glam::Vec3::new(2.0, 2.0, 0.0),
                        ..Transform::default()
                    },
                    parent: None,
                },
            )
            .expect("create point");
        let point_id = scene.selected_node.expect("point id");

        assert!(scene_light_target_world_pos(&scene, point_id).is_none());
        let initial_target =
            scene_light_target_world_pos(&scene, spot_id).expect("spot target world pos");
        assert!(initial_target.y < 4.0);

        // Drag the Spot light target to [+6, 0, +4] and verify its world emission direction aims there.
        let start_tx = scene.nodes.get(&spot_id).expect("spot node").transform;
        let origin = tessel_core::light_node_world_matrix(&scene, spot_id)
            .transform_point3(glam::Vec3::ZERO);
        let desired_target = glam::Vec3::new(6.0, 0.0, 4.0);
        let next_tx =
            compute_light_target_transform(start_tx, glam::Quat::IDENTITY, origin, desired_target)
                .expect("updated light transform");
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: spot_id,
                    transform: next_tx,
                },
            )
            .expect("commit light transform");

        let updated_dir = tessel_core::light_direction_from_world_matrix(
            tessel_core::light_node_world_matrix(&scene, spot_id),
        );
        let expected_dir = (desired_target - origin).normalize();
        assert!(
            updated_dir.dot(expected_dir) > 0.999,
            "spot light should aim at {desired_target:?}: got {updated_dir:?} vs {expected_dir:?}"
        );
    }

    #[test]
    fn arp2_studio_viewport_draws_drop_hover_overlay_when_files_hovered() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            hovered_files: vec![egui::HoveredFile {
                path: Some(std::path::PathBuf::from("/tmp/prop.glb")),
                ..Default::default()
            }],
            ..Default::default()
        };
        let out = ctx.run(raw, |c| {
            egui::CentralPanel::default().show(c, |ui| {
                let rect = ui.max_rect();
                draw_studio_drop_hover_overlay(ui, rect);
            });
        });
        let dump = format!("{:?}", out.shapes);
        assert!(dump.contains("Drop .tessel / .glb / .obj to Import into TesselStudio"));
    }

    #[test]
    fn arp3_edit_mode_marquee_box_lasso_edge_loop_and_scroll_proportional_radius() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "LoopBox".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 2.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let nid = scene.selected_node.unwrap();
        // Subdivide once with a loop cut so interior valence-4 vertices exist for edge-loop walking.
        let seed_edge = tessel_core::mesh_unique_edges(&scene.lowpoly_meshes[&nid])[0];
        history
            .execute(
                &mut scene,
                Command::LoopCutMesh {
                    node_id: nid,
                    params: tessel_core::LoopCutParams {
                        target: tessel_core::LoopCutTarget::Edge(seed_edge.0, seed_edge.1),
                        cuts: 2,
                        factor: 0.5,
                    },
                },
            )
            .unwrap();

        assert!(scene.set_mesh_edit_mode(MeshEditMode::Edit));
        let mesh = scene.lowpoly_meshes[&nid].clone();

        // 1. Edge-loop & Face-loop walkers select closed quad rings (>1 edge / >1 face).
        let all_edges = tessel_core::mesh_unique_edges(&mesh);
        let best_edge_loop = all_edges
            .iter()
            .map(|&e| compute_mesh_edge_loop(&mesh, e))
            .max_by_key(|l| l.len())
            .unwrap_or_default();
        assert!(
            best_edge_loop.len() >= 4,
            "quad mesh must produce a closed edge loop of >= 4 edges, got {}",
            best_edge_loop.len()
        );
        let best_face_loop = all_edges
            .iter()
            .map(|&e| compute_mesh_face_loop(&mesh, e))
            .max_by_key(|l| l.len())
            .unwrap_or_default();
        assert!(
            best_face_loop.len() >= 4,
            "quad mesh must produce a closed face loop of >= 4 faces, got {}",
            best_face_loop.len()
        );

        // 2. B shortcut cycles Box -> Lasso -> None and Esc cancels cleanly.
        let ctx = egui::Context::default();
        assert_eq!(cycle_edit_marquee_mode(&ctx), Some(EditMarqueeMode::Box));
        assert_eq!(cycle_edit_marquee_mode(&ctx), Some(EditMarqueeMode::Lasso));
        assert!(cancel_edit_marquee(&ctx));
        assert_eq!(active_edit_marquee_mode(&ctx), None);

        // 3. Marquee Box selects projected vertices; Lasso polygon selects inside points and subtracts cleanly.
        let cam = OrbitCamera::new();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        scene.set_sub_element_mode(SubElementMode::Vertex);
        let hits_box = apply_edit_mode_marquee_selection(
            &mut scene,
            &cam,
            rect,
            &EditMarqueeRegion::Box(rect),
            false,
            false,
        );
        assert_eq!(hits_box, mesh.vertices.len());
        assert_eq!(scene.mesh_selection.vertices.len(), mesh.vertices.len());

        let lasso_poly = vec![
            egui::pos2(0.0, 0.0),
            egui::pos2(800.0, 0.0),
            egui::pos2(800.0, 600.0),
            egui::pos2(0.0, 600.0),
        ];
        assert!(point_in_polygon_2d(egui::pos2(400.0, 300.0), &lasso_poly));
        assert!(!point_in_polygon_2d(egui::pos2(-10.0, 300.0), &lasso_poly));
        let sub_hits = apply_edit_mode_marquee_selection(
            &mut scene,
            &cam,
            rect,
            &EditMarqueeRegion::Lasso(lasso_poly),
            false,
            true,
        );
        assert_eq!(sub_hits, mesh.vertices.len());
        assert!(scene.mesh_selection.vertices.is_empty());

        // 4. Scroll-wheel proportional radius adjustment scales smoothly and clamps to [0.05, 50.0].
        let r_up = adjust_proportional_radius_from_scroll(1.0, 40.0);
        let r_down = adjust_proportional_radius_from_scroll(1.0, -40.0);
        assert!(r_up > 1.05 && r_up < 1.25);
        assert!(r_down < 0.95 && r_down > 0.80);
        assert!((adjust_proportional_radius_from_scroll(50.0, 120.0) - 50.0).abs() < 1e-5);
        assert!((adjust_proportional_radius_from_scroll(0.05, -120.0) - 0.05).abs() < 1e-5);
        assert!((adjust_proportional_radius_from_scroll(1.5, f32::NAN) - 1.5).abs() < 1e-5);
    }

    #[test]
    fn arp3_poly_normal_handle_and_loop_cut_scroll_wheel_adjust_cuts() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "ExtrudeCube".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 2.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        assert!(scene.set_mesh_edit_mode(MeshEditMode::Edit));
        scene.set_sub_element_mode(SubElementMode::Face);
        scene.select_face_multi_ui(FaceId(0), false);

        let ctx = egui::Context::default();
        let ext_handle =
            compute_active_poly_face_handle(&ctx, &scene, PolyInteractiveTool::Extrude)
                .expect("Extrude must produce a 3D normal face handle for selected face");
        assert!(!ext_handle.is_inset);
        assert!(!ext_handle.active);
        assert!((glam::Vec3::from_array(ext_handle.normal).length() - 1.0).abs() < 1e-4);

        let ins_handle = compute_active_poly_face_handle(&ctx, &scene, PolyInteractiveTool::Inset)
            .expect("Inset must produce a 3D normal face handle for selected face");
        assert!(ins_handle.is_inset);
        assert!(
            compute_active_poly_face_handle(&ctx, &scene, PolyInteractiveTool::Bevel).is_none()
        );

        // Inset handle drag inward along -screen_dir yields positive inset factor.
        let factor = compute_inset_handle_drag_factor(
            egui::pos2(200.0, 200.0),
            egui::pos2(200.0, 260.0),
            egui::vec2(0.0, -1.0),
            false,
        );
        assert!(factor > 0.2 && factor <= 0.92);

        // Scroll wheel adjusts Loop Cut cuts within [1, MAX_LOOP_CUTS] without multi-frame decay runaway.
        let mut accum = 0.0_f32;
        assert_eq!(step_loop_cut_scroll_accum(1, &mut accum, 40.0), 2);
        assert_eq!(step_loop_cut_scroll_accum(2, &mut accum, -40.0), 1);
        assert_eq!(step_loop_cut_scroll_accum(1, &mut accum, -40.0), 1);
        assert_eq!(
            step_loop_cut_scroll_accum(tessel_core::MAX_LOOP_CUTS, &mut accum, 40.0),
            tessel_core::MAX_LOOP_CUTS
        );
        assert_eq!(step_loop_cut_scroll_accum(3, &mut accum, f32::NAN), 3);
        // Fine trackpad deltas accumulate until threshold (20 px) before stepping.
        let mut tp_accum = 0.0_f32;
        assert_eq!(step_loop_cut_scroll_accum(1, &mut tp_accum, 8.0), 1);
        assert_eq!(step_loop_cut_scroll_accum(1, &mut tp_accum, 8.0), 1);
        assert_eq!(step_loop_cut_scroll_accum(1, &mut tp_accum, 8.0), 2);
    }

    #[test]
    fn arp3_light_gizmos_visibility_gates_picking_and_badges() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::AddLightNode {
                    name: "KeyLight".into(),
                    light: tessel_core::SceneLight::default_for_kind(
                        tessel_core::SceneLightKind::Point,
                    ),
                    transform: Transform {
                        translation: glam::Vec3::new(0.0, 1.0, 0.0),
                        ..Transform::default()
                    },
                    parent: None,
                },
            )
            .unwrap();
        let light_id = scene.selected_node.unwrap();
        let cam = OrbitCamera::new();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let world_pos = tessel_core::light_node_world_matrix(&scene, light_id)
            .transform_point3(glam::Vec3::ZERO);
        let sp = project_world_point(world_pos, &cam, rect).expect("light projects on screen");

        assert_eq!(
            pick_viewport_light_or_decal_badge(&scene, &cam, rect, sp, true),
            Some(light_id)
        );
        assert_eq!(
            pick_viewport_light_or_decal_badge(&scene, &cam, rect, sp, false),
            None,
            "hidden light gizmos must not be pickable via 2D viewport badges"
        );
        assert_eq!(
            pick_scene_node(
                &scene,
                glam::Vec3::new(0.0, 1.0, 4.0),
                glam::Vec3::NEG_Z,
                true
            ),
            Some((light_id, None))
        );
        assert_eq!(
            pick_scene_node(
                &scene,
                glam::Vec3::new(0.0, 1.0, 4.0),
                glam::Vec3::NEG_Z,
                false
            ),
            None,
            "hidden light gizmos must not be raycast-picked in 3D when light_gizmos is false"
        );
    }

    #[test]
    fn dp3_voxel_shortcuts_switch_tools_and_toggle_symmetry() {
        let ctx = egui::Context::default();
        let mut scene = SceneState::new();
        scene.active_mode = AppMode::Voxel;
        let mut gizmo_mode = TransformGizmoMode::Move;
        let mut show_gizmo = true;
        let mut tool = ViewportInteractionTool::Select;
        let mut free_view = true;
        let mut pan_view = true;
        let mut pan_lock = PanAxisLock::Horizontal;
        let mut walk_view = false;
        let mut render_preview = false;
        let mut selected_cam = None;

        let press = |key: egui::Key| egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };

        for (key, expected) in [
            (egui::Key::B, VoxelTool::Place),
            (egui::Key::C, VoxelTool::Erase),
            (egui::Key::P, VoxelTool::Paint),
            (egui::Key::G, VoxelTool::BoxFill),
            (egui::Key::O, VoxelTool::EllipsoidFill),
            (egui::Key::I, VoxelTool::Eyedropper),
        ] {
            let mut handled = false;
            let _ = ctx.run(press(key), |c| {
                handled = handle_viewport_navigation_shortcuts(
                    c,
                    &mut scene,
                    &mut gizmo_mode,
                    &mut show_gizmo,
                    &mut tool,
                    &mut free_view,
                    &mut pan_view,
                    &mut pan_lock,
                    &mut walk_view,
                    &mut render_preview,
                    &mut selected_cam,
                );
            });
            assert!(handled);
            assert_eq!(scene.voxel_tool, expected);
            assert_eq!(tool, ViewportInteractionTool::Edit);
            assert!(!free_view);
            assert!(!pan_view);
        }

        for key in [egui::Key::X, egui::Key::Y, egui::Key::Z] {
            let mut handled = false;
            let _ = ctx.run(press(key), |c| {
                handled = handle_viewport_navigation_shortcuts(
                    c,
                    &mut scene,
                    &mut gizmo_mode,
                    &mut show_gizmo,
                    &mut tool,
                    &mut free_view,
                    &mut pan_view,
                    &mut pan_lock,
                    &mut walk_view,
                    &mut render_preview,
                    &mut selected_cam,
                );
            });
            assert!(handled);
        }
        assert!(scene.voxel_symmetry.x);
        assert!(scene.voxel_symmetry.y);
        assert!(scene.voxel_symmetry.z);

        let mut handled_q = false;
        let _ = ctx.run(press(egui::Key::Q), |c| {
            handled_q = handle_viewport_navigation_shortcuts(
                c,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut selected_cam,
            );
        });
        assert!(handled_q);
        assert_eq!(tool, ViewportInteractionTool::Select);
    }

    #[test]
    fn dp3_voxel_box_stamp_and_symmetry_hollow_expansion() {
        let (mn, mx) = voxel_box_stamp_bounds(VoxelCoord::new(2, 0, 2), [3, 3, 3]);
        assert_eq!(mn, VoxelCoord::new(1, 0, 1));
        assert_eq!(mx, VoxelCoord::new(3, 2, 3));

        let color = tessel_core::PaletteIndex::new(4).unwrap();
        let sym = tessel_core::Symmetry3D {
            x: true,
            y: false,
            z: false,
        };
        let edits = expand_voxel_box_with_symmetry(mn, mx, Some(color), true, sym);
        // 3x3x3 hollow shell = 26 voxels, mirrored across X=0 (x=1..=3 -> x=-4..=-2, disjoint) = 52 voxels.
        assert_eq!(edits.len(), 52);
    }
}
