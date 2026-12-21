use super::*;
use crate::ui::theme::tokens;
use egui::{CornerRadius, Frame, Margin, Stroke};
use tessel_core::{
    Command, EdgeId, FaceId, HistoryStack, MeshEditMode, NodeId, SceneState, SubElementMode,
    VertexId,
};
use tessel_render::OrbitCamera;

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

pub(super) const EDIT_MARQUEE_STATE_ID: &str = "tessel_arp3_edit_marquee_state";
pub(super) const MAX_LASSO_POINTS: usize = 512;

#[derive(Clone)]
pub(super) struct EditMarqueeSession {
    mode: EditMarqueeMode,
    dragging: bool,
    start: egui::Pos2,
    current: egui::Pos2,
    lasso_points: Vec<egui::Pos2>,
}

pub(super) fn active_edit_marquee_mode(ctx: &egui::Context) -> Option<EditMarqueeMode> {
    ctx.data(|d| {
        d.get_temp::<Option<EditMarqueeSession>>(egui::Id::new(EDIT_MARQUEE_STATE_ID))
            .flatten()
            .map(|s| s.mode)
    })
}

pub(super) fn set_edit_marquee_mode(ctx: &egui::Context, mode: Option<EditMarqueeMode>) {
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

pub(super) fn point_in_marquee_region(p: egui::Pos2, region: &EditMarqueeRegion) -> bool {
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

pub(super) fn segments_intersect_2d(
    a: egui::Pos2,
    b: egui::Pos2,
    c: egui::Pos2,
    d: egui::Pos2,
) -> bool {
    let orient = |p: egui::Pos2, q: egui::Pos2, r: egui::Pos2| -> f32 {
        (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x)
    };
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    (o1 * o2 < 0.0) && (o3 * o4 < 0.0)
}

pub(super) fn segment_hits_marquee_region(
    sa: egui::Pos2,
    sb: egui::Pos2,
    region: &EditMarqueeRegion,
) -> bool {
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

pub(super) fn handle_edit_mode_marquee_input(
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

pub(super) fn draw_edit_mode_marquee_overlay(ui: &egui::Ui, rect: egui::Rect) {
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
pub(super) fn draw_edit_mode_sub_element_overlay(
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
pub(super) fn show_lowpoly_edit_mode_bar(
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
                                    crate::ui::exec_history(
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
