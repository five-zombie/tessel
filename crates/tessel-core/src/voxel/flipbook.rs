use serde::{Deserialize, Serialize};

use super::volume::VoxelVolume;

/// Maximum number of frames supported in a single `VoxelFlipbook`.
pub const MAX_VOXEL_FLIPBOOK_FRAMES: usize = 128;
/// Minimum allowed playback FPS for a `VoxelFlipbook`.
pub const MIN_VOXEL_FLIPBOOK_FPS: f32 = 1.0;
/// Maximum allowed playback FPS for a `VoxelFlipbook`.
pub const MAX_VOXEL_FLIPBOOK_FPS: f32 = 60.0;

fn default_flipbook_fps() -> f32 {
    8.0
}

fn default_flipbook_looping() -> bool {
    true
}

/// Sub-Unit: Single frame inside a stop-motion / frame-swap [`VoxelFlipbook`] (`RV-02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoxelFlipbookFrame {
    pub name: String,
    pub volume: VoxelVolume,
}

impl VoxelFlipbookFrame {
    pub fn new(name: impl Into<String>, volume: VoxelVolume) -> Self {
        Self {
            name: name.into(),
            volume,
        }
    }
}

/// Unit Anchor: Multi-frame Voxel Frame-Swap / Flipbook animation component (`RV-02`).
///
/// The currently active frame is mirrored onto `SceneState::voxel_volumes[node_id]` so greedy
/// meshing, BVH, collision, glTF export, and `.vox` export work transparently on the live frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoxelFlipbook {
    pub frames: Vec<VoxelFlipbookFrame>,
    #[serde(default)]
    pub active_frame: usize,
    #[serde(default = "default_flipbook_fps")]
    pub fps: f32,
    #[serde(default = "default_flipbook_looping")]
    pub looping: bool,
    /// Ephemeral UI/viewport preview playback flag (never persisted).
    #[serde(skip)]
    pub playing: bool,
    /// Ephemeral playback accumulator in seconds (never persisted).
    #[serde(skip)]
    pub playback_accum_secs: f32,
}

impl Default for VoxelFlipbook {
    fn default() -> Self {
        Self {
            frames: vec![VoxelFlipbookFrame::new("Frame 1", VoxelVolume::new())],
            active_frame: 0,
            fps: default_flipbook_fps(),
            looping: true,
            playing: false,
            playback_accum_secs: 0.0,
        }
    }
}

impl VoxelFlipbook {
    /// Creates a 1-frame flipbook seeded with the node's current [`VoxelVolume`].
    pub fn from_initial_volume(name: impl Into<String>, volume: VoxelVolume) -> Self {
        Self {
            frames: vec![VoxelFlipbookFrame::new(name, volume)],
            active_frame: 0,
            fps: default_flipbook_fps(),
            looping: true,
            playing: false,
            playback_accum_secs: 0.0,
        }
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn clamped_fps(&self) -> f32 {
        if self.fps.is_finite() {
            self.fps
                .clamp(MIN_VOXEL_FLIPBOOK_FPS, MAX_VOXEL_FLIPBOOK_FPS)
        } else {
            default_flipbook_fps()
        }
    }

    /// Deterministically samples which frame index is active at `time_secs`.
    pub fn sample_frame_index_at(&self, time_secs: f32) -> usize {
        let n = self.frames.len();
        if n <= 1 || !time_secs.is_finite() || time_secs <= 0.0 {
            return 0;
        }
        let step = (time_secs * self.clamped_fps()).floor().max(0.0) as usize;
        if self.looping {
            step % n
        } else {
            step.min(n - 1)
        }
    }

    /// Advances ephemeral playback by `dt_secs`; returns `Some(next_frame_index)` when the
    /// active frame advances.
    pub fn advance_playback(&mut self, dt_secs: f32) -> Option<usize> {
        if !self.playing || self.frames.len() <= 1 || !dt_secs.is_finite() || dt_secs <= 0.0 {
            return None;
        }
        let frame_dt = 1.0 / self.clamped_fps();
        self.playback_accum_secs += dt_secs.min(0.25);
        if self.playback_accum_secs < frame_dt {
            return None;
        }
        let steps = (self.playback_accum_secs / frame_dt).floor() as usize;
        self.playback_accum_secs -= (steps as f32) * frame_dt;
        let n = self.frames.len();
        let next = if self.looping {
            (self.active_frame + steps) % n
        } else {
            let clamped = self.active_frame.saturating_add(steps).min(n - 1);
            if clamped == n - 1 {
                self.playing = false;
                self.playback_accum_secs = 0.0;
            }
            clamped
        };
        if next != self.active_frame {
            Some(next)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::PaletteIndex;
    use crate::voxel::VoxelCoord;

    #[test]
    fn flipbook_samples_and_advances_frames_deterministically() {
        let mut v0 = VoxelVolume::new();
        v0.set(VoxelCoord::new(0, 0, 0), PaletteIndex::new(1).ok());
        let mut v1 = VoxelVolume::new();
        v1.set(VoxelCoord::new(1, 0, 0), PaletteIndex::new(2).ok());
        let mut v2 = VoxelVolume::new();
        v2.set(VoxelCoord::new(2, 0, 0), PaletteIndex::new(3).ok());

        let mut fb = VoxelFlipbook::from_initial_volume("Frame 1", v0);
        fb.frames.push(VoxelFlipbookFrame::new("Frame 2", v1));
        fb.frames.push(VoxelFlipbookFrame::new("Frame 3", v2));
        fb.fps = 10.0;
        fb.looping = true;

        assert_eq!(fb.sample_frame_index_at(0.0), 0);
        assert_eq!(fb.sample_frame_index_at(0.11), 1);
        assert_eq!(fb.sample_frame_index_at(0.21), 2);
        assert_eq!(fb.sample_frame_index_at(0.31), 0);

        fb.playing = true;
        assert_eq!(fb.advance_playback(0.05), None);
        assert_eq!(fb.advance_playback(0.06), Some(1));
        fb.active_frame = 1;
        assert_eq!(fb.advance_playback(0.10), Some(2));
        fb.active_frame = 2;
        assert_eq!(fb.advance_playback(0.10), Some(0));

        // Non-looping stops cleanly at the last frame
        fb.looping = false;
        fb.active_frame = 1;
        fb.playback_accum_secs = 0.0;
        assert_eq!(fb.advance_playback(0.20), Some(2));
        assert!(!fb.playing);
    }
}
