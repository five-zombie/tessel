use std::cell::Cell;
use std::sync::Arc;

use glam::Vec3;
use serde::{Deserialize, Deserializer, Serialize};

use crate::palette::Rgba8;

pub const DEFAULT_MESH_TEX_SIZE: u32 = 256;
pub const MAX_MESH_TEX_SIZE: u32 = 4096;
const MAX_MESH_TEX_BYTES: usize = (MAX_MESH_TEX_SIZE as usize) * (MAX_MESH_TEX_SIZE as usize) * 4;

thread_local! {
    static MESH_TEX_DECODE_BUDGET: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Executes `f` with a cumulative decoded byte budget across all `MeshTexture`s deserialized on the
/// current thread, preventing multi-texture RLE OOM amplification bombs during `.tessel` loading.
pub fn with_mesh_tex_decode_budget<T>(max_bytes: usize, f: impl FnOnce() -> T) -> T {
    struct ResetGuard(Option<usize>);
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            MESH_TEX_DECODE_BUDGET.with(|b| b.set(self.0));
        }
    }
    let prev = MESH_TEX_DECODE_BUDGET.with(|b| b.replace(Some(max_bytes)));
    let _guard = ResetGuard(prev);
    f()
}

fn consume_mesh_tex_budget(bytes: usize) -> Result<(), &'static str> {
    MESH_TEX_DECODE_BUDGET.with(|cell| {
        if let Some(remaining) = cell.get() {
            match remaining.checked_sub(bytes) {
                Some(next) => {
                    cell.set(Some(next));
                    Ok(())
                }
                None => Err("total decoded mesh texture bytes across scene exceed budget"),
            }
        } else {
            Ok(())
        }
    })
}

/// Sub-Unit: Per-mesh 2D RGBA texture used for freeform 3D texture painting on `LowPolyMesh`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MeshTexture {
    pub width: u32,
    pub height: u32,
    #[serde(with = "compact_rgba")]
    pub rgba: Vec<u8>,
}

#[derive(Deserialize)]
struct RawMeshTexture {
    width: u32,
    height: u32,
    #[serde(with = "compact_rgba")]
    rgba: Vec<u8>,
}

impl<'de> Deserialize<'de> for MeshTexture {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawMeshTexture::deserialize(deserializer)?;
        if raw.width == 0
            || raw.height == 0
            || raw.width > MAX_MESH_TEX_SIZE
            || raw.height > MAX_MESH_TEX_SIZE
        {
            return Err(serde::de::Error::custom(format!(
                "mesh texture dimensions {}x{} outside 1..={MAX_MESH_TEX_SIZE}",
                raw.width, raw.height
            )));
        }
        let expected = (raw.width as usize)
            .checked_mul(raw.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| serde::de::Error::custom("mesh texture dimension overflow"))?;
        if raw.rgba.len() != expected {
            return Err(serde::de::Error::custom(format!(
                "mesh texture rgba length {} does not match {}x{}x4 ({expected})",
                raw.rgba.len(),
                raw.width,
                raw.height
            )));
        }
        Ok(Self {
            width: raw.width,
            height: raw.height,
            rgba: raw.rgba,
        })
    }
}

/// Compact deterministic serde encoding for `MeshTexture::rgba`:
/// - Uses RGBA pixel RLE (`{"rle_rgba":[[count,packed_u32],...]}`) when run count is compact (`<= pixels/4`),
///   compressing uniform/baked/painted 4K maps to kilobytes.
/// - Falls back to standard Base64 (`{"b64":"..."}`) for high-entropy textures (guaranteed `<= 85.3 MiB` at 4K,
///   well below `MAX_SCENE_JSON_BYTES = 256 MiB`).
/// - Deserializes all three formats: `{"rle_rgba":...}`, `{"b64":...}`, and legacy flat JSON byte arrays `[r,g,b,a,...]`.
mod compact_rgba {
    use std::fmt;

    use serde::de::{self, MapAccess, SeqAccess, Visitor};
    use serde::ser::{SerializeMap, SerializeSeq};
    use serde::{Deserializer, Serialize, Serializer};

    use super::{consume_mesh_tex_budget, MAX_MESH_TEX_BYTES};

