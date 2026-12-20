use serde::{Deserialize, Serialize};

use crate::palette::PaletteIndex;

/// Tile edge size (in pixels) used for 4K dirty-rect GPU uploads and tile-diff Undo snapshots (`A2`).
pub const PIXEL_TILE_SIZE: u32 = 256;

/// Maximum 2D pixel brush edge length in pixels (`PX3`).
pub const MAX_PIXEL_BRUSH_SIZE: u8 = 16;

/// Nano-Unit: 2D pixel coordinate (Top-Left origin: `(0, 0)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PixelCoord {
    pub x: u32,
    pub y: u32,
}

impl PixelCoord {
    pub const fn new(x: u32, y: u32) -> Self {
        Self { x, y }
    }
}

/// Nano-Unit: Axis-aligned pixel rectangle (`x, y, width, height`) in Top-Left canvas coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn from_point(coord: PixelCoord) -> Self {
        Self {
            x: coord.x,
            y: coord.y,
            width: 1,
            height: 1,
        }
    }

    pub fn from_corners(a: PixelCoord, b: PixelCoord) -> Self {
        let min_x = a.x.min(b.x);
        let max_x = a.x.max(b.x);
        let min_y = a.y.min(b.y);
        let max_y = a.y.max(b.y);
        Self {
            x: min_x,
            y: min_y,
            width: max_x.saturating_sub(min_x).saturating_add(1),
            height: max_y.saturating_sub(min_y).saturating_add(1),
        }
    }

    pub const fn contains(self, coord: PixelCoord) -> bool {
        !self.is_empty()
            && coord.x >= self.x
            && coord.y >= self.y
            && coord.x < self.x.saturating_add(self.width)
            && coord.y < self.y.saturating_add(self.height)
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn area(self) -> u64 {
        (self.width as u64) * (self.height as u64)
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let min_x = self.x.min(other.x);
        let min_y = self.y.min(other.y);
        let max_x = self
            .x
            .saturating_add(self.width)
            .max(other.x.saturating_add(other.width));
        let max_y = self
            .y
            .saturating_add(self.height)
            .max(other.y.saturating_add(other.height));
        Self {
            x: min_x,
            y: min_y,
            width: max_x.saturating_sub(min_x),
            height: max_y.saturating_sub(min_y),
        }
    }

    pub fn clamp_to(self, canvas_w: u32, canvas_h: u32) -> Option<Self> {
        if self.is_empty() || self.x >= canvas_w || self.y >= canvas_h {
            return None;
        }
        let max_x = self.x.saturating_add(self.width).min(canvas_w);
        let max_y = self.y.saturating_add(self.height).min(canvas_h);
        let width = max_x.saturating_sub(self.x);
        let height = max_y.saturating_sub(self.y);
        if width == 0 || height == 0 {
            None
        } else {
            Some(Self {
                x: self.x,
                y: self.y,
                width,
                height,
            })
        }
    }

    /// Splits this rectangle into sub-rectangles clipped to `tile_size × tile_size` tile boundaries.
    pub fn split_into_tiles(self, tile_size: u32) -> Vec<Self> {
        let step = u64::from(tile_size.max(1));
        if self.is_empty() {
            return Vec::new();
        }
        let x_start = u64::from(self.x);
        let y_start = u64::from(self.y);
        let x_end = x_start
            .saturating_add(u64::from(self.width))
            .min(u64::from(u32::MAX));
        let y_end = y_start
            .saturating_add(u64::from(self.height))
            .min(u64::from(u32::MAX));
        if x_end <= x_start || y_end <= y_start {
            return Vec::new();
        }
        let tx0 = x_start / step;
        let ty0 = y_start / step;
        let tx1 = (x_end - 1) / step;
        let ty1 = (y_end - 1) / step;
        let est_cap = (tx1 - tx0 + 1).saturating_mul(ty1 - ty0 + 1).min(4096) as usize;
        let mut out = Vec::with_capacity(est_cap);
        for ty in ty0..=ty1 {
            let y0 = (ty * step).max(y_start);
            let y1 = ((ty + 1) * step).min(y_end);
            for tx in tx0..=tx1 {
                let x0 = (tx * step).max(x_start);
                let x1 = ((tx + 1) * step).min(x_end);
                if x1 > x0 && y1 > y0 {
                    out.push(Self::new(
                        x0 as u32,
                        y0 as u32,
                        (x1 - x0) as u32,
                        (y1 - y0) as u32,
                    ));
                }
            }
        }
        out
    }
}

/// Compact RLE snapshot of a single `PIXEL_TILE_SIZE × PIXEL_TILE_SIZE` (or edge-clipped) tile for Undo (`A2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PixelTileSnapshot {
    pub tile_x: u16,
    pub tile_y: u16,
    pub width: u16,
    pub height: u16,
    pub rle_pixels: Vec<(u32, Option<PaletteIndex>)>,
}

impl PixelTileSnapshot {
    pub fn bounds(&self) -> PixelRect {
        PixelRect::new(
            u32::from(self.tile_x).saturating_mul(PIXEL_TILE_SIZE),
            u32::from(self.tile_y).saturating_mul(PIXEL_TILE_SIZE),
            u32::from(self.width),
            u32::from(self.height),
        )
    }
}

/// Nano-Unit: Stable layer identifier inside a `PixelCanvas`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct LayerId(pub u32);

/// Nano-Unit: Zero-based animation frame index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FrameIndex(pub usize);

/// Nano-Unit: Single pixel mutation entry (`None` = transparent/erased).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelEdit {
    pub coord: PixelCoord,
    pub color: Option<PaletteIndex>,
}

/// Nano-Unit: 2D symmetry axes for pixel tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Symmetry2D {
    pub x: bool,
    pub y: bool,
}

/// Nano-Unit: Axis for flipping a rectangular 2D pixel selection (`PX3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PixelFlipAxis {
    Horizontal,
    Vertical,
}

/// Nano-Unit: In-memory rectangular pixel clipboard buffer for Copy/Paste (`PX3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PixelClipboard {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<Option<PaletteIndex>>,
}

/// Nano-Unit: Active 2D pixel editing tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PixelTool {
    #[default]
    Pencil,
    Eraser,
    Fill,
    Line,
    Rect,
    Circle,
    Select,
    Eyedropper,
}

impl PixelTool {
    pub const ALL: [Self; 8] = [
        Self::Pencil,
        Self::Eraser,
        Self::Fill,
        Self::Line,
        Self::Rect,
        Self::Circle,
        Self::Select,
        Self::Eyedropper,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pencil => "Pencil",
            Self::Eraser => "Eraser",
            Self::Fill => "Fill",
            Self::Line => "Line",
            Self::Rect => "Rect",
            Self::Circle => "Circle",
            Self::Select => "Select",
            Self::Eyedropper => "Picker",
        }
    }
}
