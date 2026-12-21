//! Interactive Cubic-Bezier Mini Curve Editor & Dope Sheet Keyframe Helpers (`CH-05`).

use egui::{Color32, CornerRadius, Pos2, Rect, Stroke};
use tessel_core::{AnimationClip, BoneId, Keyframe, KeyframeInterpolation, NodeId, SceneClip};

use super::theme::tokens;

/// Identifies a selectable/draggable keyframe inside the multi-track Dope Sheet (`CH-05`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DopeKeyRef {
    Bone {
        bone_id: BoneId,
        time_secs: f32,
    },
    NodeTransform {
        node_id: NodeId,
        time_secs: f32,
    },
    Visibility {
        node_id: NodeId,
        time_secs: f32,
    },
    Morph {
        node_id: NodeId,
        target: String,
        time_secs: f32,
    },
    Camera {
        time_secs: f32,
    },
}

impl DopeKeyRef {
    pub(crate) fn approx_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Bone {
                    bone_id: a,
                    time_secs: ta,
                },
                Self::Bone {
                    bone_id: b,
                    time_secs: tb,
                },
            ) => a == b && (ta - tb).abs() <= 1e-3,
            (
                Self::NodeTransform {
                    node_id: a,
                    time_secs: ta,
                },
                Self::NodeTransform {
                    node_id: b,
                    time_secs: tb,
                },
            ) => a == b && (ta - tb).abs() <= 1e-3,
            (
                Self::Visibility {
                    node_id: a,
                    time_secs: ta,
                },
                Self::Visibility {
                    node_id: b,
                    time_secs: tb,
                },
            ) => a == b && (ta - tb).abs() <= 1e-3,
            (
                Self::Morph {
                    node_id: na,
                    target: s_a,
                    time_secs: ta,
                },
                Self::Morph {
                    node_id: nb,
                    target: s_b,
                    time_secs: tb,
                },
            ) => na == nb && s_a == s_b && (ta - tb).abs() <= 1e-3,
            (Self::Camera { time_secs: ta }, Self::Camera { time_secs: tb }) => {
                (ta - tb).abs() <= 1e-3
            }
            _ => false,
        }
    }

    pub(crate) fn time_secs(&self) -> f32 {
        match self {
            Self::Bone { time_secs, .. }
            | Self::NodeTransform { time_secs, .. }
            | Self::Visibility { time_secs, .. }
            | Self::Morph { time_secs, .. }
            | Self::Camera { time_secs } => *time_secs,
        }
    }
}

/// Clipboard payload for multi-track keyframe copy/paste (`CH-05`).
#[derive(Debug, Clone, Default)]
pub(crate) struct DopeClipboard {
    pub(crate) anchor_time: f32,
    pub(crate) bone_keys: Vec<(BoneId, Keyframe)>,
    pub(crate) node_keys: Vec<(NodeId, Keyframe)>,
    pub(crate) vis_keys: Vec<(NodeId, f32, bool)>,
    pub(crate) morph_keys: Vec<(NodeId, String, f32, f32)>,
}

impl DopeClipboard {
    pub(crate) fn is_empty(&self) -> bool {
        self.bone_keys.is_empty()
            && self.node_keys.is_empty()
            && self.vis_keys.is_empty()
            && self.morph_keys.is_empty()
    }

    pub(crate) fn total_count(&self) -> usize {
        self.bone_keys.len() + self.node_keys.len() + self.vis_keys.len() + self.morph_keys.len()
    }
}

