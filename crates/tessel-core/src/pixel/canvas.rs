use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::palette::{Palette, PaletteIndex};

use super::layer::PixelLayer;
use super::nano::{FrameIndex, LayerId, PixelCoord, PixelRect};

/// Result of querying what changed on a `PixelCanvas` since a renderer's last upload (`A2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelDirtyQuery {
    /// Canvas pixels have not changed since `last_seq`.
    Clean,
    /// Only pixels within this clamped sub-rectangle changed since `last_seq`.
    Rect(PixelRect),
    /// Canvas requires a full re-composite & upload (resize, layer/frame/onion change, or log overflow).
    Full,
}

const MAX_DIRTY_LOG_ENTRIES: usize = 64;
static NEXT_PIXEL_TRACKER_UID: AtomicU64 = AtomicU64::new(1);

fn next_pixel_tracker_uid() -> u64 {
    NEXT_PIXEL_TRACKER_UID.fetch_add(1, Ordering::Relaxed)
}

/// Transparent dirty-rect log excluded from serialization and logical equality (`PartialEq`),
/// allowing independent renderers (GUI + offscreen) to query incremental pixel edits via `&PixelCanvas`.
/// Carries a process-unique `tracker_uid` so cloned, deserialized, or checkpoint-restored canvases
/// never collide with a previous canvas instance's sequence number (`A2`).
#[derive(Debug)]
struct PixelDirtyTracker {
    tracker_uid: u64,
    seq: u64,
    oldest_seq: u64,
    log: Vec<(u64, Option<PixelRect>)>,
}

impl Default for PixelDirtyTracker {
    fn default() -> Self {
        Self {
            tracker_uid: next_pixel_tracker_uid(),
            seq: 1,
            oldest_seq: 1,
            log: Vec::new(),
        }
    }
}

impl Clone for PixelDirtyTracker {
    fn clone(&self) -> Self {
        // Cloned canvases get a fresh tracker_uid so renderers always perform a clean full upload.
        Self::default()
    }
}

impl PartialEq for PixelDirtyTracker {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl PixelDirtyTracker {
    fn record_rect(&mut self, rect: PixelRect) {
        if rect.is_empty() {
            return;
        }
        self.seq = self.seq.saturating_add(1);
        if self.log.len() >= MAX_DIRTY_LOG_ENTRIES {
            let remove_count = self.log.len() - MAX_DIRTY_LOG_ENTRIES + 1;
            self.log.drain(0..remove_count);
            self.oldest_seq = self
                .log
                .first()
                .map(|(s, _)| s.saturating_sub(1))
                .unwrap_or(self.seq);
        }
        self.log.push((self.seq, Some(rect)));
    }

    fn record_full(&mut self) {
        self.seq = self.seq.saturating_add(1);
        self.oldest_seq = self.seq;
        self.log.clear();
    }

    fn query_since(&self, last_seq: u64, width: u32, height: u32) -> PixelDirtyQuery {
        if last_seq == self.seq {
            return PixelDirtyQuery::Clean;
        }
        if last_seq < self.oldest_seq || last_seq > self.seq {
            return PixelDirtyQuery::Full;
        }
        let mut combined: Option<PixelRect> = None;
        for &(entry_seq, entry_rect) in &self.log {
            if entry_seq <= last_seq {
                continue;
            }
            let Some(rect) = entry_rect else {
                return PixelDirtyQuery::Full;
            };
            combined = Some(match combined {
                Some(acc) => acc.union(rect),
                None => rect,
            });
        }
        match combined.and_then(|r| r.clamp_to(width, height)) {
            Some(clamped) => PixelDirtyQuery::Rect(clamped),
            None => PixelDirtyQuery::Clean,
        }
    }
}

/// Sub-Unit: One animation frame containing ordered pixel layers (bottom to top).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PixelFrame {
    pub layers: Vec<PixelLayer>,
    pub active_layer: usize,
}

impl PixelFrame {
    pub fn new(first_layer_id: LayerId, width: u32, height: u32) -> Self {
        Self {
            layers: vec![PixelLayer::new(first_layer_id, "Layer 1", width, height)],
            active_layer: 0,
        }
    }

    pub fn layer(&self, id: LayerId) -> Option<&PixelLayer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_mut(&mut self, id: LayerId) -> Option<&mut PixelLayer> {
        self.layers.iter_mut().find(|l| l.id == id)
    }

    pub fn active_layer_id(&self) -> Option<LayerId> {
        self.layers.get(self.active_layer).map(|l| l.id)
    }
}

/// Maximum supported width or height (in pixels) for a `PixelCanvas` (4K).
pub const MAX_PIXEL_CANVAS_DIM: u32 = 4096;

fn default_onion_prev_color() -> [u8; 3] {
    [90, 150, 255]
}
fn default_onion_next_color() -> [u8; 3] {
    [90, 220, 130]
}
fn default_onion_opacity() -> f32 {
    0.35
}
fn default_onion_prev_frames() -> u8 {
    1
}

