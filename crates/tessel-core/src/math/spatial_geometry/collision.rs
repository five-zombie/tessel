//! OBB & Triangle-BVH collision detection, contact points, exact overlap volume,
//! Minimum Translation Vector (`mtv`), and clearance-aware collision resolution (`SG2`, Issue #13).

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::FaceId;

use super::super::nano::{ensure_finite_f32, DET_EPSILON, MATH_EPSILON};
use super::super::spatial3d::{obb_clearance_and_penetration, Aabb3, Obb3};
use super::closest_distance::{
    aabb_aabb_dist_sq, bvh_closest_point_on_mesh, convex_gjk_epa_penetration,
    dual_bvh_closest_triangles, edge_piercing_triangle_depth, is_mesh_convex, point_in_closed_mesh,
    segment_intersects_triangle_3d, SpatialRelation,
};
use super::obb_pca::{fit_tight_obb_mesh, obb_corners};
use super::SpatialMesh;

const COLLISION_TOUCH_EPS: f32 = 1e-4;
const COLLISION_TOUCH_EPS_SQ: f32 = COLLISION_TOUCH_EPS * COLLISION_TOUCH_EPS;
const COPLANAR_EPS: f32 = 1e-4;
const CONTACT_DEDUP_EPS_SQ: f32 = 1e-6;
const MAX_REPORTED_CONTACTS: usize = 64;
const MAX_CONVEX_CLIP_PLANES: usize = 64;
const NON_CONVEX_VOLUME_MAX_CELLS: usize = 4096;
const MAX_MTV_DIRECTIONS: usize = 24;

/// Collision detection granularity (`SG2`, Issue #13).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollisionMode {
    /// Tight Oriented Bounding Box 15-axis SAT collision (fast, eliminates AABB tilt false positives).
    Obb,
    /// Full triangle-level dual-BVH narrowphase with AABB broadphase and tight-OBB midphase culling.
    #[default]
    TriangleBvh,
}

/// World-space contact point emitted by a collision query.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CollisionContact {
    pub point: Vec3,
    /// Unit contact normal pointing from mesh B outward toward mesh A.
    pub normal: Vec3,
    pub depth: f32,
    pub face_id_a: Option<FaceId>,
    pub face_id_b: Option<FaceId>,
}

/// Exact collision detection report returning contact points, penetration depth,
/// overlap volume, and Minimum Translation Vector (`mtv`) to separate mesh A from mesh B.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollisionReport {
    /// `true` when there is genuine volumetric overlap (or transverse triangle piercing for open meshes).
    pub colliding: bool,
    /// `true` when surfaces touch within tolerance without penetrating.
    pub touching: bool,
    pub relation: SpatialRelation,
    pub mode: CollisionMode,
    pub contact_points: Vec<CollisionContact>,
    pub intersecting_triangle_pairs: usize,
    /// Non-negative penetration depth (`0.0` when not colliding).
    pub penetration_depth: f32,
    /// Estimated or exact 3D intersection volume in cubic meters (`0.0` when not colliding or open).
    pub overlap_volume: f32,
    /// Minimum Translation Vector to translate mesh A out of mesh B (`Vec3::ZERO` when not colliding).
    pub mtv: Vec3,
    /// Unit direction of `mtv` pointing from B toward A (`Vec3::ZERO` when not colliding).
    pub mtv_direction: Vec3,
}

/// Clearance-aware collision resolution plan (`resolve_collision` kernel).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollisionResolutionReport {
    pub collision: CollisionReport,
    /// Requested minimum post-resolution surface clearance in meters (`>= 0.0`).
    pub clearance: f32,
    /// Translation vector to apply to mesh A to resolve penetration and satisfy `clearance`.
    pub resolved_translation_a: Vec3,
    /// Opposite translation vector (`-resolved_translation_a`) if moving mesh B instead.
    pub resolved_translation_b: Vec3,
    /// `true` when a non-zero displacement is required.
    pub needs_move: bool,
}

/// Exact intersection geometry between two 3D triangles.
#[derive(Debug, Clone, PartialEq)]
pub struct TriangleIntersection3D {
    pub points: Vec<Vec3>,
    pub midpoint: Vec3,
    pub is_coplanar: bool,
    /// `true` when at least one triangle edge strictly crosses the other triangle's plane.
    pub is_transverse: bool,
}

/// Computes the exact intersection points (segment endpoints or coplanar clipped polygon vertices)
/// between two 3D triangles `a` and `b`, or `None` if disjoint.
pub fn triangle_triangle_intersection_3d(
    a: [Vec3; 3],
    b: [Vec3; 3],
) -> Option<TriangleIntersection3D> {
    let na = (a[1] - a[0]).cross(a[2] - a[0]);
    let nb = (b[1] - b[0]).cross(b[2] - b[0]);
    let na_len = na.length();
    let nb_len = nb.length();
    if na_len <= 1e-7 || nb_len <= 1e-7 {
        return None;
    }
    let na_u = na / na_len;
    let nb_u = nb / nb_len;

    // Fast plane-side rejection tests.
    let da = [
        (a[0] - b[0]).dot(nb_u),
        (a[1] - b[0]).dot(nb_u),
        (a[2] - b[0]).dot(nb_u),
    ];
    if (da[0] > COPLANAR_EPS && da[1] > COPLANAR_EPS && da[2] > COPLANAR_EPS)
        || (da[0] < -COPLANAR_EPS && da[1] < -COPLANAR_EPS && da[2] < -COPLANAR_EPS)
    {
        return None;
    }

    let db = [
        (b[0] - a[0]).dot(na_u),
        (b[1] - a[0]).dot(na_u),
        (b[2] - a[0]).dot(na_u),
    ];
    if (db[0] > COPLANAR_EPS && db[1] > COPLANAR_EPS && db[2] > COPLANAR_EPS)
        || (db[0] < -COPLANAR_EPS && db[1] < -COPLANAR_EPS && db[2] < -COPLANAR_EPS)
    {
        return None;
    }

    // Coplanar case: all vertices of A lie in B's plane and normals are parallel.
    if da.iter().all(|d| d.abs() <= COPLANAR_EPS) && na_u.dot(nb_u).abs() > 0.999 {
        let poly = coplanar_triangle_overlap(a, b, nb_u);
        if poly.is_empty() {
            return None;
        }
        let midpoint = poly.iter().copied().sum::<Vec3>() / poly.len() as f32;
        return Some(TriangleIntersection3D {
            points: poly,
            midpoint,
            is_coplanar: true,
            is_transverse: false,
        });
    }

    // Non-coplanar case: intersect edges of A with B and edges of B with A.
    const EDGES: [(usize, usize); 3] = [(0, 1), (1, 2), (2, 0)];
    let mut pts: Vec<Vec3> = Vec::with_capacity(6);

    for &(i0, i1) in &EDGES {
        if let Some((pt, _, _)) = segment_intersects_triangle_3d(a[i0], a[i1], b) {
            push_unique_point(&mut pts, pt);
        }
    }
    for &(i0, i1) in &EDGES {
        if let Some((pt, _, _)) = segment_intersects_triangle_3d(b[i0], b[i1], a) {
            push_unique_point(&mut pts, pt);
        }
    }

    // Also detect edges lying directly inside the opposite triangle's plane.
    for &(i0, i1) in &EDGES {
        if da[i0].abs() <= COPLANAR_EPS && da[i1].abs() <= COPLANAR_EPS {
            for pt in clip_segment_to_triangle_plane(a[i0], a[i1], b, nb_u) {
                push_unique_point(&mut pts, pt);
            }
        }
        if db[i0].abs() <= COPLANAR_EPS && db[i1].abs() <= COPLANAR_EPS {
            for pt in clip_segment_to_triangle_plane(b[i0], b[i1], a, na_u) {
                push_unique_point(&mut pts, pt);
            }
        }
    }

    if pts.is_empty() {
        return None;
    }

    // Exact transverse piercing theorem: two non-coplanar triangles pierce each other transversely
    // if and only if BOTH triangles strictly straddle each other's plane AND share a positive-length
    // intersection segment (filters flush T-junctions such as a cube resting on a larger floor).
    let a_min = da[0].min(da[1]).min(da[2]);
    let a_max = da[0].max(da[1]).max(da[2]);
    let b_min = db[0].min(db[1]).min(db[2]);
    let b_max = db[0].max(db[1]).max(db[2]);
    let both_straddle = a_min < -COLLISION_TOUCH_EPS
        && a_max > COLLISION_TOUCH_EPS
        && b_min < -COLLISION_TOUCH_EPS
        && b_max > COLLISION_TOUCH_EPS;
    let has_positive_segment = pts.len() >= 2
        && pts
            .iter()
            .skip(1)
            .any(|&p| p.distance_squared(pts[0]) > CONTACT_DEDUP_EPS_SQ);
    let is_transverse = both_straddle && has_positive_segment;

    let midpoint = pts.iter().copied().sum::<Vec3>() / pts.len() as f32;
    Some(TriangleIntersection3D {
        points: pts,
        midpoint,
        is_coplanar: false,
        is_transverse,
    })
}

