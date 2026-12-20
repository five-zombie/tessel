//! Standalone Scene-Level Animation (`CH-01`):
//! Decouples non-rig scene animations (`NodeTransformTrack`, `VisibilityTrack`, `MorphWeightTrack`,
//! `CameraTrack`, and `AnimationEventKey`) from [`crate::character::CharacterRig`] so any 3D scene
//! (Voxel, Low-Poly, Studio) can animate objects, visibility, morphs, cameras, and events without
//! instantiating a skeleton.

use std::collections::BTreeMap;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::character::{
    safe_quat_normalize, AnimationClip, AnimationEventKey, Keyframe, KeyframeInterpolation,
    MorphWeightKey, MorphWeightTrack, NodeTransformTrack, VisibilityKey, VisibilityTrack,
};
use crate::error::CoreError;

use super::nano::NodeId;

/// Single camera pose keyframe on a [`CameraTrack`] (`CH-01`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CameraKeyframe {
    pub time_secs: f32,
    pub target: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    #[serde(default)]
    pub interpolation: KeyframeInterpolation,
}

impl CameraKeyframe {
    /// Validates all numeric fields are finite and within safe bounds.
    pub fn validated(self) -> Result<Self, CoreError> {
        if !self.time_secs.is_finite()
            || !(0.0..=600.0).contains(&self.time_secs)
            || self.target.iter().any(|v| !v.is_finite())
            || !self.yaw.is_finite()
            || !self.pitch.is_finite()
            || !self.distance.is_finite()
            || self.distance < 0.05
        {
            return Err(CoreError::OutOfBounds);
        }
        if let KeyframeInterpolation::CubicBezier { p1x, p1y, p2x, p2y } = self.interpolation {
            if !p1x.is_finite()
                || !p1y.is_finite()
                || !p2x.is_finite()
                || !p2y.is_finite()
                || !(0.0..=1.0).contains(&p1x)
                || !(0.0..=1.0).contains(&p2x)
                || !(-1.0..=2.0).contains(&p1y)
                || !(-1.0..=2.0).contains(&p2y)
            {
                return Err(CoreError::OutOfBounds);
            }
        }
        Ok(Self {
            time_secs: self.time_secs.clamp(0.0, 600.0),
            target: self.target,
            yaw: self.yaw,
            pitch: self.pitch.clamp(-1.52, 1.52),
            distance: self.distance.clamp(0.05, 2000.0),
            interpolation: self.interpolation,
        })
    }
}

/// Shortest signed angular delta from `a` to `b` in radians `[-PI, PI]`.
fn shortest_angle_delta(a: f32, b: f32) -> f32 {
    let mut diff = (b - a).rem_euclid(std::f32::consts::TAU);
    if diff > std::f32::consts::PI {
        diff -= std::f32::consts::TAU;
    }
    diff
}

/// Camera pose animation track stored inside a [`SceneClip`] (`CH-01`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CameraTrack {
    #[serde(default)]
    pub keys: Vec<CameraKeyframe>,
}

impl CameraTrack {
    /// Inserts or replaces a camera keyframe within 1ms tolerance, keeping timestamps sorted.
    pub fn upsert_key(&mut self, key: CameraKeyframe) {
        let time = if key.time_secs.is_finite() {
            key.time_secs.clamp(0.0, 600.0)
        } else {
            0.0
        };
        let normalized = CameraKeyframe {
            time_secs: time,
            ..key
        };
        if let Some((idx, _)) = self
            .keys
            .iter()
            .enumerate()
            .filter(|(_, k)| (k.time_secs - time).abs() <= 1e-3)
            .min_by(|(_, a), (_, b)| {
                (a.time_secs - time)
                    .abs()
                    .total_cmp(&(b.time_secs - time).abs())
            })
        {
            self.keys[idx] = normalized;
        } else {
            self.keys.push(normalized);
        }
        self.keys
            .sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
    }

    /// Removes the camera keyframe matching `time_secs` (within 1ms tolerance).
    pub fn remove_key(&mut self, time_secs: f32) -> Option<CameraKeyframe> {
        let idx = self
            .keys
            .iter()
            .position(|k| (k.time_secs - time_secs).abs() <= 1e-3)?;
        Some(self.keys.remove(idx))
    }

