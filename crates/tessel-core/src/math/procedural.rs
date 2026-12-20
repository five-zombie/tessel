use std::f32::consts::PI;

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

use super::nano::{lerp_f32, smootherstep, smoothstep, MATH_EPSILON};

/// Deterministic SplitMix64 PRNG for headless procedural math (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeededRng(u64);

impl SeededRng {
    /// Initializes a deterministic RNG stream from `seed`.
    #[inline]
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    /// Generates the next 64-bit unsigned integer.
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform float in `[0.0, 1.0)`.
    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        let bits = (self.next_u64() >> 40) as u32;
        (bits as f32) * (1.0 / ((1u32 << 24) as f32))
    }

    /// Uniform float in `[-1.0, 1.0]`.
    #[inline]
    pub fn next_signed_f32(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }

    /// Uniform float in `[min, max)` (swaps if `min > max`).
    #[inline]
    pub fn range_f32(&mut self, min: f32, max: f32) -> f32 {
        let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
        lo + (hi - lo) * self.next_f32()
    }

    /// Uniform integer in `0..upper` (`0` when `upper == 0`).
    #[inline]
    pub fn next_usize(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            return 0;
        }
        (self.next_u64() as usize) % upper
    }
}

/// Deterministic 2D integer lattice hash returning a `u32`.
#[inline]
pub fn hash_2d(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x27D4_EB2D);
    h ^= (y as u32).wrapping_mul(0x1656_67B1);
    h ^= seed.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h
}

/// Deterministic 3D integer lattice hash returning a `u32`.
#[inline]
pub fn hash_3d(x: i32, y: i32, z: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x27D4_EB2D);
    h ^= (y as u32).wrapping_mul(0x1656_67B1);
    h ^= (z as u32).wrapping_mul(0x9E37_79B9);
    h ^= seed.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h
}

#[inline]
fn hash_to_unit_f32(h: u32) -> f32 {
    ((h >> 8) as f32) * (1.0 / ((1u32 << 24) as f32))
}

/// Standard easing functions for animation curves, falloffs, and spline timing (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EasingKind {
    #[default]
    Linear,
    InQuad,
    OutQuad,
    InOutQuad,
    InCubic,
    OutCubic,
    InOutCubic,
    InSine,
    OutSine,
    InOutSine,
    InExpo,
    OutExpo,
    SmoothStep,
    SmootherStep,
}

/// Evaluates `kind` on `t` clamped to `[0.0, 1.0]`.
pub fn ease(kind: EasingKind, t: f32) -> f32 {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    match kind {
        EasingKind::Linear => t,
        EasingKind::InQuad => t * t,
        EasingKind::OutQuad => 1.0 - (1.0 - t) * (1.0 - t),
        EasingKind::InOutQuad => {
            if t < 0.5 {
                2.0 * t * t
            } else {
                1.0 - (-2.0 * t + 2.0).powi(2) * 0.5
            }
        }
        EasingKind::InCubic => t * t * t,
        EasingKind::OutCubic => 1.0 - (1.0 - t).powi(3),
        EasingKind::InOutCubic => {
            if t < 0.5 {
                4.0 * t * t * t
            } else {
                1.0 - (-2.0 * t + 2.0).powi(3) * 0.5
            }
        }
        EasingKind::InSine => 1.0 - (t * PI * 0.5).cos(),
        EasingKind::OutSine => (t * PI * 0.5).sin(),
        EasingKind::InOutSine => -((PI * t).cos() - 1.0) * 0.5,
        EasingKind::InExpo => {
            if t <= 0.0 {
                0.0
            } else {
                2.0_f32.powf(10.0 * t - 10.0)
            }
        }
        EasingKind::OutExpo => {
            if t >= 1.0 {
                1.0
            } else {
                1.0 - 2.0_f32.powf(-10.0 * t)
            }
        }
        EasingKind::SmoothStep => smoothstep(0.0, 1.0, t),
        EasingKind::SmootherStep => smootherstep(0.0, 1.0, t),
    }
}

/// Evaluates a quadratic Bezier curve at parameter `t in [0, 1]`.
#[inline]
pub fn eval_quadratic_bezier(p0: Vec3, p1: Vec3, p2: Vec3, t: f32) -> Vec3 {
    let t = t.clamp(0.0, 1.0);
    let u = 1.0 - t;
    p0 * (u * u) + p1 * (2.0 * u * t) + p2 * (t * t)
}