/// Computes the exact 3D intersection volume of two [`Obb3`] volumes via 3D half-space polygon clipping.
pub fn obb_overlap_volume(obb_a: &Obb3, obb_b: &Obb3) -> Result<f32, CoreError> {
    let a = Obb3::new(obb_a.center, obb_a.half_extents, obb_a.orientation)?;
    let b = Obb3::new(obb_b.center, obb_b.half_extents, obb_b.orientation)?;
    let clearance = obb_clearance_and_penetration(&a, &b);
    if !clearance.overlaps || clearance.penetration_depth <= COLLISION_TOUCH_EPS {
        return Ok(0.0);
    }
    let (vol, _) = clip_obb_intersection_volume_and_points(&a, &b);
    Ok(vol)
}

/// Checks collision between two [`Obb3`] volumes using exact 15-axis SAT, returning contact points,
/// exact `overlap_volume`, `penetration_depth`, and `mtv` (translating `obb_a` out of `obb_b`).
pub fn check_obb_collision(obb_a: &Obb3, obb_b: &Obb3) -> Result<CollisionReport, CoreError> {
    let a = Obb3::new(obb_a.center, obb_a.half_extents, obb_a.orientation)?;
    let b = Obb3::new(obb_b.center, obb_b.half_extents, obb_b.orientation)?;
    let sat = obb_clearance_and_penetration(&a, &b);

    if !sat.overlaps {
        if sat.clearance <= COLLISION_TOUCH_EPS {
            let contact_pt = closest_touch_point_obbs(&a, &b);
            let normal = if sat.axis.length_squared() > DET_EPSILON {
                -sat.axis.normalize()
            } else {
                Vec3::Y
            };
            return Ok(CollisionReport {
                colliding: false,
                touching: true,
                relation: SpatialRelation::Touching,
                mode: CollisionMode::Obb,
                contact_points: vec![CollisionContact {
                    point: contact_pt,
                    normal,
                    depth: 0.0,
                    face_id_a: None,
                    face_id_b: None,
                }],
                intersecting_triangle_pairs: 0,
                penetration_depth: 0.0,
                overlap_volume: 0.0,
                mtv: Vec3::ZERO,
                mtv_direction: Vec3::ZERO,
            });
        }
        return Ok(empty_separated_report(CollisionMode::Obb));
    }

    if sat.penetration_depth <= COLLISION_TOUCH_EPS {
        let contact_pt = closest_touch_point_obbs(&a, &b);
        let normal = if sat.axis.length_squared() > DET_EPSILON {
            -sat.axis.normalize()
        } else {
            Vec3::Y
        };
        return Ok(CollisionReport {
            colliding: false,
            touching: true,
            relation: SpatialRelation::Touching,
            mode: CollisionMode::Obb,
            contact_points: vec![CollisionContact {
                point: contact_pt,
                normal,
                depth: 0.0,
                face_id_a: None,
                face_id_b: None,
            }],
            intersecting_triangle_pairs: 0,
            penetration_depth: 0.0,
            overlap_volume: 0.0,
            mtv: Vec3::ZERO,
            mtv_direction: Vec3::ZERO,
        });
    }

    // `sat.axis` points from A toward B; translating A by `-sat.axis * depth` separates A from B.
    let mtv_dir = if sat.axis.length_squared() > DET_EPSILON {
        -sat.axis.normalize()
    } else {
        Vec3::Y
    };
    let mtv = mtv_dir * sat.penetration_depth;
    let (overlap_volume, poly_pts) = clip_obb_intersection_volume_and_points(&a, &b);
    let mut contact_points = Vec::new();
    if poly_pts.is_empty() {
        contact_points.push(CollisionContact {
            point: (a.center + b.center) * 0.5,
            normal: mtv_dir,
            depth: sat.penetration_depth,
            face_id_a: None,
            face_id_b: None,
        });
    } else {
        for pt in poly_pts.into_iter().take(MAX_REPORTED_CONTACTS) {
            contact_points.push(CollisionContact {
                point: pt,
                normal: mtv_dir,
                depth: sat.penetration_depth,
                face_id_a: None,
                face_id_b: None,
            });
        }
    }

    Ok(CollisionReport {
        colliding: true,
        touching: false,
        relation: SpatialRelation::Penetrating,
        mode: CollisionMode::Obb,
        contact_points,
        intersecting_triangle_pairs: 0,
        penetration_depth: sat.penetration_depth,
        overlap_volume,
        mtv,
        mtv_direction: mtv_dir,
    })
}

