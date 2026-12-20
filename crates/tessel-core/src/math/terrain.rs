use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

use super::nano::{ensure_finite_f32, ensure_finite_vec2, lerp_f32, MATH_EPSILON};
use super::procedural::{ease, fbm_2d, EasingKind, FbmParams, NoiseKind, SeededRng};
use super::spatial2d::closest_point_on_segment_2d;

/// Elevation classification band for terrain styling & gameplay checks (`§2.3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerrainHeightBand {
    Water,
    Beach,
    Grass,
    Cliff,
    Snow,
}

/// Elevation thresholds for [`classify_height_band`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TerrainHeightBands {
    pub water_max: f32,
    pub beach_max: f32,
    pub grass_max: f32,
    pub cliff_max: f32,
}

impl Default for TerrainHeightBands {
    fn default() -> Self {
        Self {
            water_max: 0.0,
            beach_max: 0.8,
            grass_max: 6.0,
            cliff_max: 14.0,
        }
    }
}

/// Surface frame evaluated at an `(x, z)` terrain coordinate (`§2.3`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainSurfaceSample {
    pub height: f32,
    pub normal: Vec3,
    pub slope_rad: f32,
    pub slope_deg: f32,
}

/// Walkability & step-up evaluation between two XZ terrain points (`§2.3`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkabilityResult {
    pub walkable: bool,
    pub slope_deg: f32,
    pub step_delta_y: f32,
    pub is_cliff: bool,
}

/// Sculpting brush operation supported on [`TerrainGrid`] (`§2.3`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TerrainBrushKind {
    Raise,
    Lower,
    Flatten {
        target_height: f32,
    },
    Smooth,
    Ramp {
        start_xz: Vec2,
        start_h: f32,
        end_xz: Vec2,
        end_h: f32,
    },
}

/// Headless 2D heightfield grid anchor for terrain sampling, walkability & shaping (`§2.3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerrainGrid {
    /// Minimum XZ world corner of the grid.
    pub origin_xz: Vec2,
    /// Total XZ world span `(width, depth)`.
    pub size_xz: Vec2,
    pub cols: usize,
    pub rows: usize,
    /// Row-major height values (`rows * cols`).
    pub heights: Vec<f32>,
}

impl TerrainGrid {
    /// Creates a flat terrain heightfield of dimensions `cols x rows` (`>= 2 x 2`).
    pub fn new(
        origin_xz: Vec2,
        size_xz: Vec2,
        cols: usize,
        rows: usize,
        initial_height: f32,
    ) -> Result<Self, CoreError> {
        ensure_finite_vec2(origin_xz)?;
        ensure_finite_vec2(size_xz)?;
        ensure_finite_f32(initial_height)?;
        if cols < 2 || rows < 2 || size_xz.x <= MATH_EPSILON || size_xz.y <= MATH_EPSILON {
            return Err(CoreError::OutOfBounds);
        }
        let total = cols.checked_mul(rows).ok_or(CoreError::OutOfBounds)?;
        Ok(Self {
            origin_xz,
            size_xz,
            cols,
            rows,
            heights: vec![initial_height; total],
        })
    }

