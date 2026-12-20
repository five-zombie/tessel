//! Headless 3D Color Grading LUT (`.cube`) parser, validator, and trilinear sampler (`AR3.2`).
//!
//! Supports the Adobe / Iridas `.cube` 3D LUT text specification (`TITLE`, `LUT_3D_SIZE`,
//! `DOMAIN_MIN`, `DOMAIN_MAX`, and `N^3` RGB float triples in canonical R-fastest, G-middle,
//! B-slowest order) with zero external dependencies.

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// Minimum supported 3D LUT cube edge dimension (`2×2×2`).
pub const MIN_LUT_3D_SIZE: u32 = 2;

/// Maximum supported 3D LUT cube edge dimension (`65×65×65`, standard cinema max).
pub const MAX_LUT_3D_SIZE: u32 = 65;

/// Sub-Unit: Validated 3D color grading lookup table parsed from a `.cube` file (`AR3.2`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColorGradingLut3D {
    #[serde(default)]
    pub title: String,
    pub size: u32,
    #[serde(default = "default_domain_min")]
    pub domain_min: [f32; 3],
    #[serde(default = "default_domain_max")]
    pub domain_max: [f32; 3],
    /// `size^3` RGB float entries ordered with R varying fastest, then G, then B.
    pub data: Vec<[f32; 3]>,
}

fn default_domain_min() -> [f32; 3] {
    [0.0, 0.0, 0.0]
}

fn default_domain_max() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

impl ColorGradingLut3D {
    /// Builds an exact identity 3D LUT of edge dimension `size` (`2..=65`).
    pub fn identity(size: u32) -> Result<Self, CoreError> {
        if !(MIN_LUT_3D_SIZE..=MAX_LUT_3D_SIZE).contains(&size) {
            return Err(CoreError::OutOfBounds);
        }
        let n = size as usize;
        let denom = (size - 1) as f32;
        let mut data = Vec::with_capacity(n * n * n);
        for b in 0..n {
            let bf = b as f32 / denom;
            for g in 0..n {
                let gf = g as f32 / denom;
                for r in 0..n {
                    let rf = r as f32 / denom;
                    data.push([rf, gf, bf]);
                }
            }
        }
        Ok(Self {
            title: "Identity".to_string(),
            size,
            domain_min: default_domain_min(),
            domain_max: default_domain_max(),
            data,
        })
    }