/// Checks collision between two [`SpatialMesh`] instances using either tight OBB SAT (`CollisionMode::Obb`)
/// or full AABB broadphase -> tight OBB midphase -> dual triangle-BVH narrowphase (`CollisionMode::TriangleBvh`).
pub fn check_mesh_collision(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
    mode: CollisionMode,
) -> Result<CollisionReport, CoreError> {
    // Stage 1: AABB broadphase (expanded by touch epsilon).
    if aabb_aabb_dist_sq(
        mesh_a.aabb().min,
        mesh_a.aabb().max,
        mesh_b.aabb().min,
        mesh_b.aabb().max,
    ) > COLLISION_TOUCH_EPS_SQ
    {
        return Ok(empty_separated_report(mode));
    }

    // Stage 2: Tight PCA-fitted OBB midphase (eliminates tilted AABB false positives).
    let obb_a = fit_tight_obb_mesh(mesh_a)?.obb;
    let obb_b = fit_tight_obb_mesh(mesh_b)?.obb;
    let obb_report = check_obb_collision(&obb_a, &obb_b)?;
    if mode == CollisionMode::Obb {
        return Ok(obb_report);
    }
    if !obb_report.colliding && !obb_report.touching {
        return Ok(empty_separated_report(CollisionMode::TriangleBvh));
    }

    // Stage 3: Dual Triangle-BVH narrowphase.
    let closed_a = mesh_a.is_closed_manifold();
    let closed_b = mesh_b.is_closed_manifold();
    let tri_hits = collect_dual_bvh_triangle_intersections(mesh_a, mesh_b);
    let intersecting_triangle_pairs = tri_hits.len();
    let has_transverse_piercing = tri_hits.iter().any(|h| h.is_transverse);

    // Detect volumetric penetration (including fully nested or identical coinciding closed solids).
    let a_in_b = closed_b && has_strictly_interior_sample(mesh_a, mesh_b, Vec3::ZERO, closed_a);
    let b_in_a = closed_a && has_strictly_interior_sample(mesh_b, mesh_a, Vec3::ZERO, closed_b);
    let volumetric_overlap = a_in_b || b_in_a;

    // For closed solid pairs, flush surface contact without transverse piercing or interior overlap
    // is `Touching` (NOT penetrating). For open sheets, transverse piercing is a true collision.
    let is_colliding = has_transverse_piercing || volumetric_overlap;

    if !is_colliding {
        if !tri_hits.is_empty() {
            let contacts = build_contacts_from_tri_hits(&tri_hits, Vec3::ZERO, 0.0);
            return Ok(CollisionReport {
                colliding: false,
                touching: true,
                relation: SpatialRelation::Touching,
                mode: CollisionMode::TriangleBvh,
                contact_points: contacts,
                intersecting_triangle_pairs,
                penetration_depth: 0.0,
                overlap_volume: 0.0,
                mtv: Vec3::ZERO,
                mtv_direction: Vec3::ZERO,
            });
        }
        // Check exact closest distance to catch near-touching within COLLISION_TOUCH_EPS.
        let pair = dual_bvh_closest_triangles(mesh_a, mesh_b)?;
        let dist = pair.distance_sq.max(0.0).sqrt();
        if dist <= COLLISION_TOUCH_EPS {
            let normal = if pair.normal_b.length_squared() > DET_EPSILON {
                pair.normal_b
            } else {
                Vec3::Y
            };
            return Ok(CollisionReport {
                colliding: false,
                touching: true,
                relation: SpatialRelation::Touching,
                mode: CollisionMode::TriangleBvh,
                contact_points: vec![CollisionContact {
                    point: (pair.point_a + pair.point_b) * 0.5,
                    normal,
                    depth: 0.0,
                    face_id_a: Some(pair.face_id_a),
                    face_id_b: Some(pair.face_id_b),
                }],
                intersecting_triangle_pairs: 0,
                penetration_depth: 0.0,
                overlap_volume: 0.0,
                mtv: Vec3::ZERO,
                mtv_direction: Vec3::ZERO,
            });
        }
        return Ok(empty_separated_report(CollisionMode::TriangleBvh));
    }

    // Stage 4: Exact MTV & penetration depth.
    let convex_a = closed_a && is_mesh_convex(mesh_a);
    let convex_b = closed_b && is_mesh_convex(mesh_b);

    let (mtv, mtv_dir, penetration_depth, epa_witness) = if convex_a && convex_b {
        if let Some(epa) = convex_gjk_epa_penetration(mesh_a.vertices(), mesh_b.vertices()) {
            let dir = -epa.normal_a_to_b.normalize_or_zero();
            if epa.depth > COLLISION_TOUCH_EPS && dir.length_squared() > DET_EPSILON {
                // Verify EPA MTV resolves penetration (guards against tiny EPA tolerance under-shoot).
                let verified_depth = if !meshes_penetrate_with_offset_a(
                    mesh_a,
                    mesh_b,
                    dir * epa.depth,
                    closed_a,
                    closed_b,
                ) {
                    Some(epa.depth)
                } else {
                    let bump = epa.depth + 5e-4;
                    if !meshes_penetrate_with_offset_a(
                        mesh_a,
                        mesh_b,
                        dir * bump,
                        closed_a,
                        closed_b,
                    ) {
                        let mut lo = epa.depth;
                        let mut hi = bump;
                        for _ in 0..8 {
                            let mid = 0.5 * (lo + hi);
                            if meshes_penetrate_with_offset_a(
                                mesh_a,
                                mesh_b,
                                dir * mid,
                                closed_a,
                                closed_b,
                            ) {
                                lo = mid;
                            } else {
                                hi = mid;
                            }
                        }
                        Some(hi)
                    } else {
                        None
                    }
                };
                if let Some(depth) = verified_depth {
                    (
                        dir * depth,
                        dir,
                        depth,
                        Some((epa.witness_a, epa.witness_b)),
                    )
                } else {
                    let (m, d, depth) = compute_non_convex_mtv(
                        mesh_a,
                        mesh_b,
                        &tri_hits,
                        obb_report.mtv_direction,
                        closed_a,
                        closed_b,
                    )?;
                    (m, d, depth, None)
                }
            } else {
                let (m, d, depth) = compute_non_convex_mtv(
                    mesh_a,
                    mesh_b,
                    &tri_hits,
                    obb_report.mtv_direction,
                    closed_a,
                    closed_b,
                )?;
                (m, d, depth, None)
            }
        } else {
            let (m, d, depth) = compute_non_convex_mtv(
                mesh_a,
                mesh_b,
                &tri_hits,
                obb_report.mtv_direction,
                closed_a,
                closed_b,
            )?;
            (m, d, depth, None)
        }
    } else {
        let (m, d, depth) = compute_non_convex_mtv(
            mesh_a,
            mesh_b,
            &tri_hits,
            obb_report.mtv_direction,
            closed_a,
            closed_b,
        )?;
        (m, d, depth, None)
    };

    // Stage 5: Exact or stratified overlap volume (0.0 for open sheets).
    let overlap_volume = if closed_a && closed_b {
        if convex_a && convex_b {
            convex_meshes_overlap_volume(mesh_a, mesh_b)
                .unwrap_or_else(|| estimate_non_convex_overlap_volume(mesh_a, mesh_b))
        } else {
            estimate_non_convex_overlap_volume(mesh_a, mesh_b)
        }
    } else {
        0.0
    };

    // Stage 6: Contact points.
    let mut contact_points = build_contacts_from_tri_hits(&tri_hits, mtv_dir, penetration_depth);
    if contact_points.is_empty() {
        let pt = match epa_witness {
            Some((wa, wb)) => (wa + wb) * 0.5,
            None => (mesh_a.aabb().center() + mesh_b.aabb().center()) * 0.5,
        };
        contact_points.push(CollisionContact {
            point: pt,
            normal: mtv_dir,
            depth: penetration_depth,
            face_id_a: None,
            face_id_b: None,
        });
    }

    Ok(CollisionReport {
        colliding: true,
        touching: false,
        relation: SpatialRelation::Penetrating,
        mode: CollisionMode::TriangleBvh,
        contact_points,
        intersecting_triangle_pairs,
        penetration_depth,
        overlap_volume,
        mtv,
        mtv_direction: mtv_dir,
    })
}

