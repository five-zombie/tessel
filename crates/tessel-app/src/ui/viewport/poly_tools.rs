use super::*;
use crate::ui::theme::tokens;
use egui::{CornerRadius, Frame, Margin, Stroke};
use tessel_core::{Command, FaceId, HistoryStack, NodeId, SceneState};
use tessel_render::{gizmo_world_axis_len, OrbitCamera, PolyFaceHandleOverlay};

pub(super) const POLY_TOOL_DRAG_ID: &str = "tessel_ux4_poly_tool_drag";
pub(super) const LOOP_CUT_UI_ID: &str = "tessel_ux4_loop_cut_ui";
pub(super) const PROP_RING_DRAG_ID: &str = "tessel_ux4_prop_ring_drag";

#[derive(Clone)]
pub(super) struct PolyToolDragState {
    pub(super) scene_uid: u64,
    pub(super) node_id: NodeId,
    pub(super) tool: PolyInteractiveTool,
    pub(super) original_mesh: std::sync::Arc<tessel_core::LowPolyMesh>,
    pub(super) original_revision: u64,
    pub(super) face_ids: Vec<FaceId>,
    pub(super) mirror_x: bool,
    pub(super) start_pointer_pos: egui::Pos2,
    pub(super) extrude_screen_dir: egui::Vec2,
    pub(super) current_value: f32,
    /// Only used for `LoopCut` interactive slide drag (`(v0, v1)` + `cuts`).
    pub(super) loop_edge: Option<(usize, usize)>,
    pub(super) loop_cuts: usize,
    /// Visual normal face handle anchor & normals (`ARP3`, `au-034`).
    pub(super) from_normal_handle: bool,
    pub(super) handle_origin_world: Option<glam::Vec3>,
    pub(super) handle_normal_world: Option<glam::Vec3>,
    pub(super) handle_local_normal: Option<glam::Vec3>,
}

pub(super) fn viewport_scroll_delta_y(ctx: &egui::Context) -> f32 {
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

pub(super) fn poly_face_handle_screen_segment(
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

pub(super) fn compute_inset_handle_drag_factor(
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

pub(super) type LoopCutCacheKey = (u64, NodeId, u64, (usize, usize), usize);

#[derive(Clone)]
pub(super) struct LoopCutUiState {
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

pub(super) fn compute_extrude_drag_distance(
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

pub(super) fn compute_inset_drag_factor(start: egui::Pos2, current: egui::Pos2, snap: bool) -> f32 {
    let px = (current.x - start.x) - (current.y - start.y);
    let mut factor = (px.abs() * 0.0035).clamp(0.0, 0.92);
    if snap {
        factor = (factor / 0.05).round() * 0.05;
    }
    factor.clamp(0.0, 0.92)
}

pub(super) fn compute_bevel_drag_amount(start: egui::Pos2, current: egui::Pos2, snap: bool) -> f32 {
    let px = (current.x - start.x) - (current.y - start.y);
    let mut amount = (px.abs() * 0.0025).clamp(0.0, 0.45);
    if snap {
        amount = (amount / 0.05).round() * 0.05;
    }
    amount.clamp(0.0, 0.45)
}

pub(super) fn compute_loop_cut_slide_factor(
    start: egui::Pos2,
    current: egui::Pos2,
    snap: bool,
) -> f32 {
    let px = current.x - start.x;
    let mut factor = (0.5 + px * 0.003).clamp(0.05, 0.95);
    if snap {
        factor = (factor / 0.05).round() * 0.05;
    }
    factor.clamp(0.05, 0.95)
}

pub(super) fn proportional_ring_geometry(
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
pub(super) fn handle_proportional_ring_gizmo_input(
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
pub(super) fn draw_proportional_ring_gizmo_overlay(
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
pub(super) fn handle_poly_tool_input(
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
                    crate::ui::exec_history(ctx, history, scene, cmd);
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
                    crate::ui::exec_history(ctx, history, scene, cmd);
                }
                PolyInteractiveTool::Bevel if drag.current_value >= 0.01 => {
                    crate::ui::exec_history(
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
                            crate::ui::push_ui_warning(
                                ctx,
                                format!("Bevel increased mesh density to {new_tris} triangles."),
                                Some("Consider Decimate or lower bevel frequency if targeting mobile/web.".into()),
                            );
                        }
                    }
                }
                PolyInteractiveTool::LoopCut => {
                    if let Some((e0, e1)) = drag.loop_edge {
                        crate::ui::exec_history(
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
                crate::ui::exec_history(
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
pub(super) fn draw_poly_tool_overlay(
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
