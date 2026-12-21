use super::*;
use crate::ui::rotate_gizmo::node_is_effectively_visible;
use crate::ui::theme::tokens;
use egui::{CornerRadius, Stroke};
use tessel_core::voxel::ops as voxel_ops;
use tessel_core::{Command, HistoryStack, NodeId, SceneState};
use tessel_render::OrbitCamera;

pub(super) fn draw_first_person_pointer_lock_overlay(ui: &egui::Ui, rect: egui::Rect) {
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

pub(super) fn draw_studio_drop_hover_overlay(ui: &egui::Ui, rect: egui::Rect) {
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

pub(super) fn world_ray_to_local(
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

pub(super) const VIEWPORT_BADGE_HIT_RADIUS_PX: f32 = 14.0;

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

pub(super) fn place_primitive_at(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    kind: tessel_core::PrimitiveKind,
    world_pos: glam::Vec3,
) {
    let mesh = crate::ui::toolbar::build_toolbar_primitive_mesh(ctx, scene, kind, 0.8);
    let tier = crate::ui::toolbar::active_poly_tier(scene);
    let max_tris = tier.max_triangles_per_mesh();
    let tri_count = mesh.triangle_count();
    if max_tris > 0 && tri_count > max_tris {
        crate::ui::push_ui_error(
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
        crate::ui::exec_history(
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
        crate::ui::exec_history(ctx, history, scene, import_cmd);
    }
}

pub(super) fn draw_camera_compass(ui: &egui::Ui, rect: egui::Rect, camera: &OrbitCamera) {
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
