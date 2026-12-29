//! Continuous sweep collision detection (`sweep_collision`, `SG2`, Issue #13):
//! - Exact analytical dual-BVH swept triangle-triangle Time of Impact (`toi` in `0.0..=1.0`) for
//!   pure linear translation sweeps (zero tunneling even on zero-thickness sheets)
//! - Conservative Advancement rigid-body sweep for rotational, combined translation+rotation,
//!   and positive-clearance sweeps using zero-allocation BVH refitting
//! - Returns `toi`, collision-free `safe_distance` / `safe_angle_deg`, first `contact_point`,
//!   `contact_normal` (pointing from static obstacle B toward moving mesh A), and face IDs.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::FaceId;

use super::super::nano::{ensure_finite_f32, ensure_finite_vec3, DET_EPSILON, MATH_EPSILON};
use super::closest_distance::{
    closest_points_segments_3d, dual_bvh_closest_triangles, MeshPairHit,
};
use super::collision::{
    check_mesh_collision, meshes_penetrate, meshes_penetrate_with_offset_a, CollisionMode,
};
use super::SpatialMesh;

const SWEEP_EPS: f32 = 1e-6;
const SWEEP_TOUCH_EPS: f32 = 1e-4;
const DEFAULT_SWEEP_TOLERANCE: f32 = 1e-4;
const DEFAULT_SWEEP_MAX_ITERS: usize = 256;
const BISECTION_ITERS: usize = 18;

/// Rigid-body sweep trajectory applied to moving mesh A over normalized time `t in [0.0, 1.0]`.
///
/// At parameter `t`, every world-space point `p` on mesh A maps to:
/// `p(t) = (pivot + translation * t) + Quat::from_axis_angle(rotation_axis, angle_rad * t) * (p - pivot)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SweepMotion {
    /// Total linear world-space displacement over `t in [0.0, 1.0]`.
    pub translation: Vec3,
    /// World-space pivot point for angular rotation.
    pub pivot: Vec3,
    /// Unit world-space rotation axis (ignored when `angle_rad == 0.0`).
    pub rotation_axis: Vec3,
    /// Total signed rotation angle in radians (right-hand rule around `rotation_axis`).
    pub angle_rad: f32,
}

impl SweepMotion {
    /// Creates a pure linear translation sweep.
    pub fn translation(delta: Vec3) -> Result<Self, CoreError> {
        let translation = ensure_finite_vec3(delta)?;
        Ok(Self {
            translation,
            pivot: Vec3::ZERO,
            rotation_axis: Vec3::Y,
            angle_rad: 0.0,
        })
    }

    /// Creates a pure rotational sweep around `(pivot, axis)` by `angle_rad` radians.
    pub fn rotation(pivot: Vec3, axis: Vec3, angle_rad: f32) -> Result<Self, CoreError> {
        Self::rigid(Vec3::ZERO, pivot, axis, angle_rad)
    }

    /// Creates a pure rotational sweep around `(pivot, axis)` by `angle_deg` degrees.
    pub fn rotation_deg(pivot: Vec3, axis: Vec3, angle_deg: f32) -> Result<Self, CoreError> {
        let deg = ensure_finite_f32(angle_deg)?;
        Self::rigid(Vec3::ZERO, pivot, axis, deg.to_radians())
    }

    /// Creates a combined translation + rotation rigid sweep.
    pub fn rigid(
        translation: Vec3,
        pivot: Vec3,
        axis: Vec3,
        angle_rad: f32,
    ) -> Result<Self, CoreError> {
        let translation = ensure_finite_vec3(translation)?;
        let pivot = ensure_finite_vec3(pivot)?;
        let angle_rad = ensure_finite_f32(angle_rad)?;
        let rotation_axis = if angle_rad.abs() > SWEEP_EPS {
            let axis = ensure_finite_vec3(axis)?;
            let len_sq = axis.length_squared();
            if len_sq <= DET_EPSILON {
                return Err(CoreError::InvalidGeometry {
                    operation: "SweepMotion::rigid".into(),
                    reason: "rotation_axis must be non-zero when angle_rad is non-zero".into(),
                });
            }
            axis / len_sq.sqrt()
        } else {
            let axis = ensure_finite_vec3(axis)?;
            axis.try_normalize().unwrap_or(Vec3::Y)
        };
        Ok(Self {
            translation,
            pivot,
            rotation_axis,
            angle_rad,
        })
    }

    /// Validates raw deserialized fields and returns a normalized [`SweepMotion`].
    pub fn validated(&self) -> Result<Self, CoreError> {
        Self::rigid(
            self.translation,
            self.pivot,
            self.rotation_axis,
            self.angle_rad,
        )
    }

    /// Returns the rotation quaternion at normalized time `t`.
    #[inline]
    pub fn rotation_at(&self, t: f32) -> Quat {
        if self.angle_rad.abs() <= SWEEP_EPS {
            Quat::IDENTITY
        } else {
            Quat::from_axis_angle(self.rotation_axis, self.angle_rad * t)
        }
    }

