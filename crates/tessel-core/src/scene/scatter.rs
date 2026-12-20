use std::collections::{BTreeSet, HashMap};
use std::f32::consts::TAU;

use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::character::safe_quat_normalize;
use crate::error::CoreError;
use crate::scene::spatial::raycast_scene;
use crate::scene::{NodeId, SceneState, Transform};

/// Maximum requested item count per `scene_scatter` call (`D1b`, raised to `4096` with spatial-grid Poisson-disc in `AR4.2`).
pub const MAX_SCATTER_COUNT: usize = 4096;

/// Spatial region over which `scene_scatter` distributes copies (`D1b`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ScatterRegion {
    /// Uniform disc in the XZ plane centered at `center` with `radius > 0`.
    Disc { center: Vec3, radius: f32 },
    /// Uniform axis-aligned area between `min` and `max`.
    BoxArea { min: Vec3, max: Vec3 },
    /// Arc-length distribution along a 3D polyline with optional lateral `width >= 0`.
    Curve { points: Vec<Vec3>, width: f32 },
}

/// Configuration for deterministic controlled scatter (`D1b`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScatterParams {
    pub region: ScatterRegion,
    /// Target number of scattered placements (`1..=512`).
    pub count: usize,
    /// Minimum Euclidean spacing between placed centers (`>= 0.0`).
    pub min_spacing: f32,
    /// When `true`, assigns a uniform random yaw in `[0, 360°)` around `+Y`.
    pub random_rotation: bool,
    /// Optional symmetric per-axis Euler rotation jitter `[-deg, +deg]` around `[X, Y, Z]`.
    pub rotation_jitter_deg: Vec3,
    /// Uniform scale jitter fraction in `0.0..=0.95` (multiplier in `[1 - j, 1 + j]`, min `0.05`).
    pub scale_jitter: f32,
    /// Deterministic PRNG seed.
    pub seed: u64,
    /// When `true`, raycasts downward onto visible scene geometry to ground each placed copy.
    pub snap_to_surface: bool,
    /// Optional surface node filter when `snap_to_surface` is `true`.
    pub surface_node_id: Option<NodeId>,
    /// When `true` alongside `snap_to_surface`, tilts each copy's `+Y` axis onto the hit normal.
    pub align_to_normal: bool,
    /// Per-instance RGB color tint jitter fraction in `0.0..=1.0` (`AR4.2`, forwarded to `InstanceRaw::inst_color_tint`).
    #[serde(default)]
    pub color_tint_jitter: f32,
}

impl ScatterParams {
    pub fn validate(&self) -> Result<(), CoreError> {
        if !(1..=MAX_SCATTER_COUNT).contains(&self.count)
            || !self.min_spacing.is_finite()
            || self.min_spacing < 0.0
            || !self.rotation_jitter_deg.is_finite()
            || self.rotation_jitter_deg.x < 0.0
            || self.rotation_jitter_deg.y < 0.0
            || self.rotation_jitter_deg.z < 0.0
            || !self.scale_jitter.is_finite()
            || !(0.0..=0.95).contains(&self.scale_jitter)
            || !self.color_tint_jitter.is_finite()
            || !(0.0..=1.0).contains(&self.color_tint_jitter)
        {
            return Err(CoreError::OutOfBounds);
        }
        match &self.region {
            ScatterRegion::Disc { center, radius } => {
                if !center.is_finite() || !radius.is_finite() || *radius <= 1e-5 {
                    return Err(CoreError::OutOfBounds);
                }
            }
            ScatterRegion::BoxArea { min, max } => {
                if !min.is_finite()
                    || !max.is_finite()
                    || min.x > max.x
                    || min.y > max.y
                    || min.z > max.z
                {
                    return Err(CoreError::OutOfBounds);
                }
            }
            ScatterRegion::Curve { points, width } => {
                if points.len() < 2
                    || points.len() > 256
                    || !width.is_finite()
                    || *width < 0.0
                    || points.iter().any(|p| !p.is_finite())
                {
                    return Err(CoreError::OutOfBounds);
                }
            }
        }
        Ok(())
    }
}