/// Evaluates the first derivative (unnormalized tangent) of a quadratic Bezier at `t`.
#[inline]
pub fn eval_quadratic_bezier_tangent(p0: Vec3, p1: Vec3, p2: Vec3, t: f32) -> Vec3 {
    let t = t.clamp(0.0, 1.0);
    (p1 - p0) * (2.0 * (1.0 - t)) + (p2 - p1) * (2.0 * t)
}

/// Evaluates a cubic Bezier curve at parameter `t in [0, 1]`.
#[inline]
pub fn eval_cubic_bezier(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, t: f32) -> Vec3 {
    let t = t.clamp(0.0, 1.0);
    let u = 1.0 - t;
    let u2 = u * u;
    let t2 = t * t;
    p0 * (u2 * u) + p1 * (3.0 * u2 * t) + p2 * (3.0 * u * t2) + p3 * (t2 * t)
}

/// Evaluates the first derivative (unnormalized tangent) of a cubic Bezier at `t`.
#[inline]
pub fn eval_cubic_bezier_tangent(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, t: f32) -> Vec3 {
    let t = t.clamp(0.0, 1.0);
    let u = 1.0 - t;
    (p1 - p0) * (3.0 * u * u) + (p2 - p1) * (6.0 * u * t) + (p3 - p2) * (3.0 * t * t)
}

/// Evaluates a Catmull-Rom spline segment between `p1` and `p2` using `p0`/`p3` as neighbors.
///
/// `alpha`: `0.0` = uniform, `0.5` = centripetal (recommended, avoids cusps), `1.0` = chordal.
pub fn eval_catmull_rom(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, t: f32, alpha: f32) -> Vec3 {
    let t = t.clamp(0.0, 1.0);
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= MATH_EPSILON {
        let t2 = t * t;
        let t3 = t2 * t;
        return 0.5
            * ((2.0 * p1)
                + (-p0 + p2) * t
                + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
    }

    let step = |a: Vec3, b: Vec3| -> f32 { a.distance(b).powf(alpha).max(1e-4) };
    let t0 = 0.0_f32;
    let t1 = t0 + step(p0, p1);
    let t2 = t1 + step(p1, p2);
    let t3 = t2 + step(p2, p3);
    let u = lerp_f32(t1, t2, t);

    let a1 = p0 * ((t1 - u) / (t1 - t0)) + p1 * ((u - t0) / (t1 - t0));
    let a2 = p1 * ((t2 - u) / (t2 - t1)) + p2 * ((u - t1) / (t2 - t1));
    let a3 = p2 * ((t3 - u) / (t3 - t2)) + p3 * ((u - t2) / (t3 - t2));

    let b1 = a1 * ((t2 - u) / (t2 - t0)) + a2 * ((u - t0) / (t2 - t0));
    let b2 = a2 * ((t3 - u) / (t3 - t1)) + a3 * ((u - t1) / (t3 - t1));

    b1 * ((t2 - u) / (t2 - t1)) + b2 * ((u - t1) / (t2 - t1))
}

/// Samples a Catmull-Rom spline across `points` (`>= 2`), supporting open or closed loops.
pub fn sample_catmull_rom_chain(
    points: &[Vec3],
    samples_per_segment: usize,
    closed: bool,
    alpha: f32,
) -> Result<Vec<Vec3>, CoreError> {
    if points.len() < 2 || samples_per_segment == 0 || points.iter().any(|p| !p.is_finite()) {
        return Err(CoreError::OutOfBounds);
    }
    let segs = if closed {
        points.len()
    } else {
        points.len() - 1
    };
    let n = points.len();
    let mut out = Vec::with_capacity(segs * samples_per_segment + 1);

    for s in 0..segs {
        let (p0, p1, p2, p3) = if closed {
            (
                points[(s + n - 1) % n],
                points[s],
                points[(s + 1) % n],
                points[(s + 2) % n],
            )
        } else {
            let i1 = s;
            let i2 = s + 1;
            let p1 = points[i1];
            let p2 = points[i2];
            let p0 = if i1 == 0 {
                p1 + (p1 - p2)
            } else {
                points[i1 - 1]
            };
            let p3 = if i2 + 1 >= n {
                p2 + (p2 - p1)
            } else {
                points[i2 + 1]
            };
            (p0, p1, p2, p3)
        };
        for k in 0..samples_per_segment {
            let t = k as f32 / samples_per_segment as f32;
            out.push(eval_catmull_rom(p0, p1, p2, p3, t, alpha));
        }
    }
    if closed {
        out.push(points[0]);
    } else {
        out.push(points[n - 1]);
    }
    Ok(out)
}

/// Distance metric for Worley / Voronoi cellular noise (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorleyMetric {
    #[default]
    Euclidean,
    Manhattan,
    Chebyshev,
}