    /// Returns the linear translation at normalized time `t`.
    #[inline]
    pub fn translation_at(&self, t: f32) -> Vec3 {
        self.translation * t
    }

    /// Transforms a world-space point `p` of mesh A to its position at time `t`.
    #[inline]
    pub fn transform_point(&self, point: Vec3, t: f32) -> Vec3 {
        let q = self.rotation_at(t);
        self.pivot + self.translation * t + q * (point - self.pivot)
    }

    /// Returns the rigid transformation matrix mapping mesh A at `t = 0` to its pose at time `t`.
    #[inline]
    pub fn pose_matrix(&self, t: f32) -> Mat4 {
        let q = self.rotation_at(t);
        let shift = self.pivot + self.translation * t - q * self.pivot;
        Mat4::from_rotation_translation(q, shift)
    }

    /// Instantaneous world-space velocity `dp/dt` of a point currently at `world_point_at_t`.
    #[inline]
    pub fn point_velocity(&self, world_point_at_t: Vec3, t: f32) -> Vec3 {
        let pivot_t = self.pivot + self.translation * t;
        let omega = self.rotation_axis * self.angle_rad;
        self.translation + omega.cross(world_point_at_t - pivot_t)
    }
}

/// Optional tuning parameters for continuous sweep collision queries.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SweepOptions {
    /// Minimum surface clearance buffer to preserve in meters (`>= 0.0`, default `0.0`).
    pub clearance: f32,
    /// Distance convergence tolerance in meters (`> 0.0`, default `1e-4`).
    pub tolerance: f32,
    /// Maximum Conservative Advancement iterations (default `256`).
    pub max_iterations: usize,
}

impl Default for SweepOptions {
    fn default() -> Self {
        Self {
            clearance: 0.0,
            tolerance: DEFAULT_SWEEP_TOLERANCE,
            max_iterations: DEFAULT_SWEEP_MAX_ITERS,
        }
    }
}

impl SweepOptions {
    fn validated(&self) -> Result<Self, CoreError> {
        let clearance = ensure_finite_f32(self.clearance)?;
        let tolerance = ensure_finite_f32(self.tolerance)?;
        if clearance < 0.0 || tolerance <= 0.0 || self.max_iterations == 0 {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            clearance,
            tolerance,
            max_iterations: self.max_iterations,
        })
    }
}

/// Result of a continuous sweep collision test (`sweep_collision`, `SG2`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SweepCollisionReport {
    /// `true` if a collision (or clearance violation) occurs anywhere in `t in [0.0, 1.0]`.
    pub hit: bool,
    /// `true` if `mesh_a` is already colliding with (or within `clearance` of) `mesh_b` at `t = 0.0`.
    pub initially_colliding: bool,
    /// Normalized Time of Impact in `0.0..=1.0` (`None` when collision-free).
    pub toi: Option<f32>,
    /// Maximum collision-free normalized parameter (`1.0` when collision-free, `toi` when hit).
    pub safe_t: f32,
    /// Total linear travel distance (`||translation||`).
    pub total_distance: f32,
    /// Collision-free linear travel distance (`total_distance * safe_t`).
    pub safe_distance: f32,
    /// Total absolute angular sweep in degrees (`|angle_rad|.to_degrees()`).
    pub total_angle_deg: f32,
    /// Collision-free angular sweep in degrees (`total_angle_deg * safe_t`).
    pub safe_angle_deg: f32,
    /// Collision-free linear displacement (`translation * safe_t`).
    pub safe_translation: Vec3,
    /// World-space first contact point at `toi` (`None` when collision-free).
    pub contact_point: Option<Vec3>,
    /// Unit surface normal at first contact pointing from obstacle B outward toward moving mesh A.
    pub contact_normal: Option<Vec3>,
    pub face_id_a: Option<FaceId>,
    pub face_id_b: Option<FaceId>,
    /// Minimum observed surface separation along the sweep (`0.0` when hit at `clearance == 0.0`).
    pub minimum_clearance: f32,
}

/// Tests whether moving `mesh_a` along `motion` (`t in [0.0, 1.0]`) collides with static `mesh_b`.
pub fn sweep_mesh_collision(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
    motion: SweepMotion,
) -> Result<SweepCollisionReport, CoreError> {
    sweep_mesh_collision_with_options(mesh_a, mesh_b, motion, SweepOptions::default())
}

