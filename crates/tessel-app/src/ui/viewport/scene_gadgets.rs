use super::*;
use crate::ui::icons::ToolIcon;
use crate::ui::rotate_gizmo::{node_world_rotation, parent_world_rotation, transform_differs};
use egui::{CornerRadius, Stroke};
use tessel_core::{Command, HistoryStack, NodeId, SceneState};
use tessel_render::overlay_pass::GIZMO_AXIS_LEN;
use tessel_render::{
    closest_point_on_axis, gizmo_world_axis_len, intersect_ray_plane, pick_move_gizmo, GizmoAxis,
    OrbitCamera,
};

pub(super) const GADGET_HIT_RADIUS_PX: f32 = 18.0;
pub(super) const MIN_SUN_ELEVATION: f32 = 0.12;
pub(super) const MAX_SUN_ELEVATION: f32 = 1.50;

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

pub(in crate::ui) fn screen_basis_at_point(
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
pub(super) fn solve_spherical_screen_drag(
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
pub(super) fn handle_showcase_camera_gizmo_input(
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
pub(super) fn handle_sun_gizmo_input(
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
            crate::ui::exec_history(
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
pub(super) fn handle_scene_light_target_gizmo_input(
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
                crate::ui::exec_history(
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
pub(super) fn handle_scene_gadget_input(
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
                    crate::ui::exec_history(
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

pub(super) fn cancel_hidden_scene_gadget_drag(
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
pub(super) fn draw_scene_gadgets(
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

pub(super) const DECAL_HANDLE_HIT_RADIUS_PX: f32 = 12.0;

/// Handles direct viewport dragging of the selected `DecalNode`'s outward normal tip (`NormalTip`)
/// and half-extent handles (`ExtentX`, `ExtentY`, `ExtentZ`) (`UX2` / `au-020`).
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_decal_gizmo_input(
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
                        crate::ui::exec_history(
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
                            crate::ui::exec_history(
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
pub(super) fn draw_scene_light_and_decal_badges(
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
pub(super) fn draw_selected_decal_handles(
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