/// Worley cellular noise sample containing nearest feature distance `f1`, second-nearest `f2`,
/// and cell boundary distance `edge = f2 - f1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorleySample {
    pub f1: f32,
    pub f2: f32,
    pub edge: f32,
    pub cell_id: u32,
}

/// Noise family selector for multi-octave `fBM` evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoiseKind {
    Value,
    #[default]
    Simplex,
    WorleyF1,
    WorleyEdge,
}

/// Parameters controlling fractional Brownian motion (`fBM`) evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FbmParams {
    pub octaves: u32,
    pub frequency: f32,
    pub lacunarity: f32,
    pub persistence: f32,
    pub seed: u32,
}

impl Default for FbmParams {
    fn default() -> Self {
        Self {
            octaves: 4,
            frequency: 1.0,
            lacunarity: 2.0,
            persistence: 0.5,
            seed: 0,
        }
    }
}

/// 2D Value noise in `[-1.0, 1.0]`.
pub fn value_noise_2d(p: Vec2, seed: u32) -> f32 {
    if !p.is_finite() {
        return 0.0;
    }
    let xi = p.x.floor() as i32;
    let yi = p.y.floor() as i32;
    let fx = p.x - xi as f32;
    let fy = p.y - yi as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);

    let v00 = hash_to_unit_f32(hash_2d(xi, yi, seed));
    let v10 = hash_to_unit_f32(hash_2d(xi.wrapping_add(1), yi, seed));
    let v01 = hash_to_unit_f32(hash_2d(xi, yi.wrapping_add(1), seed));
    let v11 = hash_to_unit_f32(hash_2d(xi.wrapping_add(1), yi.wrapping_add(1), seed));

    let x0 = lerp_f32(v00, v10, ux);
    let x1 = lerp_f32(v01, v11, ux);
    (lerp_f32(x0, x1, uy) * 2.0 - 1.0).clamp(-1.0, 1.0)
}

/// 3D Value noise in `[-1.0, 1.0]`.
pub fn value_noise_3d(p: Vec3, seed: u32) -> f32 {
    if !p.is_finite() {
        return 0.0;
    }
    let xi = p.x.floor() as i32;
    let yi = p.y.floor() as i32;
    let zi = p.z.floor() as i32;
    let fx = p.x - xi as f32;
    let fy = p.y - yi as f32;
    let fz = p.z - zi as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let uz = fz * fz * (3.0 - 2.0 * fz);

    let c000 = hash_to_unit_f32(hash_3d(xi, yi, zi, seed));
    let c100 = hash_to_unit_f32(hash_3d(xi.wrapping_add(1), yi, zi, seed));
    let c010 = hash_to_unit_f32(hash_3d(xi, yi.wrapping_add(1), zi, seed));
    let c110 = hash_to_unit_f32(hash_3d(xi.wrapping_add(1), yi.wrapping_add(1), zi, seed));
    let c001 = hash_to_unit_f32(hash_3d(xi, yi, zi.wrapping_add(1), seed));
    let c101 = hash_to_unit_f32(hash_3d(xi.wrapping_add(1), yi, zi.wrapping_add(1), seed));
    let c011 = hash_to_unit_f32(hash_3d(xi, yi.wrapping_add(1), zi.wrapping_add(1), seed));
    let c111 = hash_to_unit_f32(hash_3d(
        xi.wrapping_add(1),
        yi.wrapping_add(1),
        zi.wrapping_add(1),
        seed,
    ));

    let x00 = lerp_f32(c000, c100, ux);
    let x10 = lerp_f32(c010, c110, ux);
    let x01 = lerp_f32(c001, c101, ux);
    let x11 = lerp_f32(c011, c111, ux);
    let y0 = lerp_f32(x00, x10, uy);
    let y1 = lerp_f32(x01, x11, uy);
    (lerp_f32(y0, y1, uz) * 2.0 - 1.0).clamp(-1.0, 1.0)
}