/// Output of [`generate_scatter_transforms`].
#[derive(Debug, Clone, PartialEq)]
pub struct ScatterResult {
    pub transforms: Vec<Transform>,
    /// Deterministic per-instance RGBA color tints aligned with `transforms` (`AR4.2`).
    pub color_tints: Vec<[f32; 4]>,
    pub requested_count: usize,
    pub attempts: usize,
}

/// Deterministic 3D spatial hash grid accelerating Poisson-disc minimum-spacing checks to O(1)
/// amortized per candidate even for `> 512` scattered instances (`AR4.2`).
struct PoissonSpatialGrid {
    inv_cell: f32,
    cells: HashMap<(i32, i32, i32), Vec<usize>>,
}

impl PoissonSpatialGrid {
    fn new(min_spacing: f32, expected: usize) -> Self {
        Self {
            inv_cell: 1.0 / min_spacing.max(1e-5),
            cells: HashMap::with_capacity(expected),
        }
    }

    #[inline]
    fn cell_key(&self, p: Vec3) -> (i32, i32, i32) {
        (
            (p.x * self.inv_cell).floor() as i32,
            (p.y * self.inv_cell).floor() as i32,
            (p.z * self.inv_cell).floor() as i32,
        )
    }

    fn has_conflict(&self, p: Vec3, min_spacing_sq: f32, placed: &[Vec3]) -> bool {
        let (cx, cy, cz) = self.cell_key(p);
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if let Some(bucket) = self.cells.get(&(cx + dx, cy + dy, cz + dz)) {
                        for &idx in bucket {
                            if placed[idx].distance_squared(p) < min_spacing_sq {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        false
    }

    fn insert(&mut self, p: Vec3, idx: usize) {
        let key = self.cell_key(p);
        self.cells.entry(key).or_default().push(idx);
    }
}

/// Deterministic SplitMix64 PRNG (headless, zero external dependencies).
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform float in `[0.0, 1.0)`.
    fn next_f32(&mut self) -> f32 {
        let bits = (self.next_u64() >> 40) as u32;
        (bits as f32) * (1.0 / ((1u32 << 24) as f32))
    }

    /// Uniform float in `[-1.0, 1.0]`.
    fn next_signed(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }
}

struct CurveSampler<'a> {
    points: &'a [Vec3],
    cum_len: Vec<f32>,
    total_len: f32,
}

impl<'a> CurveSampler<'a> {
    fn new(points: &'a [Vec3]) -> Self {
        let mut cum_len = Vec::with_capacity(points.len());
        cum_len.push(0.0);
        let mut acc = 0.0f32;
        for seg in points.windows(2) {
            acc += seg[0].distance(seg[1]);
            cum_len.push(acc);
        }
        Self {
            points,
            cum_len,
            total_len: acc,
        }
    }