/// Computes the exact translation vector needed to resolve collision between `mesh_a` and `mesh_b`
/// while leaving at least `clearance` meters of gap (`clearance >= 0.0`).
pub fn compute_collision_resolution(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
    clearance: f32,
    mode: CollisionMode,
) -> Result<CollisionResolutionReport, CoreError> {
    let clearance = ensure_finite_f32(clearance)?;
    if clearance < 0.0 {
        return Err(CoreError::OutOfBounds);
    }

    let collision = check_mesh_collision(mesh_a, mesh_b, mode)?;
    if collision.colliding {
        let dist = collision.penetration_depth + clearance;
        let dir = if collision.mtv_direction.length_squared() > DET_EPSILON {
            collision.mtv_direction
        } else {
            Vec3::Y
        };
        let trans_a = dir * dist;
        return Ok(CollisionResolutionReport {
            collision,
            clearance,
            resolved_translation_a: trans_a,
            resolved_translation_b: -trans_a,
            needs_move: dist > 0.0,
        });
    }

    if clearance <= COLLISION_TOUCH_EPS {
        return Ok(CollisionResolutionReport {
            collision,
            clearance,
            resolved_translation_a: Vec3::ZERO,
            resolved_translation_b: Vec3::ZERO,
            needs_move: false,
        });
    }

    // Not colliding, but a positive clearance was requested: check if current gap < clearance.
    let (gap, sep_dir_b_to_a) = match mode {
        CollisionMode::Obb => {
            let obb_a = fit_tight_obb_mesh(mesh_a)?.obb;
            let obb_b = fit_tight_obb_mesh(mesh_b)?.obb;
            let sat = obb_clearance_and_penetration(&obb_a, &obb_b);
            let dir = if sat.axis.length_squared() > DET_EPSILON {
                -sat.axis.normalize()
            } else {
                (obb_a.center - obb_b.center)
                    .try_normalize()
                    .unwrap_or(Vec3::Y)
            };
            (sat.clearance, dir)
        }
        CollisionMode::TriangleBvh => {
            let pair = dual_bvh_closest_triangles(mesh_a, mesh_b)?;
            let gap = pair.distance_sq.max(0.0).sqrt();
            let raw = pair.point_a - pair.point_b;
            let dir = if raw.length_squared() > DET_EPSILON {
                raw.normalize()
            } else if pair.normal_b.length_squared() > DET_EPSILON {
                pair.normal_b
            } else {
                (mesh_a.aabb().center() - mesh_b.aabb().center())
                    .try_normalize()
                    .unwrap_or(Vec3::Y)
            };
            (gap, dir)
        }
    };

    if gap + COLLISION_TOUCH_EPS < clearance {
        let push = clearance - gap;
        let trans_a = sep_dir_b_to_a * push;
        Ok(CollisionResolutionReport {
            collision,
            clearance,
            resolved_translation_a: trans_a,
            resolved_translation_b: -trans_a,
            needs_move: true,
        })
    } else {
        Ok(CollisionResolutionReport {
            collision,
            clearance,
            resolved_translation_a: Vec3::ZERO,
            resolved_translation_b: Vec3::ZERO,
            needs_move: false,
        })
    }
}

/// Fast exact penetration test between `mesh_a` (shifted by `offset_a`) and `mesh_b`
/// without cloning or rebuilding either BVH.
pub(crate) fn meshes_penetrate_with_offset_a(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
    offset_a: Vec3,
    closed_a: bool,
    closed_b: bool,
) -> bool {
    let a_min = mesh_a.aabb().min + offset_a;
    let a_max = mesh_a.aabb().max + offset_a;
    if aabb_aabb_dist_sq(a_min, a_max, mesh_b.aabb().min, mesh_b.aabb().max)
        > COLLISION_TOUCH_EPS_SQ
    {
        return false;
    }

    // 1. Check transverse triangle-triangle piercing via dual BVH (early exit on first hit).
    if dual_bvh_has_transverse_piercing(mesh_a, mesh_b, offset_a) {
        return true;
    }

    // 2. Check strictly interior containment samples (catches nested and identical solids).
    if closed_b && has_strictly_interior_sample(mesh_a, mesh_b, offset_a, closed_a) {
        return true;
    }
    if closed_a && has_strictly_interior_sample(mesh_b, mesh_a, -offset_a, closed_b) {
        return true;
    }

    false
}

/// Fast exact penetration predicate for two unshifted meshes (used during rigid sweep refinement).
pub(crate) fn meshes_penetrate(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
    closed_a: bool,
    closed_b: bool,
) -> bool {
    meshes_penetrate_with_offset_a(mesh_a, mesh_b, Vec3::ZERO, closed_a, closed_b)
}

/// Fast `O(log T)` BVH ray-parity point-in-closed-mesh check with exact solid-angle fallback
/// on grazing edge/vertex rays.
pub(crate) fn point_in_closed_mesh_fast(mesh: &SpatialMesh, point: Vec3) -> bool {
    if !mesh.aabb().contains_point(point) {
        return false;
    }
    let nodes = mesh.bvh_nodes();
    let tris = mesh.triangles();
    if nodes.is_empty() {
        return false;
    }

    // Deterministic irrational-ratio unit direction to minimize edge/vertex hits.
    let dir = Vec3::new(0.731_291, 0.517_432, 0.444_168).normalize();
    let inv_dir = Vec3::new(1.0 / dir.x, 1.0 / dir.y, 1.0 / dir.z);

    let mut stack = [0u32; 64];
    let mut sp = 1usize;
    stack[0] = 0;

    let mut hits = 0usize;
    let mut ambiguous = false;

    while sp > 0 {
        sp -= 1;
        let Some(node) = nodes.get(stack[sp] as usize) else {
            continue;
        };
        if !ray_intersects_aabb_pos(point, inv_dir, node.aabb_min, node.aabb_max) {
            continue;
        }
        if node.count > 0 {
            let start = node.left_or_first as usize;
            let end = start.saturating_add(node.count as usize).min(tris.len());
            for tri in &tris[start..end] {
                if !ray_intersects_aabb_pos(point, inv_dir, tri.aabb_min, tri.aabb_max) {
                    continue;
                }
                let Some([v0, v1, v2]) = mesh.triangle_positions(tri) else {
                    continue;
                };
                let e1 = v1 - v0;
                let e2 = v2 - v0;
                let pvec = dir.cross(e2);
                let det = e1.dot(pvec);
                if det.abs() <= 1e-7 {
                    continue;
                }
                let inv_det = 1.0 / det;
                let tvec = point - v0;
                let u = tvec.dot(pvec) * inv_det;
                if !(-1e-4..=1.0 + 1e-4).contains(&u) {
                    continue;
                }
                let qvec = tvec.cross(e1);
                let v = dir.dot(qvec) * inv_det;
                if v < -1e-4 || u + v > 1.0 + 1e-4 {
                    continue;
                }
                let t = e2.dot(qvec) * inv_det;
                if !t.is_finite() || t < -1e-4 {
                    continue;
                }
                let w = 1.0 - u - v;
                if t <= 1e-4 || u <= 1e-4 || v <= 1e-4 || w <= 1e-4 {
                    ambiguous = true;
                    break;
                }
                hits += 1;
            }
            if ambiguous {
                break;
            }
        } else {
            let left = node.left_or_first;
            let right = left.saturating_add(1);
            if sp + 2 <= stack.len() {
                stack[sp] = right;
                stack[sp + 1] = left;
                sp += 2;
            }
        }
    }

    if ambiguous {
        point_in_closed_mesh(mesh, point).unwrap_or(false)
    } else {
        hits % 2 == 1
    }
}

#[derive(Debug, Clone)]
struct TriIntersectionHit {
    point: Vec3,
    face_id_a: FaceId,
    face_id_b: FaceId,
    normal_a: Vec3,
    normal_b: Vec3,
    is_transverse: bool,
}

fn empty_separated_report(mode: CollisionMode) -> CollisionReport {
    CollisionReport {
        colliding: false,
        touching: false,
        relation: SpatialRelation::Separated,
        mode,
        contact_points: Vec::new(),
        intersecting_triangle_pairs: 0,
        penetration_depth: 0.0,
        overlap_volume: 0.0,
        mtv: Vec3::ZERO,
        mtv_direction: Vec3::ZERO,
    }
}

