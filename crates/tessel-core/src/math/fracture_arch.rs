//! Phase M6 (`§2.10`) — 3D Voronoi Fracture (`Shatter`) & Modular Architecture Math:
//! - Exact 3D Voronoi cell bisector half-space clipping yielding closed watertight shards
//!   with impact-concentrated seed placement
//! - `Blondel's Law` ergonomic staircase solver (`2R + T ≈ 0.63 m`) synchronized with
//!   `View Renderer` character step-up height (`DEFAULT_STEP_UP_HEIGHT_M`)
//! - Exact 1-matrix `Socket_A -> Socket_B` modular architectural snapping (`position + forward + up`)

use glam::{Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::{Face, LowPolyMesh};
use crate::palette::PaletteIndex;
use crate::scene::{Transform, DEFAULT_STEP_UP_HEIGHT_M};

use super::nano::{ensure_finite_f32, ensure_finite_vec3, MATH_EPSILON};
use super::procedural::SeededRng;
use super::spatial3d::signed_mesh_volume_and_com;

/// Maximum Voronoi fracture shards permitted per operation.
pub const MAX_VORONOI_SHARDS: usize = 48;
/// Minimum Voronoi fracture shards permitted per operation.
pub const MIN_VORONOI_SHARDS: usize = 2;

/// Parameters for 3D Voronoi Fracture (`Shatter`, `§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VoronoiFractureParams {
    /// Target shard count (`2..=48`, default `8`).
    pub seed_count: usize,
    /// Optional local-space impact point around which seeds cluster more densely.
    pub impact_point: Option<Vec3>,
    /// Impact clustering concentration in `[0.0, 1.0]` (`0` = uniform, `1` = tightly concentrated).
    pub impact_concentration: f32,
    /// Radial outward explosion separation offset applied to each shard (meters, `>= 0`).
    pub explode_offset: f32,
    /// Deterministic PRNG seed.
    pub seed: u64,
    /// Palette slot assigned to freshly exposed interior fracture planes.
    pub interior_material: PaletteIndex,
}

impl Default for VoronoiFractureParams {
    fn default() -> Self {
        Self {
            seed_count: 8,
            impact_point: None,
            impact_concentration: 0.65,
            explode_offset: 0.04,
            seed: 1337,
            interior_material: PaletteIndex::DEFAULT_ACTIVE,
        }
    }
}

/// Single watertight 3D Voronoi fracture shard (`§2.10`).
#[derive(Debug, Clone, PartialEq)]
pub struct VoronoiCellShard {
    pub cell_index: usize,
    pub seed_point: Vec3,
    pub centroid: Vec3,
    pub volume: f32,
    pub mesh: LowPolyMesh,
}

/// Result of [`fracture_mesh_voronoi`].
#[derive(Debug, Clone, PartialEq)]
pub struct VoronoiFractureResult {
    pub shards: Vec<VoronoiCellShard>,
    pub total_triangles: usize,
    pub watertight_shard_count: usize,
}

/// Convex polyhedron represented as outward-facing oriented polygonal faces for exact
/// half-space bisector clipping (`n · p <= d`).
#[derive(Clone)]
struct ClipPolyFace {
    verts: Vec<Vec3>,
    material: PaletteIndex,
}

fn box_polyhedron(bmin: Vec3, bmax: Vec3, mat: PaletteIndex) -> Vec<ClipPolyFace> {
    let p = [
        Vec3::new(bmin.x, bmin.y, bmin.z), // 0
        Vec3::new(bmax.x, bmin.y, bmin.z), // 1
        Vec3::new(bmax.x, bmax.y, bmin.z), // 2
        Vec3::new(bmin.x, bmax.y, bmin.z), // 3
        Vec3::new(bmin.x, bmin.y, bmax.z), // 4
        Vec3::new(bmax.x, bmin.y, bmax.z), // 5
        Vec3::new(bmax.x, bmax.y, bmax.z), // 6
        Vec3::new(bmin.x, bmax.y, bmax.z), // 7
    ];
    let quads = [
        [0, 3, 2, 1], // -Z
        [4, 5, 6, 7], // +Z
        [0, 4, 7, 3], // -X
        [1, 2, 6, 5], // +X
        [0, 1, 5, 4], // -Y
        [3, 7, 6, 2], // +Y
    ];
    quads
        .into_iter()
        .map(|q| ClipPolyFace {
            verts: q.into_iter().map(|i| p[i]).collect(),
            material: mat,
        })
        .collect()
}