/// Tests whether moving `mesh_a` along `motion` (`t in [0.0, 1.0]`) collides with (or breaches
/// `options.clearance` against) static `mesh_b`.
pub fn sweep_mesh_collision_with_options(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
    motion: SweepMotion,
    options: SweepOptions,
) -> Result<SweepCollisionReport, CoreError> {
    let motion = motion.validated()?;
    let options = options.validated()?;

    let total_distance = motion.translation.length();
    let total_angle_deg = motion.angle_rad.abs().to_degrees();
    let closed_a = mesh_a.is_closed_manifold();
    let closed_b = mesh_b.is_closed_manifold();

    // 1. Check initial state at t = 0.0.
    let initial_col = check_mesh_collision(mesh_a, mesh_b, CollisionMode::TriangleBvh)?;
    if initial_col.colliding {
        let first_contact = initial_col.contact_points.first().copied();
        let contact_point = first_contact
            .map(|c| c.point)
            .unwrap_or_else(|| (mesh_a.aabb().center() + mesh_b.aabb().center()) * 0.5);
        let contact_normal = if initial_col.mtv_direction.length_squared() > DET_EPSILON {
            initial_col.mtv_direction
        } else {
            first_contact.map_or(Vec3::Y, |c| c.normal)
        };
        return Ok(SweepCollisionReport {
            hit: true,
            initially_colliding: true,
            toi: Some(0.0),
            safe_t: 0.0,
            total_distance,
            safe_distance: 0.0,
            total_angle_deg,
            safe_angle_deg: 0.0,
            safe_translation: Vec3::ZERO,
            contact_point: Some(contact_point),
            contact_normal: Some(contact_normal),
            face_id_a: first_contact.and_then(|c| c.face_id_a),
            face_id_b: first_contact.and_then(|c| c.face_id_b),
            minimum_clearance: 0.0,
        });
    }

    let pair0 = dual_bvh_closest_triangles(mesh_a, mesh_b)?;
    let dist0 = pair0.distance_sq.max(0.0).sqrt();
    if options.clearance > SWEEP_EPS && dist0 + options.tolerance * 0.5 < options.clearance {
        let normal = contact_normal_from_pair(&pair0, Vec3::ZERO);
        return Ok(SweepCollisionReport {
            hit: true,
            initially_colliding: true,
            toi: Some(0.0),
            safe_t: 0.0,
            total_distance,
            safe_distance: 0.0,
            total_angle_deg,
            safe_angle_deg: 0.0,
            safe_translation: Vec3::ZERO,
            contact_point: Some((pair0.point_a + pair0.point_b) * 0.5),
            contact_normal: Some(normal),
            face_id_a: Some(pair0.face_id_a),
            face_id_b: Some(pair0.face_id_b),
            minimum_clearance: dist0,
        });
    }

    // Degenerate zero-motion sweep: already verified non-colliding at t = 0.0.
    if total_distance <= SWEEP_EPS && motion.angle_rad.abs() <= SWEEP_EPS {
        return Ok(clear_report(&motion, dist0));
    }

    // 2. Dispatch: exact analytical linear triangle-triangle CCD when pure translation & clearance == 0,
    //    or Conservative Advancement rigid-body CCD for rotation / combined / clearance > 0.
    if motion.angle_rad.abs() <= SWEEP_EPS && options.clearance <= SWEEP_EPS {
        sweep_linear_analytical(mesh_a, mesh_b, &motion, closed_a, closed_b, dist0)
    } else {
        sweep_rigid_conservative_advancement(
            mesh_a, mesh_b, &motion, &options, closed_a, closed_b, dist0,
        )
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
struct SweptBvhEntry {
    t_enter_bits: u32,
    node_a: u32,
    node_b: u32,
}

impl Ord for SweptBvhEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reverse ordering so BinaryHeap yields smallest `t_enter` first.
        other
            .t_enter_bits
            .cmp(&self.t_enter_bits)
            .then_with(|| other.node_a.cmp(&self.node_a))
            .then_with(|| other.node_b.cmp(&self.node_b))
    }
}

impl PartialOrd for SweptBvhEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, Copy)]
struct LinearSweepHit {
    toi: f32,
    contact_point: Vec3,
    contact_normal: Vec3,
    face_id_a: FaceId,
    face_id_b: FaceId,
    is_face_hit: bool,
}