fn collect_dual_bvh_triangle_intersections(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
) -> Vec<TriIntersectionHit> {
    let nodes_a = mesh_a.bvh_nodes();
    let nodes_b = mesh_b.bvh_nodes();
    let tris_a = mesh_a.triangles();
    let tris_b = mesh_b.triangles();
    if nodes_a.is_empty() || nodes_b.is_empty() {
        return Vec::new();
    }

    let mut stack = vec![(0u32, 0u32)];
    let mut hits = Vec::new();

    while let Some((ia, ib)) = stack.pop() {
        let (Some(na), Some(nb)) = (nodes_a.get(ia as usize), nodes_b.get(ib as usize)) else {
            continue;
        };
        if aabb_aabb_dist_sq(na.aabb_min, na.aabb_max, nb.aabb_min, nb.aabb_max)
            > COLLISION_TOUCH_EPS_SQ
        {
            continue;
        }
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
                    if aabb_aabb_dist_sq(ta.aabb_min, ta.aabb_max, tb.aabb_min, tb.aabb_max)
                        > COLLISION_TOUCH_EPS_SQ
                    {
                        continue;
                    }
                    let Some(pb) = mesh_b.triangle_positions(tb) else {
                        continue;
                    };
                    if let Some(ix) = triangle_triangle_intersection_3d(pa, pb) {
                        hits.push(TriIntersectionHit {
                            point: ix.midpoint,
                            face_id_a: ta.face_id,
                            face_id_b: tb.face_id,
                            normal_a: ta.normal,
                            normal_b: tb.normal,
                            is_transverse: ix.is_transverse,
                        });
                    }
                }
            }
        } else if na.count > 0 {
            let left = nb.left_or_first;
            stack.push((ia, left));
            stack.push((ia, left.saturating_add(1)));
        } else if nb.count > 0 {
            let left = na.left_or_first;
            stack.push((left, ib));
            stack.push((left.saturating_add(1), ib));
        } else {
            let ext_a = (na.aabb_max - na.aabb_min).length_squared();
            let ext_b = (nb.aabb_max - nb.aabb_min).length_squared();
            if ext_a >= ext_b {
                let left = na.left_or_first;
                stack.push((left, ib));
                stack.push((left.saturating_add(1), ib));
            } else {
                let left = nb.left_or_first;
                stack.push((ia, left));
                stack.push((ia, left.saturating_add(1)));
            }
        }
    }

    hits
}

fn dual_bvh_has_transverse_piercing(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
    offset_a: Vec3,
) -> bool {
    let nodes_a = mesh_a.bvh_nodes();
    let nodes_b = mesh_b.bvh_nodes();
    let tris_a = mesh_a.triangles();
    let tris_b = mesh_b.triangles();
    if nodes_a.is_empty() || nodes_b.is_empty() {
        return false;
    }

    let mut stack = vec![(0u32, 0u32)];
    while let Some((ia, ib)) = stack.pop() {
        let (Some(na), Some(nb)) = (nodes_a.get(ia as usize), nodes_b.get(ib as usize)) else {
            continue;
        };
        if aabb_aabb_dist_sq(
            na.aabb_min + offset_a,
            na.aabb_max + offset_a,
            nb.aabb_min,
            nb.aabb_max,
        ) > COLLISION_TOUCH_EPS_SQ
        {
            continue;
        }
        if na.count > 0 && nb.count > 0 {
            let sa = na.left_or_first as usize;
            let ea = sa.saturating_add(na.count as usize).min(tris_a.len());
            let sb = nb.left_or_first as usize;
            let eb = sb.saturating_add(nb.count as usize).min(tris_b.len());
            for ta in &tris_a[sa..ea] {
                let ta_min = ta.aabb_min + offset_a;
                let ta_max = ta.aabb_max + offset_a;
                let Some(raw_pa) = mesh_a.triangle_positions(ta) else {
                    continue;
                };
                let pa = [
                    raw_pa[0] + offset_a,
                    raw_pa[1] + offset_a,
                    raw_pa[2] + offset_a,
                ];
                for tb in &tris_b[sb..eb] {
                    if aabb_aabb_dist_sq(ta_min, ta_max, tb.aabb_min, tb.aabb_max)
                        > COLLISION_TOUCH_EPS_SQ
                    {
                        continue;
                    }
                    let Some(pb) = mesh_b.triangle_positions(tb) else {
                        continue;
                    };
                    if edge_piercing_triangle_depth(pa, ta.normal, pb, tb.normal)
                        > COLLISION_TOUCH_EPS
                        || edge_piercing_triangle_depth(pb, tb.normal, pa, ta.normal)
                            > COLLISION_TOUCH_EPS
                    {
                        return true;
                    }
                }
            }
        } else if na.count > 0 {
            let left = nb.left_or_first;
            stack.push((ia, left));
            stack.push((ia, left.saturating_add(1)));
        } else if nb.count > 0 {
            let left = na.left_or_first;
            stack.push((left, ib));
            stack.push((left.saturating_add(1), ib));
        } else {
            let ext_a = (na.aabb_max - na.aabb_min).length_squared();
            let ext_b = (nb.aabb_max - nb.aabb_min).length_squared();
            if ext_a >= ext_b {
                let left = na.left_or_first;
                stack.push((left, ib));
                stack.push((left.saturating_add(1), ib));
            } else {
                let left = nb.left_or_first;
                stack.push((ia, left));
                stack.push((ia, left.saturating_add(1)));
            }
        }
    }
    false
}

/// Returns `true` if any point of `probe` (shifted by `offset_probe`) lies strictly inside the
/// closed solid `host` (with distance > `COLLISION_TOUCH_EPS` from `host`'s boundary).
///
/// Includes inward-nudged interior samples when `probe_is_closed` is `true` so identical
/// coinciding solids (whose vertices all sit on the boundary) are still detected as penetrating.
fn has_strictly_interior_sample(
    probe: &SpatialMesh,
    host: &SpatialMesh,
    offset_probe: Vec3,
    probe_is_closed: bool,
) -> bool {
    let host_aabb = host.aabb();
    let is_strictly_in_host = |pt: Vec3| -> bool {
        if !host_aabb.contains_point(pt) {
            return false;
        }
        let Ok(hit) = bvh_closest_point_on_mesh(pt, host) else {
            return false;
        };
        if hit.distance_sq <= COLLISION_TOUCH_EPS_SQ {
            return false;
        }
        point_in_closed_mesh_fast(host, pt)
    };

    for &v in probe.vertices() {
        if is_strictly_in_host(v + offset_probe) {
            return true;
        }
    }

    let min_dim = probe
        .aabb()
        .size()
        .x
        .min(probe.aabb().size().y)
        .min(probe.aabb().size().z)
        .max(1e-3);
    let inset = (min_dim * 0.05).clamp(5e-4, 0.02);

    if probe_is_closed {
        let center_local = probe.aabb().center();
        if point_in_closed_mesh_fast(probe, center_local)
            && is_strictly_in_host(center_local + offset_probe)
        {
            return true;
        }
    }

    for tri in probe.triangles() {
        let Some([v0, v1, v2]) = probe.triangle_positions(tri) else {
            continue;
        };
        if is_strictly_in_host(tri.centroid + offset_probe)
            || is_strictly_in_host((v0 + v1) * 0.5 + offset_probe)
            || is_strictly_in_host((v1 + v2) * 0.5 + offset_probe)
            || is_strictly_in_host((v2 + v0) * 0.5 + offset_probe)
        {
            return true;
        }
        if probe_is_closed {
            let inward = tri.centroid - tri.normal * inset;
            if point_in_closed_mesh_fast(probe, inward)
                && is_strictly_in_host(inward + offset_probe)
            {
                return true;
            }
        }
    }

    false
}