/// Clips a convex polyhedron against the half-space `normal · x <= d` and caps the cut plane
/// with a properly oriented outward polygon so the polyhedron stays 100% closed and watertight.
fn clip_polyhedron_half_space(
    faces: Vec<ClipPolyFace>,
    normal: Vec3,
    d: f32,
    cap_material: PaletteIndex,
) -> Vec<ClipPolyFace> {
    const EPS: f32 = 1e-5;
    let mut out_faces = Vec::with_capacity(faces.len() + 1);
    let mut cap_points: Vec<Vec3> = Vec::new();

    for face in faces {
        let len = face.verts.len();
        if len < 3 {
            continue;
        }
        let mut clipped = Vec::with_capacity(len + 1);
        for i in 0..len {
            let a = face.verts[i];
            let b = face.verts[(i + 1) % len];
            let da = normal.dot(a) - d;
            let db = normal.dot(b) - d;
            let a_in = da <= EPS;
            let b_in = db <= EPS;

            if a_in {
                clipped.push(a);
                if da.abs() <= EPS {
                    push_unique_vec3(&mut cap_points, a, 1e-4);
                }
            }
            if (a_in && !b_in) || (!a_in && b_in) {
                let denom = da - db;
                if denom.abs() > 1e-8 {
                    let t = (da / denom).clamp(0.0, 1.0);
                    let hit = a.lerp(b, t);
                    clipped.push(hit);
                    push_unique_vec3(&mut cap_points, hit, 1e-4);
                }
            }
        }
        dedup_consecutive_verts(&mut clipped, 1e-5);
        if clipped.len() >= 3 {
            out_faces.push(ClipPolyFace {
                verts: clipped,
                material: face.material,
            });
        }
    }

    if cap_points.len() >= 3 {
        let centroid = cap_points.iter().copied().sum::<Vec3>() / cap_points.len() as f32;
        let seed = if normal.y.abs() < 0.9 {
            Vec3::Y
        } else {
            Vec3::X
        };
        let u = (seed - normal * seed.dot(normal)).normalize();
        let v = normal.cross(u).normalize();
        cap_points.sort_by(|a, b| {
            let da = *a - centroid;
            let db = *b - centroid;
            let ang_a = da.dot(v).atan2(da.dot(u));
            let ang_b = db.dot(v).atan2(db.dot(u));
            ang_a.total_cmp(&ang_b)
        });
        dedup_consecutive_verts(&mut cap_points, 1e-5);
        if cap_points.len() >= 3 {
            // Ensure cap winding matches outward `normal`.
            let check_n = (cap_points[1] - cap_points[0]).cross(cap_points[2] - cap_points[0]);
            if check_n.dot(normal) < 0.0 {
                cap_points.reverse();
            }
            out_faces.push(ClipPolyFace {
                verts: cap_points,
                material: cap_material,
            });
        }
    }

    out_faces
}

fn push_unique_vec3(list: &mut Vec<Vec3>, p: Vec3, eps: f32) {
    let eps_sq = eps * eps;
    if !list.iter().any(|&q| q.distance_squared(p) <= eps_sq) {
        list.push(p);
    }
}

fn dedup_consecutive_verts(verts: &mut Vec<Vec3>, eps: f32) {
    let eps_sq = eps * eps;
    let mut cleaned: Vec<Vec3> = Vec::with_capacity(verts.len());
    for &p in verts.iter() {
        if cleaned
            .last()
            .is_none_or(|&prev| prev.distance_squared(p) > eps_sq)
        {
            cleaned.push(p);
        }
    }
    while cleaned.len() > 1
        && cleaned
            .first()
            .zip(cleaned.last())
            .is_some_and(|(&f, &l)| f.distance_squared(l) <= eps_sq)
    {
        cleaned.pop();
    }
    *verts = cleaned;
}