    const B64_TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    fn encode_base64(input: &[u8]) -> String {
        let out_len = input.len().div_ceil(3).saturating_mul(4);
        let mut out = String::with_capacity(out_len);
        let (chunks, rem) = input.as_chunks::<3>();
        for chunk in chunks {
            let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
            out.push(B64_TABLE[((n >> 18) & 63) as usize] as char);
            out.push(B64_TABLE[((n >> 12) & 63) as usize] as char);
            out.push(B64_TABLE[((n >> 6) & 63) as usize] as char);
            out.push(B64_TABLE[(n & 63) as usize] as char);
        }
        if rem.len() == 1 {
            let n = u32::from(rem[0]) << 16;
            out.push(B64_TABLE[((n >> 18) & 63) as usize] as char);
            out.push(B64_TABLE[((n >> 12) & 63) as usize] as char);
            out.push('=');
            out.push('=');
        } else if rem.len() == 2 {
            let n = (u32::from(rem[0]) << 16) | (u32::from(rem[1]) << 8);
            out.push(B64_TABLE[((n >> 18) & 63) as usize] as char);
            out.push(B64_TABLE[((n >> 12) & 63) as usize] as char);
            out.push(B64_TABLE[((n >> 6) & 63) as usize] as char);
            out.push('=');
        }
        out
    }

    fn b64_val(b: u8) -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some(u32::from(b - b'A')),
            b'a'..=b'z' => Some(u32::from(b - b'a') + 26),
            b'0'..=b'9' => Some(u32::from(b - b'0') + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    fn decode_base64_bounded(s: &str) -> Result<Vec<u8>, &'static str> {
        let bytes = s.as_bytes();
        if !bytes.len().is_multiple_of(4) {
            return Err("invalid base64 length");
        }
        let max_b64_len = MAX_MESH_TEX_BYTES.div_ceil(3).saturating_mul(4);
        if bytes.len() > max_b64_len {
            return Err("base64 mesh texture exceeds maximum size");
        }
        let est_decoded = (bytes.len() / 4).saturating_mul(3);
        let pad = if bytes.ends_with(b"==") {
            2
        } else if bytes.ends_with(b"=") {
            1
        } else {
            0
        };
        let exact_len = est_decoded.saturating_sub(pad);
        if exact_len > MAX_MESH_TEX_BYTES {
            return Err("decoded mesh texture exceeds maximum size");
        }
        consume_mesh_tex_budget(exact_len)?;
        let mut out = Vec::with_capacity(exact_len);
        let mut iter = bytes.as_chunks::<4>().0.iter().peekable();
        while let Some(chunk) = iter.next() {
            let is_last = iter.peek().is_none();
            let a = b64_val(chunk[0]).ok_or("invalid base64 char")?;
            let b = b64_val(chunk[1]).ok_or("invalid base64 char")?;
            if chunk[2] == b'=' {
                if !is_last || chunk[3] != b'=' {
                    return Err("invalid base64 padding");
                }
                let n = (a << 18) | (b << 12);
                out.push(((n >> 16) & 0xFF) as u8);
            } else if chunk[3] == b'=' {
                if !is_last {
                    return Err("invalid base64 padding");
                }
                let c = b64_val(chunk[2]).ok_or("invalid base64 char")?;
                let n = (a << 18) | (b << 12) | (c << 6);
                out.push(((n >> 16) & 0xFF) as u8);
                out.push(((n >> 8) & 0xFF) as u8);
            } else {
                let c = b64_val(chunk[2]).ok_or("invalid base64 char")?;
                let d = b64_val(chunk[3]).ok_or("invalid base64 char")?;
                let n = (a << 18) | (b << 12) | (c << 6) | d;
                out.push(((n >> 16) & 0xFF) as u8);
                out.push(((n >> 8) & 0xFF) as u8);
                out.push((n & 0xFF) as u8);
            }
            if out.len() > MAX_MESH_TEX_BYTES {
                return Err("decoded mesh texture exceeds maximum size");
            }
        }
        Ok(out)
    }