    /// Parses an Adobe / Iridas `.cube` 3D LUT text document.
    pub fn parse_cube(text: &str) -> Result<Self, CoreError> {
        const MAX_LUT_3D_ENTRIES: usize =
            (MAX_LUT_3D_SIZE as usize) * (MAX_LUT_3D_SIZE as usize) * (MAX_LUT_3D_SIZE as usize);

        let mut title = String::new();
        let mut size: Option<u32> = None;
        let mut domain_min = default_domain_min();
        let mut domain_max = default_domain_max();
        let mut data: Vec<[f32; 3]> = Vec::new();

        for raw_line in text.lines() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("TITLE") {
                if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                    title = rest.trim().trim_matches('"').to_string();
                    continue;
                }
            }
            let mut parts = line.split_whitespace();
            let Some(first) = parts.next() else {
                continue;
            };
            match first {
                "LUT_3D_SIZE" => {
                    if size.is_some() {
                        return Err(CoreError::OutOfBounds);
                    }
                    let Some(val_str) = parts.next() else {
                        return Err(CoreError::OutOfBounds);
                    };
                    if parts.next().is_some() {
                        return Err(CoreError::OutOfBounds);
                    }
                    if val_str.is_empty()
                        || !val_str.bytes().all(|b| b.is_ascii_digit())
                        || (val_str.len() > 1 && val_str.starts_with('0'))
                    {
                        return Err(CoreError::OutOfBounds);
                    }
                    let parsed: u32 = val_str.parse().map_err(|_| CoreError::OutOfBounds)?;
                    if !(MIN_LUT_3D_SIZE..=MAX_LUT_3D_SIZE).contains(&parsed) {
                        return Err(CoreError::OutOfBounds);
                    }
                    let cap = (parsed as usize)
                        .saturating_mul(parsed as usize)
                        .saturating_mul(parsed as usize);
                    if data.len() > cap {
                        return Err(CoreError::OutOfBounds);
                    }
                    size = Some(parsed);
                    data.reserve(cap.saturating_sub(data.len()));
                }
                "LUT_1D_SIZE" => {
                    // Only 3D LUTs are supported for color grading.
                    return Err(CoreError::OutOfBounds);
                }
                "DOMAIN_MIN" => {
                    domain_min = parse_rgb_triple(parts)?;
                }
                "DOMAIN_MAX" => {
                    domain_max = parse_rgb_triple(parts)?;
                }
                "LUT_3D_INPUT_RANGE" => {
                    // Optional Adobe extension: two floats [min, max].
                    let lo: f32 = parts
                        .next()
                        .ok_or(CoreError::OutOfBounds)?
                        .parse()
                        .map_err(|_| CoreError::OutOfBounds)?;
                    let hi: f32 = parts
                        .next()
                        .ok_or(CoreError::OutOfBounds)?
                        .parse()
                        .map_err(|_| CoreError::OutOfBounds)?;
                    if parts.next().is_some() || !lo.is_finite() || !hi.is_finite() {
                        return Err(CoreError::OutOfBounds);
                    }
                    domain_min = [lo, lo, lo];
                    domain_max = [hi, hi, hi];
                }
                _ => {
                    let r: f32 = first.parse().map_err(|_| CoreError::OutOfBounds)?;
                    let g: f32 = parts
                        .next()
                        .ok_or(CoreError::OutOfBounds)?
                        .parse()
                        .map_err(|_| CoreError::OutOfBounds)?;
                    let b: f32 = parts
                        .next()
                        .ok_or(CoreError::OutOfBounds)?
                        .parse()
                        .map_err(|_| CoreError::OutOfBounds)?;
                    if parts.next().is_some() || !r.is_finite() || !g.is_finite() || !b.is_finite()
                    {
                        return Err(CoreError::OutOfBounds);
                    }
                    let max_entries = size.map_or(MAX_LUT_3D_ENTRIES, |n| {
                        let nu = n as usize;
                        nu.saturating_mul(nu).saturating_mul(nu)
                    });
                    if data.len() >= max_entries {
                        return Err(CoreError::OutOfBounds);
                    }
                    data.push([r.max(0.0), g.max(0.0), b.max(0.0)]);
                }
            }
        }

        let resolved_size = size.ok_or(CoreError::OutOfBounds)?;
        let lut = Self {
            title,
            size: resolved_size,
            domain_min,
            domain_max,
            data,
        };
        lut.validated()
    }

    /// Serializes this 3D LUT into canonical Adobe / Iridas `.cube` text format.
    pub fn to_cube_string(&self) -> String {
        let mut out = String::new();
        if !self.title.is_empty() {
            out.push_str(&format!("TITLE \"{}\"\n", self.title.replace('"', "")));
        }
        out.push_str(&format!("LUT_3D_SIZE {}\n", self.size));
        if self.domain_min != default_domain_min() {
            out.push_str(&format!(
                "DOMAIN_MIN {:.6} {:.6} {:.6}\n",
                self.domain_min[0], self.domain_min[1], self.domain_min[2]
            ));
        }
        if self.domain_max != default_domain_max() {
            out.push_str(&format!(
                "DOMAIN_MAX {:.6} {:.6} {:.6}\n",
                self.domain_max[0], self.domain_max[1], self.domain_max[2]
            ));
        }
        for &[r, g, b] in &self.data {
            out.push_str(&format!("{r:.6} {g:.6} {b:.6}\n"));
        }
        out
    }

    /// Validates dimensions, domain ordering, exact entry count (`size^3`), and finite RGB values.
    pub fn validate(&self) -> Result<(), CoreError> {
        if !(MIN_LUT_3D_SIZE..=MAX_LUT_3D_SIZE).contains(&self.size) {
            return Err(CoreError::OutOfBounds);
        }
        for i in 0..3 {
            if !self.domain_min[i].is_finite()
                || !self.domain_max[i].is_finite()
                || self.domain_max[i] <= self.domain_min[i] + 1e-6
            {
                return Err(CoreError::OutOfBounds);
            }
        }
        let expected = (self.size as usize)
            .checked_mul(self.size as usize)
            .and_then(|v| v.checked_mul(self.size as usize))
            .ok_or(CoreError::OutOfBounds)?;
        if self.data.len() != expected {
            return Err(CoreError::OutOfBounds);
        }
        for entry in &self.data {
            if entry.iter().any(|c| !c.is_finite()) {
                return Err(CoreError::OutOfBounds);
            }
        }
        Ok(())
    }

    /// Validates dimensions, domain ordering, exact entry count (`size^3`), and clamps entries to `>= 0`.
    pub fn validated(mut self) -> Result<Self, CoreError> {
        self.validate()?;
        for entry in &mut self.data {
            entry[0] = entry[0].max(0.0);
            entry[1] = entry[1].max(0.0);
            entry[2] = entry[2].max(0.0);
        }
        Ok(self)
    }

    /// Evaluates trilinear interpolation matching GPU `textureSampleLevel(lut_3d_tex, linear, uvw, 0.0)`.
    pub fn sample_trilinear(&self, rgb: [f32; 3]) -> [f32; 3] {
        let n = self.size as usize;
        if n < 2 || self.data.len() != n * n * n {
            return rgb;
        }
        let max_idx = (n - 1) as f32;
        let mut coord = [0.0f32; 3];
        for i in 0..3 {
            let span = (self.domain_max[i] - self.domain_min[i]).max(1e-6);
            let norm = ((rgb[i] - self.domain_min[i]) / span).clamp(0.0, 1.0);
            coord[i] = norm * max_idx;
        }
        let r0 = (coord[0].floor() as usize).min(n - 1);
        let g0 = (coord[1].floor() as usize).min(n - 1);
        let b0 = (coord[2].floor() as usize).min(n - 1);
        let r1 = (r0 + 1).min(n - 1);
        let g1 = (g0 + 1).min(n - 1);
        let b1 = (b0 + 1).min(n - 1);
        let fr = coord[0] - r0 as f32;
        let fg = coord[1] - g0 as f32;
        let fb = coord[2] - b0 as f32;

        let fetch = |r: usize, g: usize, b: usize| -> [f32; 3] { self.data[(b * n + g) * n + r] };
        let lerp3 = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] {
            [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ]
        };
        let c000 = fetch(r0, g0, b0);
        let c100 = fetch(r1, g0, b0);
        let c010 = fetch(r0, g1, b0);
        let c110 = fetch(r1, g1, b0);
        let c001 = fetch(r0, g0, b1);
        let c101 = fetch(r1, g0, b1);
        let c011 = fetch(r0, g1, b1);
        let c111 = fetch(r1, g1, b1);

        let c00 = lerp3(c000, c100, fr);
        let c10 = lerp3(c010, c110, fr);
        let c01 = lerp3(c001, c101, fr);
        let c11 = lerp3(c011, c111, fr);
        let c0 = lerp3(c00, c10, fg);
        let c1 = lerp3(c01, c11, fg);
        lerp3(c0, c1, fb)
    }

    /// Deterministic FNV-1a 64-bit content fingerprint for GPU upload deduplication.
    pub fn fingerprint(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |bytes: &[u8]| {
            for &b in bytes {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x1000_0000_01b3);
            }
        };
        mix(&self.size.to_le_bytes());
        for v in self.domain_min.iter().chain(self.domain_max.iter()) {
            mix(&v.to_bits().to_le_bytes());
        }
        mix(&(self.data.len() as u64).to_le_bytes());
        for entry in &self.data {
            for v in entry {
                mix(&v.to_bits().to_le_bytes());
            }
        }
        h
    }
}