fn polyhedron_to_mesh(faces: &[ClipPolyFace]) -> LowPolyMesh {
    let mut mesh = LowPolyMesh::new();
    const WELD_EPS_SQ: f32 = 1e-8;
    let mut find_or_insert = |p: Vec3| -> usize {
        if let Some(idx) = mesh
            .vertices
            .iter()
            .position(|&q| q.distance_squared(p) <= WELD_EPS_SQ)
        {
            idx
        } else {
            let idx = mesh.vertices.len();
            mesh.vertices.push(p);
            idx
        }
    };

    for pf in faces {
        let mut indices = Vec::with_capacity(pf.verts.len());
        for &v in &pf.verts {
            let idx = find_or_insert(v);
            if indices.last().copied() != Some(idx) {
                indices.push(idx);
            }
        }
        if indices.len() >= 3 && indices.first() == indices.last() {
            indices.pop();
        }
        if indices.len() >= 3 {
            mesh.faces.push(Face::new(indices, pf.material));
        }
    }
    mesh
}

fn mesh_is_watertight_edges(mesh: &LowPolyMesh) -> bool {
    if mesh.faces.is_empty() {
        return false;
    }
    let mut counts = std::collections::BTreeMap::<(usize, usize), u32>::new();
    for face in &mesh.faces {
        let n = face.vertices.len();
        if n < 3 {
            return false;
        }
        for i in 0..n {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % n];
            let key = if a < b { (a, b) } else { (b, a) };
            *counts.entry(key).or_insert(0) += 1;
        }
    }
    !counts.is_empty() && counts.values().all(|&c| c == 2)
}

/// Partitions `mesh`'s bounding volume into watertight 3D Voronoi cell shards using exact
/// bisector half-space clipping, clustering seeds denser near `impact_point` (`§2.10`).
pub fn fracture_mesh_voronoi(
    mesh: &LowPolyMesh,
    params: &VoronoiFractureParams,
) -> Result<VoronoiFractureResult, CoreError> {
    if mesh.vertices.is_empty() || mesh.faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let seed_count = params
        .seed_count
        .clamp(MIN_VORONOI_SHARDS, MAX_VORONOI_SHARDS);
    let concentration = ensure_finite_f32(params.impact_concentration)?.clamp(0.0, 1.0);
    let explode = ensure_finite_f32(params.explode_offset)?.clamp(0.0, 10.0);

    let (bmin, bmax) = mesh.bounds();
    let ext = bmax - bmin;
    if ext.x <= 1e-4 || ext.y <= 1e-4 || ext.z <= 1e-4 {
        return Err(CoreError::OutOfBounds);
    }
    let center = (bmin + bmax) * 0.5;
    let outer_mat = mesh
        .faces
        .first()
        .map(|f| f.material)
        .unwrap_or(PaletteIndex::DEFAULT_ACTIVE);

    let impact = match params.impact_point {
        Some(pt) => Some(ensure_finite_vec3(pt)?.clamp(bmin, bmax)),
        None => None,
    };

    let mut rng = SeededRng::new(params.seed);
    let mut seeds = Vec::with_capacity(seed_count);
    let margin = ext * 0.04;
    let lo = bmin + margin;
    let hi = bmax - margin;

    for i in 0..seed_count {
        let raw = Vec3::new(
            rng.range_f32(lo.x, hi.x),
            rng.range_f32(lo.y, hi.y),
            rng.range_f32(lo.z, hi.z),
        );
        let p = if let Some(imp) = impact {
            // Pull ~65% of seeds toward impact point proportionally to concentration.
            if i < (seed_count * 2) / 3 {
                let pull = concentration * rng.range_f32(0.35, 0.85);
                raw.lerp(imp, pull)
            } else {
                raw
            }
        } else {
            raw
        };
        seeds.push(p);
    }

    let base_poly = box_polyhedron(bmin, bmax, outer_mat);
    let mut shards = Vec::with_capacity(seed_count);
    let mut total_triangles = 0usize;
    let mut watertight_shard_count = 0usize;

    for (i, &si) in seeds.iter().enumerate() {
        let mut cell = base_poly.clone();
        for (j, &sj) in seeds.iter().enumerate() {
            if i == j || cell.is_empty() {
                continue;
            }
            let diff = sj - si;
            let dist = diff.length();
            if dist <= 1e-5 {
                continue;
            }
            let normal = diff / dist;
            let mid = (si + sj) * 0.5;
            let d = normal.dot(mid);
            cell = clip_polyhedron_half_space(cell, normal, d, params.interior_material);
        }

        let mut shard_mesh = polyhedron_to_mesh(&cell);
        if shard_mesh.faces.len() < 4 {
            continue;
        }
        let mut tris = Vec::new();
        for f in &shard_mesh.faces {
            for k in 1..f.vertices.len().saturating_sub(1) {
                tris.push([f.vertices[0], f.vertices[k], f.vertices[k + 1]]);
            }
        }
        let Ok(vol_rep) = signed_mesh_volume_and_com(&shard_mesh.vertices, &tris) else {
            continue;
        };
        if vol_rep.signed_volume.abs() <= 1e-7 {
            continue;
        }
        let centroid = vol_rep.center_of_mass;

        if explode > 1e-5 {
            let push_dir = (centroid - center).normalize_or_zero();
            let offset = push_dir * explode;
            for v in &mut shard_mesh.vertices {
                *v += offset;
            }
        }

        total_triangles += shard_mesh.triangle_count();
        if mesh_is_watertight_edges(&shard_mesh) {
            watertight_shard_count += 1;
        }
        shards.push(VoronoiCellShard {
            cell_index: i,
            seed_point: si,
            centroid,
            volume: vol_rep.signed_volume.abs(),
            mesh: shard_mesh,
        });
    }

    Ok(VoronoiFractureResult {
        shards,
        total_triangles,
        watertight_shard_count,
    })
}