    struct RleRgbaRuns<'a>(&'a [[u8; 4]], usize);

    impl Serialize for RleRgbaRuns<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut seq = serializer.serialize_seq(Some(self.1))?;
            let mut iter = self.0.iter();
            if let Some(&first) = iter.next() {
                let mut current = u32::from_be_bytes(first);
                let mut count: u32 = 1;
                for &px in iter {
                    let packed = u32::from_be_bytes(px);
                    if packed == current && count < u32::MAX {
                        count += 1;
                    } else {
                        seq.serialize_element(&(count, current))?;
                        current = packed;
                        count = 1;
                    }
                }
                seq.serialize_element(&(count, current))?;
            }
            seq.end()
        }
    }

    fn count_rle_runs(pixels: &[[u8; 4]], limit: usize) -> Option<usize> {
        let mut iter = pixels.iter();
        let first = iter.next()?;
        let mut current = *first;
        let mut run_len: u32 = 1;
        let mut runs = 1usize;
        for &px in iter {
            if px == current && run_len < u32::MAX {
                run_len += 1;
            } else {
                current = px;
                run_len = 1;
                runs += 1;
                if runs > limit {
                    return None;
                }
            }
        }
        Some(runs)
    }

    pub fn serialize<S: Serializer>(rgba: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        if rgba.len().is_multiple_of(4) && !rgba.is_empty() {
            let pixels = rgba.as_chunks::<4>().0;
            // Use compact RGBA RLE when run count <= pixels / 4 (saves >60% vs base64).
            let rle_limit = (pixels.len() / 4).max(16);
            if let Some(run_count) = count_rle_runs(pixels, rle_limit) {
                map.serialize_entry("rle_rgba", &RleRgbaRuns(pixels, run_count))?;
                return map.end();
            }
        }
        let encoded = encode_base64(rgba);
        map.serialize_entry("b64", &encoded)?;
        map.end()
    }

    struct BoundedRleRgba(Vec<u8>);

    impl<'de> serde::Deserialize<'de> for BoundedRleRgba {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct RunsVisitor;
            impl<'de> Visitor<'de> for RunsVisitor {
                type Value = BoundedRleRgba;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("a sequence of [count, packed_rgba_u32] runs")
                }
                fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                    let mut out = Vec::new();
                    while let Some((count, packed)) = seq.next_element::<(u32, u32)>()? {
                        if count == 0 {
                            return Err(de::Error::custom("RLE rgba run count must be >= 1"));
                        }
                        let add_bytes = (count as usize)
                            .checked_mul(4)
                            .ok_or_else(|| de::Error::custom("RLE rgba byte overflow"))?;
                        let next_len = out
                            .len()
                            .checked_add(add_bytes)
                            .filter(|&n| n <= MAX_MESH_TEX_BYTES)
                            .ok_or_else(|| {
                                de::Error::custom("RLE rgba texture exceeds maximum size")
                            })?;
                        consume_mesh_tex_budget(add_bytes).map_err(de::Error::custom)?;
                        out.reserve(next_len - out.len());
                        let bytes = packed.to_be_bytes();
                        for _ in 0..count {
                            out.extend_from_slice(&bytes);
                        }
                    }
                    Ok(BoundedRleRgba(out))
                }
            }
            deserializer.deserialize_seq(RunsVisitor)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        struct RgbaVisitor;
        impl<'de> Visitor<'de> for RgbaVisitor {
            type Value = Vec<u8>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "an RGBA object {\"rle_rgba\":...} / {\"b64\":...} or legacy byte array",
                )
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some(b) = seq.next_element::<u8>()? {
                    if out.len() >= MAX_MESH_TEX_BYTES {
                        return Err(de::Error::custom("mesh texture rgba exceeds maximum size"));
                    }
                    consume_mesh_tex_budget(1).map_err(de::Error::custom)?;
                    out.push(b);
                }
                Ok(out)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut decoded: Option<Vec<u8>> = None;
                while let Some(key) = map.next_key::<String>()? {
                    if decoded.is_some() {
                        return Err(de::Error::custom("duplicate mesh texture data field"));
                    }
                    match key.as_str() {
                        "rle_rgba" => {
                            let runs: BoundedRleRgba = map.next_value()?;
                            decoded = Some(runs.0);
                        }
                        "b64" => {
                            let s: String = map.next_value()?;
                            let bytes = decode_base64_bounded(&s).map_err(de::Error::custom)?;
                            decoded = Some(bytes);
                        }
                        other => {
                            return Err(de::Error::unknown_field(other, &["rle_rgba", "b64"]));
                        }
                    }
                }
                decoded.ok_or_else(|| de::Error::missing_field("rle_rgba or b64"))
            }
        }
        deserializer.deserialize_any(RgbaVisitor)
    }
}

