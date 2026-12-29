//! Headless scene-graph bridge for SG1/SG2 spatial geometry kernels (`SG3`, Issue #13):
//! - Converts `SceneState` 3D nodes (`PolyMesh`, `VoxelVolume`, `Group`, `Decal`) to world-space [`SpatialMesh`]
//! - Resolves collision displacements (`CollisionMoveTarget`) into parent-local [`Transform`]s
//! - Computes plane-match / target-angle local [`Transform`]s with optional world-space pivot
//! - Provides conservative swept-AABB broadphase bounds for scene-wide continuous sweep queries

use std::collections::{BTreeMap, BTreeSet};

use glam::{Mat4, Quat, Vec3};

use crate::character::{safe_decompose_trs, safe_quat_normalize};
use crate::error::CoreError;
use crate::math::{
    aabbs_overlap, check_mesh_collision, compute_collision_resolution, ensure_finite_f32,
    ensure_finite_quat, ensure_finite_vec3, sweep_mesh_collision_with_options, Aabb3,
    CollisionMode, CollisionReport, CollisionResolutionReport, Obb3, SpatialMesh,
    SweepCollisionReport, SweepMotion, SweepOptions, DET_EPSILON,
};
use crate::mesh::FaceId;
use crate::scene::{
    is_ancestor_or_self, is_node_effectively_visible, world_delta_to_local_translation, NodeId,
    NodeKind, SceneState, Transform, TwoLevelBvh,
};
use crate::voxel::try_greedy_mesh_volume;

/// Which participant(s) to translate when resolving a pairwise node collision (`SG3`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CollisionMoveTarget {
    /// Translate node A by `+resolved_translation_a`.
    #[default]
    Source,
    /// Translate node B by `+resolved_translation_b`.
    Target,
    /// Split the separation displacement equally between node A (`+0.5`) and node B (`-0.5`).
    Split,
}

/// Planned parent-local transform update for a single node during collision resolution.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeTransformResolution {
    pub node_id: NodeId,
    pub transform: Transform,
    pub world_delta: Vec3,
}

/// Complete scene-level collision resolution plan combining the pure [`CollisionResolutionReport`]
/// with concrete parent-local [`Transform`] updates ready for the `Command` bus.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneCollisionResolution {
    pub report: CollisionResolutionReport,
    pub move_target: CollisionMoveTarget,
    pub moves: Vec<NodeTransformResolution>,
}

/// Extracts the world-space rotation quaternion of `node_id`.
pub fn node_world_rotation(scene: &SceneState, node_id: NodeId) -> Result<Quat, CoreError> {
    if !scene.nodes.contains_key(&node_id) {
        return Err(CoreError::NodeNotFound(node_id));
    }
    let world_mat = scene.node_world_matrix(node_id);
    if !world_mat.is_finite() {
        return Err(CoreError::InvalidGeometry {
            operation: "node_world_rotation".into(),
            reason: format!("node {} has a non-finite world matrix", node_id.0),
        });
    }
    let (_s, rot, _t) = safe_decompose_trs(world_mat);
    Ok(safe_quat_normalize(rot))
}

/// Extracts the world-space origin position of `node_id`.
pub fn node_world_origin(scene: &SceneState, node_id: NodeId) -> Result<Vec3, CoreError> {
    if !scene.nodes.contains_key(&node_id) {
        return Err(CoreError::NodeNotFound(node_id));
    }
    let world_mat = scene.node_world_matrix(node_id);
    if !world_mat.is_finite() {
        return Err(CoreError::InvalidGeometry {
            operation: "node_world_origin".into(),
            reason: format!("node {} has a non-finite world matrix", node_id.0),
        });
    }
    ensure_finite_vec3(world_mat.transform_point3(Vec3::ZERO))
}

