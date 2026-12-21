use super::*;
use crate::ui::rotate_gizmo::{
    compute_floating_rotate_transform, compute_floating_rotate_world_delta,
    node_is_effectively_visible, node_world_rotation, parent_world_rotation,
    pressed_rotate_axis_key, transform_differs, RotateAxisMode, RotateDragState,
    ROTATE_DISC_RADIUS_PX,
};
use crate::ui::theme::tokens;
use egui::{CornerRadius, Stroke};
use tessel_core::{Command, HistoryStack, SceneState, SubElementMode, Transform};
use tessel_render::overlay_pass::GIZMO_AXIS_LEN;
use tessel_render::{
    closest_point_on_axis, gizmo_world_axis_len, intersect_ray_plane, pick_move_gizmo, GizmoAxis,
    OrbitCamera, TransformGizmoMode, GIZMO_PLANE_MAX, GIZMO_PLANE_MIN,
};

pub(super) const SCALE_HANDLE_HIT_RADIUS_PX: f32 = 12.0;

pub(super) fn pick_scale_handle_screen(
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

pub(super) fn pick_oriented_scale_shaft(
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
pub(super) fn scale_screen_drag_basis(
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
pub(super) fn draw_scale_gizmo_overlay(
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
pub(super) fn draw_move_planar_handles_overlay(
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
pub(super) fn handle_gizmo_drag_input(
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
                            crate::ui::exec_history(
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
                            crate::ui::exec_history(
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
                        crate::ui::exec_history(&response.ctx, history, scene, cmd);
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
                            crate::ui::exec_history(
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
                            crate::ui::exec_history(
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