impl MeshTexture {
    /// Wraps this texture in a shared `Arc` handle for Copy-on-Write snapshots (`A1`).
    pub fn share(&self) -> Arc<Self> {
        Arc::new(self.clone())
    }

    /// Returns a mutable reference to the inner `MeshTexture`, cloning only when shared (`A1`).
    pub fn cow_mut(shared: &mut Arc<Self>) -> &mut Self {
        Arc::make_mut(shared)
    }

    pub fn solid(width: u32, height: u32, color: Rgba8) -> Self {
        let w = width.clamp(16, MAX_MESH_TEX_SIZE);
        let h = height.clamp(16, MAX_MESH_TEX_SIZE);
        let pixel_count = (w as usize).saturating_mul(h as usize);
        let mut rgba = Vec::with_capacity(pixel_count * 4);
        for _ in 0..pixel_count {
            rgba.extend_from_slice(&[color.r, color.g, color.b, color.a]);
        }
        Self {
            width: w,
            height: h,
            rgba,
        }
    }

    pub fn fill(&mut self, color: Rgba8) {
        for px in self.rgba.as_chunks_mut::<4>().0 {
            *px = [color.r, color.g, color.b, color.a];
        }
    }

    /// Paints a solid circular brush stamp centered at normalized `uv` with pixel radius `radius_px`.
    /// Returns `(byte_offset, previous_rgba)` entries for lightweight undo.
    /// Paints a solid hard-edged circular disc at UV coordinate `uv`.
    pub fn paint_disc(
        &mut self,
        uv: [f32; 2],
        radius_px: f32,
        color: Rgba8,
    ) -> Vec<(usize, [u8; 4])> {
        self.paint_disc_soft(
            uv,
            radius_px,
            color,
            super::sculpt::SculptFalloff::Constant,
            1.0,
            1.0,
        )
    }

    /// Paints a circular disc at UV coordinate `uv` with configurable radial soft falloff,
    /// inner core `hardness` (`0.0..=1.0`), and `opacity` (`0.0..=1.0`) (`D2b`).
    pub fn paint_disc_soft(
        &mut self,
        uv: [f32; 2],
        radius_px: f32,
        color: Rgba8,
        falloff: super::sculpt::SculptFalloff,
        hardness: f32,
        opacity: f32,
    ) -> Vec<(usize, [u8; 4])> {
        let w = self.width as i32;
        let h = self.height as i32;
        let expected = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|n| n.checked_mul(4));
        if w <= 0
            || h <= 0
            || expected.is_none_or(|e| self.rgba.len() < e)
            || !uv[0].is_finite()
            || !uv[1].is_finite()
            || !radius_px.is_finite()
        {
            return Vec::new();
        }
        let eff_opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if eff_opacity <= 1e-6 {
            return Vec::new();
        }
        let eff_hardness = if hardness.is_finite() {
            hardness.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let cx = (uv[0].clamp(0.0, 1.0) * (w - 1) as f32).round() as i32;
        let cy = (uv[1].clamp(0.0, 1.0) * (h - 1) as f32).round() as i32;
        let r = radius_px.clamp(1.0, 96.0);
        let r_ceil = r.ceil() as i32;
        let r2 = r * r;

        let mut undo_pixels = Vec::new();
        let new_px = [color.r, color.g, color.b, color.a];

        let min_y = (cy - r_ceil).max(0);
        let max_y = (cy + r_ceil).min(h - 1);
        let min_x = (cx - r_ceil).max(0);
        let max_x = (cx + r_ceil).min(w - 1);

        for py in min_y..=max_y {
            let dy = (py - cy) as f32;
            for px in min_x..=max_x {
                let dx = (px - cx) as f32;
                let dist_sq = dx * dx + dy * dy;
                if dist_sq <= r2 {
                    let weight = super::paint::evaluate_paint_falloff(
                        dist_sq.sqrt(),
                        r,
                        falloff,
                        eff_hardness,
                    ) * eff_opacity;
                    if weight <= 1e-6 {
                        continue;
                    }
                    let offset = ((py as usize) * (w as usize) + (px as usize)) * 4;
                    let prev = [
                        self.rgba[offset],
                        self.rgba[offset + 1],
                        self.rgba[offset + 2],
                        self.rgba[offset + 3],
                    ];
                    let blended = super::paint::blend_rgba_over(prev, new_px, weight);
                    if prev != blended {
                        undo_pixels.push((offset, prev));
                        self.rgba[offset..offset + 4].copy_from_slice(&blended);
                    }
                }
            }
        }
        undo_pixels
    }