const GRAD2: [[f32; 2]; 8] = [
    [1.0, 0.0],
    [-1.0, 0.0],
    [0.0, 1.0],
    [0.0, -1.0],
    [0.70710677, 0.70710677],
    [-0.70710677, 0.70710677],
    [0.70710677, -0.70710677],
    [-0.70710677, -0.70710677],
];

const GRAD3: [[f32; 3]; 12] = [
    [1.0, 1.0, 0.0],
    [-1.0, 1.0, 0.0],
    [1.0, -1.0, 0.0],
    [-1.0, -1.0, 0.0],
    [1.0, 0.0, 1.0],
    [-1.0, 0.0, 1.0],
    [1.0, 0.0, -1.0],
    [-1.0, 0.0, -1.0],
    [0.0, 1.0, 1.0],
    [0.0, -1.0, 1.0],
    [0.0, 1.0, -1.0],
    [0.0, -1.0, -1.0],
];

/// 2D Simplex gradient noise in `[-1.0, 1.0]`.
pub fn simplex_noise_2d(p: Vec2, seed: u32) -> f32 {
    if !p.is_finite() {
        return 0.0;
    }
    const F2: f32 = 0.366_025_42; // (sqrt(3) - 1) / 2
    const G2: f32 = 0.211_324_87; // (3 - sqrt(3)) / 6

    let s = (p.x + p.y) * F2;
    let i = (p.x + s).floor() as i32;
    let j = (p.y + s).floor() as i32;

    let t = ((i + j) as f32) * G2;
    let x0 = p.x - ((i as f32) - t);
    let y0 = p.y - ((j as f32) - t);

    let (i1, j1) = if x0 > y0 { (1, 0) } else { (0, 1) };
    let x1 = x0 - (i1 as f32) + G2;
    let y1 = y0 - (j1 as f32) + G2;
    let x2 = x0 - 1.0 + 2.0 * G2;
    let y2 = y0 - 1.0 + 2.0 * G2;

    let contrib = |gx: i32, gy: i32, x: f32, y: f32| -> f32 {
        let mut t0 = 0.5 - x * x - y * y;
        if t0 < 0.0 {
            0.0
        } else {
            t0 *= t0;
            let g = GRAD2[(hash_2d(gx, gy, seed) as usize) % GRAD2.len()];
            t0 * t0 * (g[0] * x + g[1] * y)
        }
    };

    let n0 = contrib(i, j, x0, y0);
    let n1 = contrib(i.wrapping_add(i1), j.wrapping_add(j1), x1, y1);
    let n2 = contrib(i.wrapping_add(1), j.wrapping_add(1), x2, y2);
    (70.0 * (n0 + n1 + n2)).clamp(-1.0, 1.0)
}