/// Customizable onion-skinning appearance & frame range for 2D pixel animation (`S4`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OnionSkinSettings {
    #[serde(default = "default_onion_prev_color")]
    pub prev_color: [u8; 3],
    #[serde(default = "default_onion_next_color")]
    pub next_color: [u8; 3],
    #[serde(default = "default_onion_opacity")]
    pub opacity: f32,
    #[serde(default = "default_onion_prev_frames")]
    pub prev_frames: u8,
    #[serde(default)]
    pub next_frames: u8,
}

impl Default for OnionSkinSettings {
    fn default() -> Self {
        Self {
            prev_color: default_onion_prev_color(),
            next_color: default_onion_next_color(),
            opacity: default_onion_opacity(),
            prev_frames: default_onion_prev_frames(),
            next_frames: 0,
        }
    }
}

impl OnionSkinSettings {
    /// Validates finite values and clamps opacity & frame range to safe bounds.
    pub fn validated(self) -> Result<Self, CoreError> {
        if !self.opacity.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            prev_color: self.prev_color,
            next_color: self.next_color,
            opacity: self.opacity.clamp(0.05, 0.95),
            prev_frames: self.prev_frames.min(4),
            next_frames: self.next_frames.min(4),
        })
    }
}

/// Unit Anchor: 2D sprite & texture canvas with layers and frame-by-frame animation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PixelCanvas {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<PixelFrame>,
    pub active_frame: usize,
    pub onion_skin: bool,
    #[serde(default)]
    pub onion_skin_settings: OnionSkinSettings,
    pub fps: u16,
    next_layer_id: u32,
    #[serde(skip, default)]
    dirty: PixelDirtyTracker,
}

