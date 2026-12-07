use std::collections::BTreeSet;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::lowpoly::LowPolyMesh;
use crate::mesh::ops::compute_smooth_vertex_normals;

/// 3D procedural noise algorithm for vertex displacement (`D1c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplaceNoiseKind {
    #[default]
    Perlin,
    Simplex,
}

impl DisplaceNoiseKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "perlin" => Some(Self::Perlin),
            "simplex" => Some(Self::Simplex),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Perlin => "perlin",
            Self::Simplex => "simplex",
        }
    }
}

/// Displacement vector mode for `mesh_displace_noise` (`D1c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplaceDirection {
    /// Displaces each vertex along its averaged smooth vertex normal.
    #[default]
    Normal,
    /// Displaces each vertex along 3 decorrelated 3D noise axes `(nx, ny, nz)`.
    Xyz,
    /// Displaces strictly along local `X`, `Y`, or `Z`.
    X,
    Y,
    Z,
}

impl DisplaceDirection {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "xyz" | "vector" | "3d" => Some(Self::Xyz),
            "x" => Some(Self::X),
            "y" => Some(Self::Y),
            "z" => Some(Self::Z),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Xyz => "xyz",
            Self::X => "x",
            Self::Y => "y",
            Self::Z => "z",
        }
    }
}

/// Parameters for `mesh_displace_noise` (`D1c`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplaceNoiseParams {
    /// Maximum displacement amplitude in local meters (finite, `-10.0..=10.0`).
    pub strength: f32,
    /// Spatial noise frequency in cycles per meter (`0.01..=100.0`).
    pub scale: f32,
    /// Number of fBm octaves (`1..=6`).
    pub octaves: u32,
    /// Octave amplitude decay (`0.1..=1.0`, default `0.5`).
    pub persistence: f32,
    /// Octave frequency multiplier (`1.1..=4.0`, default `2.0`).
    pub lacunarity: f32,
    /// Deterministic noise seed.
    pub seed: u32,
    /// 3D noise algorithm (`perlin` or `simplex`).
    pub noise_type: DisplaceNoiseKind,
    /// Displacement direction (`normal`, `xyz`, `x`, `y`, `z`).
    pub direction: DisplaceDirection,
    /// Optional subset of vertex indices to displace (`None` = all vertices).
    pub vertex_ids: Option<Vec<usize>>,
}

impl Default for DisplaceNoiseParams {
    fn default() -> Self {
        Self {
            strength: 0.15,
            scale: 2.0,
            octaves: 3,
            persistence: 0.5,
            lacunarity: 2.0,
            seed: 0,
            noise_type: DisplaceNoiseKind::Perlin,
            direction: DisplaceDirection::Normal,
            vertex_ids: None,
        }
    }
}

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

#[inline]
fn hash_grid_3d(x: i32, y: i32, z: i32, seed: u32) -> usize {
    let mut h = (x as u32).wrapping_mul(0x27D4_EB2D);
    h ^= (y as u32).wrapping_mul(0x1656_67B1);
    h ^= (z as u32).wrapping_mul(0x9E37_79B9);
    h ^= seed.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h as usize) % 12
}

#[inline]
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn grad_dot(ix: i32, iy: i32, iz: i32, dx: f32, dy: f32, dz: f32, seed: u32) -> f32 {
    let g = GRAD3[hash_grid_3d(ix, iy, iz, seed)];
    g[0] * dx + g[1] * dy + g[2] * dz
}

