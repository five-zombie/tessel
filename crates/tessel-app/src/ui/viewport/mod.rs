use egui::{Frame, Margin, Sense};
use tessel_core::{
    AppMode, Command, FaceId, HistoryStack, MeshEditMode, NodeId, PixelCoord, SceneState,
    Transform, VoxelCoord, VoxelTool,
};
use tessel_render::{
    closest_point_on_axis, gizmo_world_origin_for_node, intersect_ray_plane,
    CharacterViewportOverlay, GizmoAxis, OrbitCamera, PanAxisLock, PanBounds, PixelCamera2D,
    PlacementGhost, PolyFaceHandleOverlay, TransformGizmoMode, MAX_CAMERA_DISTANCE,
    MIN_CAMERA_DISTANCE,
};

pub use super::rotate_gizmo::RotateAxisMode;
use super::rotate_gizmo::{
    draw_floating_rotate_disc, show_rotate_axis_and_ruler_hud, RotateDragState, RotateOverlayState,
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

mod bounds;
mod character_ik;
mod edit_mode;
mod gizmo_drag;
mod hud_camera;
mod picking;
mod pixel_input;
mod poly_tools;
mod scene_gadgets;
mod voxel_input;

#[cfg(test)]
mod tests;

pub use bounds::{project_bounds_to_screen_rect, scene_world_bounds, selected_node_world_bounds};
pub use edit_mode::{
    cancel_edit_marquee, cycle_edit_marquee_mode, dist_point_to_segment_2d,
    handle_edit_mode_sub_element_click, pick_mesh_edge, pick_mesh_face,
};
pub use hud_camera::focus_camera_on_selection_or_scene;
pub use picking::{pick_scene_node, pick_viewport_light_or_decal_badge, raycast_placement_point};
pub use poly_tools::{
    adjust_proportional_radius_from_scroll, cancel_poly_tool_drag, compute_active_poly_face_handle,
};
pub(super) use scene_gadgets::screen_basis_at_point;
pub use scene_gadgets::{light_world_position, project_world_point, sun_gizmo_radius};

use bounds::{cached_scene_world_bounds, draw_selection_brackets, rig_bounds_cache_key};
use character_ik::handle_character_viewport_ik_and_overlay;
use edit_mode::{
    draw_edit_mode_marquee_overlay, draw_edit_mode_sub_element_overlay,
    handle_edit_mode_marquee_input, show_lowpoly_edit_mode_bar,
};
use gizmo_drag::{
    draw_move_planar_handles_overlay, draw_scale_gizmo_overlay, handle_gizmo_drag_input,
};
use hud_camera::{
    compute_hover_voxel, handle_3d_viewport_input, show_camera_helper_dock, show_viewport_hud,
};
use picking::{
    draw_camera_compass, draw_first_person_pointer_lock_overlay, draw_studio_drop_hover_overlay,
    place_primitive_at, world_ray_to_local, VIEWPORT_BADGE_HIT_RADIUS_PX,
};
use pixel_input::handle_pixel_viewport_input;
use poly_tools::{
    draw_poly_tool_overlay, draw_proportional_ring_gizmo_overlay, handle_poly_tool_input,
    handle_proportional_ring_gizmo_input, viewport_scroll_delta_y, PROP_RING_DRAG_ID,
};
use scene_gadgets::{
    draw_scene_gadgets, draw_scene_light_and_decal_badges, draw_selected_decal_handles,
    handle_decal_gizmo_input, handle_scene_gadget_input, handle_scene_light_target_gizmo_input,
    handle_showcase_camera_gizmo_input, handle_sun_gizmo_input, MAX_SUN_ELEVATION,
    MIN_SUN_ELEVATION,
};
use voxel_input::{
    cancel_voxel_drag_sessions, draw_voxel_tool_ghost_overlay, handle_voxel_sculpt_input,
};