impl PixelCanvas {
    pub fn new(width: u32, height: u32) -> Result<Self, CoreError> {
        if width == 0
            || height == 0
            || width > MAX_PIXEL_CANVAS_DIM
            || height > MAX_PIXEL_CANVAS_DIM
        {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            width,
            height,
            frames: vec![PixelFrame::new(LayerId(1), width, height)],
            active_frame: 0,
            onion_skin: false,
            onion_skin_settings: OnionSkinSettings::default(),
            fps: 8,
            next_layer_id: 2,
            dirty: PixelDirtyTracker::default(),
        })
    }

    /// Returns the process-unique dirty tracker identity for this canvas instance (`A2`).
    pub const fn dirty_tracker_uid(&self) -> u64 {
        self.dirty.tracker_uid
    }

    /// Returns the monotonic dirty sequence number incremented on every pixel/layer mutation (`A2`).
    pub const fn dirty_seq(&self) -> u64 {
        self.dirty.seq
    }

    /// Records a localized dirty rectangle for incremental 256×256 tile GPU upload (`A2`).
    pub fn mark_dirty_rect(&mut self, rect: PixelRect) {
        if let Some(clamped) = rect.clamp_to(self.width, self.height) {
            self.dirty.record_rect(clamped);
        }
    }

    /// Marks the entire canvas dirty (layer/frame/opacity/onion-skin/resize changes) (`A2`).
    pub fn mark_full_dirty(&mut self) {
        self.dirty.record_full();
    }

    /// Queries the dirty region accumulated strictly after `last_seq` (`A2`).
    pub fn dirty_since(&self, last_seq: u64) -> PixelDirtyQuery {
        self.dirty.query_since(last_seq, self.width, self.height)
    }

    /// Resizes all frames and layers to `(width, height)`, preserving overlapping top-left pixels.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), CoreError> {
        if width == 0
            || height == 0
            || width > MAX_PIXEL_CANVAS_DIM
            || height > MAX_PIXEL_CANVAS_DIM
        {
            return Err(CoreError::OutOfBounds);
        }
        if self.width == width && self.height == height {
            return Ok(());
        }
        for frame in &mut self.frames {
            for layer in &mut frame.layers {
                layer.resize(width, height);
            }
        }
        self.width = width;
        self.height = height;
        self.mark_full_dirty();
        Ok(())
    }

    pub fn allocate_layer_id(&mut self) -> LayerId {
        let id = LayerId(self.next_layer_id);
        self.next_layer_id = self.next_layer_id.saturating_add(1);
        id
    }

    /// Rewinds `next_layer_id` when undoing the most recently allocated layer so Redo reproduces the exact ID.
    pub fn rollback_layer_id(&mut self, id: LayerId) {
        if self.next_layer_id == id.0.saturating_add(1) {
            self.next_layer_id = id.0;
        }
    }

    pub fn current_frame(&self) -> Option<&PixelFrame> {
        self.frames.get(self.active_frame)
    }

    pub fn current_frame_mut(&mut self) -> Option<&mut PixelFrame> {
        self.frames.get_mut(self.active_frame)
    }

    pub fn frame(&self, index: FrameIndex) -> Option<&PixelFrame> {
        self.frames.get(index.0)
    }

    pub fn frame_mut(&mut self, index: FrameIndex) -> Option<&mut PixelFrame> {
        self.frames.get_mut(index.0)
    }

    /// Samples the topmost visible non-empty pixel at `coord` in the active frame.
    pub fn sample_active_pixel(&self, coord: PixelCoord) -> Option<PaletteIndex> {
        let frame = self.current_frame()?;
        for layer in frame.layers.iter().rev() {
            if !layer.visible {
                continue;
            }
            if let Some(idx) = layer.get(coord) {
                return Some(idx);
            }
        }
        None
    }

    /// Composites all visible layers of `frame_idx` into `out` (`width * height * 4` RGBA8 bytes),
    /// reusing existing buffer capacity to avoid repeated multi-megabyte allocations on 4K canvases.
    pub fn composite_frame_rgba_into(
        &self,
        frame_idx: usize,
        palette: &Palette,
        out: &mut Vec<u8>,
    ) {
        const MAX_COMPOSITE_DIM: usize = MAX_PIXEL_CANVAS_DIM as usize;
        let w = (self.width as usize).min(MAX_COMPOSITE_DIM);
        let h = (self.height as usize).min(MAX_COMPOSITE_DIM);
        let pixel_count = w.saturating_mul(h);
        let byte_len = pixel_count.saturating_mul(4);
        out.clear();
        out.resize(byte_len, 0);
        let Some(frame) = self.frames.get(frame_idx) else {
            return;
        };

        // Precompute a 256-entry stack LUT once per frame to avoid repeated palette lookups per pixel.
        let mut lut: [Option<[u8; 4]>; 256] = [None; 256];
        for (&idx, entry) in palette.iter() {
            lut[idx.get() as usize] =
                Some([entry.color.r, entry.color.g, entry.color.b, entry.color.a]);
        }

        for layer in &frame.layers {
            if !layer.visible || !layer.opacity.is_finite() || layer.opacity <= 0.0 {
                continue;
            }
            let layer_alpha = layer.opacity.clamp(0.0, 1.0);
            let full_layer_opacity = layer_alpha >= 1.0 - 1e-6;
            let dst_chunks = out.as_chunks_mut::<4>().0;
            for (dst, cell) in dst_chunks
                .iter_mut()
                .zip(layer.pixels().iter().take(pixel_count))
            {
                let Some(idx) = cell else {
                    continue;
                };
                let Some(rgba) = lut[idx.get() as usize] else {
                    continue;
                };
                if rgba[3] == 0 {
                    continue;
                }
                if full_layer_opacity && rgba[3] == 255 {
                    *dst = rgba;
                    continue;
                }
                let src_a = (f32::from(rgba[3]) / 255.0) * layer_alpha;
                if src_a <= 0.0 {
                    continue;
                }
                if dst[3] == 0 {
                    dst[0] = rgba[0];
                    dst[1] = rgba[1];
                    dst[2] = rgba[2];
                    dst[3] = (src_a.clamp(0.0, 1.0) * 255.0).round() as u8;
                    continue;
                }
                let dst_a = f32::from(dst[3]) / 255.0;
                let inv_src = 1.0 - src_a;
                let out_a = src_a + dst_a * inv_src;
                if out_a <= 0.0 {
                    continue;
                }
                let blend = |src: u8, d_val: u8| -> u8 {
                    let s = f32::from(src) / 255.0;
                    let d = f32::from(d_val) / 255.0;
                    let c = (s * src_a + d * dst_a * inv_src) / out_a;
                    (c.clamp(0.0, 1.0) * 255.0).round() as u8
                };
                dst[0] = blend(rgba[0], dst[0]);
                dst[1] = blend(rgba[1], dst[1]);
                dst[2] = blend(rgba[2], dst[2]);
                dst[3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }

    /// Composites all visible layers of `frame_idx` into tightly packed RGBA8 bytes (`width * height * 4`).
    pub fn composite_frame_rgba(&self, frame_idx: usize, palette: &Palette) -> Vec<u8> {
        let mut out = Vec::new();
        self.composite_frame_rgba_into(frame_idx, palette, &mut out);
        out
    }

    /// Composites the active frame with optional previous/next-frame tinted onion skinning into `out`,
    /// reusing `prev_scratch` and `onion_scratch` so zero per-frame allocations occur even at 4K.
    ///
    /// Overlapping previous/next ghosts are interleaved by frame distance and alpha-blended together,
    /// then the active frame is alpha-composited OVER the accumulated onion skin so semi-transparent
    /// active pixels still reveal the ghosts underneath.
    pub fn composite_viewport_rgba_with_scratches(
        &self,
        palette: &Palette,
        out: &mut Vec<u8>,
        prev_scratch: &mut Vec<u8>,
        onion_scratch: &mut Vec<u8>,
    ) {
        self.composite_frame_rgba_into(self.active_frame, palette, out);
        if !self.onion_skin {
            return;
        }
        let cfg = self.onion_skin_settings;
        let base_opacity = if cfg.opacity.is_finite() {
            cfg.opacity.clamp(0.05, 0.95)
        } else {
            0.35
        };
        let prev_count = usize::from(cfg.prev_frames.min(4));
        let next_count = usize::from(cfg.next_frames.min(4));
        let max_dist = prev_count.max(next_count);
        if max_dist == 0 {
            return;
        }

        onion_scratch.clear();
        onion_scratch.resize(out.len(), 0u8);
        let blend_ghost_under = |onion: &mut [u8], scratch: &[u8], tint: [u8; 3], scale: f32| {
            let tr = f32::from(tint[0]);
            let tg = f32::from(tint[1]);
            let tb = f32::from(tint[2]);
            for (dst, src) in onion
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(scratch.as_chunks::<4>().0)
            {
                if src[3] == 0 {
                    continue;
                }
                let src_a = ((f32::from(src[3]) / 255.0) * scale).clamp(0.0, 1.0);
                if src_a <= 0.001 {
                    continue;
                }
                let sr = (f32::from(src[0]) * 0.45 + tr * 0.55).clamp(0.0, 255.0);
                let sg = (f32::from(src[1]) * 0.45 + tg * 0.55).clamp(0.0, 255.0);
                let sb = (f32::from(src[2]) * 0.45 + tb * 0.55).clamp(0.0, 255.0);

                // Source-under blend: closer ghosts already in `onion` stay in front while
                // overlapping previous/next ghosts blend visibly through the remaining alpha.
                let dst_a = f32::from(dst[3]) / 255.0;
                let contrib = src_a * (1.0 - dst_a);
                let out_a = (dst_a + contrib).clamp(0.0, 1.0);
                if out_a > 1e-4 {
                    dst[0] = ((f32::from(dst[0]) * dst_a + sr * contrib) / out_a)
                        .clamp(0.0, 255.0)
                        .round() as u8;
                    dst[1] = ((f32::from(dst[1]) * dst_a + sg * contrib) / out_a)
                        .clamp(0.0, 255.0)
                        .round() as u8;
                    dst[2] = ((f32::from(dst[2]) * dst_a + sb * contrib) / out_a)
                        .clamp(0.0, 255.0)
                        .round() as u8;
                    dst[3] = (out_a * 255.0).clamp(0.0, 255.0).round() as u8;
                }
            }
        };

        // Interleave by distance so dist=1 prev & next take precedence over dist=2..4 ghosts,
        // and overlapping prev/next silhouettes blend visibly instead of discarding next.
        for dist in 1..=max_dist {
            let scale = base_opacity / (dist as f32);
            if dist <= prev_count {
                if let Some(prev_idx) = self.active_frame.checked_sub(dist) {
                    self.composite_frame_rgba_into(prev_idx, palette, prev_scratch);
                    blend_ghost_under(onion_scratch, prev_scratch, cfg.prev_color, scale);
                }
            }
            if dist <= next_count {
                let next_idx = self.active_frame.saturating_add(dist);
                if next_idx < self.frames.len() {
                    self.composite_frame_rgba_into(next_idx, palette, prev_scratch);
                    blend_ghost_under(onion_scratch, prev_scratch, cfg.next_color, scale);
                }
            }
        }

        // Composite active frame OVER accumulated onion-skin buffer (supports semi-transparent active pixels).
        for (dst, bg) in out
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(onion_scratch.as_chunks::<4>().0)
        {
            if bg[3] == 0 || dst[3] == 255 {
                continue;
            }
            if dst[3] == 0 {
                *dst = *bg;
                continue;
            }
            let fg_a = f32::from(dst[3]) / 255.0;
            let bg_a = f32::from(bg[3]) / 255.0;
            let bg_contrib = bg_a * (1.0 - fg_a);
            let out_a = (fg_a + bg_contrib).clamp(0.0, 1.0);
            if out_a > 1e-4 {
                dst[0] = ((f32::from(dst[0]) * fg_a + f32::from(bg[0]) * bg_contrib) / out_a)
                    .clamp(0.0, 255.0)
                    .round() as u8;
                dst[1] = ((f32::from(dst[1]) * fg_a + f32::from(bg[1]) * bg_contrib) / out_a)
                    .clamp(0.0, 255.0)
                    .round() as u8;
                dst[2] = ((f32::from(dst[2]) * fg_a + f32::from(bg[2]) * bg_contrib) / out_a)
                    .clamp(0.0, 255.0)
                    .round() as u8;
                dst[3] = (out_a * 255.0).clamp(0.0, 255.0).round() as u8;
            }
        }
    }

    /// Composites all visible layers of `frame_idx` strictly within `rect` (clamped to canvas bounds)
    /// into tightly packed RGBA8 bytes (`clamped.width * clamped.height * 4`), avoiding full-4K blending
    /// on localized edits (`A2`). Returns the clamped `PixelRect` actually composited, or `None` if empty.
    pub fn composite_frame_rgba_rect_into(
        &self,
        frame_idx: usize,
        rect: PixelRect,
        palette: &Palette,
        out: &mut Vec<u8>,
    ) -> Option<PixelRect> {
        const MAX_COMPOSITE_DIM: usize = MAX_PIXEL_CANVAS_DIM as usize;
        let w = (self.width as usize).min(MAX_COMPOSITE_DIM);
        let h = (self.height as usize).min(MAX_COMPOSITE_DIM);
        let Some(clamped) = rect.clamp_to(w as u32, h as u32) else {
            out.clear();
            return None;
        };
        let rw = clamped.width as usize;
        let rh = clamped.height as usize;
        let byte_len = rw.saturating_mul(rh).saturating_mul(4);
        out.clear();
        out.resize(byte_len, 0);
        let Some(frame) = self.frames.get(frame_idx) else {
            return Some(clamped);
        };

        let mut lut: [Option<[u8; 4]>; 256] = [None; 256];
        for (&idx, entry) in palette.iter() {
            lut[idx.get() as usize] =
                Some([entry.color.r, entry.color.g, entry.color.b, entry.color.a]);
        }

        let rx = clamped.x as usize;
        let ry = clamped.y as usize;
        for layer in &frame.layers {
            if !layer.visible || !layer.opacity.is_finite() || layer.opacity <= 0.0 {
                continue;
            }
            let layer_alpha = layer.opacity.clamp(0.0, 1.0);
            let full_layer_opacity = layer_alpha >= 1.0 - 1e-6;
            let pixels = layer.pixels();
            let dst_chunks = out.as_chunks_mut::<4>().0;
            for dy in 0..rh {
                let src_row_start = (ry + dy) * w + rx;
                let dst_row_start = dy * rw;
                let Some(src_row) = pixels.get(src_row_start..src_row_start + rw) else {
                    continue;
                };
                let Some(dst_row) = dst_chunks.get_mut(dst_row_start..dst_row_start + rw) else {
                    continue;
                };
                for (dst, cell) in dst_row.iter_mut().zip(src_row.iter()) {
                    let Some(idx) = cell else {
                        continue;
                    };
                    let Some(rgba) = lut[idx.get() as usize] else {
                        continue;
                    };
                    if rgba[3] == 0 {
                        continue;
                    }
                    if full_layer_opacity && rgba[3] == 255 {
                        *dst = rgba;
                        continue;
                    }
                    let src_a = (f32::from(rgba[3]) / 255.0) * layer_alpha;
                    if src_a <= 0.0 {
                        continue;
                    }
                    if dst[3] == 0 {
                        dst[0] = rgba[0];
                        dst[1] = rgba[1];
                        dst[2] = rgba[2];
                        dst[3] = (src_a.clamp(0.0, 1.0) * 255.0).round() as u8;
                        continue;
                    }
                    let dst_a = f32::from(dst[3]) / 255.0;
                    let inv_src = 1.0 - src_a;
                    let out_a = src_a + dst_a * inv_src;
                    if out_a <= 0.0 {
                        continue;
                    }
                    let blend = |src: u8, d_val: u8| -> u8 {
                        let s = f32::from(src) / 255.0;
                        let d = f32::from(d_val) / 255.0;
                        let c = (s * src_a + d * dst_a * inv_src) / out_a;
                        (c.clamp(0.0, 1.0) * 255.0).round() as u8
                    };
                    dst[0] = blend(rgba[0], dst[0]);
                    dst[1] = blend(rgba[1], dst[1]);
                    dst[2] = blend(rgba[2], dst[2]);
                    dst[3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        }
        Some(clamped)
    }

    /// Composites the active frame + optional onion skin strictly within `rect` (clamped to canvas
    /// bounds) into tightly packed RGBA8 bytes (`clamped.width * clamped.height * 4`), reusing
    /// scratch buffers (`A2`). Returns the clamped `PixelRect` actually composited, or `None` if empty.
    pub fn composite_viewport_rgba_rect_with_scratches(
        &self,
        rect: PixelRect,
        palette: &Palette,
        out: &mut Vec<u8>,
        prev_scratch: &mut Vec<u8>,
        onion_scratch: &mut Vec<u8>,
    ) -> Option<PixelRect> {
        let clamped = self.composite_frame_rgba_rect_into(self.active_frame, rect, palette, out)?;
        if !self.onion_skin || out.is_empty() {
            return Some(clamped);
        }
        let cfg = self.onion_skin_settings;
        let base_opacity = if cfg.opacity.is_finite() {
            cfg.opacity.clamp(0.05, 0.95)
        } else {
            0.35
        };
        let prev_count = usize::from(cfg.prev_frames.min(4));
        let next_count = usize::from(cfg.next_frames.min(4));
        let max_dist = prev_count.max(next_count);
        if max_dist == 0 {
            return Some(clamped);
        }

        onion_scratch.clear();
        onion_scratch.resize(out.len(), 0u8);
        let blend_ghost_under = |onion: &mut [u8], scratch: &[u8], tint: [u8; 3], scale: f32| {
            let tr = f32::from(tint[0]);
            let tg = f32::from(tint[1]);
            let tb = f32::from(tint[2]);
            for (dst, src) in onion
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(scratch.as_chunks::<4>().0)
            {
                if src[3] == 0 {
                    continue;
                }
                let src_a = ((f32::from(src[3]) / 255.0) * scale).clamp(0.0, 1.0);
                if src_a <= 0.001 {
                    continue;
                }
                let sr = (f32::from(src[0]) * 0.45 + tr * 0.55).clamp(0.0, 255.0);
                let sg = (f32::from(src[1]) * 0.45 + tg * 0.55).clamp(0.0, 255.0);
                let sb = (f32::from(src[2]) * 0.45 + tb * 0.55).clamp(0.0, 255.0);

                let dst_a = f32::from(dst[3]) / 255.0;
                let contrib = src_a * (1.0 - dst_a);
                let out_a = (dst_a + contrib).clamp(0.0, 1.0);
                if out_a > 1e-4 {
                    dst[0] = ((f32::from(dst[0]) * dst_a + sr * contrib) / out_a)
                        .clamp(0.0, 255.0)
                        .round() as u8;
                    dst[1] = ((f32::from(dst[1]) * dst_a + sg * contrib) / out_a)
                        .clamp(0.0, 255.0)
                        .round() as u8;
                    dst[2] = ((f32::from(dst[2]) * dst_a + sb * contrib) / out_a)
                        .clamp(0.0, 255.0)
                        .round() as u8;
                    dst[3] = (out_a * 255.0).clamp(0.0, 255.0).round() as u8;
                }
            }
        };

        for dist in 1..=max_dist {
            let scale = base_opacity / (dist as f32);
            if dist <= prev_count {
                if let Some(prev_idx) = self.active_frame.checked_sub(dist) {
                    self.composite_frame_rgba_rect_into(prev_idx, rect, palette, prev_scratch);
                    blend_ghost_under(onion_scratch, prev_scratch, cfg.prev_color, scale);
                }
            }
            if dist <= next_count {
                let next_idx = self.active_frame.saturating_add(dist);
                if next_idx < self.frames.len() {
                    self.composite_frame_rgba_rect_into(next_idx, rect, palette, prev_scratch);
                    blend_ghost_under(onion_scratch, prev_scratch, cfg.next_color, scale);
                }
            }
        }

        for (dst, bg) in out
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(onion_scratch.as_chunks::<4>().0)
        {
            if bg[3] == 0 || dst[3] == 255 {
                continue;
            }
            if dst[3] == 0 {
                *dst = *bg;
                continue;
            }
            let fg_a = f32::from(dst[3]) / 255.0;
            let bg_a = f32::from(bg[3]) / 255.0;
            let bg_contrib = bg_a * (1.0 - fg_a);
            let out_a = (fg_a + bg_contrib).clamp(0.0, 1.0);
            if out_a > 1e-4 {
                dst[0] = ((f32::from(dst[0]) * fg_a + f32::from(bg[0]) * bg_contrib) / out_a)
                    .clamp(0.0, 255.0)
                    .round() as u8;
                dst[1] = ((f32::from(dst[1]) * fg_a + f32::from(bg[1]) * bg_contrib) / out_a)
                    .clamp(0.0, 255.0)
                    .round() as u8;
                dst[2] = ((f32::from(dst[2]) * fg_a + f32::from(bg[2]) * bg_contrib) / out_a)
                    .clamp(0.0, 255.0)
                    .round() as u8;
                dst[3] = (out_a * 255.0).clamp(0.0, 255.0).round() as u8;
            }
        }
        Some(clamped)
    }

    /// Composites the active frame with optional previous/next-frame tinted onion skinning into `out`,
    /// reusing `prev_scratch`.
    pub fn composite_viewport_rgba_with_scratch(
        &self,
        palette: &Palette,
        out: &mut Vec<u8>,
        prev_scratch: &mut Vec<u8>,
    ) {
        let mut onion_scratch = Vec::new();
        self.composite_viewport_rgba_with_scratches(palette, out, prev_scratch, &mut onion_scratch);
    }

    /// Composites the active frame with optional previous-frame blue-tinted onion skinning into `out`.
    pub fn composite_viewport_rgba_into(&self, palette: &Palette, out: &mut Vec<u8>) {
        let mut prev_scratch = Vec::new();
        self.composite_viewport_rgba_with_scratch(palette, out, &mut prev_scratch);
    }

    /// Composites the active frame with optional previous-frame blue-tinted onion skinning.
    pub fn composite_viewport_rgba(&self, palette: &Palette) -> Vec<u8> {
        let mut rgba = Vec::new();
        self.composite_viewport_rgba_into(palette, &mut rgba);
        rgba
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::{PaletteEntry, Rgba8};

    #[test]
    fn composite_frame_rgba_into_blends_opaque_and_translucent_layers_and_reuses_buffer() {
        let mut palette = Palette::default();
        let red = PaletteIndex::new(10).unwrap();
        let blue = PaletteIndex::new(11).unwrap();
        palette.set(
            red,
            PaletteEntry::matte("Red", Rgba8::rgba(200, 20, 20, 255)),
        );
        palette.set(
            blue,
            PaletteEntry::matte("Blue", Rgba8::rgba(20, 40, 220, 255)),
        );

        let mut canvas = PixelCanvas::new(2, 1).unwrap();
        let lid1 = canvas.frames[0].layers[0].id;
        let lid2 = canvas.allocate_layer_id();
        canvas.frames[0]
            .layers
            .push(PixelLayer::new(lid2, "Overlay", 2, 1));
        canvas.frames[0].layers[1].opacity = 0.5;

        canvas.frames[0]
            .layer_mut(lid1)
            .unwrap()
            .set(PixelCoord::new(0, 0), Some(red));
        canvas.frames[0]
            .layer_mut(lid2)
            .unwrap()
            .set(PixelCoord::new(0, 0), Some(blue));
        canvas.frames[0]
            .layer_mut(lid2)
            .unwrap()
            .set(PixelCoord::new(1, 0), Some(blue));

        let mut buf = Vec::with_capacity(64);
        canvas.composite_viewport_rgba_into(&palette, &mut buf);
        assert_eq!(buf.len(), 8);
        assert!(buf.capacity() >= 64);
        // Pixel 0: 50% blue over 100% red -> (110, 30, 120, 255)
        assert_eq!(&buf[0..4], &[110, 30, 120, 255]);
        // Pixel 1: 50% blue over transparent -> (20, 40, 220, 128)
        assert_eq!(&buf[4..8], &[20, 40, 220, 128]);
    }

    #[test]
    fn onion_skin_renders_prev_and_next_frames_with_custom_colors_and_opacity() {
        let mut palette = Palette::default();
        let white = PaletteIndex::new(10).unwrap();
        palette.set(
            white,
            PaletteEntry::matte("White", Rgba8::rgba(255, 255, 255, 255)),
        );

        let mut canvas = PixelCanvas::new(3, 1).unwrap();
        // Frame 0: pixel at x=0
        let l0 = canvas.frames[0].layers[0].id;
        canvas.frames[0]
            .layer_mut(l0)
            .unwrap()
            .set(PixelCoord::new(0, 0), Some(white));
        // Frame 1 (active): pixel at x=1
        let l1 = canvas.allocate_layer_id();
        let mut f1 = PixelFrame::new(l1, 3, 1);
        f1.layer_mut(l1)
            .unwrap()
            .set(PixelCoord::new(1, 0), Some(white));
        canvas.frames.push(f1);
        // Frame 2 (next): pixel at x=2
        let l2 = canvas.allocate_layer_id();
        let mut f2 = PixelFrame::new(l2, 3, 1);
        f2.layer_mut(l2)
            .unwrap()
            .set(PixelCoord::new(2, 0), Some(white));
        canvas.frames.push(f2);

        canvas.active_frame = 1;
        canvas.onion_skin = true;
        canvas.onion_skin_settings = OnionSkinSettings {
            prev_color: [20, 40, 255],
            next_color: [20, 255, 40],
            opacity: 0.5,
            prev_frames: 1,
            next_frames: 1,
        };

        let rgba = canvas.composite_viewport_rgba(&palette);
        // x=0: prev frame blue-tinted ghost
        assert!(rgba[2] > rgba[0] && rgba[3] > 100);
        // x=1: active frame solid white
        assert_eq!(&rgba[4..8], &[255, 255, 255, 255]);
        // x=2: next frame green-tinted ghost
        assert!(rgba[9] > rgba[8] && rgba[11] > 100);
    }

    #[test]
    fn onion_skin_blends_overlapping_prev_next_and_semitransparent_active() {
        let mut palette = Palette::default();
        let white = PaletteIndex::new(10).unwrap();
        palette.set(
            white,
            PaletteEntry::matte("White", Rgba8::rgba(255, 255, 255, 255)),
        );
        let semi = PaletteIndex::new(11).unwrap();
        palette.set(
            semi,
            PaletteEntry::matte("Semi", Rgba8::rgba(255, 255, 255, 128)),
        );

        let mut canvas = PixelCanvas::new(2, 1).unwrap();
        // Frame 0 (prev): pixels at x=0 and x=1
        let l0 = canvas.frames[0].layers[0].id;
        canvas.frames[0]
            .layer_mut(l0)
            .unwrap()
            .set(PixelCoord::new(0, 0), Some(white));
        canvas.frames[0]
            .layer_mut(l0)
            .unwrap()
            .set(PixelCoord::new(1, 0), Some(white));
        // Frame 1 (active): empty at x=0, semi-transparent white at x=1
        let l1 = canvas.allocate_layer_id();
        let mut f1 = PixelFrame::new(l1, 2, 1);
        f1.layer_mut(l1)
            .unwrap()
            .set(PixelCoord::new(1, 0), Some(semi));
        canvas.frames.push(f1);
        // Frame 2 (next): pixel at x=0 (overlaps prev!)
        let l2 = canvas.allocate_layer_id();
        let mut f2 = PixelFrame::new(l2, 2, 1);
        f2.layer_mut(l2)
            .unwrap()
            .set(PixelCoord::new(0, 0), Some(white));
        canvas.frames.push(f2);

        canvas.active_frame = 1;
        canvas.onion_skin = true;
        canvas.onion_skin_settings = OnionSkinSettings {
            prev_color: [0, 0, 255],
            next_color: [0, 255, 0],
            opacity: 0.5,
            prev_frames: 1,
            next_frames: 1,
        };

        let rgba = canvas.composite_viewport_rgba(&palette);
        // x=0: overlapping prev (blue) + next (green) must blend both channels (alpha > 0.5, green > red)
        assert!(
            rgba[3] > 150,
            "overlapping prev+next ghosts must accumulate alpha > 150, got {}",
            rgba[3]
        );
        assert!(
            rgba[1] > rgba[0] + 20 && rgba[2] > rgba[0] + 20,
            "overlapping prev+next ghosts must retain both green and blue tints, got {:?}",
            &rgba[0..4]
        );
        // x=1: semi-transparent active pixel (alpha=128) over blue prev ghost must have alpha > 128 and blue > red
        assert!(
            rgba[7] > 150 && rgba[6] > rgba[4],
            "semi-transparent active pixel must reveal onion skin behind it, got {:?}",
            &rgba[4..8]
        );
    }

    #[test]
    fn dirty_rect_compositing_matches_full_canvas_bit_for_bit_including_onion_skin() {
        let mut palette = Palette::default();
        let red = PaletteIndex::new(10).unwrap();
        let blue = PaletteIndex::new(11).unwrap();
        let green = PaletteIndex::new(12).unwrap();
        palette.set(
            red,
            PaletteEntry::matte("Red", Rgba8::rgba(220, 40, 30, 255)),
        );
        palette.set(
            blue,
            PaletteEntry::matte("Blue", Rgba8::rgba(30, 80, 240, 180)),
        );
        palette.set(
            green,
            PaletteEntry::matte("Green", Rgba8::rgba(40, 210, 90, 255)),
        );

        let mut canvas = PixelCanvas::new(16, 12).unwrap();
        let l0 = canvas.frames[0].layers[0].id;
        canvas.frames[0]
            .layer_mut(l0)
            .unwrap()
            .set(PixelCoord::new(5, 4), Some(green));
        let l1 = canvas.allocate_layer_id();
        let mut f1 = PixelFrame::new(l1, 16, 12);
        let l2 = canvas.allocate_layer_id();
        f1.layers.push(PixelLayer::new(l2, "Top", 16, 12));
        f1.layers[1].opacity = 0.6;
        f1.layer_mut(l1)
            .unwrap()
            .set(PixelCoord::new(4, 3), Some(red));
        f1.layer_mut(l2)
            .unwrap()
            .set(PixelCoord::new(4, 3), Some(blue));
        f1.layer_mut(l2)
            .unwrap()
            .set(PixelCoord::new(5, 4), Some(blue));
        canvas.frames.push(f1);
        canvas.active_frame = 1;
        canvas.onion_skin = true;
        canvas.onion_skin_settings.prev_frames = 1;

        let full = canvas.composite_viewport_rgba(&palette);
        let rect = PixelRect::new(3, 2, 6, 5);
        let mut partial = Vec::new();
        let mut prev_s = Vec::new();
        let mut onion_s = Vec::new();
        canvas.composite_viewport_rgba_rect_with_scratches(
            rect,
            &palette,
            &mut partial,
            &mut prev_s,
            &mut onion_s,
        );
        assert_eq!(partial.len(), (rect.width * rect.height * 4) as usize);
        for dy in 0..rect.height {
            for dx in 0..rect.width {
                let fx = rect.x + dx;
                let fy = rect.y + dy;
                let full_off = ((fy * canvas.width + fx) * 4) as usize;
                let part_off = ((dy * rect.width + dx) * 4) as usize;
                assert_eq!(
                    &partial[part_off..part_off + 4],
                    &full[full_off..full_off + 4],
                    "mismatch at ({fx}, {fy})"
                );
            }
        }
    }

    #[test]
    fn tile_diff_undo_snapshots_only_touched_256x256_tiles() {
        let mut scene = crate::SceneState::new();
        let mut history = crate::HistoryStack::new();
        history
            .execute(
                &mut scene,
                crate::Command::CreatePixelCanvas {
                    name: "Big".into(),
                    width: 600,
                    height: 600,
                },
            )
            .unwrap();
        let nid = scene.active_pixel_node().unwrap();
        let lid = scene.pixel_canvases[&nid].frames[0].layers[0].id;
        let wall = PaletteIndex::new(2).unwrap();
        let fill = PaletteIndex::new(5).unwrap();

        // Draw an enclosed 20x20 box strictly inside tile (0, 0)
        let wall_edits: Vec<crate::PixelEdit> = super::super::ops::rect_outline_points(
            PixelCoord::new(10, 10),
            PixelCoord::new(30, 30),
        )
        .into_iter()
        .map(|coord| crate::PixelEdit {
            coord,
            color: Some(wall),
        })
        .collect();
        history
            .execute(
                &mut scene,
                crate::Command::DrawPixels {
                    node_id: nid,
                    frame: FrameIndex(0),
                    layer_id: lid,
                    edits: wall_edits,
                },
            )
            .unwrap();
        let seq_before = scene.pixel_canvases[&nid].dirty_seq();

        // Flood fill interior: must only snapshot 1 tile (0,0) instead of all 9 tiles of 600x600!
        let canvas_before = scene.pixel_canvases[&nid].clone();
        history
            .execute(
                &mut scene,
                crate::Command::FloodFillPixels {
                    node_id: nid,
                    frame: FrameIndex(0),
                    layer_id: lid,
                    start: PixelCoord::new(15, 15),
                    color: Some(fill),
                    global: false,
                },
            )
            .unwrap();
        assert_eq!(
            scene.pixel_canvases[&nid].frames[0]
                .layer(lid)
                .unwrap()
                .get(PixelCoord::new(15, 15)),
            Some(fill)
        );
        // Dirty query since seq_before must report strictly the bounded interior rect (11..=29, 11..=29)
        assert_eq!(
            scene.pixel_canvases[&nid].dirty_since(seq_before),
            PixelDirtyQuery::Rect(PixelRect::new(11, 11, 19, 19))
        );

        // Undo must restore pixel-for-pixel equality and also emit a localized dirty rect
        let seq_after_fill = scene.pixel_canvases[&nid].dirty_seq();
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.pixel_canvases[&nid], canvas_before);
        match scene.pixel_canvases[&nid].dirty_since(seq_after_fill) {
            PixelDirtyQuery::Rect(r) => {
                assert_eq!(r, PixelRect::new(0, 0, 256, 256));
            }
            other => panic!("expected localized tile dirty rect after undo, got {other:?}"),
        }
    }
}