/// Computes a verified minimum translation vector (MTV) separating `mesh_a` from `mesh_b`
/// across contact face normals, interior escape directions, OBB SAT axis, and principal axes.
fn compute_non_convex_mtv(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
    tri_hits: &[TriIntersectionHit],
    obb_mtv_dir: Vec3,
    closed_a: bool,
    closed_b: bool,
) -> Result<(Vec3, Vec3, f32), CoreError> {
    let mut dirs: Vec<Vec3> = Vec::with_capacity(MAX_MTV_DIRECTIONS);

    // 1. Dominant outward face normals from intersecting triangles of B and negated normals of A.
    let mut normal_buckets: Vec<(Vec3, usize)> = Vec::new();
    for hit in tri_hits {
        for cand in [hit.normal_b, -hit.normal_a] {
            let n = cand.normalize_or_zero();
            if n.length_squared() <= DET_EPSILON {
                continue;
            }
            if let Some((_, count)) = normal_buckets.iter_mut().find(|(d, _)| d.dot(n) > 0.995) {
                *count += 1;
            } else if normal_buckets.len() < 32 {
                normal_buckets.push((n, 1));
            }
        }
    }
    normal_buckets.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (n, _) in normal_buckets.into_iter().take(10) {
        push_unique_dir(&mut dirs, n);
    }

    // 2. Interior escape directions for vertices of A strictly inside B (and vice versa).
    if closed_b {
        let mut best_esc = (0.0_f32, Vec3::ZERO);
        for &va in mesh_a.vertices() {
            if mesh_b.aabb().contains_point(va) && point_in_closed_mesh_fast(mesh_b, va) {
                if let Ok(hit) = bvh_closest_point_on_mesh(va, mesh_b) {
                    let d = hit.distance_sq.sqrt();
                    let esc = (hit.point - va).normalize_or_zero();
                    if d > best_esc.0 && esc.length_squared() > DET_EPSILON {
                        best_esc = (d, esc);
                    }
                }
            }
        }
        if best_esc.0 > COLLISION_TOUCH_EPS {
            push_unique_dir(&mut dirs, best_esc.1);
        }
    }
    if closed_a {
        let mut best_esc = (0.0_f32, Vec3::ZERO);
        for &vb in mesh_b.vertices() {
            if mesh_a.aabb().contains_point(vb) && point_in_closed_mesh_fast(mesh_a, vb) {
                if let Ok(hit) = bvh_closest_point_on_mesh(vb, mesh_a) {
                    let d = hit.distance_sq.sqrt();
                    let esc = (vb - hit.point).normalize_or_zero();
                    if d > best_esc.0 && esc.length_squared() > DET_EPSILON {
                        best_esc = (d, esc);
                    }
                }
            }
        }
        if best_esc.0 > COLLISION_TOUCH_EPS {
            push_unique_dir(&mut dirs, best_esc.1);
        }
    }

    // 3. OBB SAT separation direction, centroid axis, and canonical world axes.
    if obb_mtv_dir.length_squared() > DET_EPSILON {
        push_unique_dir(&mut dirs, obb_mtv_dir);
        push_unique_dir(&mut dirs, -obb_mtv_dir);
    }
    let centroid_dir = (mesh_a.aabb().center() - mesh_b.aabb().center()).normalize_or_zero();
    if centroid_dir.length_squared() > DET_EPSILON {
        push_unique_dir(&mut dirs, centroid_dir);
    }
    for axis in [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ] {
        push_unique_dir(&mut dirs, axis);
    }

    let mut best_dist = f32::INFINITY;
    let mut best_dir = Vec3::Y;

    for dir in dirs.into_iter().take(MAX_MTV_DIRECTIONS) {
        let s_bound = directional_clear_upper_bound(mesh_a, mesh_b, dir);
        let search_max = s_bound.min(best_dist);
        if search_max <= COLLISION_TOUCH_EPS {
            continue;
        }

        // Scan ascending sub-intervals to find the nearest collision-free pocket (crucial for
        // non-convex notches like L-shapes or U-shapes where `search_max` overshoots a pocket).
        const PROBE_STEPS: usize = 8;
        let mut clear_hi: Option<f32> = None;
        let mut pen_lo = 0.0_f32;
        for step in 1..=PROBE_STEPS {
            let s = search_max * (step as f32 / PROBE_STEPS as f32);
            if !meshes_penetrate_with_offset_a(mesh_a, mesh_b, dir * s, closed_a, closed_b) {
                clear_hi = Some(s);
                break;
            }
            pen_lo = s;
        }

        let Some(mut hi) = clear_hi else {
            continue;
        };
        let mut lo = pen_lo;

        // 16 binary-search steps give precision `<= search_max / 65536`.
        for _ in 0..16 {
            let mid = 0.5 * (lo + hi);
            if meshes_penetrate_with_offset_a(mesh_a, mesh_b, dir * mid, closed_a, closed_b) {
                lo = mid;
            } else {
                hi = mid;
            }
        }

        if hi < best_dist {
            best_dist = hi;
            best_dir = dir;
        }
    }

    if !best_dist.is_finite() {
        let fallback_dir = if obb_mtv_dir.length_squared() > DET_EPSILON {
            obb_mtv_dir
        } else {
            Vec3::Y
        };
        let fallback_dist = directional_clear_upper_bound(mesh_a, mesh_b, fallback_dir);
        return Ok((fallback_dir * fallback_dist, fallback_dir, fallback_dist));
    }

    Ok((best_dir * best_dist, best_dir, best_dist))
}

fn directional_clear_upper_bound(mesh_a: &SpatialMesh, mesh_b: &SpatialMesh, dir: Vec3) -> f32 {
    let mut min_a = f32::INFINITY;
    for &v in mesh_a.vertices() {
        min_a = min_a.min(v.dot(dir));
    }
    let mut max_b = f32::NEG_INFINITY;
    for &v in mesh_b.vertices() {
        max_b = max_b.max(v.dot(dir));
    }
    (max_b - min_a).max(0.0) + 2e-3
}

fn build_contacts_from_tri_hits(
    tri_hits: &[TriIntersectionHit],
    fallback_normal: Vec3,
    depth: f32,
) -> Vec<CollisionContact> {
    let mut contacts: Vec<CollisionContact> = Vec::new();
    for hit in tri_hits {
        if contacts.len() >= MAX_REPORTED_CONTACTS {
            break;
        }
        if contacts
            .iter()
            .any(|c| c.point.distance_squared(hit.point) <= CONTACT_DEDUP_EPS_SQ)
        {
            continue;
        }
        let normal = if fallback_normal.length_squared() > DET_EPSILON {
            fallback_normal
        } else if hit.normal_b.length_squared() > DET_EPSILON {
            hit.normal_b
        } else {
            Vec3::Y
        };
        contacts.push(CollisionContact {
            point: hit.point,
            normal,
            depth,
            face_id_a: Some(hit.face_id_a),
            face_id_b: Some(hit.face_id_b),
        });
    }
    contacts
}

fn push_unique_point(pts: &mut Vec<Vec3>, p: Vec3) {
    if !pts
        .iter()
        .any(|q| q.distance_squared(p) <= CONTACT_DEDUP_EPS_SQ)
    {
        pts.push(p);
    }
}

fn push_unique_dir(dirs: &mut Vec<Vec3>, raw: Vec3) {
    let d = raw.normalize_or_zero();
    if d.length_squared() <= DET_EPSILON {
        return;
    }
    if !dirs.iter().any(|existing| existing.dot(d) > 0.995) {
        dirs.push(d);
    }
}

fn closest_touch_point_obbs(a: &Obb3, b: &Obb3) -> Vec3 {
    let ca = obb_corners(a);
    let cb = obb_corners(b);
    let mut best_sq = f32::INFINITY;
    let mut best_mid = (a.center + b.center) * 0.5;
    for &va in &ca {
        let pb = b.closest_point(va);
        let d_sq = va.distance_squared(pb);
        if d_sq < best_sq {
            best_sq = d_sq;
            best_mid = (va + pb) * 0.5;
        }
    }
    for &vb in &cb {
        let pa = a.closest_point(vb);
        let d_sq = pa.distance_squared(vb);
        if d_sq < best_sq {
            best_sq = d_sq;
            best_mid = (pa + vb) * 0.5;
        }
    }
    best_mid
}