    pub fn restore_pixels(&mut self, edits: &[(usize, [u8; 4])]) {
        for &(offset, prev) in edits.iter().rev() {
            if let Some(end) = offset.checked_add(4) {
                if end <= self.rgba.len() {
                    self.rgba[offset..end].copy_from_slice(&prev);
                }
            }
        }
    }

    /// Paints a solid line segment from `uv_start` to `uv_end` with pixel width `width_px`.
    /// Returns `(byte_offset, previous_rgba)` entries for lightweight undo.
    pub fn paint_line(
        &mut self,
        uv_start: [f32; 2],
        uv_end: [f32; 2],
        width_px: f32,
        color: Rgba8,
    ) -> Vec<(usize, [u8; 4])> {
        let w = self.width as i32;
        let h = self.height as i32;
        let expected = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|n| n.checked_mul(4));
        if w <= 0
            || h <= 0
            || expected.is_none_or(|e| self.rgba.len() < e)
            || !uv_start[0].is_finite()
            || !uv_start[1].is_finite()
            || !uv_end[0].is_finite()
            || !uv_end[1].is_finite()
            || !width_px.is_finite()
        {
            return Vec::new();
        }
        let x0 = uv_start[0].clamp(0.0, 1.0) * (w - 1) as f32;
        let y0 = uv_start[1].clamp(0.0, 1.0) * (h - 1) as f32;
        let x1 = uv_end[0].clamp(0.0, 1.0) * (w - 1) as f32;
        let y1 = uv_end[1].clamp(0.0, 1.0) * (h - 1) as f32;
        let r = (width_px.clamp(1.0, 96.0) * 0.5).max(0.5);
        let r_ceil = r.ceil() as i32;
        let r2 = r * r;

        let min_x = (x0.min(x1).floor() as i32 - r_ceil).max(0);
        let max_x = (x0.max(x1).ceil() as i32 + r_ceil).min(w - 1);
        let min_y = (y0.min(y1).floor() as i32 - r_ceil).max(0);
        let max_y = (y0.max(y1).ceil() as i32 + r_ceil).min(h - 1);

        let vx = x1 - x0;
        let vy = y1 - y0;
        let len2 = vx * vx + vy * vy;
        let new_px = [color.r, color.g, color.b, color.a];
        let mut undo_pixels = Vec::new();

