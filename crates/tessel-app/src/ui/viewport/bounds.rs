use crate::ui::rotate_gizmo::node_is_effectively_visible;
use crate::ui::theme::tokens;
use egui::Stroke;
use tessel_core::{AppMode, NodeId, SceneState};
use tessel_render::OrbitCamera;

/// Computes the world-space AABB `(min, max)` of `node_id` geometry (recursing into `Group`
/// children up to 16 hops). Returns `None` for hidden or empty nodes.
pub(super) fn selected_node_geometry_bounds(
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

pub(super) fn transform_aabb(
    mat: glam::Mat4,
    min: glam::Vec3,
    max: glam::Vec3,
) -> (glam::Vec3, glam::Vec3) {
    tessel_core::math::transform_aabb_finite(mat, min, max).unwrap_or((
        glam::Vec3::splat(f32::INFINITY),
        glam::Vec3::splat(f32::NEG_INFINITY),
    ))
}

pub(super) fn rig_bounds_cache_key(scene: &SceneState) -> (usize, u32, u32) {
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

pub(super) fn cached_scene_world_bounds(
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

pub(super) fn draw_selection_brackets(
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