/// 3D half-space plane `{ x : normal . x <= d }`.
#[derive(Debug, Clone, Copy)]
struct HalfSpace {
    normal: Vec3,
    d: f32,
}

fn obb_faces_and_planes(obb: &Obb3) -> ([([Vec3; 4], HalfSpace); 6], [HalfSpace; 6]) {
    let c = obb_corners(obb);
    let axes = obb.axes();
    let he = obb.half_extents;
    let make_plane = |normal: Vec3, offset: f32| HalfSpace {
        normal,
        d: normal.dot(obb.center) + offset,
    };

    let p_px = make_plane(axes[0], he.x);
    let p_nx = make_plane(-axes[0], he.x);
    let p_py = make_plane(axes[1], he.y);
    let p_ny = make_plane(-axes[1], he.y);
    let p_pz = make_plane(axes[2], he.z);
    let p_nz = make_plane(-axes[2], he.z);

    // Outward CCW quads matching corner bitmask (bit0=+X, bit1=+Y, bit2=+Z).
    let faces = [
        ([c[5], c[1], c[3], c[7]], p_px),
        ([c[0], c[4], c[6], c[2]], p_nx),
        ([c[6], c[7], c[3], c[2]], p_py),
        ([c[0], c[1], c[5], c[4]], p_ny),
        ([c[4], c[5], c[7], c[6]], p_pz),
        ([c[1], c[0], c[2], c[3]], p_nz),
    ];
    let planes = [p_px, p_nx, p_py, p_ny, p_pz, p_nz];
    (faces, planes)
}

fn clip_polygon_against_half_space(poly: &[Vec3], hs: HalfSpace) -> Vec<Vec3> {
    if poly.is_empty() {
        return Vec::new();
    }
    let eps = 1e-5;
    let mut out = Vec::with_capacity(poly.len() + 1);
    let mut prev = poly[poly.len() - 1];
    let mut prev_dist = hs.normal.dot(prev) - hs.d;

    for &curr in poly {
        let curr_dist = hs.normal.dot(curr) - hs.d;
        let prev_in = prev_dist <= eps;
        let curr_in = curr_dist <= eps;

        if curr_in {
            if !prev_in {
                let denom = prev_dist - curr_dist;
                if denom.abs() > DET_EPSILON {
                    let t = (prev_dist / denom).clamp(0.0, 1.0);
                    out.push(prev.lerp(curr, t));
                }
            }
            out.push(curr);
        } else if prev_in {
            let denom = prev_dist - curr_dist;
            if denom.abs() > DET_EPSILON {
                let t = (prev_dist / denom).clamp(0.0, 1.0);
                out.push(prev.lerp(curr, t));
            }
        }

        prev = curr;
        prev_dist = curr_dist;
    }
    out
}

fn clip_polygon_against_planes(initial: &[Vec3], planes: &[HalfSpace]) -> Vec<Vec3> {
    let mut poly = initial.to_vec();
    for &hs in planes {
        poly = clip_polygon_against_half_space(&poly, hs);
        if poly.len() < 3 {
            return Vec::new();
        }
    }
    poly
}

fn clip_obb_intersection_volume_and_points(a: &Obb3, b: &Obb3) -> (f32, Vec<Vec3>) {
    let (faces_a, planes_a) = obb_faces_and_planes(a);
    let (faces_b, planes_b) = obb_faces_and_planes(b);

    let mut clipped_faces: Vec<Vec<Vec3>> = Vec::with_capacity(12);
    let mut unique_pts: Vec<Vec3> = Vec::new();

    for (quad, _) in &faces_a {
        let clipped = clip_polygon_against_planes(quad, &planes_b);
        if clipped.len() >= 3 {
            for &p in &clipped {
                push_unique_point(&mut unique_pts, p);
            }
            clipped_faces.push(clipped);
        }
    }

    for (quad, plane_b) in &faces_b {
        // Skip coplanar same-facing boundary planes already contributed by A.
        let dup_plane = planes_a
            .iter()
            .any(|pa| pa.normal.dot(plane_b.normal) > 0.9999 && (pa.d - plane_b.d).abs() <= 1e-4);
        if dup_plane {
            continue;
        }
        let clipped = clip_polygon_against_planes(quad, &planes_a);
        if clipped.len() >= 3 {
            for &p in &clipped {
                push_unique_point(&mut unique_pts, p);
            }
            clipped_faces.push(clipped);
        }
    }

    let vol = integrate_closed_polygons_volume(&clipped_faces);
    (vol, unique_pts)
}

fn convex_meshes_overlap_volume(mesh_a: &SpatialMesh, mesh_b: &SpatialMesh) -> Option<f32> {
    let planes_a = extract_unique_half_spaces(mesh_a)?;
    let planes_b = extract_unique_half_spaces(mesh_b)?;

    let mut clipped_faces: Vec<Vec<Vec3>> = Vec::new();
    for tri in mesh_a.triangles() {
        let [v0, v1, v2] = mesh_a.triangle_positions(tri)?;
        let clipped = clip_polygon_against_planes(&[v0, v1, v2], &planes_b);
        if clipped.len() >= 3 {
            clipped_faces.push(clipped);
        }
    }

    let scale = mesh_a
        .aabb()
        .size()
        .length()
        .max(mesh_b.aabb().size().length())
        .max(1.0);
    let plane_tol = 1e-4 * scale;

    for tri in mesh_b.triangles() {
        let [v0, v1, v2] = mesh_b.triangle_positions(tri)?;
        let d_b = tri.normal.dot(v0);
        let dup_plane = planes_a
            .iter()
            .any(|pa| pa.normal.dot(tri.normal) > 0.9999 && (pa.d - d_b).abs() <= plane_tol);
        if dup_plane {
            continue;
        }
        let clipped = clip_polygon_against_planes(&[v0, v1, v2], &planes_a);
        if clipped.len() >= 3 {
            clipped_faces.push(clipped);
        }
    }

    Some(integrate_closed_polygons_volume(&clipped_faces))
}

fn extract_unique_half_spaces(mesh: &SpatialMesh) -> Option<Vec<HalfSpace>> {
    let scale = mesh.aabb().size().length().max(1.0);
    let tol = 1e-4 * scale;
    let mut planes: Vec<HalfSpace> = Vec::new();

    for tri in mesh.triangles() {
        let [v0, _, _] = mesh.triangle_positions(tri)?;
        let n = tri.normal;
        let d = n.dot(v0);
        if planes
            .iter()
            .any(|p| p.normal.dot(n) > 0.9999 && (p.d - d).abs() <= tol)
        {
            continue;
        }
        if planes.len() >= MAX_CONVEX_CLIP_PLANES {
            return None;
        }
        planes.push(HalfSpace { normal: n, d });
    }
    Some(planes)
}

fn integrate_closed_polygons_volume(faces: &[Vec<Vec3>]) -> f32 {
    if faces.len() < 4 {
        return 0.0;
    }
    let mut ref_sum = [0.0_f64; 3];
    let mut count = 0usize;
    for poly in faces {
        for &p in poly {
            ref_sum[0] += p.x as f64;
            ref_sum[1] += p.y as f64;
            ref_sum[2] += p.z as f64;
            count += 1;
        }
    }
    if count == 0 {
        return 0.0;
    }
    let ox = ref_sum[0] / count as f64;
    let oy = ref_sum[1] / count as f64;
    let oz = ref_sum[2] / count as f64;

    let mut vol6 = 0.0_f64;
    for poly in faces {
        if poly.len() < 3 {
            continue;
        }
        let a = poly[0];
        let p0 = [a.x as f64 - ox, a.y as f64 - oy, a.z as f64 - oz];
        for k in 1..(poly.len() - 1) {
            let b = poly[k];
            let c = poly[k + 1];
            let p1 = [b.x as f64 - ox, b.y as f64 - oy, b.z as f64 - oz];
            let p2 = [c.x as f64 - ox, c.y as f64 - oy, c.z as f64 - oz];
            let cx = p1[1] * p2[2] - p1[2] * p2[1];
            let cy = p1[2] * p2[0] - p1[0] * p2[2];
            let cz = p1[0] * p2[1] - p1[1] * p2[0];
            vol6 += p0[0] * cx + p0[1] * cy + p0[2] * cz;
        }
    }
    (vol6 / 6.0).max(0.0) as f32
}