    fn sample(&self, u: f32) -> (Vec3, Vec3) {
        if self.total_len <= 1e-6 {
            return (self.points[0], Vec3::Z);
        }
        let target = (u.clamp(0.0, 1.0)) * self.total_len;
        let seg_idx = match self.cum_len.binary_search_by(|v| v.total_cmp(&target)) {
            Ok(i) => i.min(self.points.len().saturating_sub(2)),
            Err(i) => i.saturating_sub(1).min(self.points.len().saturating_sub(2)),
        };
        let a = self.points[seg_idx];
        let b = self.points[seg_idx + 1];
        let seg_len = (self.cum_len[seg_idx + 1] - self.cum_len[seg_idx]).max(1e-6);
        let t = ((target - self.cum_len[seg_idx]) / seg_len).clamp(0.0, 1.0);
        let pos = a.lerp(b, t);
        let tangent = (b - a).normalize_or_zero();
        let tangent = if tangent.length_squared() > 1e-6 {
            tangent
        } else {
            Vec3::Z
        };
        (pos, tangent)
    }
}

/// Generates deterministic world-space scatter transforms for `source_node_id` respecting
/// `min_spacing`, `random_rotation`, `rotation_jitter_deg`, `scale_jitter`, and optional surface snapping (`D1b`).
pub fn generate_scatter_transforms(
    scene: &SceneState,
    source_node_id: NodeId,
    params: &ScatterParams,
) -> Result<ScatterResult, CoreError> {
    params.validate()?;
    let source_node = scene
        .nodes
        .get(&source_node_id)
        .ok_or(CoreError::NodeNotFound(source_node_id))?;

    let base_rot = safe_quat_normalize(source_node.transform.rotation);
    let base_scale = source_node.transform.scale;
    let local_min_y = scene
        .lowpoly_meshes
        .get(&source_node_id)
        .map(|m| m.bounds().0.y)
        .unwrap_or(0.0);

    let mut exclude_nodes = BTreeSet::new();
    exclude_nodes.insert(source_node_id);
    let include_nodes: Option<BTreeSet<NodeId>> = match params.surface_node_id {
        Some(surface_id) => {
            if !scene.nodes.contains_key(&surface_id) {
                return Err(CoreError::NodeNotFound(surface_id));
            }
            let mut inc = BTreeSet::new();
            inc.insert(surface_id);
            Some(inc)
        }
        None => None,
    };

    let curve_sampler = match &params.region {
        ScatterRegion::Curve { points, .. } => Some(CurveSampler::new(points)),
        _ => None,
    };

    let min_spacing_sq = params.min_spacing * params.min_spacing;
    let max_attempts = if params.min_spacing > 0.0 || params.snap_to_surface {
        params.count.saturating_mul(32).clamp(256, 131_072)
    } else {
        params.count
    };

    let mut rng = SplitMix64::new(params.seed);
    let mut placed_positions: Vec<Vec3> = Vec::with_capacity(params.count);
    let mut spatial_grid = (params.min_spacing > 0.0)
        .then(|| PoissonSpatialGrid::new(params.min_spacing, params.count));
    let mut transforms: Vec<Transform> = Vec::with_capacity(params.count);
    let mut color_tints: Vec<[f32; 4]> = Vec::with_capacity(params.count);
    let mut attempts = 0usize;

    while transforms.len() < params.count && attempts < max_attempts {
        attempts += 1;
        let (mut pos, tangent_opt) = match &params.region {
            ScatterRegion::Disc { center, radius } => {
                let angle = rng.next_f32() * TAU;
                let r = radius * rng.next_f32().sqrt();
                let (s, c) = angle.sin_cos();
                (*center + Vec3::new(c * r, 0.0, s * r), None)
            }
            ScatterRegion::BoxArea { min, max } => {
                let x = min.x + (max.x - min.x) * rng.next_f32();
                let y = min.y + (max.y - min.y) * rng.next_f32();
                let z = min.z + (max.z - min.z) * rng.next_f32();
                (Vec3::new(x, y, z), None)
            }
            ScatterRegion::Curve { width, .. } => {
                let Some(sampler) = curve_sampler.as_ref() else {
                    return Err(CoreError::OutOfBounds);
                };
                let (mut p, tangent) = sampler.sample(rng.next_f32());
                if *width > 1e-6 {
                    let up = if tangent.y.abs() < 0.9 {
                        Vec3::Y
                    } else {
                        Vec3::X
                    };
                    let lateral = tangent.cross(up).normalize_or_zero();
                    let offset = rng.next_signed() * (*width);
                    p += lateral * offset;
                }
                (p, Some(tangent))
            }
        };

        let scale_mult = if params.scale_jitter > 0.0 {
            (1.0 + rng.next_signed() * params.scale_jitter).max(0.05)
        } else {
            1.0
        };
        let scale = base_scale * scale_mult;

        let mut hit_normal: Option<Vec3> = None;
        if params.snap_to_surface {
            let ray_origin = Vec3::new(pos.x, pos.y + 500.0, pos.z);
            let Some(hit) = raycast_scene(
                scene,
                ray_origin,
                Vec3::NEG_Y,
                1000.0,
                include_nodes.as_ref(),
                &exclude_nodes,
                false,
            )?
            else {
                continue;
            };
            pos = Vec3::new(
                hit.point.x,
                hit.point.y - local_min_y * scale.y,
                hit.point.z,
            );
            hit_normal = Some(hit.normal);
        }

        if let Some(grid) = spatial_grid.as_ref() {
            if grid.has_conflict(pos, min_spacing_sq, &placed_positions) {
                continue;
            }
        }

        let yaw_rot = if params.random_rotation {
            Quat::from_rotation_y(rng.next_f32() * TAU)
        } else if let Some(tangent) = tangent_opt {
            // Align local +Z with horizontal curve tangent when random_rotation is disabled.
            let horiz = Vec3::new(tangent.x, 0.0, tangent.z);
            if horiz.length_squared() > 1e-6 {
                Quat::from_rotation_y(horiz.x.atan2(horiz.z))
            } else {
                Quat::IDENTITY
            }
        } else {
            Quat::IDENTITY
        };

        let jitter_rot = if params.rotation_jitter_deg.length_squared() > 1e-8 {
            Quat::from_euler(
                EulerRot::XYZ,
                (rng.next_signed() * params.rotation_jitter_deg.x).to_radians(),
                (rng.next_signed() * params.rotation_jitter_deg.y).to_radians(),
                (rng.next_signed() * params.rotation_jitter_deg.z).to_radians(),
            )
        } else {
            Quat::IDENTITY
        };

        let surface_rot = if params.align_to_normal {
            hit_normal
                .filter(|n| n.is_finite() && n.length_squared() > 1e-6)
                .map(|n| Quat::from_rotation_arc(Vec3::Y, n.normalize()))
                .unwrap_or(Quat::IDENTITY)
        } else {
            Quat::IDENTITY
        };

        let rotation = safe_quat_normalize(surface_rot * yaw_rot * jitter_rot * base_rot);
        let tint = if params.color_tint_jitter > 1e-4 {
            let j = params.color_tint_jitter.clamp(0.0, 1.0);
            [
                (1.0 + rng.next_signed() * j).clamp(0.05, 2.0),
                (1.0 + rng.next_signed() * j).clamp(0.05, 2.0),
                (1.0 + rng.next_signed() * j).clamp(0.05, 2.0),
                1.0,
            ]
        } else {
            [1.0, 1.0, 1.0, 1.0]
        };
        let placed_idx = placed_positions.len();
        placed_positions.push(pos);
        if let Some(grid) = spatial_grid.as_mut() {
            grid.insert(pos, placed_idx);
        }
        transforms.push(Transform {
            translation: pos,
            rotation,
            scale,
        });
        color_tints.push(tint);
    }

    Ok(ScatterResult {
        transforms,
        color_tints,
        requested_count: params.count,
        attempts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::Command;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    #[test]
    fn scatter_disc_enforces_min_spacing_scale_jitter_and_determinism() {
        let mut scene = SceneState::new();
        let mat = PaletteIndex::new(1).unwrap();
        Command::CreatePrimitiveMesh {
            name: "Rock".into(),
            kind: PrimitiveKind::Cube,
            size: 0.5,
            material: mat,
        }
        .apply(&mut scene)
        .unwrap();
        let rock_id = scene.selected_node.unwrap();

        let params = ScatterParams {
            region: ScatterRegion::Disc {
                center: Vec3::new(2.0, 0.0, -3.0),
                radius: 8.0,
            },
            count: 25,
            min_spacing: 1.5,
            random_rotation: true,
            rotation_jitter_deg: Vec3::new(5.0, 0.0, 5.0),
            scale_jitter: 0.25,
            seed: 12345,
            snap_to_surface: false,
            surface_node_id: None,
            align_to_normal: false,
            color_tint_jitter: 0.0,
        };
        let r1 = generate_scatter_transforms(&scene, rock_id, &params).unwrap();
        let r2 = generate_scatter_transforms(&scene, rock_id, &params).unwrap();
        assert_eq!(r1, r2, "scatter must be deterministic for the same seed");
        assert_eq!(r1.transforms.len(), 25);

        for (i, a) in r1.transforms.iter().enumerate() {
            let radial = Vec3::new(a.translation.x - 2.0, 0.0, a.translation.z + 3.0).length();
            assert!(radial <= 8.001);
            assert!((0.749..=1.251).contains(&a.scale.x));
            for b in &r1.transforms[(i + 1)..] {
                assert!(
                    a.translation.distance(b.translation) >= 1.5 - 1e-4,
                    "min_spacing violated"
                );
            }
        }
    }

    #[test]
    fn scatter_along_curve_places_within_width_and_snaps_to_surface() {
        let mut scene = SceneState::new();
        let mat = PaletteIndex::new(1).unwrap();
        // Ground plane at Y = 2.0
        Command::CreatePrimitiveMesh {
            name: "Ground".into(),
            kind: PrimitiveKind::Plane,
            size: 40.0,
            material: mat,
        }
        .apply(&mut scene)
        .unwrap();
        let ground_id = scene.selected_node.unwrap();
        Command::SetNodeTransform {
            node_id: ground_id,
            transform: Transform {
                translation: Vec3::new(0.0, 2.0, 0.0),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();

        Command::CreatePrimitiveMesh {
            name: "Post".into(),
            kind: PrimitiveKind::Cube,
            size: 0.4,
            material: mat,
        }
        .apply(&mut scene)
        .unwrap();
        let post_id = scene.selected_node.unwrap();

        let params = ScatterParams {
            region: ScatterRegion::Curve {
                points: vec![Vec3::new(-5.0, 0.0, 0.0), Vec3::new(5.0, 0.0, 0.0)],
                width: 0.5,
            },
            count: 8,
            min_spacing: 0.6,
            random_rotation: false,
            rotation_jitter_deg: Vec3::ZERO,
            scale_jitter: 0.0,
            seed: 7,
            snap_to_surface: true,
            surface_node_id: Some(ground_id),
            align_to_normal: true,
            color_tint_jitter: 0.0,
        };
        let res = generate_scatter_transforms(&scene, post_id, &params).unwrap();
        assert_eq!(res.transforms.len(), 8);
        for t in &res.transforms {
            assert!((-5.01..=5.01).contains(&t.translation.x));
            assert!(t.translation.z.abs() <= 0.501);
            assert!(
                (t.translation.y - 2.0).abs() < 1e-3,
                "expected grounded Y=2.0, got {}",
                t.translation.y
            );
        }
    }

    #[test]
    fn ar4_2_spatial_grid_poisson_disc_scales_above_512_with_color_tint_jitter() {
        let mut scene = SceneState::new();
        let mat = PaletteIndex::new(1).unwrap();
        Command::CreatePrimitiveMesh {
            name: "GrassTuft".into(),
            kind: PrimitiveKind::Cube,
            size: 0.2,
            material: mat,
        }
        .apply(&mut scene)
        .unwrap();
        let grass_id = scene.selected_node.unwrap();

        let params = ScatterParams {
            region: ScatterRegion::Disc {
                center: Vec3::ZERO,
                radius: 40.0,
            },
            count: 800,
            min_spacing: 1.0,
            random_rotation: true,
            rotation_jitter_deg: Vec3::ZERO,
            scale_jitter: 0.2,
            seed: 4242,
            snap_to_surface: false,
            surface_node_id: None,
            align_to_normal: false,
            color_tint_jitter: 0.35,
        };
        let res = generate_scatter_transforms(&scene, grass_id, &params).unwrap();
        let res2 = generate_scatter_transforms(&scene, grass_id, &params).unwrap();
        assert_eq!(res, res2, "spatial-grid scatter must remain deterministic");
        assert_eq!(res.transforms.len(), 800);
        assert_eq!(res.color_tints.len(), 800);

        let mut min_r = f32::INFINITY;
        let mut max_r = 0.0f32;
        for c in &res.color_tints {
            min_r = min_r.min(c[0]);
            max_r = max_r.max(c[0]);
            assert!((0.64..=1.36).contains(&c[0]));
            assert_eq!(c[3], 1.0);
        }
        assert!(
            max_r - min_r > 0.4,
            "color_tint_jitter must diversify instance tints"
        );

        // Spot-check pairwise spacing on first 120 points to verify spatial grid enforces min_spacing.
        for i in 0..120 {
            for j in (i + 1)..res.transforms.len() {
                assert!(
                    res.transforms[i]
                        .translation
                        .distance(res.transforms[j].translation)
                        >= 1.0 - 1e-4,
                    "spatial-grid Poisson-disc violated min_spacing"
                );
            }
        }
    }
}