/// Renders an interactive 2D Cubic-Bezier easing curve canvas with draggable `P1(x1,y1)` / `P2(x2,y2)`
/// handles and quick preset pills (`CH-05`). Returns `true` when `bezier` was modified.
pub(crate) fn show_mini_bezier_curve_editor(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    bezier: &mut [f32; 4],
) -> bool {
    let mut changed = false;
    ui.push_id(id_salt, |ui| {
        ui.horizontal(|ui| {
            let size = egui::vec2(104.0, 52.0);
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
            let pad = 7.0;
            let inner = Rect::from_min_max(
                Pos2::new(rect.left() + pad, rect.top() + pad),
                Pos2::new(rect.right() - pad, rect.bottom() - pad),
            );
            let to_screen = |u: f32, v: f32| -> Pos2 {
                // Map v in [-0.25, 1.25] vertically so slight overshoot curves stay visible inside canvas.
                let v_norm = ((v + 0.25) / 1.5).clamp(0.0, 1.0);
                Pos2::new(
                    inner.left() + u.clamp(0.0, 1.0) * inner.width(),
                    inner.bottom() - v_norm * inner.height(),
                )
            };
            let from_screen = |p: Pos2| -> (f32, f32) {
                let u = ((p.x - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0);
                let v_norm = ((inner.bottom() - p.y) / inner.height().max(1.0)).clamp(0.0, 1.0);
                let v = (v_norm * 1.5 - 0.25).clamp(-1.0, 2.0);
                (u, v)
            };

            let p0 = to_screen(0.0, 0.0);
            let p3 = to_screen(1.0, 1.0);
            let p1 = to_screen(bezier[0], bezier[1]);
            let p2 = to_screen(bezier[2], bezier[3]);

            let active_handle_id = ui.make_persistent_id("bezier_drag_handle");
            let mut active_handle: Option<u8> = ui.ctx().data(|d| d.get_temp(active_handle_id));

            if response.drag_started() {
                if let Some(pos) = response.interact_pointer_pos() {
                    let d1 = pos.distance(p1);
                    let d2 = pos.distance(p2);
                    active_handle = Some(if d1 <= d2 { 1 } else { 2 });
                }
            }
            if response.dragged() {
                if let (Some(handle), Some(pos)) = (active_handle, response.interact_pointer_pos())
                {
                    let (u, v) = from_screen(pos);
                    if handle == 1 {
                        bezier[0] = u;
                        bezier[1] = v;
                    } else {
                        bezier[2] = u;
                        bezier[3] = v;
                    }
                    changed = true;
                }
            }
            if response.drag_stopped() {
                active_handle = None;
            }
            ui.ctx()
                .data_mut(|d| d.insert_temp(active_handle_id, active_handle));

            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, CornerRadius::same(4), tokens::SURFACE_LOW);
            painter.rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
                egui::StrokeKind::Inside,
            );
            // Unit [0,1] baseline box & linear reference diagonal
            let u0 = to_screen(0.0, 0.0);
            let u1 = to_screen(1.0, 1.0);
            painter.rect_stroke(
                Rect::from_two_pos(u0, u1),
                CornerRadius::ZERO,
                Stroke::new(0.75_f32, tokens::SURFACE_HIGH),
                egui::StrokeKind::Inside,
            );
            painter.line_segment([p0, p3], Stroke::new(0.8_f32, tokens::OUTLINE_VARIANT));

            // Sampled cubic-bezier curve polyline
            let interp = KeyframeInterpolation::CubicBezier {
                p1x: bezier[0].clamp(0.0, 1.0),
                p1y: bezier[1].clamp(-1.0, 2.0),
                p2x: bezier[2].clamp(0.0, 1.0),
                p2y: bezier[3].clamp(-1.0, 2.0),
            };
            let mut pts = Vec::with_capacity(21);
            for i in 0..=20 {
                let t = i as f32 / 20.0;
                let y = interp.apply(t);
                pts.push(to_screen(t, y));
            }
            painter.add(egui::Shape::line(
                pts,
                Stroke::new(1.8_f32, tokens::PRIMARY),
            ));

            // Tangent arms + draggable handles
            let c1 = Color32::from_rgb(76, 201, 240);
            let c2 = Color32::from_rgb(245, 183, 59);
            let p1_now = to_screen(bezier[0], bezier[1]);
            let p2_now = to_screen(bezier[2], bezier[3]);
            painter.line_segment([p0, p1_now], Stroke::new(1.0_f32, c1));
            painter.line_segment([p3, p2_now], Stroke::new(1.0_f32, c2));
            painter.circle_filled(p1_now, 4.0, c1);
            painter.circle_filled(p2_now, 4.0, c2);

            // Quick curve presets
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    for (lbl, vals) in [
                        ("Ease", [0.25, 0.1, 0.25, 1.0]),
                        ("In", [0.42, 0.0, 1.0, 1.0]),
                        ("Out", [0.0, 0.0, 0.58, 1.0]),
                    ] {
                        if ui.small_button(lbl).clicked() {
                            *bezier = vals;
                            changed = true;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    for (lbl, vals) in [
                        ("Snap", [0.85, 0.0, 0.15, 1.0]),
                        ("Over", [0.34, 1.45, 0.64, 1.0]),
                    ] {
                        if ui.small_button(lbl).clicked() {
                            *bezier = vals;
                            changed = true;
                        }
                    }
                });
            });
        });
    });
    changed
}