    /// Samples the camera track at `time_secs` with easing and shortest-arc yaw interpolation.
    pub fn sample(&self, time_secs: f32) -> Option<CameraKeyframe> {
        let first = *self.keys.first()?;
        if self.keys.len() == 1 || time_secs <= first.time_secs {
            return Some(first);
        }
        let last = self.keys.last().copied().unwrap_or(first);
        if time_secs >= last.time_secs {
            return Some(last);
        }
        for pair in self.keys.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if time_secs >= a.time_secs && time_secs < b.time_secs {
                let span = (b.time_secs - a.time_secs).max(1e-5);
                let alpha = ((time_secs - a.time_secs) / span).clamp(0.0, 1.0);
                let eased = a.interpolation.apply(alpha);
                let ta = Vec3::from_array(a.target);
                let tb = Vec3::from_array(b.target);
                let target = ta.lerp(tb, eased).to_array();
                let yaw = a.yaw + shortest_angle_delta(a.yaw, b.yaw) * eased;
                let pitch = (a.pitch + (b.pitch - a.pitch) * eased).clamp(-1.52, 1.52);
                let distance = (a.distance + (b.distance - a.distance) * eased).max(0.05);
                return Some(CameraKeyframe {
                    time_secs,
                    target,
                    yaw,
                    pitch,
                    distance,
                    interpolation: a.interpolation,
                });
            }
        }
        Some(last)
    }
}

fn default_looping_true() -> bool {
    true
}

/// Standalone scene-level animation clip (`CH-01`) independent of [`crate::character::CharacterRig`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneClip {
    pub name: String,
    pub duration_secs: f32,
    #[serde(default)]
    pub node_transform_tracks: Vec<NodeTransformTrack>,
    #[serde(default)]
    pub visibility_tracks: Vec<VisibilityTrack>,
    #[serde(default)]
    pub morph_tracks: Vec<MorphWeightTrack>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_track: Option<CameraTrack>,
    #[serde(default)]
    pub events: Vec<AnimationEventKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stepped_fps: Option<f32>,
    #[serde(default = "default_looping_true")]
    pub looping: bool,
}

impl SceneClip {
    pub fn new_empty(name: impl Into<String>, duration_secs: f32) -> Self {
        Self {
            name: name.into(),
            duration_secs: if duration_secs.is_finite() {
                duration_secs.clamp(0.05, 600.0)
            } else {
                2.0
            },
            node_transform_tracks: Vec::new(),
            visibility_tracks: Vec::new(),
            morph_tracks: Vec::new(),
            camera_track: None,
            events: Vec::new(),
            stepped_fps: None,
            looping: true,
        }
    }

    pub fn effective_time(&self, time_secs: f32) -> f32 {
        let t = if time_secs.is_finite() {
            time_secs.max(0.0)
        } else {
            0.0
        };
        match self.stepped_fps {
            Some(fps) if fps.is_finite() && fps > 0.0 => (t * fps).floor() / fps,
            _ => t,
        }
    }

    pub fn upsert_node_transform_key(&mut self, node: NodeId, keyframe: Keyframe) {
        let time = if keyframe.time_secs.is_finite() {
            keyframe.time_secs.clamp(0.0, 600.0)
        } else {
            0.0
        };
        if time > self.duration_secs {
            self.duration_secs = time;
        }
        let kf = Keyframe {
            time_secs: time,
            ..keyframe
        };
        if let Some(track) = self
            .node_transform_tracks
            .iter_mut()
            .find(|t| t.node == node)
        {
            if let Some((idx, _)) = track
                .keyframes
                .iter()
                .enumerate()
                .filter(|(_, k)| (k.time_secs - time).abs() <= 1e-3)
                .min_by(|(_, a), (_, b)| {
                    (a.time_secs - time)
                        .abs()
                        .total_cmp(&(b.time_secs - time).abs())
                })
            {
                track.keyframes[idx] = kf;
            } else {
                track.keyframes.push(kf);
            }
            track
                .keyframes
                .sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
        } else {
            self.node_transform_tracks.push(NodeTransformTrack {
                node,
                keyframes: vec![kf],
            });
        }
    }