/// Evaluates 3D Improved Perlin gradient noise in approximately `[-1.0, 1.0]`.
pub fn perlin_noise_3d(p: Vec3, seed: u32) -> f32 {
    let xi = p.x.floor() as i32;
    let yi = p.y.floor() as i32;
    let zi = p.z.floor() as i32;
    let xf = p.x - (xi as f32);
    let yf = p.y - (yi as f32);
    let zf = p.z - (zi as f32);

    let u = fade(xf);
    let v = fade(yf);
    let w = fade(zf);

    let n000 = grad_dot(xi, yi, zi, xf, yf, zf, seed);
    let n100 = grad_dot(xi + 1, yi, zi, xf - 1.0, yf, zf, seed);
    let n010 = grad_dot(xi, yi + 1, zi, xf, yf - 1.0, zf, seed);
    let n110 = grad_dot(xi + 1, yi + 1, zi, xf - 1.0, yf - 1.0, zf, seed);
    let n001 = grad_dot(xi, yi, zi + 1, xf, yf, zf - 1.0, seed);
    let n101 = grad_dot(xi + 1, yi, zi + 1, xf - 1.0, yf, zf - 1.0, seed);
    let n011 = grad_dot(xi, yi + 1, zi + 1, xf, yf - 1.0, zf - 1.0, seed);
    let n111 = grad_dot(xi + 1, yi + 1, zi + 1, xf - 1.0, yf - 1.0, zf - 1.0, seed);

    let x00 = lerp(n000, n100, u);
    let x10 = lerp(n010, n110, u);
    let x01 = lerp(n001, n101, u);
    let x11 = lerp(n011, n111, u);
    let y0 = lerp(x00, x10, v);
    let y1 = lerp(x01, x11, v);
    lerp(y0, y1, w).clamp(-1.0, 1.0)
}

/// Evaluates 3D Gustavson Simplex noise in approximately `[-1.0, 1.0]`.
pub fn simplex_noise_3d(p: Vec3, seed: u32) -> f32 {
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
            t0 * t0 * grad_dot(gx, gy, gz, x, y, z, seed)
        }
    };

    let n0 = contrib(i, j, k, x0, y0, z0);
    let n1 = contrib(i + i1, j + j1, k + k1, x1, y1, z1);
    let n2 = contrib(i + i2, j + j2, k + k2, x2, y2, z2);
    let n3 = contrib(i + 1, j + 1, k + 1, x3, y3, z3);
    (32.0 * (n0 + n1 + n2 + n3)).clamp(-1.0, 1.0)
}