/// Retimes every keyframe in `selected` on `clip` by `delta_secs`, returning the updated clip.
///
/// Uses a two-pass remove-then-upsert strategy (`DP-05`) so shifting adjacent keys into each
/// other's former timestamps (e.g. `[0.0s=A, 1.0s=B]` by `+1.0s`) never overwrites B before
/// B is moved to `2.0s`.
pub(crate) fn retime_animation_clip_keys(
    clip: &AnimationClip,
    selected: &[DopeKeyRef],
    delta_secs: f32,
) -> Option<(AnimationClip, Vec<DopeKeyRef>)> {
    if selected.is_empty() || !delta_secs.is_finite() || delta_secs.abs() <= 1e-4 {
        return None;
    }
    let mut updated = clip.clone();
    let mut next_selected = Vec::with_capacity(selected.len());
    let mut bone_staged = Vec::new();
    let mut node_staged = Vec::new();
    let mut vis_staged = Vec::new();
    let mut morph_staged = Vec::new();

    for key in selected {
        let new_t = (key.time_secs() + delta_secs).clamp(0.0, 600.0);
        match key {
            DopeKeyRef::Bone { bone_id, time_secs } => {
                if let Some(mut removed) = updated.remove_keyframe(*bone_id, *time_secs) {
                    removed.time_secs = new_t;
                    bone_staged.push((*bone_id, removed));
                    next_selected.push(DopeKeyRef::Bone {
                        bone_id: *bone_id,
                        time_secs: new_t,
                    });
                }
            }
            DopeKeyRef::NodeTransform { node_id, time_secs } => {
                if let Some(mut removed) = updated.remove_node_transform_key(*node_id, *time_secs) {
                    removed.time_secs = new_t;
                    node_staged.push((*node_id, removed));
                    next_selected.push(DopeKeyRef::NodeTransform {
                        node_id: *node_id,
                        time_secs: new_t,
                    });
                }
            }
            DopeKeyRef::Visibility { node_id, time_secs } => {
                if let Some(vis) = updated.remove_visibility_key(*node_id, *time_secs) {
                    vis_staged.push((*node_id, new_t, vis));
                    next_selected.push(DopeKeyRef::Visibility {
                        node_id: *node_id,
                        time_secs: new_t,
                    });
                }
            }
            DopeKeyRef::Morph {
                node_id,
                target,
                time_secs,
            } => {
                if let Some(w) = updated.remove_morph_weight(*node_id, target, *time_secs) {
                    morph_staged.push((*node_id, target.clone(), new_t, w));
                    next_selected.push(DopeKeyRef::Morph {
                        node_id: *node_id,
                        target: target.clone(),
                        time_secs: new_t,
                    });
                }
            }
            DopeKeyRef::Camera { .. } => {}
        }
    }

    if next_selected.is_empty() {
        return None;
    }

    for (bone_id, kf) in bone_staged {
        updated.upsert_keyframe(bone_id, kf);
    }
    for (node_id, kf) in node_staged {
        updated.upsert_node_transform_key(node_id, kf);
    }
    for (node_id, new_t, vis) in vis_staged {
        updated.upsert_visibility_key(node_id, new_t, vis);
    }
    for (node_id, target, new_t, w) in morph_staged {
        updated.upsert_morph_weight(node_id, &target, new_t, w);
    }

    Some((updated, next_selected))
}