    pub fn remove_node_transform_key(&mut self, node: NodeId, time_secs: f32) -> Option<Keyframe> {
        let t_idx = self
            .node_transform_tracks
            .iter()
            .position(|t| t.node == node)?;
        let k_idx = self.node_transform_tracks[t_idx]
            .keyframes
            .iter()
            .position(|k| (k.time_secs - time_secs).abs() <= 1e-3)?;
        let removed = self.node_transform_tracks[t_idx].keyframes.remove(k_idx);
        if self.node_transform_tracks[t_idx].keyframes.is_empty() {
            self.node_transform_tracks.remove(t_idx);
        }
        Some(removed)
    }

    pub fn sample_node_transforms(&self, time_secs: f32) -> Vec<(NodeId, Keyframe)> {
        let time_secs = self.effective_time(time_secs);
        let mut out = Vec::with_capacity(self.node_transform_tracks.len());
        for track in &self.node_transform_tracks {
            let Some(&first) = track.keyframes.first() else {
                continue;
            };
            if track.keyframes.len() == 1 || time_secs <= first.time_secs {
                out.push((track.node, first));
                continue;
            }
            let last = track.keyframes.last().copied().unwrap_or(first);
            if time_secs >= last.time_secs {
                out.push((track.node, last));
                continue;
            }
            let mut sampled = last;
            for pair in track.keyframes.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if time_secs >= a.time_secs && time_secs < b.time_secs {
                    let span = (b.time_secs - a.time_secs).max(1e-5);
                    let alpha = ((time_secs - a.time_secs) / span).clamp(0.0, 1.0);
                    let eased = a.interpolation.apply(alpha);
                    sampled = Keyframe {
                        time_secs,
                        translation: a.translation.lerp(b.translation, eased),
                        rotation: safe_quat_normalize(a.rotation.slerp(b.rotation, eased)),
                        scale: a.scale.lerp(b.scale, eased).max(Vec3::splat(1e-5)),
                        interpolation: a.interpolation,
                    };
                    break;
                }
            }
            out.push((track.node, sampled));
        }
        out
    }

    pub fn upsert_visibility_key(&mut self, node: NodeId, time_secs: f32, visible: bool) {
        let time = if time_secs.is_finite() {
            time_secs.clamp(0.0, 600.0)
        } else {
            0.0
        };
        if time > self.duration_secs {
            self.duration_secs = time;
        }
        if let Some(track) = self.visibility_tracks.iter_mut().find(|t| t.node == node) {
            if let Some((idx, _)) = track
                .keys
                .iter()
                .enumerate()
                .filter(|(_, k)| (k.time_secs - time).abs() <= 1e-3)
                .min_by(|(_, a), (_, b)| {
                    (a.time_secs - time)
                        .abs()
                        .total_cmp(&(b.time_secs - time).abs())
                })
            {
                track.keys[idx] = VisibilityKey {
                    time_secs: time,
                    visible,
                };
            } else {
                track.keys.push(VisibilityKey {
                    time_secs: time,
                    visible,
                });
            }
            track
                .keys
                .sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
        } else {
            self.visibility_tracks.push(VisibilityTrack {
                node,
                keys: vec![VisibilityKey {
                    time_secs: time,
                    visible,
                }],
            });
        }
    }

    pub fn remove_visibility_key(&mut self, node: NodeId, time_secs: f32) -> Option<bool> {
        let t_idx = self.visibility_tracks.iter().position(|t| t.node == node)?;
        let k_idx = self.visibility_tracks[t_idx]
            .keys
            .iter()
            .position(|k| (k.time_secs - time_secs).abs() <= 1e-3)?;
        let removed = self.visibility_tracks[t_idx].keys.remove(k_idx);
        if self.visibility_tracks[t_idx].keys.is_empty() {
            self.visibility_tracks.remove(t_idx);
        }
        Some(removed.visible)
    }

    pub fn sample_node_visibility(&self, time_secs: f32) -> Vec<(NodeId, bool)> {
        let time_secs = self.effective_time(time_secs);
        let mut out = Vec::with_capacity(self.visibility_tracks.len());
        for track in &self.visibility_tracks {
            let Some(first) = track.keys.first() else {
                continue;
            };
            let mut val = first.visible;
            for k in &track.keys {
                if k.time_secs <= time_secs + 1e-4 {
                    val = k.visible;
                } else {
                    break;
                }
            }
            out.push((track.node, val));
        }
        out
    }

    pub fn upsert_morph_weight(&mut self, node: NodeId, target: &str, time_secs: f32, weight: f32) {
        let time = if time_secs.is_finite() {
            time_secs.clamp(0.0, 600.0)
        } else {
            0.0
        };
        if time > self.duration_secs {
            self.duration_secs = time;
        }
        let clamped_w = if weight.is_finite() {
            weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if let Some(track) = self
            .morph_tracks
            .iter_mut()
            .find(|t| t.node == node && t.target == target)
        {
            if let Some((idx, _)) = track
                .keys
                .iter()
                .enumerate()
                .filter(|(_, k)| (k.time_secs - time).abs() <= 1e-3)
                .min_by(|(_, a), (_, b)| {
                    (a.time_secs - time)
                        .abs()
                        .total_cmp(&(b.time_secs - time).abs())
                })
            {
                track.keys[idx] = MorphWeightKey {
                    time_secs: time,
                    weight: clamped_w,
                };
            } else {
                track.keys.push(MorphWeightKey {
                    time_secs: time,
                    weight: clamped_w,
                });
            }
            track
                .keys
                .sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
        } else {
            self.morph_tracks.push(MorphWeightTrack {
                node,
                target: target.to_string(),
                keys: vec![MorphWeightKey {
                    time_secs: time,
                    weight: clamped_w,
                }],
            });
        }
    }

    pub fn remove_morph_weight(
        &mut self,
        node: NodeId,
        target: &str,
        time_secs: f32,
    ) -> Option<f32> {
        let t_idx = self
            .morph_tracks
            .iter()
            .position(|t| t.node == node && t.target == target)?;
        let k_idx = self.morph_tracks[t_idx]
            .keys
            .iter()
            .position(|k| (k.time_secs - time_secs).abs() <= 1e-3)?;
        let removed = self.morph_tracks[t_idx].keys.remove(k_idx);
        if self.morph_tracks[t_idx].keys.is_empty() {
            self.morph_tracks.remove(t_idx);
        }
        Some(removed.weight)
    }

    pub fn sample_morph_weights(&self, time_secs: f32) -> Vec<(NodeId, String, f32)> {
        let time_secs = self.effective_time(time_secs);
        let mut out = Vec::with_capacity(self.morph_tracks.len());
        for track in &self.morph_tracks {
            if track.keys.is_empty() {
                continue;
            }
            let w = if track.keys.len() == 1 || time_secs <= track.keys[0].time_secs {
                track.keys[0].weight
            } else if time_secs >= track.keys.last().map(|k| k.time_secs).unwrap_or(0.0) {
                track.keys.last().map(|k| k.weight).unwrap_or(0.0)
            } else {
                let mut w = track.keys.last().map(|k| k.weight).unwrap_or(0.0);
                for pair in track.keys.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    if time_secs >= a.time_secs && time_secs < b.time_secs {
                        let span = (b.time_secs - a.time_secs).max(1e-5);
                        let alpha = ((time_secs - a.time_secs) / span).clamp(0.0, 1.0);
                        w = a.weight + (b.weight - a.weight) * alpha;
                        break;
                    }
                }
                w
            };
            out.push((track.node, track.target.clone(), w));
        }
        out
    }

    pub fn upsert_camera_key(&mut self, key: CameraKeyframe) {
        let time = if key.time_secs.is_finite() {
            key.time_secs.clamp(0.0, 600.0)
        } else {
            0.0
        };
        if time > self.duration_secs {
            self.duration_secs = time;
        }
        self.camera_track
            .get_or_insert_with(CameraTrack::default)
            .upsert_key(CameraKeyframe {
                time_secs: time,
                ..key
            });
    }

    pub fn remove_camera_key(&mut self, time_secs: f32) -> Option<CameraKeyframe> {
        let track = self.camera_track.as_mut()?;
        let removed = track.remove_key(time_secs)?;
        if track.keys.is_empty() {
            self.camera_track = None;
        }
        Some(removed)
    }

    pub fn sample_camera(&self, time_secs: f32) -> Option<CameraKeyframe> {
        let t = self.effective_time(time_secs);
        self.camera_track.as_ref()?.sample(t)
    }

    pub fn add_event(&mut self, event: AnimationEventKey) {
        let time = if event.time_secs.is_finite() {
            event.time_secs.clamp(0.0, 600.0)
        } else {
            0.0
        };
        if time > self.duration_secs {
            self.duration_secs = time;
        }
        self.events.push(AnimationEventKey {
            time_secs: time,
            ..event
        });
        self.events
            .sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
    }

    pub fn remove_event(&mut self, index: usize) -> Option<AnimationEventKey> {
        if index < self.events.len() {
            Some(self.events.remove(index))
        } else {
            None
        }
    }

    /// Converts this standalone [`SceneClip`] into an [`AnimationClip`] view (0 bone channels)
    /// for unified glTF 2.0 animation export without duplicating exporter paths.
    pub fn to_animation_clip(&self) -> AnimationClip {
        AnimationClip {
            name: self.name.clone(),
            duration_secs: self.duration_secs,
            channels: Vec::new(),
            morph_tracks: self.morph_tracks.clone(),
            visibility_tracks: self.visibility_tracks.clone(),
            parent_switch_tracks: Vec::new(),
            node_transform_tracks: self.node_transform_tracks.clone(),
            stepped_fps: self.stepped_fps,
            events: self.events.clone(),
        }
    }
}