/// Builds a validated world-space [`SpatialMesh`] for a 3D scene node (`PolyMesh`, `VoxelVolume`,
/// `Group` subtree, or `Decal`).
///
/// - For `PolyMesh`: preserves original `FaceId` and `VertexId` indices via [`SpatialMesh::from_poly_mesh`].
/// - For `VoxelVolume`: uses exact greedy meshing with vertex welding (watertight for closed voxel
///   solids), falling back to the volume's oriented local AABB box if greedy span exceeds limits.
/// - For `Group`: merges all visible descendant 3D nodes in deterministic `NodeId` order.
pub fn build_node_spatial_mesh(
    scene: &SceneState,
    node_id: NodeId,
) -> Result<SpatialMesh, CoreError> {
    let node = scene
        .nodes
        .get(&node_id)
        .ok_or(CoreError::NodeNotFound(node_id))?;

    match node.kind {
        NodeKind::PolyMesh => {
            let mesh =
                scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .ok_or_else(|| CoreError::InvalidGeometry {
                        operation: "build_node_spatial_mesh".into(),
                        reason: format!("node {} has no PolyMesh payload", node_id.0),
                    })?;
            let world_mat = scene.node_world_matrix(node_id);
            validate_world_matrix(world_mat, node_id)?;
            SpatialMesh::from_poly_mesh(mesh, world_mat)
        }
        NodeKind::VoxelVolume => build_voxel_spatial_mesh(scene, node_id),
        NodeKind::Decal => build_decal_spatial_mesh(scene, node_id),
        NodeKind::Group => build_group_spatial_mesh(scene, node_id),
        NodeKind::PixelCanvas | NodeKind::RigRoot | NodeKind::Light => {
            Err(CoreError::InvalidGeometry {
                operation: "build_node_spatial_mesh".into(),
                reason: format!(
                    "node {} ('{}') of kind {:?} does not have 3D solid geometry",
                    node_id.0, node.name, node.kind
                ),
            })
        }
    }
}

/// Computes the area-weighted outward world-space unit normal of `face_id` on `node_id`.
pub fn area_weighted_node_face_normal(
    scene: &SceneState,
    node_id: NodeId,
    face_id: FaceId,
) -> Result<Vec3, CoreError> {
    let spatial = build_node_spatial_mesh(scene, node_id)?;
    let mut accum = Vec3::ZERO;
    let mut found = false;
    for tri in spatial.triangles() {
        if tri.face_id == face_id {
            if let Some([v0, v1, v2]) = spatial.triangle_positions(tri) {
                accum += (v1 - v0).cross(v2 - v0);
                found = true;
            }
        }
    }
    if !found {
        return Err(CoreError::OutOfBounds);
    }
    let len_sq = accum.length_squared();
    if !len_sq.is_finite() || len_sq <= DET_EPSILON {
        return Err(CoreError::InvalidGeometry {
            operation: "area_weighted_node_face_normal".into(),
            reason: format!("face {} on node {} is degenerate", face_id.0, node_id.0),
        });
    }
    Ok(accum / len_sq.sqrt())
}

/// Computes the exact collision resolution and parent-local [`Transform`] updates needed to separate
/// `node_a` and `node_b` with at least `clearance` meters of gap.
pub fn compute_resolve_collision_transforms(
    scene: &SceneState,
    node_a: NodeId,
    node_b: NodeId,
    clearance: f32,
    mode: CollisionMode,
    move_target: CollisionMoveTarget,
) -> Result<SceneCollisionResolution, CoreError> {
    let clearance = ensure_finite_f32(clearance)?;
    if clearance < 0.0 {
        return Err(CoreError::OutOfBounds);
    }
    if node_a == node_b {
        return Err(CoreError::InvalidGeometry {
            operation: "compute_resolve_collision_transforms".into(),
            reason: "node_a and node_b must be distinct nodes".into(),
        });
    }
    let _ = scene
        .nodes
        .get(&node_a)
        .ok_or(CoreError::NodeNotFound(node_a))?;
    let _ = scene
        .nodes
        .get(&node_b)
        .ok_or(CoreError::NodeNotFound(node_b))?;
    if is_ancestor_or_self(scene, node_a, node_b) || is_ancestor_or_self(scene, node_b, node_a) {
        return Err(CoreError::InvalidGeometry {
            operation: "compute_resolve_collision_transforms".into(),
            reason: "cannot resolve collision between an ancestor and its descendant".into(),
        });
    }

    let mesh_a = build_node_spatial_mesh(scene, node_a)?;
    let mesh_b = build_node_spatial_mesh(scene, node_b)?;
    let report = compute_collision_resolution(&mesh_a, &mesh_b, clearance, mode)?;

    let mut moves = Vec::new();
    if report.needs_move {
        match move_target {
            CollisionMoveTarget::Source => {
                moves.push(plan_world_translation(
                    scene,
                    node_a,
                    report.resolved_translation_a,
                )?);
            }
            CollisionMoveTarget::Target => {
                moves.push(plan_world_translation(
                    scene,
                    node_b,
                    report.resolved_translation_b,
                )?);
            }
            CollisionMoveTarget::Split => {
                moves.push(plan_world_translation(
                    scene,
                    node_a,
                    report.resolved_translation_a * 0.5,
                )?);
                moves.push(plan_world_translation(
                    scene,
                    node_b,
                    report.resolved_translation_b * 0.5,
                )?);
            }
        }
    }

    Ok(SceneCollisionResolution {
        report,
        move_target,
        moves,
    })
}