/// Retimes every keyframe in `selected` on a standalone [`SceneClip`] by `delta_secs`.
///
/// Uses a two-pass remove-then-upsert strategy (`DP-05`) to prevent keyframe collisions.
pub(crate) fn retime_scene_clip_keys(
    clip: &SceneClip,
    selected: &[DopeKeyRef],
    delta_secs: f32,
) -> Option<(SceneClip, Vec<DopeKeyRef>)> {
    if selected.is_empty() || !delta_secs.is_finite() || delta_secs.abs() <= 1e-4 {
        return None;
    }
    let mut updated = clip.clone();
    let mut next_selected = Vec::with_capacity(selected.len());
    let mut node_staged = Vec::new();
    let mut vis_staged = Vec::new();
    let mut morph_staged = Vec::new();
    let mut cam_staged = Vec::new();

    for key in selected {
        let new_t = (key.time_secs() + delta_secs).clamp(0.0, 600.0);
        match key {
            DopeKeyRef::NodeTransform { node_id, time_secs } => {
                if let Some(mut removed) = updated.remove_node_transform_key(*node_id, *time_secs) {
                    removed.time_secs = new_t;
                    node_staged.push((*node_id, removed));
                    next_selected.push(DopeKeyRef::NodeTransform {
                        node_id: *node_id,
                        time_secs: new_t,
                    });
                }
            }
            DopeKeyRef::Visibility { node_id, time_secs } => {
                if let Some(vis) = updated.remove_visibility_key(*node_id, *time_secs) {
                    vis_staged.push((*node_id, new_t, vis));
                    next_selected.push(DopeKeyRef::Visibility {
                        node_id: *node_id,
                        time_secs: new_t,
                    });
                }
            }
            DopeKeyRef::Morph {
                node_id,
                target,
                time_secs,
            } => {
                if let Some(w) = updated.remove_morph_weight(*node_id, target, *time_secs) {
                    morph_staged.push((*node_id, target.clone(), new_t, w));
                    next_selected.push(DopeKeyRef::Morph {
                        node_id: *node_id,
                        target: target.clone(),
                        time_secs: new_t,
                    });
                }
            }
            DopeKeyRef::Camera { time_secs } => {
                if let Some(mut removed) = updated.remove_camera_key(*time_secs) {
                    removed.time_secs = new_t;
                    cam_staged.push(removed);
                    next_selected.push(DopeKeyRef::Camera { time_secs: new_t });
                }
            }
            DopeKeyRef::Bone { .. } => {}
        }
    }

    if next_selected.is_empty() {
        return None;
    }

    for (node_id, kf) in node_staged {
        updated.upsert_node_transform_key(node_id, kf);
    }
    for (node_id, new_t, vis) in vis_staged {
        updated.upsert_visibility_key(node_id, new_t, vis);
    }
    for (node_id, target, new_t, w) in morph_staged {
        updated.upsert_morph_weight(node_id, &target, new_t, w);
    }
    for kf in cam_staged {
        updated.upsert_camera_key(kf);
    }

    Some((updated, next_selected))
}

/// Copies the keyframes referenced by `selected` from `clip` into a [`DopeClipboard`].
pub(crate) fn copy_animation_clip_keys(
    clip: &AnimationClip,
    selected: &[DopeKeyRef],
) -> DopeClipboard {
    let mut cb = DopeClipboard::default();
    let mut min_t = f32::INFINITY;
    for key in selected {
        match key {
            DopeKeyRef::Bone { bone_id, time_secs } => {
                if let Some(kf) = clip
                    .channels
                    .iter()
                    .find(|c| c.bone_id == *bone_id)
                    .and_then(|c| {
                        c.keyframes
                            .iter()
                            .find(|k| (k.time_secs - *time_secs).abs() <= 1e-3)
                    })
                {
                    min_t = min_t.min(kf.time_secs);
                    cb.bone_keys.push((*bone_id, *kf));
                }
            }
            DopeKeyRef::NodeTransform { node_id, time_secs } => {
                if let Some(kf) = clip
                    .node_transform_tracks
                    .iter()
                    .find(|t| t.node == *node_id)
                    .and_then(|t| {
                        t.keyframes
                            .iter()
                            .find(|k| (k.time_secs - *time_secs).abs() <= 1e-3)
                    })
                {
                    min_t = min_t.min(kf.time_secs);
                    cb.node_keys.push((*node_id, *kf));
                }
            }
            DopeKeyRef::Visibility { node_id, time_secs } => {
                if let Some(k) = clip
                    .visibility_tracks
                    .iter()
                    .find(|t| t.node == *node_id)
                    .and_then(|t| {
                        t.keys
                            .iter()
                            .find(|k| (k.time_secs - *time_secs).abs() <= 1e-3)
                    })
                {
                    min_t = min_t.min(k.time_secs);
                    cb.vis_keys.push((*node_id, k.time_secs, k.visible));
                }
            }
            DopeKeyRef::Morph {
                node_id,
                target,
                time_secs,
            } => {
                if let Some(k) = clip
                    .morph_tracks
                    .iter()
                    .find(|t| t.node == *node_id && t.target == *target)
                    .and_then(|t| {
                        t.keys
                            .iter()
                            .find(|k| (k.time_secs - *time_secs).abs() <= 1e-3)
                    })
                {
                    min_t = min_t.min(k.time_secs);
                    cb.morph_keys
                        .push((*node_id, target.clone(), k.time_secs, k.weight));
                }
            }
            DopeKeyRef::Camera { .. } => {}
        }
    }
    cb.anchor_time = if min_t.is_finite() { min_t } else { 0.0 };
    cb
}

