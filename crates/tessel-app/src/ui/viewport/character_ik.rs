use super::*;
use egui::{CornerRadius, Sense, Stroke};
use tessel_core::{Command, HistoryStack, SceneState};
use tessel_render::{intersect_ray_plane, CharacterViewportOverlay, OrbitCamera};

#[derive(Debug, Clone, Copy)]
pub(super) struct IkHandleDragState {
    handle: u8, // 1 = target, 2 = pole
    plane_origin: glam::Vec3,
    plane_normal: glam::Vec3,
    start_world: glam::Vec3,
    start_hit: glam::Vec3,
}

pub(super) fn discover_valid_ik_chain(
    rig: &tessel_core::CharacterRig,
    prefs: &crate::ui::CharacterViewportGizmoPrefs,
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
pub(super) fn handle_character_viewport_ik_and_overlay(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera: &OrbitCamera,
) -> CharacterViewportOverlay {
    let mut prefs = crate::ui::character_viewport_gizmo_prefs(ui.ctx(), scene.scene_uid());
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
        crate::ui::set_character_viewport_gizmo_prefs(ui.ctx(), scene.scene_uid(), prefs);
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
                        crate::ui::set_character_viewport_gizmo_prefs(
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
        crate::ui::commit_debounced_command(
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