/// Parameters for ergonomic `Blondel's Law` staircase generation (`2R + T ≈ 0.63 m`, `§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BlondelStairParams {
    /// Total vertical climb in meters (`> 0`).
    pub total_rise_m: f32,
    /// Staircase width in meters (`> 0`).
    pub width_m: f32,
    /// Blondel target constant `2R + T` in meters (standard `0.63 m`, range `0.60..=0.65 m`).
    pub target_blondel_m: f32,
    /// Preferred riser height `R` in meters (default `0.17 m`).
    pub preferred_riser_m: f32,
    /// Walkthrough character maximum step-up height (`DEFAULT_STEP_UP_HEIGHT_M = 0.35 m`).
    pub max_character_step_up_m: f32,
    pub material: PaletteIndex,
}

impl Default for BlondelStairParams {
    fn default() -> Self {
        Self {
            total_rise_m: 2.72,
            width_m: 1.2,
            target_blondel_m: 0.63,
            preferred_riser_m: 0.17,
            max_character_step_up_m: DEFAULT_STEP_UP_HEIGHT_M,
            material: PaletteIndex::DEFAULT_ACTIVE,
        }
    }
}

/// Solved ergonomic staircase dimensions complying with Blondel's Law (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BlondelStairSpec {
    pub step_count: usize,
    pub riser_m: f32,
    pub tread_m: f32,
    pub total_rise_m: f32,
    pub total_run_m: f32,
    pub width_m: f32,
    pub blondel_value_m: f32,
    pub slope_deg: f32,
    pub walkable_by_character: bool,
}