/// Pastes `clipboard` into `clip` anchored at `target_time`.
pub(crate) fn paste_animation_clip_keys(
    clip: &AnimationClip,
    clipboard: &DopeClipboard,
    target_time: f32,
) -> Option<AnimationClip> {
    if clipboard.is_empty() || !target_time.is_finite() {
        return None;
    }
    let mut updated = clip.clone();
    let shift = target_time - clipboard.anchor_time;
    for (bone_id, kf) in &clipboard.bone_keys {
        let mut copy = *kf;
        copy.time_secs = (kf.time_secs + shift).clamp(0.0, 600.0);
        updated.upsert_keyframe(*bone_id, copy);
    }
    for (node_id, kf) in &clipboard.node_keys {
        let mut copy = *kf;
        copy.time_secs = (kf.time_secs + shift).clamp(0.0, 600.0);
        updated.upsert_node_transform_key(*node_id, copy);
    }
    for (node_id, t, visible) in &clipboard.vis_keys {
        updated.upsert_visibility_key(*node_id, (*t + shift).clamp(0.0, 600.0), *visible);
    }
    for (node_id, target, t, weight) in &clipboard.morph_keys {
        updated.upsert_morph_weight(*node_id, target, (*t + shift).clamp(0.0, 600.0), *weight);
    }
    Some(updated)
}