/// Root container for standalone non-rig scene animations stored directly on [`super::SceneState`] (`CH-01`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SceneAnimationState {
    #[serde(default)]
    pub clips: Vec<SceneClip>,
    #[serde(default)]
    pub active_clip: usize,
    #[serde(default)]
    pub playback_time: f32,
    #[serde(default)]
    pub playing: bool,
    /// Live evaluated node transform delta overrides for the active [`SceneClip`].
    #[serde(default)]
    pub node_transform_overrides: BTreeMap<NodeId, Keyframe>,
    /// Live evaluated node visibility overrides for the active [`SceneClip`].
    #[serde(default)]
    pub node_visibility: BTreeMap<NodeId, bool>,
    /// Live evaluated morph weight overrides for the active [`SceneClip`].
    #[serde(default)]
    pub morph_weights: BTreeMap<(NodeId, String), f32>,
    /// Live evaluated camera pose from the active [`SceneClip`]'s `CameraTrack`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_camera_pose: Option<CameraKeyframe>,
}

impl SceneAnimationState {
    pub fn is_empty(&self) -> bool {
        self.clips.is_empty()
            && self.node_transform_overrides.is_empty()
            && self.node_visibility.is_empty()
            && self.morph_weights.is_empty()
            && self.active_camera_pose.is_none()
    }