/// Solves ergonomic staircase riser `R` and tread `T` satisfying Blondel's Law (`2R + T ≈ 0.63 m`)
/// and `View Renderer` character step-up compatibility (`§2.10`).
pub fn solve_blondel_stairs(params: &BlondelStairParams) -> Result<BlondelStairSpec, CoreError> {
    let total_rise = ensure_finite_f32(params.total_rise_m)?;
    let width = ensure_finite_f32(params.width_m)?;
    if total_rise <= 0.05 || total_rise > 100.0 || width <= 0.1 || width > 50.0 {
        return Err(CoreError::OutOfBounds);
    }
    let target_blondel = ensure_finite_f32(params.target_blondel_m)?.clamp(0.55, 0.70);
    let max_step_up = ensure_finite_f32(params.max_character_step_up_m)?.clamp(0.10, 0.50);
    let pref_r = ensure_finite_f32(params.preferred_riser_m)?.clamp(0.10, max_step_up.min(0.24));

    let min_steps_for_walk = (total_rise / max_step_up).ceil() as usize;
    let ideal_steps = (total_rise / pref_r).round() as usize;
    let step_count = ideal_steps.max(min_steps_for_walk).clamp(1, 256);

    let riser_m = total_rise / step_count as f32;
    let tread_m = (target_blondel - 2.0 * riser_m).clamp(0.22, 0.42);
    let blondel_value_m = 2.0 * riser_m + tread_m;
    let total_run_m = tread_m * step_count as f32;
    let slope_deg = riser_m.atan2(tread_m).to_degrees();
    let walkable_by_character = riser_m <= max_step_up + 1e-4 && slope_deg <= 45.0;

    Ok(BlondelStairSpec {
        step_count,
        riser_m,
        tread_m,
        total_rise_m: total_rise,
        total_run_m,
        width_m: width,
        blondel_value_m,
        slope_deg,
        walkable_by_character,
    })
}

/// Generates a solid watertight stepped `LowPolyMesh` staircase complying with Blondel's Law (`§2.10`).
pub fn generate_blondel_stair_mesh(
    params: &BlondelStairParams,
) -> Result<(BlondelStairSpec, LowPolyMesh), CoreError> {
    let spec = solve_blondel_stairs(params)?;
    let mut mesh = LowPolyMesh::new();
    let half_w = spec.width_m * 0.5;
    let mat = params.material;
    let n = spec.step_count;

    // Unified watertight manifold vertices along +Z (run) and +Y (rise), centered on X in [-half_w, +half_w]:
    // Bottom row left/right: b_l[k], b_r[k] for k in 0..=n
    // Top step corners for step i in 0..n: f_l[i], f_r[i] (riser top) and t_l[i], t_r[i] (tread back)
    let mut b_l = Vec::with_capacity(n + 1);
    let mut b_r = Vec::with_capacity(n + 1);
    for k in 0..=n {
        let z = k as f32 * spec.tread_m;
        b_l.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(-half_w, 0.0, z));
        b_r.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(half_w, 0.0, z));
    }

    let mut f_l = Vec::with_capacity(n);
    let mut f_r = Vec::with_capacity(n);
    let mut t_l = Vec::with_capacity(n);
    let mut t_r = Vec::with_capacity(n);
    for i in 0..n {
        let z0 = i as f32 * spec.tread_m;
        let z1 = (i + 1) as f32 * spec.tread_m;
        let y = (i + 1) as f32 * spec.riser_m;
        f_l.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(-half_w, y, z0));
        f_r.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(half_w, y, z0));
        t_l.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(-half_w, y, z1));
        t_r.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(half_w, y, z1));
    }

    for i in 0..n {
        // Riser face (normal -Z): from previous top (or bottom[0]) up to f_l[i]/f_r[i]
        let prev_l = if i == 0 { b_l[0] } else { t_l[i - 1] };
        let prev_r = if i == 0 { b_r[0] } else { t_r[i - 1] };
        mesh.faces
            .push(Face::new(vec![prev_l, f_l[i], f_r[i], prev_r], mat));

        // Tread face (normal +Y)
        mesh.faces
            .push(Face::new(vec![f_l[i], t_l[i], t_r[i], f_r[i]], mat));

        // Bottom strip (normal -Y)
        mesh.faces
            .push(Face::new(vec![b_l[i], b_r[i], b_r[i + 1], b_l[i + 1]], mat));

        // Left cheek strip (normal -X): split along existing prev_l vertex when i > 0 to avoid T-junctions
        if i == 0 {
            mesh.faces
                .push(Face::new(vec![b_l[0], b_l[1], t_l[0], f_l[0]], mat));
        } else {
            mesh.faces.push(Face::new(
                vec![b_l[i], b_l[i + 1], t_l[i], f_l[i], prev_l],
                mat,
            ));
        }
        // Right cheek strip (normal +X)
        if i == 0 {
            mesh.faces
                .push(Face::new(vec![b_r[0], f_r[0], t_r[0], b_r[1]], mat));
        } else {
            mesh.faces.push(Face::new(
                vec![b_r[i], prev_r, f_r[i], t_r[i], b_r[i + 1]],
                mat,
            ));
        }
    }

    // Back wall (normal +Z)
    mesh.faces
        .push(Face::new(vec![b_l[n], b_r[n], t_r[n - 1], t_l[n - 1]], mat));

    Ok((spec, mesh))
}