/// 3D Simplex gradient noise in `[-1.0, 1.0]`.
pub fn simplex_noise_3d(p: Vec3, seed: u32) -> f32 {
    if !p.is_finite() {
        return 0.0;
    }
    const F3: f32 = 1.0 / 3.0;
    const G3: f32 = 1.0 / 6.0;

    let s = (p.x + p.y + p.z) * F3;
    let i = (p.x + s).floor() as i32;
    let j = (p.y + s).floor() as i32;
    let k = (p.z + s).floor() as i32;

    let t = ((i + j + k) as f32) * G3;
    let x0 = p.x - ((i as f32) - t);
    let y0 = p.y - ((j as f32) - t);
    let z0 = p.z - ((k as f32) - t);

    let (i1, j1, k1, i2, j2, k2) = if x0 >= y0 {
        if y0 >= z0 {
            (1, 0, 0, 1, 1, 0)
        } else if x0 >= z0 {
            (1, 0, 0, 1, 0, 1)
        } else {
            (0, 0, 1, 1, 0, 1)
        }
    } else if y0 < z0 {
        (0, 0, 1, 0, 1, 1)
    } else if x0 < z0 {
        (0, 1, 0, 0, 1, 1)
    } else {
        (0, 1, 0, 1, 1, 0)
    };

    let x1 = x0 - (i1 as f32) + G3;
    let y1 = y0 - (j1 as f32) + G3;
    let z1 = z0 - (k1 as f32) + G3;
    let x2 = x0 - (i2 as f32) + 2.0 * G3;
    let y2 = y0 - (j2 as f32) + 2.0 * G3;
    let z2 = z0 - (k2 as f32) + 2.0 * G3;
    let x3 = x0 - 1.0 + 3.0 * G3;
    let y3 = y0 - 1.0 + 3.0 * G3;
    let z3 = z0 - 1.0 + 3.0 * G3;

    let contrib = |gx: i32, gy: i32, gz: i32, x: f32, y: f32, z: f32| -> f32 {
        let mut t0 = 0.6 - x * x - y * y - z * z;
        if t0 < 0.0 {
            0.0
        } else {
            t0 *= t0;
            let g = GRAD3[(hash_3d(gx, gy, gz, seed) as usize) % GRAD3.len()];
            t0 * t0 * (g[0] * x + g[1] * y + g[2] * z)
        }
    };

    let n0 = contrib(i, j, k, x0, y0, z0);
    let n1 = contrib(
        i.wrapping_add(i1),
        j.wrapping_add(j1),
        k.wrapping_add(k1),
        x1,
        y1,
        z1,
    );
    let n2 = contrib(
        i.wrapping_add(i2),
        j.wrapping_add(j2),
        k.wrapping_add(k2),
        x2,
        y2,
        z2,
    );
    let n3 = contrib(
        i.wrapping_add(1),
        j.wrapping_add(1),
        k.wrapping_add(1),
        x3,
        y3,
        z3,
    );
    (32.0 * (n0 + n1 + n2 + n3)).clamp(-1.0, 1.0)
}

/// 2D Worley / cellular noise returning `(F1, F2, F2 - F1, cell_id)`.
pub fn worley_noise_2d(p: Vec2, seed: u32, metric: WorleyMetric) -> WorleySample {
    if !p.is_finite() {
        return WorleySample {
            f1: 0.0,
            f2: 0.0,
            edge: 0.0,
            cell_id: 0,
        };
    }
    let xi = p.x.floor() as i32;
    let yi = p.y.floor() as i32;
    let mut f1 = f32::INFINITY;
    let mut f2 = f32::INFINITY;
    let mut cell_id = 0u32;

    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = xi.wrapping_add(dx);
            let cy = yi.wrapping_add(dy);
            let h1 = hash_2d(cx, cy, seed);
            let h2 = hash_2d(cx, cy, seed ^ 0x517C_C1B7);
            let fp = Vec2::new(
                cx as f32 + hash_to_unit_f32(h1),
                cy as f32 + hash_to_unit_f32(h2),
            );
            let delta = (fp - p).abs();
            let d = match metric {
                WorleyMetric::Euclidean => delta.length(),
                WorleyMetric::Manhattan => delta.x + delta.y,
                WorleyMetric::Chebyshev => delta.x.max(delta.y),
            };
            if d < f1 {
                f2 = f1;
                f1 = d;
                cell_id = h1;
            } else if d < f2 {
                f2 = d;
            }
        }
    }
    WorleySample {
        f1,
        f2,
        edge: (f2 - f1).max(0.0),
        cell_id,
    }
}