    pub fn has_clips(&self) -> bool {
        !self.clips.is_empty()
    }

    pub fn active_clip(&self) -> Option<&SceneClip> {
        self.clips.get(self.active_clip)
    }

    pub fn active_clip_time(&self) -> f32 {
        let Some(clip) = self.active_clip() else {
            return 0.0;
        };
        let dur = if clip.duration_secs.is_finite() {
            clip.duration_secs.max(0.05)
        } else {
            1.0
        };
        if !self.playback_time.is_finite() || self.playback_time < 0.0 {
            0.0
        } else if clip.looping {
            crate::character::CharacterRig::normalized_playback_time(self.playback_time, dur)
        } else {
            self.playback_time.min(dur)
        }
    }

    /// Evaluates the active [`SceneClip`] at `playback_time` into live override caches.
    pub fn apply_active_clip(&mut self) {
        self.node_transform_overrides.clear();
        self.node_visibility.clear();
        self.morph_weights.clear();
        self.active_camera_pose = None;

        let Some(clip) = self.clips.get(self.active_clip).cloned() else {
            return;
        };
        let t = self.active_clip_time();
        for (node, kf) in clip.sample_node_transforms(t) {
            self.node_transform_overrides.insert(node, kf);
        }
        for (node, visible) in clip.sample_node_visibility(t) {
            self.node_visibility.insert(node, visible);
        }
        for (node, target, weight) in clip.sample_morph_weights(t) {
            if weight.is_finite() {
                self.morph_weights
                    .insert((node, target), weight.clamp(0.0, 1.0));
            }
        }
        self.active_camera_pose = clip.sample_camera(t);
    }

    /// Clears all live evaluated overrides without removing authored clips.
    pub fn reset_overrides(&mut self) {
        self.node_transform_overrides.clear();
        self.node_visibility.clear();
        self.morph_weights.clear();
        self.active_camera_pose = None;
    }