    /// Creates a validated terrain grid from an existing height buffer.
    pub fn from_heights(
        origin_xz: Vec2,
        size_xz: Vec2,
        cols: usize,
        rows: usize,
        heights: Vec<f32>,
    ) -> Result<Self, CoreError> {
        ensure_finite_vec2(origin_xz)?;
        ensure_finite_vec2(size_xz)?;
        if cols < 2
            || rows < 2
            || size_xz.x <= MATH_EPSILON
            || size_xz.y <= MATH_EPSILON
            || heights.len() != cols.saturating_mul(rows)
            || heights.iter().any(|h| !h.is_finite())
        {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            origin_xz,
            size_xz,
            cols,
            rows,
            heights,
        })
    }

    /// Generates a deterministic terrain grid using 2D `fBM` noise.
    pub fn from_fbm(
        origin_xz: Vec2,
        size_xz: Vec2,
        cols: usize,
        rows: usize,
        height_scale: f32,
        fbm: FbmParams,
        kind: NoiseKind,
    ) -> Result<Self, CoreError> {
        ensure_finite_f32(height_scale)?;
        let mut grid = Self::new(origin_xz, size_xz, cols, rows, 0.0)?;
        for r in 0..rows {
            let v = r as f32 / (rows - 1) as f32;
            let z = origin_xz.y + v * size_xz.y;
            for c in 0..cols {
                let u = c as f32 / (cols - 1) as f32;
                let x = origin_xz.x + u * size_xz.x;
                grid.heights[r * cols + c] = fbm_2d(Vec2::new(x, z), fbm, kind) * height_scale;
            }
        }
        Ok(grid)
    }

    #[inline]
    pub fn cell_spacing(&self) -> Vec2 {
        Vec2::new(
            self.size_xz.x / (self.cols - 1) as f32,
            self.size_xz.y / (self.rows - 1) as f32,
        )
    }

    #[inline]
    fn grid_coords(&self, x: f32, z: f32) -> (f32, f32) {
        let u = ((x - self.origin_xz.x) / self.size_xz.x).clamp(0.0, 1.0);
        let v = ((z - self.origin_xz.y) / self.size_xz.y).clamp(0.0, 1.0);
        (u * (self.cols - 1) as f32, v * (self.rows - 1) as f32)
    }

    #[inline]
    fn height_clamped(&self, col: isize, row: isize) -> f32 {
        let c = col.clamp(0, (self.cols - 1) as isize) as usize;
        let r = row.clamp(0, (self.rows - 1) as isize) as usize;
        self.heights[r * self.cols + c]
    }

    /// Samples world height at `(x, z)` using bilinear interpolation (clamped at edges).
    pub fn sample_height_bilinear(&self, x: f32, z: f32) -> f32 {
        if !x.is_finite() || !z.is_finite() {
            return 0.0;
        }
        let (gx, gz) = self.grid_coords(x, z);
        let c0 = (gx.floor() as isize).clamp(0, (self.cols - 1) as isize);
        let r0 = (gz.floor() as isize).clamp(0, (self.rows - 1) as isize);
        let tx = gx - c0 as f32;
        let tz = gz - r0 as f32;

        let h00 = self.height_clamped(c0, r0);
        let h10 = self.height_clamped(c0 + 1, r0);
        let h01 = self.height_clamped(c0, r0 + 1);
        let h11 = self.height_clamped(c0 + 1, r0 + 1);

        let a = lerp_f32(h00, h10, tx);
        let b = lerp_f32(h01, h11, tx);
        lerp_f32(a, b, tz)
    }

    /// Samples world height at `(x, z)` using smooth Catmull-Rom bicubic interpolation.
    pub fn sample_height_bicubic(&self, x: f32, z: f32) -> f32 {
        if !x.is_finite() || !z.is_finite() {
            return 0.0;
        }
        let (gx, gz) = self.grid_coords(x, z);
        let c1 = gx.floor() as isize;
        let r1 = gz.floor() as isize;
        let tx = gx - c1 as f32;
        let tz = gz - r1 as f32;

        let cubic = |p0: f32, p1: f32, p2: f32, p3: f32, t: f32| -> f32 {
            let t2 = t * t;
            let t3 = t2 * t;
            0.5 * ((2.0 * p1)
                + (-p0 + p2) * t
                + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
        };

        let mut rows_val = [0.0_f32; 4];
        for (idx, dr) in (-1..=2).enumerate() {
            rows_val[idx] = cubic(
                self.height_clamped(c1 - 1, r1 + dr),
                self.height_clamped(c1, r1 + dr),
                self.height_clamped(c1 + 1, r1 + dr),
                self.height_clamped(c1 + 2, r1 + dr),
                tx,
            );
        }
        cubic(rows_val[0], rows_val[1], rows_val[2], rows_val[3], tz)
    }

    /// Samples unit surface normal (`+Y` up) at `(x, z)` via central finite differences in the
    /// interior and exact one-sided differences along grid boundaries.
    pub fn sample_normal(&self, x: f32, z: f32) -> Vec3 {
        if !x.is_finite() || !z.is_finite() {
            return Vec3::Y;
        }
        let spacing = self.cell_spacing();
        let dx = spacing.x.max(1e-3) * 0.5;
        let dz = spacing.y.max(1e-3) * 0.5;
        let x_min = self.origin_xz.x;
        let x_max = self.origin_xz.x + self.size_xz.x;
        let z_min = self.origin_xz.y;
        let z_max = self.origin_xz.y + self.size_xz.y;
        let xc = x.clamp(x_min, x_max);
        let zc = z.clamp(z_min, z_max);

        let xl = (xc - dx).max(x_min);
        let xr = (xc + dx).min(x_max);
        let zd = (zc - dz).max(z_min);
        let zu = (zc + dz).min(z_max);

        let span_x = (xr - xl).max(1e-5);
        let span_z = (zu - zd).max(1e-5);
        let hl = self.sample_height_bilinear(xl, zc);
        let hr = self.sample_height_bilinear(xr, zc);
        let hd = self.sample_height_bilinear(xc, zd);
        let hu = self.sample_height_bilinear(xc, zu);
        let dh_dx = (hr - hl) / span_x;
        let dh_dz = (hu - hd) / span_z;
        Vec3::new(-dh_dx, 1.0, -dh_dz).normalize_or_zero()
    }

    /// Samples height, normal, and slope angles at `(x, z)`.
    pub fn sample_surface_frame(&self, x: f32, z: f32) -> TerrainSurfaceSample {
        let height = self.sample_height_bilinear(x, z);
        let normal = self.sample_normal(x, z);
        let cos_theta = normal.y.clamp(-1.0, 1.0);
        let slope_rad = cos_theta.acos();
        TerrainSurfaceSample {
            height,
            normal,
            slope_rad,
            slope_deg: slope_rad.to_degrees(),
        }
    }

    /// Evaluates walkability and cliff/step-up rules along the segment from `from_xz` to `to_xz`,
    /// checking intermediate terrain obstacles as well as steep vertical drops.
    pub fn check_walkability(
        &self,
        from_xz: Vec2,
        to_xz: Vec2,
        max_slope_deg: f32,
        max_step_up: f32,
    ) -> Result<WalkabilityResult, CoreError> {
        ensure_finite_vec2(from_xz)?;
        ensure_finite_vec2(to_xz)?;
        ensure_finite_f32(max_slope_deg)?;
        ensure_finite_f32(max_step_up)?;
        if max_slope_deg < 0.0 || max_step_up < 0.0 {
            return Err(CoreError::OutOfBounds);
        }
        let h_from = self.sample_height_bilinear(from_xz.x, from_xz.y);
        let to_sample = self.sample_surface_frame(to_xz.x, to_xz.y);
        let step_delta_y = to_sample.height - h_from;

        let horiz_dist = from_xz.distance(to_xz);
        let spacing = self.cell_spacing();
        let min_step = (spacing.x.min(spacing.y) * 0.5).max(1e-3);
        let sub_steps = if horiz_dist > min_step {
            ((horiz_dist / min_step).ceil() as usize).clamp(1, 64)
        } else {
            1
        };

        let mut max_slope_seen = to_sample.slope_deg;
        let mut exceeds_step_up = step_delta_y > max_step_up;
        let mut prev_h = h_from;
        let sub_horiz = horiz_dist / sub_steps as f32;

        for s in 1..=sub_steps {
            let t = s as f32 / sub_steps as f32;
            let p = from_xz.lerp(to_xz, t);
            let sample = self.sample_surface_frame(p.x, p.y);
            let dh = sample.height - prev_h;
            if dh > max_step_up {
                exceeds_step_up = true;
            }
            max_slope_seen = max_slope_seen.max(sample.slope_deg);
            if sub_horiz > MATH_EPSILON {
                let seg_slope_deg = dh.abs().atan2(sub_horiz).to_degrees();
                max_slope_seen = max_slope_seen.max(seg_slope_deg);
            }
            prev_h = sample.height;
        }

        let is_cliff = max_slope_seen > max_slope_deg;
        let walkable = !is_cliff && !exceeds_step_up;
        Ok(WalkabilityResult {
            walkable,
            slope_deg: max_slope_seen,
            step_delta_y,
            is_cliff,
        })
    }

    /// Applies a falloff sculpting brush centered at `center_xz` (`§2.3`).
    pub fn apply_brush(
        &mut self,
        center_xz: Vec2,
        radius: f32,
        strength: f32,
        falloff: EasingKind,
        kind: TerrainBrushKind,
    ) -> Result<usize, CoreError> {
        ensure_finite_vec2(center_xz)?;
        ensure_finite_f32(radius)?;
        ensure_finite_f32(strength)?;
        if radius <= MATH_EPSILON {
            return Err(CoreError::OutOfBounds);
        }
        match kind {
            TerrainBrushKind::Flatten { target_height } => {
                ensure_finite_f32(target_height)?;
            }
            TerrainBrushKind::Ramp {
                start_xz,
                start_h,
                end_xz,
                end_h,
            } => {
                ensure_finite_vec2(start_xz)?;
                ensure_finite_vec2(end_xz)?;
                ensure_finite_f32(start_h)?;
                ensure_finite_f32(end_h)?;
            }
            TerrainBrushKind::Raise | TerrainBrushKind::Lower | TerrainBrushKind::Smooth => {}
        }
        let snapshot = matches!(kind, TerrainBrushKind::Smooth).then(|| self.heights.clone());
        let spacing = self.cell_spacing();
        let mut modified = 0usize;

        for r in 0..self.rows {
            let z = self.origin_xz.y + r as f32 * spacing.y;
            for c in 0..self.cols {
                let x = self.origin_xz.x + c as f32 * spacing.x;
                let p = Vec2::new(x, z);
                let dist = p.distance(center_xz);
                if dist > radius {
                    continue;
                }
                let w = ease(falloff, 1.0 - dist / radius) * strength.clamp(0.0, 1.0);
                if w <= MATH_EPSILON {
                    continue;
                }
                let idx = r * self.cols + c;
                match kind {
                    TerrainBrushKind::Raise => self.heights[idx] += w,
                    TerrainBrushKind::Lower => self.heights[idx] -= w,
                    TerrainBrushKind::Flatten { target_height } => {
                        ensure_finite_f32(target_height)?;
                        self.heights[idx] = lerp_f32(self.heights[idx], target_height, w);
                    }
                    TerrainBrushKind::Smooth => {
                        if let Some(ref src) = snapshot {
                            let mut sum = 0.0_f32;
                            let mut cnt = 0usize;
                            for dr in -1_isize..=1 {
                                for dc in -1_isize..=1 {
                                    let rr = (r as isize + dr).clamp(0, (self.rows - 1) as isize)
                                        as usize;
                                    let cc = (c as isize + dc).clamp(0, (self.cols - 1) as isize)
                                        as usize;
                                    sum += src[rr * self.cols + cc];
                                    cnt += 1;
                                }
                            }
                            let avg = sum / cnt as f32;
                            self.heights[idx] = lerp_f32(self.heights[idx], avg, w);
                        }
                    }
                    TerrainBrushKind::Ramp {
                        start_xz,
                        start_h,
                        end_xz,
                        end_h,
                    } => {
                        let seg = end_xz - start_xz;
                        let len_sq = seg.length_squared();
                        let t = if len_sq > MATH_EPSILON {
                            ((p - start_xz).dot(seg) / len_sq).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let ramp_h = lerp_f32(start_h, end_h, t);
                        self.heights[idx] = lerp_f32(self.heights[idx], ramp_h, w);
                    }
                }
                modified += 1;
            }
        }
        Ok(modified)
    }

    /// Applies terrace / step quantization across the terrain (`sharpness in 0..=1`, `1.0` = hard steps).
    pub fn quantize_terraces(&mut self, step_height: f32, sharpness: f32) -> Result<(), CoreError> {
        ensure_finite_f32(step_height)?;
        ensure_finite_f32(sharpness)?;
        if step_height <= MATH_EPSILON {
            return Err(CoreError::OutOfBounds);
        }
        let s = sharpness.clamp(0.0, 1.0);
        for h in &mut self.heights {
            let quantized = (*h / step_height).round() * step_height;
            *h = lerp_f32(*h, quantized, s);
        }
        Ok(())
    }

    /// Flattens terrain smoothly along a 3D spline (e.g. roads or rivers) using its `(x, y, z)` profile.
    pub fn flatten_along_spline(
        &mut self,
        spline_points: &[Vec3],
        half_width: f32,
        blend_margin: f32,
    ) -> Result<usize, CoreError> {
        if spline_points.len() < 2
            || spline_points.iter().any(|p| !p.is_finite())
            || !half_width.is_finite()
            || half_width < 0.0
            || !blend_margin.is_finite()
            || blend_margin < 0.0
        {
            return Err(CoreError::OutOfBounds);
        }
        let outer = half_width + blend_margin;
        let spacing = self.cell_spacing();
        let mut modified = 0usize;

        for r in 0..self.rows {
            let z = self.origin_xz.y + r as f32 * spacing.y;
            for c in 0..self.cols {
                let x = self.origin_xz.x + c as f32 * spacing.x;
                let p = Vec2::new(x, z);

                let mut best_dist = f32::INFINITY;
                let mut best_y = 0.0_f32;
                for seg in spline_points.windows(2) {
                    let a2 = Vec2::new(seg[0].x, seg[0].z);
                    let b2 = Vec2::new(seg[1].x, seg[1].z);
                    let cp = closest_point_on_segment_2d(p, a2, b2);
                    let d = p.distance(cp);
                    if d < best_dist {
                        best_dist = d;
                        let ab = b2 - a2;
                        let t = if ab.length_squared() > MATH_EPSILON {
                            ((cp - a2).dot(ab) / ab.length_squared()).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        best_y = lerp_f32(seg[0].y, seg[1].y, t);
                    }
                }

                if best_dist <= half_width {
                    self.heights[r * self.cols + c] = best_y;
                    modified += 1;
                } else if best_dist < outer && blend_margin > MATH_EPSILON {
                    let t = (best_dist - half_width) / blend_margin;
                    let w = 1.0 - ease(EasingKind::SmoothStep, t);
                    let idx = r * self.cols + c;
                    self.heights[idx] = lerp_f32(self.heights[idx], best_y, w);
                    modified += 1;
                }
            }
        }
        Ok(modified)
    }

    /// Runs lightweight deterministic thermal talus erosion (`§2.3`).
    pub fn apply_thermal_erosion(
        &mut self,
        iterations: u32,
        talus_angle_deg: f32,
        rate: f32,
    ) -> Result<(), CoreError> {
        ensure_finite_f32(talus_angle_deg)?;
        ensure_finite_f32(rate)?;
        if !(1.0..=89.0).contains(&talus_angle_deg) {
            return Err(CoreError::OutOfBounds);
        }
        let spacing = self.cell_spacing();
        let avg_spacing = (spacing.x + spacing.y) * 0.5;
        let talus = talus_angle_deg.to_radians().tan() * avg_spacing;
        let rate = rate.clamp(0.01, 0.5);
        let mut delta = vec![0.0_f32; self.heights.len()];

        for _ in 0..iterations.min(256) {
            delta.fill(0.0);
            for r in 0..self.rows {
                for c in 0..self.cols {
                    let idx = r * self.cols + c;
                    let h = self.heights[idx];
                    let mut max_diff = 0.0_f32;
                    let mut total_excess = 0.0_f32;
                    let mut nbrs = [(0usize, 0.0_f32); 4];
                    let mut n_cnt = 0usize;
                    for (dc, dr) in [(-1_isize, 0_isize), (1, 0), (0, -1), (0, 1)] {
                        let nc = c as isize + dc;
                        let nr = r as isize + dr;
                        if nc >= 0 && nc < self.cols as isize && nr >= 0 && nr < self.rows as isize
                        {
                            let nidx = nr as usize * self.cols + nc as usize;
                            let diff = h - self.heights[nidx];
                            if diff > talus {
                                max_diff = max_diff.max(diff);
                                total_excess += diff - talus;
                                nbrs[n_cnt] = (nidx, diff - talus);
                                n_cnt += 1;
                            }
                        }
                    }
                    if total_excess > MATH_EPSILON {
                        let move_amt = rate * (max_diff - talus);
                        delta[idx] -= move_amt;
                        for &(nidx, ex) in &nbrs[..n_cnt] {
                            delta[nidx] += move_amt * (ex / total_excess);
                        }
                    }
                }
            }
            for (h, d) in self.heights.iter_mut().zip(delta.iter()) {
                *h += *d;
            }
        }
        Ok(())
    }

    /// Runs lightweight seed-deterministic droplet hydraulic erosion (`§2.3`).
    pub fn apply_hydraulic_erosion(
        &mut self,
        droplets: u32,
        seed: u64,
        inertia: f32,
        sediment_capacity: f32,
        erode_speed: f32,
        deposit_speed: f32,
    ) -> Result<(), CoreError> {
        ensure_finite_f32(inertia)?;
        ensure_finite_f32(sediment_capacity)?;
        ensure_finite_f32(erode_speed)?;
        ensure_finite_f32(deposit_speed)?;
        let inertia = inertia.clamp(0.0, 0.99);
        let cap_mult = sediment_capacity.clamp(0.1, 16.0);
        let erode_rate = erode_speed.clamp(0.01, 1.0);
        let deposit_rate = deposit_speed.clamp(0.01, 1.0);
        let mut rng = SeededRng::new(seed);
        let spacing = self.cell_spacing();

        for _ in 0..droplets.min(20_000) {
            let mut gx = rng.range_f32(0.0, (self.cols - 1) as f32);
            let mut gz = rng.range_f32(0.0, (self.rows - 1) as f32);
            let mut dir = Vec2::ZERO;
            let mut speed = 1.0_f32;
            let mut water = 1.0_f32;
            let mut sediment = 0.0_f32;

            for _step in 0..32 {
                let c0 = (gx.floor() as usize).min(self.cols - 2);
                let r0 = (gz.floor() as usize).min(self.rows - 2);
                let tx = (gx - c0 as f32).clamp(0.0, 1.0);
                let tz = (gz - r0 as f32).clamp(0.0, 1.0);

                let i00 = r0 * self.cols + c0;
                let i10 = i00 + 1;
                let i01 = i00 + self.cols;
                let i11 = i01 + 1;

                let h00 = self.heights[i00];
                let h10 = self.heights[i10];
                let h01 = self.heights[i01];
                let h11 = self.heights[i11];

                let grad_x = ((h10 - h00) * (1.0 - tz) + (h11 - h01) * tz) / spacing.x.max(1e-3);
                let grad_z = ((h01 - h00) * (1.0 - tx) + (h11 - h10) * tx) / spacing.y.max(1e-3);
                let h_old = lerp_f32(lerp_f32(h00, h10, tx), lerp_f32(h01, h11, tx), tz);

                dir = dir * inertia - Vec2::new(grad_x, grad_z) * (1.0 - inertia);
                if dir.length_squared() <= 1e-8 {
                    break;
                }
                dir = dir.normalize();
                let step_world = spacing.x.min(spacing.y).max(1e-3);
                gx += (dir.x * step_world) / spacing.x.max(1e-3);
                gz += (dir.y * step_world) / spacing.y.max(1e-3);
                if gx < 0.0
                    || gz < 0.0
                    || gx > (self.cols - 1) as f32
                    || gz > (self.rows - 1) as f32
                {
                    break;
                }

                let wx = self.origin_xz.x + (gx / (self.cols - 1) as f32) * self.size_xz.x;
                let wz = self.origin_xz.y + (gz / (self.rows - 1) as f32) * self.size_xz.y;
                let h_new = self.sample_height_bilinear(wx, wz);
                let dh = h_new - h_old;
                let cap = (-dh).max(0.01) * speed * water * cap_mult;

                let w00 = (1.0 - tx) * (1.0 - tz);
                let w10 = tx * (1.0 - tz);
                let w01 = (1.0 - tx) * tz;
                let w11 = tx * tz;

                if sediment > cap || dh > 0.0 {
                    let dep = if dh > 0.0 {
                        dh.min(sediment)
                    } else {
                        (sediment - cap) * deposit_rate
                    };
                    sediment -= dep;
                    self.heights[i00] += dep * w00;
                    self.heights[i10] += dep * w10;
                    self.heights[i01] += dep * w01;
                    self.heights[i11] += dep * w11;
                } else {
                    let er = ((cap - sediment) * erode_rate).min(-dh);
                    sediment += er;
                    self.heights[i00] -= er * w00;
                    self.heights[i10] -= er * w10;
                    self.heights[i01] -= er * w01;
                    self.heights[i11] -= er * w11;
                }

                speed = (speed * speed + (-dh) * 4.0).max(0.01).sqrt();
                water *= 0.95;
            }
        }
        Ok(())
    }
}

/// Classifies `height` into a standard [`TerrainHeightBand`] (`§2.3`).
#[inline]
pub fn classify_height_band(height: f32, bands: &TerrainHeightBands) -> TerrainHeightBand {
    if height <= bands.water_max {
        TerrainHeightBand::Water
    } else if height <= bands.beach_max {
        TerrainHeightBand::Beach
    } else if height <= bands.grass_max {
        TerrainHeightBand::Grass
    } else if height <= bands.cliff_max {
        TerrainHeightBand::Cliff
    } else {
        TerrainHeightBand::Snow
    }
}