/// 3D Worley / cellular noise returning `(F1, F2, F2 - F1, cell_id)`.
pub fn worley_noise_3d(p: Vec3, seed: u32, metric: WorleyMetric) -> WorleySample {
    if !p.is_finite() {
        return WorleySample {
            f1: 0.0,
            f2: 0.0,
            edge: 0.0,
            cell_id: 0,
        };
    }
    let xi = p.x.floor() as i32;
    let yi = p.y.floor() as i32;
    let zi = p.z.floor() as i32;
    let mut f1 = f32::INFINITY;
    let mut f2 = f32::INFINITY;
    let mut cell_id = 0u32;

    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                let cx = xi.wrapping_add(dx);
                let cy = yi.wrapping_add(dy);
                let cz = zi.wrapping_add(dz);
                let h1 = hash_3d(cx, cy, cz, seed);
                let h2 = hash_3d(cx, cy, cz, seed ^ 0x517C_C1B7);
                let h3 = hash_3d(cx, cy, cz, seed ^ 0x9E37_79B9);
                let fp = Vec3::new(
                    cx as f32 + hash_to_unit_f32(h1),
                    cy as f32 + hash_to_unit_f32(h2),
                    cz as f32 + hash_to_unit_f32(h3),
                );
                let delta = (fp - p).abs();
                let d = match metric {
                    WorleyMetric::Euclidean => delta.length(),
                    WorleyMetric::Manhattan => delta.x + delta.y + delta.z,
                    WorleyMetric::Chebyshev => delta.x.max(delta.y).max(delta.z),
                };
                if d < f1 {
                    f2 = f1;
                    f1 = d;
                    cell_id = h1;
                } else if d < f2 {
                    f2 = d;
                }
            }
        }
    }
    WorleySample {
        f1,
        f2,
        edge: (f2 - f1).max(0.0),
        cell_id,
    }
}

/// Evaluates normalized multi-octave 2D `fBM` in approximately `[-1.0, 1.0]`.
pub fn fbm_2d(p: Vec2, params: FbmParams, kind: NoiseKind) -> f32 {
    if !p.is_finite() || !params.frequency.is_finite() {
        return 0.0;
    }
    let octaves = params.octaves.clamp(1, 12);
    let persistence = if params.persistence.is_finite() {
        params.persistence.clamp(0.01, 1.0)
    } else {
        0.5
    };
    let lacunarity = if params.lacunarity.is_finite() {
        params.lacunarity.clamp(1.0, 8.0)
    } else {
        2.0
    };
    let mut freq = params.frequency;
    let mut amp = 1.0_f32;
    let mut sum = 0.0_f32;
    let mut norm = 0.0_f32;

    for oct in 0..octaves {
        let s = params.seed.wrapping_add(oct.wrapping_mul(1013));
        let q = p * freq;
        let sample = match kind {
            NoiseKind::Value => value_noise_2d(q, s),
            NoiseKind::Simplex => simplex_noise_2d(q, s),
            NoiseKind::WorleyF1 => {
                (worley_noise_2d(q, s, WorleyMetric::Euclidean).f1.min(1.5) / 1.5) * 2.0 - 1.0
            }
            NoiseKind::WorleyEdge => {
                (worley_noise_2d(q, s, WorleyMetric::Euclidean).edge.min(1.5) / 1.5) * 2.0 - 1.0
            }
        };
        sum += sample * amp;
        norm += amp;
        amp *= persistence;
        freq *= lacunarity;
    }
    if norm > MATH_EPSILON {
        (sum / norm).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Evaluates normalized multi-octave 3D `fBM` in approximately `[-1.0, 1.0]`.
pub fn fbm_3d(p: Vec3, params: FbmParams, kind: NoiseKind) -> f32 {
    if !p.is_finite() || !params.frequency.is_finite() {
        return 0.0;
    }
    let octaves = params.octaves.clamp(1, 12);
    let persistence = if params.persistence.is_finite() {
        params.persistence.clamp(0.01, 1.0)
    } else {
        0.5
    };
    let lacunarity = if params.lacunarity.is_finite() {
        params.lacunarity.clamp(1.0, 8.0)
    } else {
        2.0
    };
    let mut freq = params.frequency;
    let mut amp = 1.0_f32;
    let mut sum = 0.0_f32;
    let mut norm = 0.0_f32;

    for oct in 0..octaves {
        let s = params.seed.wrapping_add(oct.wrapping_mul(1013));
        let q = p * freq;
        let sample = match kind {
            NoiseKind::Value => value_noise_3d(q, s),
            NoiseKind::Simplex => simplex_noise_3d(q, s),
            NoiseKind::WorleyF1 => {
                (worley_noise_3d(q, s, WorleyMetric::Euclidean).f1.min(1.5) / 1.5) * 2.0 - 1.0
            }
            NoiseKind::WorleyEdge => {
                (worley_noise_3d(q, s, WorleyMetric::Euclidean).edge.min(1.5) / 1.5) * 2.0 - 1.0
            }
        };
        sum += sample * amp;
        norm += amp;
        amp *= persistence;
        freq *= lacunarity;
    }
    if norm > MATH_EPSILON {
        (sum / norm).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}