/// Computes a new parent-local [`Transform`] that rotates `node_id` to `target_world_rot`,
/// optionally orbiting the node origin around `pivot_world`.
pub fn compute_align_angle_transform(
    scene: &SceneState,
    node_id: NodeId,
    target_world_rot: Quat,
    pivot_world: Option<Vec3>,
) -> Result<Transform, CoreError> {
    let target_q = ensure_finite_quat(target_world_rot)?;
    let node = scene
        .nodes
        .get(&node_id)
        .ok_or(CoreError::NodeNotFound(node_id))?;

    let current_world_rot = node_world_rotation(scene, node_id)?;
    let parent_rot = match node.parent {
        Some(pid) => node_world_rotation(scene, pid)?,
        None => Quat::IDENTITY,
    };

    let mut next_transform = node.transform;
    next_transform.rotation = safe_quat_normalize(parent_rot.inverse() * target_q);

    if let Some(raw_pivot) = pivot_world {
        let pivot = ensure_finite_vec3(raw_pivot)?;
        let origin_world = node_world_origin(scene, node_id)?;
        let delta_world_rot = safe_quat_normalize(target_q * current_world_rot.inverse());
        let rotated_origin = pivot + delta_world_rot * (origin_world - pivot);
        let world_delta = rotated_origin - origin_world;
        if world_delta.length_squared() > 0.0 {
            let local_delta = world_delta_to_local_translation(scene, node_id, world_delta)?;
            next_transform.translation += local_delta;
        }
    }

    Ok(next_transform)
}

/// Computes a conservative world-space AABB enclosing `mesh` over the entire rigid trajectory
/// `motion` (`t in [0.0, 1.0]`), expanded by `clearance`.
pub fn swept_aabb_conservative(mesh: &SpatialMesh, motion: &SweepMotion, clearance: f32) -> Aabb3 {
    let aabb0 = mesh.aabb();
    let pad = Vec3::splat(clearance.max(0.0) + 1e-3);
    if motion.angle_rad.abs() <= 1e-6 {
        let min_p = aabb0.min.min(aabb0.min + motion.translation) - pad;
        let max_p = aabb0.max.max(aabb0.max + motion.translation) + pad;
        return Aabb3 {
            min: min_p,
            max: max_p,
        };
    }

    // For rotational or combined rigid sweeps, every vertex stays within `max_radius` of the
    // moving pivot line segment `[pivot, pivot + translation]`.
    let mut max_r_sq = 0.0_f32;
    for &v in mesh.vertices() {
        let d_sq = (v - motion.pivot).length_squared();
        if d_sq > max_r_sq {
            max_r_sq = d_sq;
        }
    }
    let radius = max_r_sq.sqrt();
    let piv_min = motion.pivot.min(motion.pivot + motion.translation);
    let piv_max = motion.pivot.max(motion.pivot + motion.translation);
    let ext = Vec3::splat(radius) + pad;
    Aabb3 {
        min: piv_min - ext,
        max: piv_max + ext,
    }
}

/// Result of sweeping a moving node against static scene obstacles (`SG3`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneSweepResult {
    pub hit_node_id: Option<NodeId>,
    pub report: SweepCollisionReport,
    pub tested_obstacles: usize,
}