    /// Advances playback by `dt_secs` when `playing` is true; returns `true` when updated.
    pub fn advance_playback(&mut self, dt_secs: f32) -> bool {
        if self.clips.is_empty() {
            self.playing = false;
            return false;
        }
        if !self.playing || !dt_secs.is_finite() || dt_secs < 0.0 {
            return false;
        }
        let (dur, looping) = self
            .clips
            .get(self.active_clip)
            .map_or((1.0, true), |c| (c.duration_secs.max(0.05), c.looping));
        if looping {
            self.playback_time = (self.playback_time + dt_secs).rem_euclid(dur);
        } else {
            self.playback_time = (self.playback_time + dt_secs).min(dur);
            if self.playback_time >= dur - 1e-5 {
                self.playing = false;
            }
        }
        self.apply_active_clip();
        true
    }

    /// Returns `true` if any clip track or live override references `node_id`.
    pub fn references_node(&self, node_id: NodeId) -> bool {
        self.node_transform_overrides.contains_key(&node_id)
            || self.node_visibility.contains_key(&node_id)
            || self.morph_weights.keys().any(|(nid, _)| *nid == node_id)
            || self.clips.iter().any(|c| {
                c.node_transform_tracks.iter().any(|t| t.node == node_id)
                    || c.visibility_tracks.iter().any(|t| t.node == node_id)
                    || c.morph_tracks.iter().any(|t| t.node == node_id)
            })
    }

    /// Purges all track and live override references to a deleted `node_id`.
    pub fn purge_node(&mut self, node_id: NodeId) {
        self.node_transform_overrides.remove(&node_id);
        self.node_visibility.remove(&node_id);
        self.morph_weights.retain(|(nid, _), _| *nid != node_id);
        for clip in &mut self.clips {
            clip.node_transform_tracks.retain(|t| t.node != node_id);
            clip.visibility_tracks.retain(|t| t.node != node_id);
            clip.morph_tracks.retain(|t| t.node != node_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_clip_samples_node_visibility_morph_and_camera_without_rig() {
        let mut anim = SceneAnimationState::default();
        let mut clip = SceneClip::new_empty("IntroShot", 2.0);
        let n1 = NodeId(1);
        clip.upsert_node_transform_key(
            n1,
            Keyframe {
                time_secs: 0.0,
                translation: Vec3::ZERO,
                rotation: glam::Quat::IDENTITY,
                scale: Vec3::ONE,
                interpolation: KeyframeInterpolation::Linear,
            },
        );
        clip.upsert_node_transform_key(
            n1,
            Keyframe {
                time_secs: 2.0,
                translation: Vec3::new(0.0, 4.0, 0.0),
                rotation: glam::Quat::IDENTITY,
                scale: Vec3::ONE,
                interpolation: KeyframeInterpolation::Linear,
            },
        );
        clip.upsert_visibility_key(n1, 0.0, true);
        clip.upsert_visibility_key(n1, 1.0, false);
        clip.upsert_morph_weight(n1, "Blink", 0.0, 0.0);
        clip.upsert_morph_weight(n1, "Blink", 2.0, 1.0);
        clip.upsert_camera_key(CameraKeyframe {
            time_secs: 0.0,
            target: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.2,
            distance: 5.0,
            interpolation: KeyframeInterpolation::Linear,
        });
        clip.upsert_camera_key(CameraKeyframe {
            time_secs: 2.0,
            target: [2.0, 1.0, 0.0],
            yaw: 1.0,
            pitch: 0.4,
            distance: 3.0,
            interpolation: KeyframeInterpolation::Linear,
        });

        anim.clips.push(clip);
        anim.playback_time = 1.0;
        anim.apply_active_clip();

        assert!((anim.node_transform_overrides[&n1].translation.y - 2.0).abs() < 1e-4);
        assert!(!anim.node_visibility[&n1]);
        assert!((anim.morph_weights[&(n1, "Blink".to_string())] - 0.5).abs() < 1e-4);
        let cam = anim.active_camera_pose.expect("camera keyframe sampled");
        assert!((cam.target[0] - 1.0).abs() < 1e-4);
        assert!((cam.distance - 4.0).abs() < 1e-4);
    }
}