/// Deterministic stratified grid integration of intersection volume inside `aabb_a ∩ aabb_b`
/// for non-convex closed meshes.
fn estimate_non_convex_overlap_volume(mesh_a: &SpatialMesh, mesh_b: &SpatialMesh) -> f32 {
    let min = mesh_a.aabb().min.max(mesh_b.aabb().min);
    let max = mesh_a.aabb().max.min(mesh_b.aabb().max);
    let size = max - min;
    if size.x <= COLLISION_TOUCH_EPS
        || size.y <= COLLISION_TOUCH_EPS
        || size.z <= COLLISION_TOUCH_EPS
    {
        return 0.0;
    }
    let overlap_box = Aabb3 { min, max };
    let box_vol = overlap_box.volume();
    if box_vol <= 0.0 {
        return 0.0;
    }

    // Choose axis subdivisions proportional to box dimensions within `NON_CONVEX_VOLUME_MAX_CELLS`.
    let scale = (NON_CONVEX_VOLUME_MAX_CELLS as f32 / box_vol).cbrt();
    let nx = ((size.x * scale).round() as usize).clamp(6, 24);
    let ny = ((size.y * scale).round() as usize).clamp(6, 24);
    let nz = ((size.z * scale).round() as usize).clamp(6, 24);

    let dx = size.x / nx as f32;
    let dy = size.y / ny as f32;
    let dz = size.z / nz as f32;
    let mut inside_count = 0usize;

    for ix in 0..nx {
        let x = min.x + (ix as f32 + 0.5) * dx;
        for iy in 0..ny {
            let y = min.y + (iy as f32 + 0.5) * dy;
            for iz in 0..nz {
                let z = min.z + (iz as f32 + 0.5) * dz;
                let p = Vec3::new(x, y, z);
                if point_in_closed_mesh_fast(mesh_a, p) && point_in_closed_mesh_fast(mesh_b, p) {
                    inside_count += 1;
                }
            }
        }
    }

    let total_cells = (nx * ny * nz) as f32;
    box_vol * (inside_count as f32 / total_cells)
}

#[inline]
fn ray_intersects_aabb_pos(origin: Vec3, inv_dir: Vec3, bmin: Vec3, bmax: Vec3) -> bool {
    let t1 = (bmin - origin) * inv_dir;
    let t2 = (bmax - origin) * inv_dir;
    let tmin = t1.min(t2).max_element().max(0.0);
    let tmax = t1.max(t2).min_element();
    tmax >= tmin
}

fn coplanar_triangle_overlap(a: [Vec3; 3], b: [Vec3; 3], plane_normal: Vec3) -> Vec<Vec3> {
    let (u_axis, v_axis) = orthonormal_plane_basis(plane_normal);
    let origin = b[0];

    let to_2d = |p: Vec3| -> Vec2 {
        let d = p - origin;
        Vec2::new(d.dot(u_axis), d.dot(v_axis))
    };
    let to_3d = |q: Vec2| -> Vec3 { origin + u_axis * q.x + v_axis * q.y };

    let mut poly = vec![to_2d(a[0]), to_2d(a[1]), to_2d(a[2])];
    let mut clip = [to_2d(b[0]), to_2d(b[1]), to_2d(b[2])];
    // Ensure clip triangle is CCW in 2D.
    let area2 = (clip[1] - clip[0]).perp_dot(clip[2] - clip[0]);
    if area2 < 0.0 {
        clip.swap(1, 2);
    }

    for i in 0..3 {
        let e0 = clip[i];
        let e1 = clip[(i + 1) % 3];
        poly = clip_poly_2d_left_of_edge(&poly, e0, e1);
        if poly.is_empty() {
            return Vec::new();
        }
    }

    let mut out = Vec::with_capacity(poly.len());
    for q in poly {
        push_unique_point(&mut out, to_3d(q));
    }
    out
}

fn clip_segment_to_triangle_plane(
    p0: Vec3,
    p1: Vec3,
    tri: [Vec3; 3],
    tri_normal: Vec3,
) -> Vec<Vec3> {
    let (u_axis, v_axis) = orthonormal_plane_basis(tri_normal);
    let origin = tri[0];
    let to_2d = |p: Vec3| -> Vec2 {
        let d = p - origin;
        Vec2::new(d.dot(u_axis), d.dot(v_axis))
    };
    let to_3d = |q: Vec2| -> Vec3 { origin + u_axis * q.x + v_axis * q.y };

    let mut s0 = to_2d(p0);
    let mut s1 = to_2d(p1);
    let mut clip = [to_2d(tri[0]), to_2d(tri[1]), to_2d(tri[2])];
    if (clip[1] - clip[0]).perp_dot(clip[2] - clip[0]) < 0.0 {
        clip.swap(1, 2);
    }

    for i in 0..3 {
        let e0 = clip[i];
        let e1 = clip[(i + 1) % 3];
        let edge = e1 - e0;
        let d0 = edge.perp_dot(s0 - e0);
        let d1 = edge.perp_dot(s1 - e0);
        if d0 < -MATH_EPSILON && d1 < -MATH_EPSILON {
            return Vec::new();
        }
        if d0 < -MATH_EPSILON {
            let t = (d0 / (d0 - d1)).clamp(0.0, 1.0);
            s0 = s0.lerp(s1, t);
        } else if d1 < -MATH_EPSILON {
            let t = (d0 / (d0 - d1)).clamp(0.0, 1.0);
            s1 = s0.lerp(s1, t);
        }
    }

    let mut out = Vec::with_capacity(2);
    push_unique_point(&mut out, to_3d(s0));
    push_unique_point(&mut out, to_3d(s1));
    out
}

fn clip_poly_2d_left_of_edge(poly: &[Vec2], e0: Vec2, e1: Vec2) -> Vec<Vec2> {
    if poly.is_empty() {
        return Vec::new();
    }
    let edge = e1 - e0;
    let mut out = Vec::with_capacity(poly.len() + 1);
    let mut prev = poly[poly.len() - 1];
    let mut prev_d = edge.perp_dot(prev - e0);

    for &curr in poly {
        let curr_d = edge.perp_dot(curr - e0);
        let prev_in = prev_d >= -MATH_EPSILON;
        let curr_in = curr_d >= -MATH_EPSILON;

        if curr_in {
            if !prev_in {
                let denom = prev_d - curr_d;
                if denom.abs() > DET_EPSILON {
                    let t = (prev_d / denom).clamp(0.0, 1.0);
                    out.push(prev.lerp(curr, t));
                }
            }
            out.push(curr);
        } else if prev_in {
            let denom = prev_d - curr_d;
            if denom.abs() > DET_EPSILON {
                let t = (prev_d / denom).clamp(0.0, 1.0);
                out.push(prev.lerp(curr, t));
            }
        }

        prev = curr;
        prev_d = curr_d;
    }
    out
}

fn orthonormal_plane_basis(normal: Vec3) -> (Vec3, Vec3) {
    let n = normal.normalize_or_zero();
    let seed = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    let u = (seed - n * seed.dot(n)).normalize_or_zero();
    let v = n.cross(u).normalize_or_zero();
    (u, v)
}