        for py in min_y..=max_y {
            let fy = py as f32;
            for px in min_x..=max_x {
                let fx = px as f32;
                let t = if len2 > 1e-6 {
                    (((fx - x0) * vx + (fy - y0) * vy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dx = fx - (x0 + vx * t);
                let dy = fy - (y0 + vy * t);
                if dx * dx + dy * dy <= r2 {
                    let offset = ((py as usize) * (w as usize) + (px as usize)) * 4;
                    let prev = [
                        self.rgba[offset],
                        self.rgba[offset + 1],
                        self.rgba[offset + 2],
                        self.rgba[offset + 3],
                    ];
                    if prev != new_px {
                        undo_pixels.push((offset, prev));
                        self.rgba[offset..offset + 4].copy_from_slice(&new_px);
                    }
                }
            }
        }
        undo_pixels
    }

    /// Paints a solid axis-aligned UV rectangle `[uv_min, uv_max]`.
    /// Returns `(byte_offset, previous_rgba)` entries for lightweight undo.
    pub fn paint_rect(
        &mut self,
        uv_min: [f32; 2],
        uv_max: [f32; 2],
        color: Rgba8,
    ) -> Vec<(usize, [u8; 4])> {
        let w = self.width as i32;
        let h = self.height as i32;
        let expected = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|n| n.checked_mul(4));
        if w <= 0
            || h <= 0
            || expected.is_none_or(|e| self.rgba.len() < e)
            || !uv_min[0].is_finite()
            || !uv_min[1].is_finite()
            || !uv_max[0].is_finite()
            || !uv_max[1].is_finite()
        {
            return Vec::new();
        }
        let u0 = uv_min[0].min(uv_max[0]).clamp(0.0, 1.0);
        let u1 = uv_min[0].max(uv_max[0]).clamp(0.0, 1.0);
        let v0 = uv_min[1].min(uv_max[1]).clamp(0.0, 1.0);
        let v1 = uv_min[1].max(uv_max[1]).clamp(0.0, 1.0);

        let min_x = ((u0 * (w - 1) as f32).floor() as i32).max(0);
        let max_x = ((u1 * (w - 1) as f32).ceil() as i32).min(w - 1);
        let min_y = ((v0 * (h - 1) as f32).floor() as i32).max(0);
        let max_y = ((v1 * (h - 1) as f32).ceil() as i32).min(h - 1);

        let new_px = [color.r, color.g, color.b, color.a];
        let mut undo_pixels = Vec::new();
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let offset = ((py as usize) * (w as usize) + (px as usize)) * 4;
                let prev = [
                    self.rgba[offset],
                    self.rgba[offset + 1],
                    self.rgba[offset + 2],
                    self.rgba[offset + 3],
                ];
                if prev != new_px {
                    undo_pixels.push((offset, prev));
                    self.rgba[offset..offset + 4].copy_from_slice(&new_px);
                }
            }
        }
        undo_pixels
    }
}

/// Automatic UV projection mode for `LowPolyMesh`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UvProjection {
    Box,
    PlanarX,
    PlanarY,
    PlanarZ,
    CylindricalY,
    Spherical,
}

/// Deterministic 3x2 box-projection UV atlas mapping any 3D point + outward normal
/// onto 6 non-overlapping cells in `[0, 1] x [0, 1]`.
pub fn box_atlas_uv(pos: Vec3, normal: Vec3, min: Vec3, max: Vec3) -> [f32; 2] {
    let ext = (max - min).max(Vec3::splat(1e-4));
    let nx = ((pos.x - min.x) / ext.x).clamp(0.0, 1.0);
    let ny = ((pos.y - min.y) / ext.y).clamp(0.0, 1.0);
    let nz = ((pos.z - min.z) / ext.z).clamp(0.0, 1.0);

    let ax = normal.x.abs();
    let ay = normal.y.abs();
    let az = normal.z.abs();

    let (col, row, local_u, local_v) = if ax >= ay && ax >= az {
        if normal.x >= 0.0 {
            (0.0_f32, 0.0_f32, nz, 1.0 - ny) // +X Right
        } else {
            (1.0_f32, 0.0_f32, 1.0 - nz, 1.0 - ny) // -X Left
        }
    } else if ay >= ax && ay >= az {
        if normal.y >= 0.0 {
            (2.0_f32, 0.0_f32, nx, 1.0 - nz) // +Y Top
        } else {
            (0.0_f32, 1.0_f32, nx, nz) // -Y Bottom
        }
    } else if normal.z >= 0.0 {
        (1.0_f32, 1.0_f32, nx, 1.0 - ny) // +Z Front
    } else {
        (2.0_f32, 1.0_f32, 1.0 - nx, 1.0 - ny) // -Z Back
    };

    let pad = 0.03;
    let lu = pad + local_u * (1.0 - 2.0 * pad);
    let lv = pad + local_v * (1.0 - 2.0 * pad);
    [(col + lu) / 3.0, (row + lv) / 2.0]
}
