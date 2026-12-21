use super::*;
use tessel_core::voxel::ops as voxel_ops;
use tessel_core::{Command, HistoryStack, NodeId, SceneState, VoxelCoord, VoxelEdit, VoxelTool};
use tessel_render::OrbitCamera;

pub(super) const VOXEL_STROKE_SESSION_ID: &str = "tessel_dp3_voxel_stroke_session";
pub(super) const VOXEL_BOX_DRAG_SESSION_ID: &str = "tessel_dp3_voxel_box_drag_session";
pub(super) const MAX_VOXEL_SCULPT_COORD_ABS: i32 = tessel_core::MAX_VOXEL_COORD_ABS;

#[derive(Clone)]
pub(super) struct VoxelDragStrokeSession {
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
pub(super) struct VoxelBoxDragSession {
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

pub(super) fn cancel_voxel_drag_sessions(ctx: &egui::Context, scene: &mut SceneState) -> bool {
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

pub(super) fn voxel_box_stamp_bounds(base: VoxelCoord, size: [u8; 3]) -> (VoxelCoord, VoxelCoord) {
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

pub(super) fn expand_voxel_box_with_symmetry(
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
pub(super) struct LocalVoxelRay {
    ray_origin: glam::Vec3,
    node_mat: glam::Mat4,
    inv: glam::Mat4,
    local_origin: glam::Vec3,
    local_dir: glam::Vec3,
}

pub(super) fn raycast_horizontal_voxel_plane(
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

pub(super) fn raycast_arbitrary_voxel_plane(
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

pub(super) fn apply_voxel_stroke_sample(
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

pub(super) fn finish_voxel_stroke_session(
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
    crate::ui::exec_history(
        ctx,
        history,
        scene,
        Command::SetVoxels {
            node_id: session.node_id,
            edits,
        },
    );
}

pub(super) fn handle_voxel_sculpt_input(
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
                let box_cfg = crate::ui::get_voxel_box_tool_settings(ctx);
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
                    crate::ui::exec_history(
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
                let box_cfg = crate::ui::get_voxel_box_tool_settings(ctx);
                let (min, max) = voxel_box_stamp_bounds(base_coord, box_cfg.size);
                let edits = expand_voxel_box_with_symmetry(
                    min,
                    max,
                    Some(scene.active_color),
                    box_cfg.hollow,
                    scene.voxel_symmetry,
                );
                if !edits.is_empty() {
                    crate::ui::exec_history(
                        ctx,
                        history,
                        scene,
                        Command::SetVoxels { node_id, edits },
                    );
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
            crate::ui::exec_history(ctx, history, scene, Command::SetVoxels { node_id, edits });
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
            crate::ui::exec_history(ctx, history, scene, Command::SetVoxels { node_id, edits });
        }
    }
}

pub(super) fn draw_projected_wire_box(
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

pub(super) fn draw_voxel_tool_ghost_overlay(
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
            let box_cfg = crate::ui::get_voxel_box_tool_settings(ui.ctx());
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