/// Exact analytical dual-BVH swept triangle-triangle TOI solver for pure translation sweeps.
fn sweep_linear_analytical(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
    motion: &SweepMotion,
    closed_a: bool,
    closed_b: bool,
    dist0: f32,
) -> Result<SweepCollisionReport, CoreError> {
    let delta = motion.translation;
    let delta_len = delta.length();
    let delta_unit = delta / delta_len;

    let min_dim = min_nonzero_extent(mesh_a).min(min_nonzero_extent(mesh_b));
    let probe_dist = (0.08 * min_dim).clamp(2e-4, 2e-3);
    let probe_dt = (probe_dist / delta_len.max(1e-6)).min(1e-2);

    let nodes_a = mesh_a.bvh_nodes();
    let nodes_b = mesh_b.bvh_nodes();
    let tris_a = mesh_a.triangles();
    let tris_b = mesh_b.triangles();

    let (Some(root_a), Some(root_b)) = (nodes_a.first(), nodes_b.first()) else {
        return Err(CoreError::InvalidGeometry {
            operation: "sweep_mesh_collision".into(),
            reason: "mesh BVH is empty".into(),
        });
    };

    let mut best_t = 1.0_f32;
    let mut best_hit: Option<LinearSweepHit> = None;

    if let Some(root_enter) = swept_aabb_enter_time(
        root_a.aabb_min,
        root_a.aabb_max,
        root_b.aabb_min,
        root_b.aabb_max,
        delta,
        best_t,
    ) {
        let mut heap = BinaryHeap::new();
        heap.push(SweptBvhEntry {
            t_enter_bits: root_enter.to_bits(),
            node_a: 0,
            node_b: 0,
        });

        while let Some(entry) = heap.pop() {
            let t_enter = f32::from_bits(entry.t_enter_bits);
            if best_hit.is_some() && t_enter > best_t + SWEEP_EPS {
                break;
            }
            let (Some(na), Some(nb)) = (
                nodes_a.get(entry.node_a as usize),
                nodes_b.get(entry.node_b as usize),
            ) else {
                continue;
            };

            if na.count > 0 && nb.count > 0 {
                let sa = na.left_or_first as usize;
                let ea = sa.saturating_add(na.count as usize).min(tris_a.len());
                let sb = nb.left_or_first as usize;
                let eb = sb.saturating_add(nb.count as usize).min(tris_b.len());

                for ta in &tris_a[sa..ea] {
                    let Some(pa) = mesh_a.triangle_positions(ta) else {
                        continue;
                    };
                    for tb in &tris_b[sb..eb] {
                        if swept_aabb_enter_time(
                            ta.aabb_min,
                            ta.aabb_max,
                            tb.aabb_min,
                            tb.aabb_max,
                            delta,
                            best_t,
                        )
                        .is_none()
                        {
                            continue;
                        }
                        let Some(pb) = mesh_b.triangle_positions(tb) else {
                            continue;
                        };
                        if let Some((tc, pt, normal, is_face_hit)) = swept_triangles_linear_toi(
                            pa, ta.normal, pb, tb.normal, delta, delta_unit, best_t,
                        ) {
                            let improves = match best_hit {
                                None => tc <= 1.0 + SWEEP_EPS,
                                Some(prev) => {
                                    if tc + 1e-5 < best_t {
                                        true
                                    } else if (tc - best_t).abs() <= 1e-5 {
                                        // On tied TOI, prefer face contacts over edge-edge cross products
                                        // and prefer the normal most directly opposing the motion.
                                        (is_face_hit && !prev.is_face_hit)
                                            || (is_face_hit == prev.is_face_hit
                                                && normal.dot(delta_unit)
                                                    < prev.contact_normal.dot(delta_unit) - 1e-4)
                                    } else {
                                        false
                                    }
                                }
                            };
                            if !improves {
                                continue;
                            }
                            // Verify true inward penetration (filters out pure tangential sliding/grazing).
                            let is_real_hit = if closed_a || closed_b {
                                meshes_penetrate_with_offset_a(
                                    mesh_a,
                                    mesh_b,
                                    delta * (tc + probe_dt),
                                    closed_a,
                                    closed_b,
                                )
                            } else {
                                normal.dot(delta_unit) < -1e-4
                            };
                            if is_real_hit {
                                best_t = tc.clamp(0.0, 1.0);
                                best_hit = Some(LinearSweepHit {
                                    toi: best_t,
                                    contact_point: pt,
                                    contact_normal: normal,
                                    face_id_a: ta.face_id,
                                    face_id_b: tb.face_id,
                                    is_face_hit,
                                });
                            }
                        }
                    }
                }
            } else {
                let expand_a = if na.count > 0 {
                    false
                } else if nb.count > 0 {
                    true
                } else {
                    let ext_a = (na.aabb_max - na.aabb_min).length_squared();
                    let ext_b = (nb.aabb_max - nb.aabb_min).length_squared();
                    ext_a >= ext_b
                };

                if expand_a {
                    let left = na.left_or_first;
                    let right = left.saturating_add(1);
                    for child_a in [left, right] {
                        if let Some(ca) = nodes_a.get(child_a as usize) {
                            if let Some(te) = swept_aabb_enter_time(
                                ca.aabb_min,
                                ca.aabb_max,
                                nb.aabb_min,
                                nb.aabb_max,
                                delta,
                                best_t,
                            ) {
                                heap.push(SweptBvhEntry {
                                    t_enter_bits: te.to_bits(),
                                    node_a: child_a,
                                    node_b: entry.node_b,
                                });
                            }
                        }
                    }
                } else {
                    let left = nb.left_or_first;
                    let right = left.saturating_add(1);
                    for child_b in [left, right] {
                        if let Some(cb) = nodes_b.get(child_b as usize) {
                            if let Some(te) = swept_aabb_enter_time(
                                na.aabb_min,
                                na.aabb_max,
                                cb.aabb_min,
                                cb.aabb_max,
                                delta,
                                best_t,
                            ) {
                                heap.push(SweptBvhEntry {
                                    t_enter_bits: te.to_bits(),
                                    node_a: entry.node_a,
                                    node_b: child_b,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(hit) = best_hit {
        return Ok(hit_report(
            motion,
            hit.toi,
            hit.contact_point,
            hit.contact_normal,
            Some(hit.face_id_a),
            Some(hit.face_id_b),
            0.0,
        ));
    }

    // No collision along [0, 1]; measure minimum clearance along the linear trajectory.
    let mut posed = mesh_a.clone();
    let mut min_clearance = dist0;
    for t in [0.25_f32, 0.5, 0.75, 1.0] {
        mesh_a.refit_from_rigid(Quat::IDENTITY, Vec3::ZERO, delta * t, &mut posed);
        let pair = dual_bvh_closest_triangles(&posed, mesh_b)?;
        min_clearance = min_clearance.min(pair.distance_sq.max(0.0).sqrt());
    }

    Ok(clear_report(motion, min_clearance))
}

/// Conservative Advancement continuous collision solver for rotational, combined rigid-body,
/// and positive-clearance sweeps.
fn sweep_rigid_conservative_advancement(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
    motion: &SweepMotion,
    options: &SweepOptions,
    closed_a: bool,
    closed_b: bool,
    dist0: f32,
) -> Result<SweepCollisionReport, CoreError> {
    // Exact upper bound on the instantaneous speed of every point on mesh A.
    let mut r_max = 0.0_f32;
    for &v in mesh_a.vertices() {
        let rel = v - motion.pivot;
        let radial = rel - motion.rotation_axis * rel.dot(motion.rotation_axis);
        r_max = r_max.max(radial.length());
    }
    let max_point_speed = motion.translation.length() + motion.angle_rad.abs() * r_max;
    if max_point_speed <= SWEEP_EPS {
        return Ok(clear_report(motion, dist0));
    }

    let min_dim = min_nonzero_extent(mesh_a).min(min_nonzero_extent(mesh_b));
    let probe_dist = (0.08 * min_dim).clamp(2e-4, 2e-3);
    let probe_dt = (probe_dist / max_point_speed).clamp(1e-5, 1e-2);
    let min_step = (options.tolerance / max_point_speed).clamp(1e-5, 1e-3);

    let mut posed = mesh_a.clone();
    let mut t = 0.0_f32;
    let mut min_clearance = dist0;

    let check_violating = |pose: &SpatialMesh,
                           clearance: f32,
                           tol: f32|
     -> Result<(bool, MeshPairHit, f32), CoreError> {
        let pair = dual_bvh_closest_triangles(pose, mesh_b)?;
        let dist = pair.distance_sq.max(0.0).sqrt();
        let pen = meshes_penetrate(pose, mesh_b, closed_a, closed_b);
        let violating = if clearance > SWEEP_EPS {
            pen || dist < clearance - tol * 0.25
        } else {
            pen
        };
        Ok((violating, pair, dist))
    };

    for _ in 0..options.max_iterations {
        mesh_a.refit_from_rigid(
            motion.rotation_at(t),
            motion.pivot,
            motion.translation_at(t),
            &mut posed,
        );
        let pair = dual_bvh_closest_triangles(&posed, mesh_b)?;
        let dist = pair.distance_sq.max(0.0).sqrt();
        min_clearance = min_clearance.min(dist);

        let gap = dist - options.clearance;
        if gap > options.tolerance {
            let dt_ca = gap / max_point_speed;
            if dt_ca >= min_step {
                let t_next = (t + dt_ca).min(1.0);
                if t_next >= 1.0 - SWEEP_EPS {
                    mesh_a.refit_from_rigid(
                        motion.rotation_at(1.0),
                        motion.pivot,
                        motion.translation_at(1.0),
                        &mut posed,
                    );
                    let (viol_end, pair_end, dist_end) =
                        check_violating(&posed, options.clearance, options.tolerance)?;
                    min_clearance = min_clearance.min(dist_end);
                    if viol_end {
                        return finalize_bisected_hit(
                            mesh_a, mesh_b, motion, options, closed_a, closed_b, t, 1.0, &mut posed,
                        );
                    }
                    if dist_end <= options.clearance + options.tolerance {
                        mesh_a.refit_from_rigid(
                            motion.rotation_at(1.0 + probe_dt),
                            motion.pivot,
                            motion.translation_at(1.0 + probe_dt),
                            &mut posed,
                        );
                        let (viol_past, _, _) =
                            check_violating(&posed, options.clearance, options.tolerance)?;
                        if viol_past {
                            let vel = motion.point_velocity(pair_end.point_a, 1.0);
                            let normal = contact_normal_from_pair(&pair_end, vel);
                            return Ok(hit_report(
                                motion,
                                1.0,
                                (pair_end.point_a + pair_end.point_b) * 0.5,
                                normal,
                                Some(pair_end.face_id_a),
                                Some(pair_end.face_id_b),
                                dist_end.min(options.clearance),
                            ));
                        }
                    }
                    return Ok(clear_report(motion, min_clearance));
                }
                t = t_next;
            } else {
                // Close approach: advance by small `min_step` and bisect if contact is crossed.
                let t_next = (t + min_step).min(1.0);
                mesh_a.refit_from_rigid(
                    motion.rotation_at(t_next),
                    motion.pivot,
                    motion.translation_at(t_next),
                    &mut posed,
                );
                let (viol_next, pair_next, dist_next) =
                    check_violating(&posed, options.clearance, options.tolerance)?;
                min_clearance = min_clearance.min(dist_next);
                if viol_next {
                    return finalize_bisected_hit(
                        mesh_a, mesh_b, motion, options, closed_a, closed_b, t, t_next, &mut posed,
                    );
                }
                if t_next >= 1.0 - SWEEP_EPS {
                    if dist_next <= options.clearance + options.tolerance {
                        mesh_a.refit_from_rigid(
                            motion.rotation_at(1.0 + probe_dt),
                            motion.pivot,
                            motion.translation_at(1.0 + probe_dt),
                            &mut posed,
                        );
                        let (viol_past, _, _) =
                            check_violating(&posed, options.clearance, options.tolerance)?;
                        if viol_past {
                            let vel = motion.point_velocity(pair_next.point_a, 1.0);
                            let normal = contact_normal_from_pair(&pair_next, vel);
                            return Ok(hit_report(
                                motion,
                                1.0,
                                (pair_next.point_a + pair_next.point_b) * 0.5,
                                normal,
                                Some(pair_next.face_id_a),
                                Some(pair_next.face_id_b),
                                dist_next.min(options.clearance),
                            ));
                        }
                    }
                    return Ok(clear_report(motion, min_clearance));
                }
                t = t_next;
            }
        } else {
            // Within contact band (`dist <= clearance + tolerance`): distinguish approaching hit
            // from pure tangential sliding along a surface.
            let t_probe = t + probe_dt;
            mesh_a.refit_from_rigid(
                motion.rotation_at(t_probe),
                motion.pivot,
                motion.translation_at(t_probe),
                &mut posed,
            );
            let (viol_probe, _, _) = check_violating(&posed, options.clearance, options.tolerance)?;
            if viol_probe {
                if t <= SWEEP_EPS {
                    let vel = motion.point_velocity(pair.point_a, 0.0);
                    let normal = contact_normal_from_pair(&pair, vel);
                    return Ok(hit_report(
                        motion,
                        0.0,
                        (pair.point_a + pair.point_b) * 0.5,
                        normal,
                        Some(pair.face_id_a),
                        Some(pair.face_id_b),
                        dist.min(options.clearance),
                    ));
                }
                if t >= 1.0 - SWEEP_EPS {
                    let vel = motion.point_velocity(pair.point_a, 1.0);
                    let normal = contact_normal_from_pair(&pair, vel);
                    return Ok(hit_report(
                        motion,
                        1.0,
                        (pair.point_a + pair.point_b) * 0.5,
                        normal,
                        Some(pair.face_id_a),
                        Some(pair.face_id_b),
                        dist.min(options.clearance),
                    ));
                }
                return finalize_bisected_hit(
                    mesh_a,
                    mesh_b,
                    motion,
                    options,
                    closed_a,
                    closed_b,
                    t,
                    t_probe.min(1.0),
                    &mut posed,
                );
            }

            if t >= 1.0 - SWEEP_EPS {
                return Ok(clear_report(motion, min_clearance));
            }

            // Pure tangential sliding / separating: advance by a bounded step and verify no crossing.
            let dt_slide = (min_step * 16.0).clamp(5e-3, 0.02).min(1.0 - t);
            let t_next = (t + dt_slide).min(1.0);
            mesh_a.refit_from_rigid(
                motion.rotation_at(t_next),
                motion.pivot,
                motion.translation_at(t_next),
                &mut posed,
            );
            let (viol_next, _, dist_next) =
                check_violating(&posed, options.clearance, options.tolerance)?;
            min_clearance = min_clearance.min(dist_next);
            if viol_next {
                return finalize_bisected_hit(
                    mesh_a, mesh_b, motion, options, closed_a, closed_b, t, t_next, &mut posed,
                );
            }
            t = t_next;
        }
    }

    // Safety fallback if `max_iterations` was exhausted on an extreme grazing curve:
    // verify remaining `[t, 1.0]` in deterministic substeps so we never miss a late collision.
    const FALLBACK_STEPS: usize = 32;
    let mut prev_t = t;
    for k in 1..=FALLBACK_STEPS {
        let cur_t = t + (1.0 - t) * (k as f32 / FALLBACK_STEPS as f32);
        mesh_a.refit_from_rigid(
            motion.rotation_at(cur_t),
            motion.pivot,
            motion.translation_at(cur_t),
            &mut posed,
        );
        let (viol, _, dist) = check_violating(&posed, options.clearance, options.tolerance)?;
        min_clearance = min_clearance.min(dist);
        if viol {
            return finalize_bisected_hit(
                mesh_a, mesh_b, motion, options, closed_a, closed_b, prev_t, cur_t, &mut posed,
            );
        }
        prev_t = cur_t;
    }

    Ok(clear_report(motion, min_clearance))
}

#[allow(clippy::too_many_arguments)]
fn finalize_bisected_hit(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
    motion: &SweepMotion,
    options: &SweepOptions,
    closed_a: bool,
    closed_b: bool,
    mut t_clear: f32,
    mut t_hit: f32,
    posed: &mut SpatialMesh,
) -> Result<SweepCollisionReport, CoreError> {
    for _ in 0..BISECTION_ITERS {
        let mid = 0.5 * (t_clear + t_hit);
        mesh_a.refit_from_rigid(
            motion.rotation_at(mid),
            motion.pivot,
            motion.translation_at(mid),
            posed,
        );
        let pair = dual_bvh_closest_triangles(posed, mesh_b)?;
        let dist = pair.distance_sq.max(0.0).sqrt();
        let pen = meshes_penetrate(posed, mesh_b, closed_a, closed_b);
        let violating = if options.clearance > SWEEP_EPS {
            pen || dist < options.clearance - options.tolerance * 0.25
        } else {
            pen
        };
        if violating {
            t_hit = mid;
        } else {
            t_clear = mid;
        }
    }

    let toi = t_clear.clamp(0.0, 1.0);
    mesh_a.refit_from_rigid(
        motion.rotation_at(toi),
        motion.pivot,
        motion.translation_at(toi),
        posed,
    );
    let pair = dual_bvh_closest_triangles(posed, mesh_b)?;
    let vel = motion.point_velocity(pair.point_a, toi);
    let normal = contact_normal_from_pair(&pair, vel);
    let contact_point = (pair.point_a + pair.point_b) * 0.5;
    let min_clear = if options.clearance > SWEEP_EPS {
        pair.distance_sq.max(0.0).sqrt().min(options.clearance)
    } else {
        0.0
    };

    Ok(hit_report(
        motion,
        toi,
        contact_point,
        normal,
        Some(pair.face_id_a),
        Some(pair.face_id_b),
        min_clear,
    ))
}

/// Computes the earliest entry time `t in [0.0, t_max]` when AABB `[a_min + t*delta, a_max + t*delta]`
/// overlaps static AABB `[b_min, b_max]`, or `None` if disjoint throughout `[0.0, t_max]`.
fn swept_aabb_enter_time(
    a_min: Vec3,
    a_max: Vec3,
    b_min: Vec3,
    b_max: Vec3,
    delta: Vec3,
    t_max: f32,
) -> Option<f32> {
    let pad = Vec3::splat(SWEEP_TOUCH_EPS);
    let m_min = b_min - a_max - pad;
    let m_max = b_max - a_min + pad;

    let mut t_enter = 0.0_f32;
    let mut t_exit = t_max;

    for axis in 0..3 {
        let d = delta[axis];
        if d.abs() <= 1e-10 {
            if 0.0 < m_min[axis] || 0.0 > m_max[axis] {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let mut t0 = m_min[axis] * inv;
            let mut t1 = m_max[axis] * inv;
            if t0 > t1 {
                std::mem::swap(&mut t0, &mut t1);
            }
            t_enter = t_enter.max(t0);
            t_exit = t_exit.min(t1);
            if t_enter > t_exit {
                return None;
            }
        }
    }

    (t_exit >= 0.0 && t_enter <= t_max).then_some(t_enter.max(0.0))
}

/// Exact analytical first contact `(toi, contact_point, contact_normal, is_face_hit)` between
/// moving triangle `a + t * delta` (`t in [0.0, t_max]`) and static triangle `b`.
fn swept_triangles_linear_toi(
    a: [Vec3; 3],
    normal_a: Vec3,
    b: [Vec3; 3],
    normal_b: Vec3,
    delta: Vec3,
    delta_unit: Vec3,
    t_max: f32,
) -> Option<(f32, Vec3, Vec3, bool)> {
    let mut best: Option<(f32, Vec3, Vec3, bool)> = None;
    let mut consider = |t: f32, pt: Vec3, raw_normal: Vec3, is_face_hit: bool| {
        if !t.is_finite() || t < -SWEEP_EPS || t > t_max + SWEEP_EPS {
            return;
        }
        let tc = t.clamp(0.0, t_max);
        let n = orient_normal_opposing(raw_normal, delta_unit);
        let better = match best {
            None => true,
            Some((bt, _, bn, b_face)) => {
                if tc + 1e-5 < bt {
                    true
                } else if (tc - bt).abs() <= 1e-5 {
                    (is_face_hit && !b_face)
                        || (is_face_hit == b_face && n.dot(delta_unit) < bn.dot(delta_unit) - 1e-4)
                } else {
                    false
                }
            }
        };
        if better {
            best = Some((tc, pt, n, is_face_hit));
        }
    };

    // 1. Vertices of A sweeping as rays `va + t * delta` against static triangle B.
    for &va in &a {
        if let Some((t, hit_pt)) = ray_hits_triangle_in_range(va, delta, b, t_max) {
            consider(t, hit_pt, normal_b, true);
        }
    }

    // 2. Vertices of B sweeping backwards `vb - t * delta` against triangle A.
    let neg_delta = -delta;
    for &vb in &b {
        if let Some((t, _)) = ray_hits_triangle_in_range(vb, neg_delta, a, t_max) {
            // World-space contact occurs at static vertex `vb`.
            consider(t, vb, -normal_a, true);
        }
    }

    // 3. All 9 edge-edge analytical sweeps: moving edge `ea + t*delta` vs static edge `eb`.
    const EDGES: [(usize, usize); 3] = [(0, 1), (1, 2), (2, 0)];
    for &(ia0, ia1) in &EDGES {
        let a0 = a[ia0];
        let a1 = a[ia1];
        let ea = a1 - a0;
        for &(ib0, ib1) in &EDGES {
            let b0 = b[ib0];
            let b1 = b[ib1];
            let eb = b1 - b0;
            let cross = ea.cross(eb);
            let cross_len_sq = cross.length_squared();
            if cross_len_sq <= DET_EPSILON {
                continue;
            }
            let denom = delta.dot(cross);
            if denom.abs() <= 1e-10 {
                continue;
            }
            let t = (b0 - a0).dot(cross) / denom;
            if !t.is_finite() || t < -SWEEP_EPS || t > t_max + SWEEP_EPS {
                continue;
            }
            let tc = t.clamp(0.0, t_max);
            let shift = delta * tc;
            let (pa, pb, _, _, dist_sq) =
                closest_points_segments_3d(a0 + shift, a1 + shift, b0, b1);
            if dist_sq <= 1e-7 {
                consider(tc, (pa + pb) * 0.5, cross / cross_len_sq.sqrt(), false);
            }
        }
    }

    best
}

fn ray_hits_triangle_in_range(
    origin: Vec3,
    dir: Vec3,
    tri: [Vec3; 3],
    t_max: f32,
) -> Option<(f32, Vec3)> {
    let e1 = tri[1] - tri[0];
    let e2 = tri[2] - tri[0];
    let pvec = dir.cross(e2);
    let det = e1.dot(pvec);
    if det.abs() <= DET_EPSILON {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = origin - tri[0];
    let u = tvec.dot(pvec) * inv_det;
    if !(-MATH_EPSILON..=1.0 + MATH_EPSILON).contains(&u) {
        return None;
    }
    let qvec = tvec.cross(e1);
    let v = dir.dot(qvec) * inv_det;
    if v < -MATH_EPSILON || u + v > 1.0 + MATH_EPSILON {
        return None;
    }
    let t = e2.dot(qvec) * inv_det;
    if !t.is_finite() || t < -SWEEP_EPS || t > t_max + SWEEP_EPS {
        return None;
    }
    let tc = t.clamp(0.0, t_max);
    Some((tc, origin + dir * tc))
}

fn orient_normal_opposing(raw_normal: Vec3, motion_dir: Vec3) -> Vec3 {
    let mut n = raw_normal.normalize_or_zero();
    if n.length_squared() <= DET_EPSILON {
        n = (-motion_dir).try_normalize().unwrap_or(Vec3::Y);
    }
    if n.dot(motion_dir) > 0.0 {
        n = -n;
    }
    n
}

fn contact_normal_from_pair(pair: &MeshPairHit, approach_vel: Vec3) -> Vec3 {
    let sep = pair.point_a - pair.point_b;
    let mut n = if sep.length_squared() > 1e-8 {
        sep.normalize()
    } else if pair.normal_b.length_squared() > DET_EPSILON {
        pair.normal_b.normalize()
    } else if pair.normal_a.length_squared() > DET_EPSILON {
        -pair.normal_a.normalize()
    } else {
        Vec3::Y
    };
    if approach_vel.length_squared() > DET_EPSILON && n.dot(approach_vel) > 0.0 {
        n = -n;
    }
    n
}

fn min_nonzero_extent(mesh: &SpatialMesh) -> f32 {
    let s = mesh.aabb().size();
    let mut best = f32::INFINITY;
    for dim in [s.x, s.y, s.z] {
        if dim > 1e-4 {
            best = best.min(dim);
        }
    }
    if best.is_finite() {
        best
    } else {
        1.0
    }
}

fn clear_report(motion: &SweepMotion, minimum_clearance: f32) -> SweepCollisionReport {
    let total_distance = motion.translation.length();
    let total_angle_deg = motion.angle_rad.abs().to_degrees();
    SweepCollisionReport {
        hit: false,
        initially_colliding: false,
        toi: None,
        safe_t: 1.0,
        total_distance,
        safe_distance: total_distance,
        total_angle_deg,
        safe_angle_deg: total_angle_deg,
        safe_translation: motion.translation,
        contact_point: None,
        contact_normal: None,
        face_id_a: None,
        face_id_b: None,
        minimum_clearance: minimum_clearance.max(0.0),
    }
}

fn hit_report(
    motion: &SweepMotion,
    toi: f32,
    contact_point: Vec3,
    contact_normal: Vec3,
    face_id_a: Option<FaceId>,
    face_id_b: Option<FaceId>,
    minimum_clearance: f32,
) -> SweepCollisionReport {
    let safe_t = toi.clamp(0.0, 1.0);
    let total_distance = motion.translation.length();
    let total_angle_deg = motion.angle_rad.abs().to_degrees();
    SweepCollisionReport {
        hit: true,
        initially_colliding: false,
        toi: Some(safe_t),
        safe_t,
        total_distance,
        safe_distance: total_distance * safe_t,
        total_angle_deg,
        safe_angle_deg: total_angle_deg * safe_t,
        safe_translation: motion.translation * safe_t,
        contact_point: Some(contact_point),
        contact_normal: Some(contact_normal),
        face_id_a,
        face_id_b,
        minimum_clearance: minimum_clearance.max(0.0),
    }
}