fn parse_rgb_triple<'a>(mut parts: impl Iterator<Item = &'a str>) -> Result<[f32; 3], CoreError> {
    let r: f32 = parts
        .next()
        .ok_or(CoreError::OutOfBounds)?
        .parse()
        .map_err(|_| CoreError::OutOfBounds)?;
    let g: f32 = parts
        .next()
        .ok_or(CoreError::OutOfBounds)?
        .parse()
        .map_err(|_| CoreError::OutOfBounds)?;
    let b: f32 = parts
        .next()
        .ok_or(CoreError::OutOfBounds)?
        .parse()
        .map_err(|_| CoreError::OutOfBounds)?;
    if parts.next().is_some() || !r.is_finite() || !g.is_finite() || !b.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    Ok([r, g, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ar3_2_cube_lut_identity_roundtrip_and_trilinear_sampling() {
        let id = ColorGradingLut3D::identity(5).unwrap();
        let cube_text = id.to_cube_string();
        let parsed = ColorGradingLut3D::parse_cube(&cube_text).unwrap();
        assert_eq!(parsed.size, 5);
        assert_eq!(parsed.data.len(), 125);

        let sample = parsed.sample_trilinear([0.23, 0.67, 0.91]);
        assert!((sample[0] - 0.23).abs() < 1e-5);
        assert!((sample[1] - 0.67).abs() < 1e-5);
        assert!((sample[2] - 0.91).abs() < 1e-5);
    }

    #[test]
    fn ar3_2_cube_lut_parses_custom_warm_grade_and_rejects_malformed() {
        // 2x2x2 warm-shift LUT that swaps R and B channels.
        let cube = r#"
# Test .cube LUT
TITLE "Swap RB"
DOMAIN_MIN 0.0 0.0 0.0
DOMAIN_MAX 1.0 1.0 1.0
LUT_3D_SIZE 2
0.0 0.0 0.0
0.0 0.0 1.0
0.0 1.0 0.0
0.0 1.0 1.0
1.0 0.0 0.0
1.0 0.0 1.0
1.0 1.0 0.0
1.0 1.0 1.0
"#;
        let lut = ColorGradingLut3D::parse_cube(cube).unwrap();
        assert_eq!(lut.title, "Swap RB");
        let out = lut.sample_trilinear([0.8, 0.2, 0.1]);
        assert!((out[0] - 0.1).abs() < 1e-5);
        assert!((out[1] - 0.2).abs() < 1e-5);
        assert!((out[2] - 0.8).abs() < 1e-5);

        // Reject 1D LUT, wrong entry count, and inverted domain.
        assert!(ColorGradingLut3D::parse_cube("LUT_1D_SIZE 4\n0 0 0\n").is_err());
        assert!(ColorGradingLut3D::parse_cube("LUT_3D_SIZE 2\n0 0 0\n").is_err());
        assert!(ColorGradingLut3D::parse_cube(
            "LUT_3D_SIZE 2\nDOMAIN_MIN 1 1 1\nDOMAIN_MAX 0 0 0\n0 0 0\n0 0 0\n0 0 0\n0 0 0\n0 0 0\n0 0 0\n0 0 0\n0 0 0\n"
        )
        .is_err());
    }

    #[test]
    fn d03_01_parse_cube_rejects_duplicate_size_non_canonical_int_and_excess_entries() {
        let valid_rows = "0 0 0\n".repeat(8);
        // Reject duplicate LUT_3D_SIZE header.
        assert!(ColorGradingLut3D::parse_cube(&format!(
            "LUT_3D_SIZE 2\nLUT_3D_SIZE 2\n{valid_rows}"
        ))
        .is_err());
        // Reject leading plus sign and leading zeros.
        assert!(ColorGradingLut3D::parse_cube(&format!("LUT_3D_SIZE +2\n{valid_rows}")).is_err());
        assert!(ColorGradingLut3D::parse_cube(&format!("LUT_3D_SIZE 02\n{valid_rows}")).is_err());
        // Reject excess RGB entries immediately beyond size^3.
        let excess_rows = "0 0 0\n".repeat(9);
        assert!(ColorGradingLut3D::parse_cube(&format!("LUT_3D_SIZE 2\n{excess_rows}")).is_err());
    }
}