/// Deletes every keyframe referenced by `selected` from `clip`.
pub(crate) fn delete_animation_clip_keys(
    clip: &AnimationClip,
    selected: &[DopeKeyRef],
) -> Option<AnimationClip> {
    if selected.is_empty() {
        return None;
    }
    let mut updated = clip.clone();
    let mut removed_any = false;
    for key in selected {
        match key {
            DopeKeyRef::Bone { bone_id, time_secs } => {
                removed_any |= updated.remove_keyframe(*bone_id, *time_secs).is_some();
            }
            DopeKeyRef::NodeTransform { node_id, time_secs } => {
                removed_any |= updated
                    .remove_node_transform_key(*node_id, *time_secs)
                    .is_some();
            }
            DopeKeyRef::Visibility { node_id, time_secs } => {
                removed_any |= updated
                    .remove_visibility_key(*node_id, *time_secs)
                    .is_some();
            }
            DopeKeyRef::Morph {
                node_id,
                target,
                time_secs,
            } => {
                removed_any |= updated
                    .remove_morph_weight(*node_id, target, *time_secs)
                    .is_some();
            }
            DopeKeyRef::Camera { .. } => {}
        }
    }
    removed_any.then_some(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Quat, Vec3};
    use tessel_core::CameraKeyframe;

    #[test]
    fn dp05_retime_animation_clip_keys_preserves_overlapping_shifted_keys() {
        let mut clip = AnimationClip::new_empty("Walk", 4.0);
        let bone_id = BoneId(1);
        let kf_a = Keyframe {
            time_secs: 0.0,
            translation: Vec3::new(1.0, 0.0, 0.0),
            rotation: Quat::from_rotation_y(0.25),
            scale: Vec3::ONE,
            interpolation: KeyframeInterpolation::Linear,
        };
        let kf_b = Keyframe {
            time_secs: 1.0,
            translation: Vec3::new(2.0, 0.0, 0.0),
            rotation: Quat::from_rotation_y(1.25),
            scale: Vec3::ONE,
            interpolation: KeyframeInterpolation::Linear,
        };
        clip.upsert_keyframe(bone_id, kf_a);
        clip.upsert_keyframe(bone_id, kf_b);

        let selected = vec![
            DopeKeyRef::Bone {
                bone_id,
                time_secs: 0.0,
            },
            DopeKeyRef::Bone {
                bone_id,
                time_secs: 1.0,
            },
        ];

        let (retimed, next_sel) = retime_animation_clip_keys(&clip, &selected, 1.0).unwrap();
        assert_eq!(next_sel.len(), 2);
        let ch = retimed
            .channels
            .iter()
            .find(|c| c.bone_id == bone_id)
            .unwrap();
        assert_eq!(ch.keyframes.len(), 2);
        assert!((ch.keyframes[0].time_secs - 1.0).abs() <= 1e-4);
        assert_eq!(ch.keyframes[0].translation, Vec3::new(1.0, 0.0, 0.0));
        assert!((ch.keyframes[1].time_secs - 2.0).abs() <= 1e-4);
        assert_eq!(ch.keyframes[1].translation, Vec3::new(2.0, 0.0, 0.0));
    }

    #[test]
    fn dp05_retime_scene_clip_keys_preserves_overlapping_shifted_keys() {
        let mut clip = SceneClip::new_empty("Pan", 4.0);
        let node_id = NodeId(7);
        clip.upsert_node_transform_key(
            node_id,
            Keyframe {
                time_secs: 0.0,
                translation: Vec3::new(1.0, 0.0, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
                interpolation: KeyframeInterpolation::Linear,
            },
        );
        clip.upsert_node_transform_key(
            node_id,
            Keyframe {
                time_secs: 1.0,
                translation: Vec3::new(2.0, 0.0, 0.0),
                rotation: Quat::from_rotation_y(0.75),
                scale: Vec3::ONE,
                interpolation: KeyframeInterpolation::Linear,
            },
        );
        clip.upsert_camera_key(CameraKeyframe {
            time_secs: 0.0,
            target: [1.0, 0.0, 0.0],
            yaw: 0.1,
            pitch: 0.2,
            distance: 5.0,
            interpolation: KeyframeInterpolation::Linear,
        });
        clip.upsert_camera_key(CameraKeyframe {
            time_secs: 1.0,
            target: [2.0, 0.0, 0.0],
            yaw: 0.8,
            pitch: 0.3,
            distance: 8.0,
            interpolation: KeyframeInterpolation::Linear,
        });

        let selected = vec![
            DopeKeyRef::NodeTransform {
                node_id,
                time_secs: 0.0,
            },
            DopeKeyRef::NodeTransform {
                node_id,
                time_secs: 1.0,
            },
            DopeKeyRef::Camera { time_secs: 0.0 },
            DopeKeyRef::Camera { time_secs: 1.0 },
        ];

        let (retimed, next_sel) = retime_scene_clip_keys(&clip, &selected, 1.0).unwrap();
        assert_eq!(next_sel.len(), 4);
        let nch = retimed
            .node_transform_tracks
            .iter()
            .find(|c| c.node == node_id)
            .unwrap();
        assert_eq!(nch.keyframes.len(), 2);
        assert!((nch.keyframes[0].time_secs - 1.0).abs() <= 1e-4);
        assert_eq!(nch.keyframes[0].translation, Vec3::new(1.0, 0.0, 0.0));
        assert!((nch.keyframes[1].time_secs - 2.0).abs() <= 1e-4);
        assert_eq!(nch.keyframes[1].translation, Vec3::new(2.0, 0.0, 0.0));

        let cam_keys = &retimed.camera_track.as_ref().unwrap().keys;
        assert_eq!(cam_keys.len(), 2);
        assert!((cam_keys[0].time_secs - 1.0).abs() <= 1e-4);
        assert_eq!(cam_keys[0].target, [1.0, 0.0, 0.0]);
        assert!((cam_keys[1].time_secs - 2.0).abs() <= 1e-4);
        assert_eq!(cam_keys[1].target, [2.0, 0.0, 0.0]);
    }
}