fn eval_fbm_3d(
    p: Vec3,
    kind: DisplaceNoiseKind,
    scale: f32,
    octaves: u32,
    persistence: f32,
    lacunarity: f32,
    seed: u32,
) -> f32 {
    let mut amp = 1.0f32;
    let mut freq = scale;
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    for oct in 0..octaves {
        let s = seed.wrapping_add(oct.wrapping_mul(1013));
        let n = match kind {
            DisplaceNoiseKind::Perlin => perlin_noise_3d(p * freq, s),
            DisplaceNoiseKind::Simplex => simplex_noise_3d(p * freq, s),
        };
        sum += n * amp;
        norm += amp;
        amp *= persistence;
        freq *= lacunarity;
    }
    if norm > 1e-6 {
        (sum / norm).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Displaces vertices of `mesh` using deterministic 3D Perlin or Simplex fBm noise (`D1c`).
/// Returns `(displaced_mesh, affected_vertex_count)`.
pub fn displace_mesh_noise(
    mesh: &LowPolyMesh,
    params: &DisplaceNoiseParams,
) -> Result<(LowPolyMesh, usize), CoreError> {
    if mesh.vertices.is_empty()
        || !params.strength.is_finite()
        || !(-10.0..=10.0).contains(&params.strength)
        || !params.scale.is_finite()
        || !(0.01..=100.0).contains(&params.scale)
        || !(1..=6).contains(&params.octaves)
        || !params.persistence.is_finite()
        || !(0.1..=1.0).contains(&params.persistence)
        || !params.lacunarity.is_finite()
        || !(1.1..=4.0).contains(&params.lacunarity)
    {
        return Err(CoreError::OutOfBounds);
    }

    let targets: Vec<usize> = match &params.vertex_ids {
        Some(ids) => {
            if ids.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            let unique: BTreeSet<usize> = ids.iter().copied().collect();
            if unique.iter().any(|&vi| vi >= mesh.vertices.len()) {
                return Err(CoreError::OutOfBounds);
            }
            unique.into_iter().collect()
        }
        None => (0..mesh.vertices.len()).collect(),
    };

    let normals = if params.direction == DisplaceDirection::Normal {
        Some(compute_smooth_vertex_normals(mesh))
    } else {
        None
    };

    let mut out = mesh.clone();
    for &vi in &targets {
        let p = mesh.vertices[vi];
        if !p.is_finite() {
            continue;
        }
        let delta = match params.direction {
            DisplaceDirection::Normal => {
                let n = normals
                    .as_ref()
                    .and_then(|ns| ns.get(vi).copied())
                    .unwrap_or(Vec3::Y);
                let v = eval_fbm_3d(
                    p,
                    params.noise_type,
                    params.scale,
                    params.octaves,
                    params.persistence,
                    params.lacunarity,
                    params.seed,
                );
                n * (v * params.strength)
            }
            DisplaceDirection::Xyz => {
                let nx = eval_fbm_3d(
                    p + Vec3::new(11.3, 0.0, 0.0),
                    params.noise_type,
                    params.scale,
                    params.octaves,
                    params.persistence,
                    params.lacunarity,
                    params.seed,
                );
                let ny = eval_fbm_3d(
                    p + Vec3::new(0.0, 27.7, 0.0),
                    params.noise_type,
                    params.scale,
                    params.octaves,
                    params.persistence,
                    params.lacunarity,
                    params.seed.wrapping_add(7919),
                );
                let nz = eval_fbm_3d(
                    p + Vec3::new(0.0, 0.0, 43.1),
                    params.noise_type,
                    params.scale,
                    params.octaves,
                    params.persistence,
                    params.lacunarity,
                    params.seed.wrapping_add(15485),
                );
                Vec3::new(nx, ny, nz) * params.strength
            }
            DisplaceDirection::X => {
                let v = eval_fbm_3d(
                    p,
                    params.noise_type,
                    params.scale,
                    params.octaves,
                    params.persistence,
                    params.lacunarity,
                    params.seed,
                );
                Vec3::new(v * params.strength, 0.0, 0.0)
            }
            DisplaceDirection::Y => {
                let v = eval_fbm_3d(
                    p,
                    params.noise_type,
                    params.scale,
                    params.octaves,
                    params.persistence,
                    params.lacunarity,
                    params.seed,
                );
                Vec3::new(0.0, v * params.strength, 0.0)
            }
            DisplaceDirection::Z => {
                let v = eval_fbm_3d(
                    p,
                    params.noise_type,
                    params.scale,
                    params.octaves,
                    params.persistence,
                    params.lacunarity,
                    params.seed,
                );
                Vec3::new(0.0, 0.0, v * params.strength)
            }
        };
        if delta.is_finite() {
            out.vertices[vi] = p + delta;
        }
    }
    out.mark_dirty();
    Ok((out, targets.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    #[test]
    fn displace_noise_perlin_and_simplex_are_deterministic_and_bounded() {
        let mat = PaletteIndex::new(1).unwrap();
        let sphere = create_primitive(PrimitiveKind::Sphere, 2.0, mat);

        for kind in [DisplaceNoiseKind::Perlin, DisplaceNoiseKind::Simplex] {
            let params = DisplaceNoiseParams {
                strength: 0.25,
                scale: 2.5,
                octaves: 3,
                persistence: 0.5,
                lacunarity: 2.0,
                seed: 42,
                noise_type: kind,
                direction: DisplaceDirection::Normal,
                vertex_ids: None,
            };
            let (m1, cnt1) = displace_mesh_noise(&sphere, &params).unwrap();
            let (m2, cnt2) = displace_mesh_noise(&sphere, &params).unwrap();
            assert_eq!(cnt1, sphere.vertices.len());
            assert_eq!(cnt1, cnt2);
            assert_eq!(m1.vertices, m2.vertices);

            let max_delta = sphere
                .vertices
                .iter()
                .zip(m1.vertices.iter())
                .map(|(a, b)| a.distance(*b))
                .fold(0.0f32, f32::max);
            assert!(
                max_delta > 0.01,
                "{kind:?} should visibly displace sphere vertices"
            );
            assert!(
                max_delta <= 0.251,
                "{kind:?} displacement must stay within strength"
            );
        }
    }
}