/// Scans visible 3D nodes in `scene` for exact OBB or triangle-BVH collisions using the TLAS
/// broadphase and cached per-node [`SpatialMesh`] narrowphase (`SG3`).
pub fn check_scene_collisions(
    scene: &SceneState,
    filter_nodes: Option<&BTreeSet<NodeId>>,
    mode: CollisionMode,
    max_pairs: usize,
    ignore_parent_child: bool,
    include_touching: bool,
) -> Result<Vec<(NodeId, NodeId, CollisionReport)>, CoreError> {
    let limit = max_pairs.clamp(1, 256);
    let expanded_filter = filter_nodes.map(|set| {
        let mut out = BTreeSet::new();
        for &id in set {
            for nid in scene.collect_subtree_postorder(id) {
                out.insert(nid);
            }
        }
        out
    });

    let bvh = TwoLevelBvh::build(scene);
    let mut items: Vec<(NodeId, Vec3, Vec3)> = Vec::new();
    bvh.for_each_entry(|id, (wmin, wmax), visible| {
        if visible {
            items.push((id, wmin, wmax));
        }
    });
    items.sort_by_key(|(id, _, _)| *id);

    let pad = Vec3::splat(1e-3);
    let mut candidate_pairs: Vec<(NodeId, NodeId)> = Vec::new();
    let mut seen: BTreeSet<(NodeId, NodeId)> = BTreeSet::new();
    for &(id_a, a_min, a_max) in &items {
        if expanded_filter
            .as_ref()
            .is_some_and(|flt| !flt.contains(&id_a))
        {
            continue;
        }
        bvh.visit_aabb_entries(a_min - pad, a_max + pad, |id_b, _, visible| {
            if !visible || id_b == id_a {
                return;
            }
            let canonical = if id_a < id_b {
                (id_a, id_b)
            } else {
                (id_b, id_a)
            };
            if !seen.insert(canonical) {
                return;
            }
            if ignore_parent_child
                && (is_ancestor_or_self(scene, canonical.0, canonical.1)
                    || is_ancestor_or_self(scene, canonical.1, canonical.0))
            {
                return;
            }
            candidate_pairs.push(canonical);
        });
    }

    let mut mesh_cache: BTreeMap<NodeId, SpatialMesh> = BTreeMap::new();
    let mut hits: Vec<(NodeId, NodeId, CollisionReport)> = Vec::new();
    for (id_a, id_b) in candidate_pairs {
        if let std::collections::btree_map::Entry::Vacant(e) = mesh_cache.entry(id_a) {
            if let Ok(m) = build_node_spatial_mesh(scene, id_a) {
                e.insert(m);
            }
        }
        if let std::collections::btree_map::Entry::Vacant(e) = mesh_cache.entry(id_b) {
            if let Ok(m) = build_node_spatial_mesh(scene, id_b) {
                e.insert(m);
            }
        }
        let (Some(ma), Some(mb)) = (mesh_cache.get(&id_a), mesh_cache.get(&id_b)) else {
            continue;
        };
        let Ok(report) = check_mesh_collision(ma, mb, mode) else {
            continue;
        };
        if report.colliding || (include_touching && report.touching) {
            hits.push((id_a, id_b, report));
        }
    }

    hits.sort_by(|a, b| {
        b.2.colliding
            .cmp(&a.2.colliding)
            .then_with(|| b.2.penetration_depth.total_cmp(&a.2.penetration_depth))
            .then_with(|| b.2.overlap_volume.total_cmp(&a.2.overlap_volume))
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    hits.truncate(limit);
    Ok(hits)
}

/// Continuously sweeps `node_a` along `motion` against all visible 3D obstacles in `scene`
/// (optionally filtered by `include_nodes` / `ignore_nodes`), returning the earliest `toi` hit.
pub fn sweep_node_against_scene(
    scene: &SceneState,
    node_a: NodeId,
    motion: SweepMotion,
    options: SweepOptions,
    include_nodes: Option<&BTreeSet<NodeId>>,
    ignore_nodes: Option<&BTreeSet<NodeId>>,
) -> Result<SceneSweepResult, CoreError> {
    let mesh_a = build_node_spatial_mesh(scene, node_a)?;
    let motion = motion.validated()?;

    let include_set = include_nodes.map(|set| {
        let mut out = BTreeSet::new();
        for &id in set {
            for nid in scene.collect_subtree_postorder(id) {
                out.insert(nid);
            }
        }
        out
    });
    let mut ignore_set: BTreeSet<NodeId> = scene
        .collect_subtree_postorder(node_a)
        .into_iter()
        .collect();
    if let Some(extra_ignore) = ignore_nodes {
        for &id in extra_ignore {
            for nid in scene.collect_subtree_postorder(id) {
                ignore_set.insert(nid);
            }
        }
    }

    let swept_box = swept_aabb_conservative(&mesh_a, &motion, options.clearance);
    let bvh = TwoLevelBvh::build(scene);
    let mut candidates: Vec<NodeId> = Vec::new();
    bvh.for_each_entry(|id, (wmin, wmax), visible| {
        if !visible || ignore_set.contains(&id) {
            return;
        }
        if include_set.as_ref().is_some_and(|inc| !inc.contains(&id)) {
            return;
        }
        if aabbs_overlap(swept_box.min, swept_box.max, wmin, wmax) {
            candidates.push(id);
        }
    });
    candidates.sort_unstable();

    let total_distance = motion.translation.length();
    let total_angle_deg = motion.angle_rad.abs().to_degrees();
    let mut best_hit: Option<(NodeId, SweepCollisionReport)> = None;
    let mut min_clearance = f32::INFINITY;
    let mut tested = 0usize;

    for obs_id in candidates {
        let Ok(mesh_b) = build_node_spatial_mesh(scene, obs_id) else {
            continue;
        };
        let Ok(rep) = sweep_mesh_collision_with_options(&mesh_a, &mesh_b, motion, options) else {
            continue;
        };
        tested += 1;
        min_clearance = min_clearance.min(rep.minimum_clearance);
        if rep.hit {
            let is_earlier = match best_hit {
                None => true,
                Some((prev_id, prev_rep)) => {
                    let prev_t = prev_rep.toi.unwrap_or(1.0);
                    let cur_t = rep.toi.unwrap_or(1.0);
                    cur_t < prev_t - 1e-6 || ((cur_t - prev_t).abs() <= 1e-6 && obs_id < prev_id)
                }
            };
            if is_earlier {
                best_hit = Some((obs_id, rep));
            }
        }
    }

    if let Some((hit_id, rep)) = best_hit {
        return Ok(SceneSweepResult {
            hit_node_id: Some(hit_id),
            report: rep,
            tested_obstacles: tested,
        });
    }

    Ok(SceneSweepResult {
        hit_node_id: None,
        report: SweepCollisionReport {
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
            minimum_clearance: if min_clearance.is_finite() {
                min_clearance
            } else {
                0.0
            },
        },
        tested_obstacles: tested,
    })
}

/// Verifies whether `check_mesh_collision` sees two nodes as colliding or touching under `mode`
/// using their exact world-space [`SpatialMesh`] representations.
pub fn check_nodes_collision(
    scene: &SceneState,
    node_a: NodeId,
    node_b: NodeId,
    mode: CollisionMode,
) -> Result<CollisionReport, CoreError> {
    if node_a == node_b {
        return Err(CoreError::InvalidGeometry {
            operation: "check_nodes_collision".into(),
            reason: "node_a and node_b must be distinct nodes".into(),
        });
    }
    let mesh_a = build_node_spatial_mesh(scene, node_a)?;
    let mesh_b = build_node_spatial_mesh(scene, node_b)?;
    check_mesh_collision(&mesh_a, &mesh_b, mode)
}

fn plan_world_translation(
    scene: &SceneState,
    node_id: NodeId,
    world_delta: Vec3,
) -> Result<NodeTransformResolution, CoreError> {
    let node = scene
        .nodes
        .get(&node_id)
        .ok_or(CoreError::NodeNotFound(node_id))?;
    let local_delta = world_delta_to_local_translation(scene, node_id, world_delta)?;
    let mut transform = node.transform;
    transform.translation += local_delta;
    Ok(NodeTransformResolution {
        node_id,
        transform,
        world_delta,
    })
}

fn validate_world_matrix(world_mat: Mat4, node_id: NodeId) -> Result<(), CoreError> {
    if !world_mat.is_finite() || world_mat.determinant().abs() <= 1e-10 {
        return Err(CoreError::InvalidGeometry {
            operation: "build_node_spatial_mesh".into(),
            reason: format!(
                "node {} has a singular or non-finite world transform",
                node_id.0
            ),
        });
    }
    Ok(())
}

fn build_voxel_spatial_mesh(scene: &SceneState, node_id: NodeId) -> Result<SpatialMesh, CoreError> {
    let vol = scene
        .voxel_volumes
        .get(&node_id)
        .ok_or_else(|| CoreError::InvalidGeometry {
            operation: "build_voxel_spatial_mesh".into(),
            reason: format!("node {} has no VoxelVolume payload", node_id.0),
        })?;
    let world_mat = scene.node_world_matrix(node_id);
    validate_world_matrix(world_mat, node_id)?;

    let (bmin, bmax) = vol.bounds().ok_or_else(|| CoreError::InvalidGeometry {
        operation: "build_voxel_spatial_mesh".into(),
        reason: format!("voxel volume {} is empty", node_id.0),
    })?;

    if let Ok(greedy) = try_greedy_mesh_volume(vol, scene.unit_scale) {
        if !greedy.vertices.is_empty() && greedy.indices.len() >= 3 {
            let flip_winding = world_mat.determinant() < 0.0;
            let mut welded_map: BTreeMap<[u32; 3], usize> = BTreeMap::new();
            let mut verts: Vec<Vec3> = Vec::with_capacity(greedy.vertices.len() / 2);
            let mut remap: Vec<usize> = Vec::with_capacity(greedy.vertices.len());

            for v in &greedy.vertices {
                let lp = Vec3::from_array(v.position);
                let key = [
                    quantize_coord_bits(lp.x),
                    quantize_coord_bits(lp.y),
                    quantize_coord_bits(lp.z),
                ];
                let idx = if let Some(&existing) = welded_map.get(&key) {
                    existing
                } else {
                    let wp = ensure_finite_vec3(world_mat.transform_point3(lp))?;
                    let next_idx = verts.len();
                    verts.push(wp);
                    welded_map.insert(key, next_idx);
                    next_idx
                };
                remap.push(idx);
            }

            let mut tris: Vec<[usize; 3]> = Vec::with_capacity(greedy.indices.len() / 3);
            for &[a, b, c] in greedy.indices.as_chunks::<3>().0 {
                let (Some(&i0), Some(&i1), Some(&i2)) = (
                    remap.get(a as usize),
                    remap.get(b as usize),
                    remap.get(c as usize),
                ) else {
                    continue;
                };
                if flip_winding {
                    tris.push([i0, i2, i1]);
                } else {
                    tris.push([i0, i1, i2]);
                }
            }
            if !tris.is_empty() {
                if let Ok(sm) = SpatialMesh::from_indexed(&verts, &tris) {
                    return Ok(sm);
                }
            }
        }
    }

    // Fallback: transformed local AABB box when voxel span exceeds greedy mesher limits.
    let s = scene.unit_scale;
    let lmin = Vec3::new(bmin.x as f32, bmin.y as f32, bmin.z as f32) * s;
    let lmax = Vec3::new(
        (bmax.x + 1) as f32,
        (bmax.y + 1) as f32,
        (bmax.z + 1) as f32,
    ) * s;
    build_box_spatial_mesh(lmin, lmax, world_mat)
}

fn build_decal_spatial_mesh(scene: &SceneState, node_id: NodeId) -> Result<SpatialMesh, CoreError> {
    let decal = scene
        .decals
        .get(&node_id)
        .ok_or_else(|| CoreError::InvalidGeometry {
            operation: "build_decal_spatial_mesh".into(),
            reason: format!("node {} has no Decal payload", node_id.0),
        })?;
    let world_mat = scene.node_world_matrix(node_id);
    validate_world_matrix(world_mat, node_id)?;
    let (lmin, lmax) = decal.local_aabb();
    build_box_spatial_mesh(lmin, lmax, world_mat)
}

fn build_group_spatial_mesh(scene: &SceneState, node_id: NodeId) -> Result<SpatialMesh, CoreError> {
    let mut subtree = scene.collect_subtree_postorder(node_id);
    subtree.sort_unstable();
    let mut all_verts: Vec<Vec3> = Vec::new();
    let mut all_tris: Vec<[usize; 3]> = Vec::new();

    for cid in subtree {
        if cid == node_id {
            continue;
        }
        let Some(cnode) = scene.nodes.get(&cid) else {
            continue;
        };
        if !matches!(cnode.kind, NodeKind::PolyMesh | NodeKind::VoxelVolume) {
            continue;
        }
        if !is_node_effectively_visible(scene, cid) {
            continue;
        }
        let Ok(child_mesh) = build_node_spatial_mesh(scene, cid) else {
            continue;
        };
        let base = all_verts.len();
        all_verts.extend_from_slice(child_mesh.vertices());
        for tri in child_mesh.triangles() {
            all_tris.push([
                base + tri.vertices[0],
                base + tri.vertices[1],
                base + tri.vertices[2],
            ]);
        }
    }

    if all_verts.is_empty() || all_tris.is_empty() {
        return Err(CoreError::InvalidGeometry {
            operation: "build_group_spatial_mesh".into(),
            reason: format!("group node {} contains no visible 3D geometry", node_id.0),
        });
    }
    SpatialMesh::from_indexed(&all_verts, &all_tris)
}

fn build_box_spatial_mesh(
    lmin: Vec3,
    lmax: Vec3,
    world_mat: Mat4,
) -> Result<SpatialMesh, CoreError> {
    let aabb = Aabb3::new(lmin, lmax)?;
    let local_center = aabb.center();
    let local_half = aabb.half_extents();
    let corners_local = [
        Vec3::new(lmin.x, lmin.y, lmin.z),
        Vec3::new(lmax.x, lmin.y, lmin.z),
        Vec3::new(lmin.x, lmax.y, lmin.z),
        Vec3::new(lmax.x, lmax.y, lmin.z),
        Vec3::new(lmin.x, lmin.y, lmax.z),
        Vec3::new(lmax.x, lmin.y, lmax.z),
        Vec3::new(lmin.x, lmax.y, lmax.z),
        Vec3::new(lmax.x, lmax.y, lmax.z),
    ];
    let mut corners_world = [Vec3::ZERO; 8];
    for (dst, &src) in corners_world.iter_mut().zip(corners_local.iter()) {
        *dst = ensure_finite_vec3(world_mat.transform_point3(src))?;
    }
    let flip = world_mat.determinant() < 0.0;
    const BOX_TRIS: [[usize; 3]; 12] = [
        [4, 5, 7],
        [4, 7, 6],
        [1, 0, 2],
        [1, 2, 3],
        [5, 1, 3],
        [5, 3, 7],
        [0, 4, 6],
        [0, 6, 2],
        [6, 7, 3],
        [6, 3, 2],
        [0, 1, 5],
        [0, 5, 4],
    ];
    let tris: Vec<[usize; 3]> = BOX_TRIS
        .iter()
        .map(|&[a, b, c]| if flip { [a, c, b] } else { [a, b, c] })
        .collect();
    if local_half.length_squared() <= DET_EPSILON {
        let obb = Obb3::new(
            world_mat.transform_point3(local_center),
            Vec3::splat(1e-3),
            Quat::IDENTITY,
        )?;
        return SpatialMesh::from_obb(&obb);
    }
    SpatialMesh::from_indexed(&corners_world, &tris)
}

#[inline]
fn quantize_coord_bits(v: f32) -> u32 {
    // Quantize to 0.0001m grid (0.1mm) to weld identical greedy-mesh corners deterministically.
    let q = (v * 10_000.0).round() as i32;
    q as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{measure_mesh_distance, measure_mesh_geometry, SpatialRelation};
    use crate::mesh::{ops as mesh_ops, PrimitiveKind};
    use crate::palette::PaletteIndex;
    use crate::scene::SceneNode;
    use crate::voxel::{VoxelCoord, VoxelVolume};

    fn add_cube(scene: &mut SceneState, name: &str, pos: Vec3, rot: Quat, size: f32) -> NodeId {
        let id = scene.allocate_node_id();
        let mesh =
            mesh_ops::create_primitive(PrimitiveKind::Cube, size, PaletteIndex::DEFAULT_ACTIVE);
        scene.nodes.insert(
            id,
            SceneNode {
                id,
                name: name.into(),
                kind: NodeKind::PolyMesh,
                visible: true,
                parent: None,
                transform: Transform {
                    translation: pos,
                    rotation: rot,
                    scale: Vec3::ONE,
                },
            },
        );
        scene.lowpoly_meshes.insert(id, std::sync::Arc::new(mesh));
        id
    }

    #[test]
    fn build_node_spatial_mesh_supports_polymesh_voxel_and_group() {
        let mut scene = SceneState::new();
        let cube = add_cube(
            &mut scene,
            "Cube",
            Vec3::new(0.0, 0.0, 0.0),
            Quat::IDENTITY,
            2.0,
        );
        let sm_cube = build_node_spatial_mesh(&scene, cube).expect("poly spatial mesh");
        let geom_cube = measure_mesh_geometry(&sm_cube, None).expect("cube geometry");
        assert!(geom_cube.is_watertight);
        assert!((geom_cube.volume - 8.0).abs() < 1e-3);
        assert!((geom_cube.surface_area - 24.0).abs() < 1e-3);

        // VoxelVolume: 10x10x10 voxels at unit_scale=0.1m -> 1.0m cube (volume=1.0, area=6.0).
        let vox_id = scene.allocate_node_id();
        let mut vol = VoxelVolume::new();
        for x in 0..10 {
            for y in 0..10 {
                for z in 0..10 {
                    vol.set(VoxelCoord::new(x, y, z), Some(PaletteIndex::DEFAULT_ACTIVE));
                }
            }
        }
        scene.nodes.insert(
            vox_id,
            SceneNode {
                id: vox_id,
                name: "VoxCube".into(),
                kind: NodeKind::VoxelVolume,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        scene.voxel_volumes.insert(vox_id, vol);
        let sm_vox = build_node_spatial_mesh(&scene, vox_id).expect("voxel spatial mesh");
        let geom_vox = measure_mesh_geometry(&sm_vox, None).expect("voxel geometry");
        assert!(geom_vox.is_watertight);
        assert!((geom_vox.volume - 1.0).abs() < 1e-3);
        assert!((geom_vox.surface_area - 6.0).abs() < 1e-3);

        // Group merging two separated cubes.
        let grp_id = scene.allocate_node_id();
        let c1 = add_cube(
            &mut scene,
            "Part1",
            Vec3::new(10.0, 0.0, 0.0),
            Quat::IDENTITY,
            1.0,
        );
        let c2 = add_cube(
            &mut scene,
            "Part2",
            Vec3::new(12.0, 0.0, 0.0),
            Quat::IDENTITY,
            1.0,
        );
        scene.nodes.insert(
            grp_id,
            SceneNode {
                id: grp_id,
                name: "Assembly".into(),
                kind: NodeKind::Group,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        scene.nodes.get_mut(&c1).unwrap().parent = Some(grp_id);
        scene.nodes.get_mut(&c2).unwrap().parent = Some(grp_id);
        let sm_grp = build_node_spatial_mesh(&scene, grp_id).expect("group spatial mesh");
        let geom_grp = measure_mesh_geometry(&sm_grp, None).expect("group geometry");
        assert!((geom_grp.volume - 2.0).abs() < 1e-3);
        assert!((geom_grp.surface_area - 12.0).abs() < 1e-3);
    }

    #[test]
    fn resolve_collision_parented_nodes_and_split_mode_eliminate_overlap() {
        let mut scene = SceneState::new();
        let parent_id = scene.allocate_node_id();
        scene.nodes.insert(
            parent_id,
            SceneNode {
                id: parent_id,
                name: "RotatedParent".into(),
                kind: NodeKind::Group,
                visible: true,
                parent: None,
                transform: Transform {
                    translation: Vec3::new(0.0, 0.0, 0.0),
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                    scale: Vec3::ONE,
                },
            },
        );

        let a = add_cube(
            &mut scene,
            "A",
            Vec3::new(0.0, 0.0, 0.0),
            Quat::IDENTITY,
            1.0,
        );
        scene.nodes.get_mut(&a).unwrap().parent = Some(parent_id);
        let b = add_cube(
            &mut scene,
            "B",
            Vec3::new(0.6, 0.0, 0.0),
            Quat::IDENTITY,
            1.0,
        );

        let res = compute_resolve_collision_transforms(
            &scene,
            a,
            b,
            0.1,
            CollisionMode::TriangleBvh,
            CollisionMoveTarget::Source,
        )
        .expect("resolve collision");
        assert!(res.report.collision.colliding);
        assert!((res.report.collision.penetration_depth - 0.4).abs() < 1e-3);
        assert_eq!(res.moves.len(), 1);
        scene.nodes.get_mut(&a).unwrap().transform = res.moves[0].transform;

        let sm_a = build_node_spatial_mesh(&scene, a).unwrap();
        let sm_b = build_node_spatial_mesh(&scene, b).unwrap();
        let dist = measure_mesh_distance(&sm_a, &sm_b).unwrap();
        assert_eq!(dist.relation, SpatialRelation::Separated);
        assert!(
            (dist.signed_distance - 0.1).abs() < 2e-3,
            "expected clearance 0.1m, got {}",
            dist.signed_distance
        );

        // Split mode returns two opposite half-moves.
        scene.nodes.get_mut(&a).unwrap().transform.translation = Vec3::ZERO;
        let split = compute_resolve_collision_transforms(
            &scene,
            a,
            b,
            0.0,
            CollisionMode::TriangleBvh,
            CollisionMoveTarget::Split,
        )
        .expect("split resolve");
        assert_eq!(split.moves.len(), 2);
        assert!((split.moves[0].world_delta + split.moves[1].world_delta).length() < 1e-4);
    }

    #[test]
    fn align_angle_with_pivot_rotates_and_orbits_accurately() {
        let mut scene = SceneState::new();
        let a = add_cube(
            &mut scene,
            "Lever",
            Vec3::new(2.0, 0.0, 0.0),
            Quat::IDENTITY,
            1.0,
        );
        let target_rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let next = compute_align_angle_transform(&scene, a, target_rot, Some(Vec3::ZERO))
            .expect("align with pivot");
        assert!((next.translation - Vec3::new(0.0, 2.0, 0.0)).length() < 1e-4);
        assert!((next.rotation * Vec3::Y - Vec3::NEG_X).length() < 1e-4);
    }
}