/// Named architectural connection port / socket (`position + forward + up`, `§2.10`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModularSocket {
    pub name: String,
    pub position: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
}

impl ModularSocket {
    /// Builds a right-handed orthonormal basis `Mat3(right, up, forward)` for this socket.
    pub fn basis_matrix(&self) -> Result<Mat3, CoreError> {
        let fwd = ensure_finite_vec3(self.forward)?.normalize_or_zero();
        if fwd.length_squared() < 1e-8 {
            return Err(CoreError::OutOfBounds);
        }
        let raw_up = ensure_finite_vec3(self.up)?.normalize_or_zero();
        let raw_up = if raw_up.length_squared() < 1e-8 {
            Vec3::Y
        } else {
            raw_up
        };
        let mut right = raw_up.cross(fwd).normalize_or_zero();
        if right.length_squared() < 1e-8 {
            let alt = if fwd.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
            right = alt.cross(fwd).normalize();
        }
        let ortho_up = fwd.cross(right).normalize();
        Ok(Mat3::from_cols(right, ortho_up, fwd))
    }
}

/// Result of exact 1-matrix `Socket_A -> Socket_B` modular snapping (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SocketSnapResult {
    pub transform: Transform,
    pub world_matrix: Mat4,
    pub alignment_error_rad: f32,
    pub gap_distance_m: f32,
}

/// Computes the exact node world [`Transform`] that snaps a module's local `source_socket_local`
/// flush onto `target_socket_world` (`position + forward + up`, `§2.10`).
///
/// When `oppose_forward` is `true` (standard face-to-face mating for walls, pipes, and bridges),
/// `source_socket_local.forward` aligns with `-target_socket_world.forward` while preserving `up`.
pub fn compute_socket_snap_transform(
    source_socket_local: &ModularSocket,
    target_socket_world: &ModularSocket,
    oppose_forward: bool,
) -> Result<SocketSnapResult, CoreError> {
    let src_pos = ensure_finite_vec3(source_socket_local.position)?;
    let dst_pos = ensure_finite_vec3(target_socket_world.position)?;

    let src_basis = source_socket_local.basis_matrix()?;
    let target_socket_oriented = if oppose_forward {
        ModularSocket {
            name: target_socket_world.name.clone(),
            position: dst_pos,
            forward: -target_socket_world.forward,
            up: target_socket_world.up,
        }
    } else {
        target_socket_world.clone()
    };
    let dst_basis = target_socket_oriented.basis_matrix()?;

    // Desired rotation maps source local basis onto target world basis: R * B_src = B_dst => R = B_dst * B_src^T.
    let rot_mat = dst_basis * src_basis.transpose();
    let rotation = Quat::from_mat3(&rot_mat).normalize();
    let translation = dst_pos - rotation * src_pos;

    let transform = Transform {
        translation,
        rotation,
        scale: Vec3::ONE,
    };
    let world_matrix = Mat4::from_scale_rotation_translation(
        transform.scale,
        transform.rotation,
        transform.translation,
    );

    // Verify residual gap and angular error.
    let snapped_pos = world_matrix.transform_point3(src_pos);
    let snapped_fwd = (rotation * source_socket_local.forward).normalize_or_zero();
    let desired_fwd = target_socket_oriented.forward.normalize_or_zero();
    let alignment_error_rad = snapped_fwd.dot(desired_fwd).clamp(-1.0, 1.0).acos();
    let gap_distance_m = snapped_pos.distance(dst_pos);

    if !alignment_error_rad.is_finite()
        || !gap_distance_m.is_finite()
        || gap_distance_m > 1e-2 + MATH_EPSILON
    {
        return Err(CoreError::OutOfBounds);
    }

    Ok(SocketSnapResult {
        transform,
        world_matrix,
        alignment_error_rad,
        gap_distance_m,
    })
}
