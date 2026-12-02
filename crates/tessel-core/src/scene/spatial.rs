use std::collections::BTreeSet;

use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::character::safe_quat_normalize;
use crate::error::CoreError;
use crate::mesh::{FaceId, MeshBvh};
use crate::scene::{NodeId, NodeKind, SceneState, Transform, MAX_NODE_HIERARCHY_DEPTH};
use crate::voxel::CHUNK_SIZE;

/// World-space raycast hit against a 3D scene node (`LowPolyMesh` or `VoxelVolume`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SceneRayHit {
    pub node_id: NodeId,
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
    pub face_id: Option<FaceId>,
}

/// Pairwise world-space AABB overlap report between two 3D nodes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SceneOverlapPair {
    pub node_a: NodeId,
    pub node_b: NodeId,
    pub overlap_min: Vec3,
    pub overlap_max: Vec3,
    pub penetration: Vec3,
    pub volume: f32,
}

/// Cardinal side relative to a reference node's world AABB (Right-Handed `+Y` up, `+Z` front, `+X` left).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlignSide {
    PosX,
    NegX,
    PosY,
    NegY,
    PosZ,
    NegZ,
}

impl AlignSide {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "+x" | "pos_x" | "left" => Some(Self::PosX),
            "-x" | "neg_x" | "right" => Some(Self::NegX),
            "+y" | "pos_y" | "top" | "above" => Some(Self::PosY),
            "-y" | "neg_y" | "bottom" | "below" => Some(Self::NegY),
            "+z" | "pos_z" | "front" => Some(Self::PosZ),
            "-z" | "neg_z" | "back" => Some(Self::NegZ),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PosX => "+x",
            Self::NegX => "-x",
            Self::PosY => "+y",
            Self::NegY => "-y",
            Self::PosZ => "+z",
            Self::NegZ => "-z",
        }
    }
}

/// Returns whether `id` and every ancestor up to root is marked visible.
pub fn is_node_effectively_visible(scene: &SceneState, id: NodeId) -> bool {
    let mut curr = Some(id);
    let mut hops = 0usize;
    while let Some(nid) = curr {
        if hops >= MAX_NODE_HIERARCHY_DEPTH {
            break;
        }
        let Some(node) = scene.nodes.get(&nid) else {
            return false;
        };
        if !node.visible {
            return false;
        }
        curr = node.parent;
        hops += 1;
    }
    true
}

/// Returns `true` if `candidate_ancestor` is an ancestor of `node_id` (or equal to it).
pub fn is_ancestor_or_self(
    scene: &SceneState,
    candidate_ancestor: NodeId,
    node_id: NodeId,
) -> bool {
    let mut curr = Some(node_id);
    let mut hops = 0usize;
    while let Some(nid) = curr {
        if nid == candidate_ancestor {
            return true;
        }
        if hops >= MAX_NODE_HIERARCHY_DEPTH {
            break;
        }
        curr = scene.nodes.get(&nid).and_then(|n| n.parent);
        hops += 1;
    }
    false
}

/// Computes the union of world-space AABBs across all effectively visible 3D nodes.
pub fn scene_visible_world_bounds(scene: &SceneState) -> Option<(Vec3, Vec3)> {
    let mut wmin = Vec3::splat(f32::INFINITY);
    let mut wmax = Vec3::splat(f32::NEG_INFINITY);
    let mut any = false;
    for (&id, node) in &scene.nodes {
        if !matches!(node.kind, NodeKind::LowPolyMesh | NodeKind::VoxelVolume) {
            continue;
        }
        if !is_node_effectively_visible(scene, id) {
            continue;
        }
        if let Some((nmin, nmax)) = scene.node_world_bounds(id) {
            wmin = wmin.min(nmin);
            wmax = wmax.max(nmax);
            any = true;
        }
    }
    (any && wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax))
}

/// Computes the world-space AABB `(min, max)` for `node_id` if its local `Transform` were
/// replaced with `override_transform` (supports `LowPolyMesh`, `VoxelVolume`, and `Group` subtrees).
pub fn node_world_bounds_with_override(
    scene: &SceneState,
    node_id: NodeId,
    override_transform: Transform,
) -> Option<(Vec3, Vec3)> {
    let node = scene.nodes.get(&node_id)?;
    let parent_mat = node
        .parent
        .map(|pid| scene.node_world_matrix(pid))
        .unwrap_or(Mat4::IDENTITY);
    let new_local = Mat4::from_scale_rotation_translation(
        override_transform.scale,
        safe_quat_normalize(override_transform.rotation),
        override_transform.translation,
    );
    let new_world = parent_mat * new_local;
    if !new_world.is_finite() {
        return None;
    }
    let mut visited = BTreeSet::new();
    subtree_world_bounds_under(scene, node_id, new_world, 0, &mut visited)
}

fn subtree_world_bounds_under(
    scene: &SceneState,
    id: NodeId,
    world_mat: Mat4,
    depth: usize,
    visited: &mut BTreeSet<NodeId>,
) -> Option<(Vec3, Vec3)> {
    if depth >= MAX_NODE_HIERARCHY_DEPTH || !visited.insert(id) || !world_mat.is_finite() {
        return None;
    }
    let node = scene.nodes.get(&id)?;
    match node.kind {
        NodeKind::LowPolyMesh => {
            let mesh = scene.lowpoly_meshes.get(&id)?;
            if mesh.vertices.is_empty() {
                return None;
            }
            let mut wmin = Vec3::splat(f32::INFINITY);
            let mut wmax = Vec3::splat(f32::NEG_INFINITY);
            let mut any = false;
            for &v in &mesh.vertices {
                let wp = world_mat.transform_point3(v);
                if wp.is_finite() {
                    wmin = wmin.min(wp);
                    wmax = wmax.max(wp);
                    any = true;
                }
            }
            any.then_some((wmin, wmax))
        }
        NodeKind::VoxelVolume => {
            let vol = scene.voxel_volumes.get(&id)?;
            let (bmin, bmax) = vol.bounds()?;
            let s = scene.unit_scale;
            let lmin = Vec3::new(bmin.x as f32, bmin.y as f32, bmin.z as f32) * s;
            let lmax = Vec3::new(
                (bmax.x + 1) as f32,
                (bmax.y + 1) as f32,
                (bmax.z + 1) as f32,
            ) * s;
            transform_aabb_finite(world_mat, lmin, lmax)
        }
        NodeKind::Group => {
            let mut wmin = Vec3::splat(f32::INFINITY);
            let mut wmax = Vec3::splat(f32::NEG_INFINITY);
            let mut any = false;
            let children: Vec<(NodeId, Transform)> = scene
                .nodes
                .iter()
                .filter_map(|(&cid, c)| (c.parent == Some(id)).then_some((cid, c.transform)))
                .collect();
            for (cid, ctr) in children {
                let child_local = Mat4::from_scale_rotation_translation(
                    ctr.scale,
                    safe_quat_normalize(ctr.rotation),
                    ctr.translation,
                );
                if let Some((cmin, cmax)) = subtree_world_bounds_under(
                    scene,
                    cid,
                    world_mat * child_local,
                    depth + 1,
                    visited,
                ) {
                    wmin = wmin.min(cmin);
                    wmax = wmax.max(cmax);
                    any = true;
                }
            }
            any.then_some((wmin, wmax))
        }
        NodeKind::PixelCanvas | NodeKind::RigRoot | NodeKind::Light => None,
    }
}

/// Evaluates the exact extreme world point of `node_id` (and its descendants if a `Group`)
/// in direction `dir` (normalized) when `node_id` has local transform `override_transform`.
fn node_world_support_extent(
    scene: &SceneState,
    node_id: NodeId,
    override_transform: Transform,
    dir: Vec3,
) -> Option<(f32, Vec3)> {
    let node = scene.nodes.get(&node_id)?;
    let parent_mat = node
        .parent
        .map(|pid| scene.node_world_matrix(pid))
        .unwrap_or(Mat4::IDENTITY);
    let local_mat = Mat4::from_scale_rotation_translation(
        override_transform.scale,
        safe_quat_normalize(override_transform.rotation),
        override_transform.translation,
    );
    let world_mat = parent_mat * local_mat;
    if !world_mat.is_finite() {
        return None;
    }
    let mut visited = BTreeSet::new();
    let mut best: Option<(f32, Vec3)> = None;
    accumulate_support_point(scene, node_id, world_mat, dir, 0, &mut visited, &mut best);
    best
}

fn accumulate_support_point(
    scene: &SceneState,
    id: NodeId,
    world_mat: Mat4,
    dir: Vec3,
    depth: usize,
    visited: &mut BTreeSet<NodeId>,
    best: &mut Option<(f32, Vec3)>,
) {
    if depth >= MAX_NODE_HIERARCHY_DEPTH || !visited.insert(id) || !world_mat.is_finite() {
        return;
    }
    let Some(node) = scene.nodes.get(&id) else {
        return;
    };
    let mut consider = |wp: Vec3| {
        if wp.is_finite() {
            let proj = wp.dot(dir);
            if best.is_none_or(|(b, _)| proj > b) {
                *best = Some((proj, wp));
            }
        }
    };
    match node.kind {
        NodeKind::LowPolyMesh => {
            if let Some(mesh) = scene.lowpoly_meshes.get(&id) {
                for &v in &mesh.vertices {
                    consider(world_mat.transform_point3(v));
                }
            }
        }
        NodeKind::VoxelVolume => {
            if let Some(vol) = scene.voxel_volumes.get(&id) {
                if let Some((bmin, bmax)) = vol.bounds() {
                    let s = scene.unit_scale;
                    let lmin = Vec3::new(bmin.x as f32, bmin.y as f32, bmin.z as f32) * s;
                    let lmax = Vec3::new(
                        (bmax.x + 1) as f32,
                        (bmax.y + 1) as f32,
                        (bmax.z + 1) as f32,
                    ) * s;
                    for dx in [lmin.x, lmax.x] {
                        for dy in [lmin.y, lmax.y] {
                            for dz in [lmin.z, lmax.z] {
                                consider(world_mat.transform_point3(Vec3::new(dx, dy, dz)));
                            }
                        }
                    }
                }
            }
        }
        NodeKind::Group => {
            let children: Vec<(NodeId, Transform)> = scene
                .nodes
                .iter()
                .filter_map(|(&cid, c)| (c.parent == Some(id)).then_some((cid, c.transform)))
                .collect();
            for (cid, ctr) in children {
                let child_local = Mat4::from_scale_rotation_translation(
                    ctr.scale,
                    safe_quat_normalize(ctr.rotation),
                    ctr.translation,
                );
                accumulate_support_point(
                    scene,
                    cid,
                    world_mat * child_local,
                    dir,
                    depth + 1,
                    visited,
                    best,
                );
            }
        }
        NodeKind::PixelCanvas | NodeKind::RigRoot | NodeKind::Light => {}
    }
}

/// Converts a world-space translation delta into a parent-local translation delta for `node_id`.
pub fn world_delta_to_local_translation(
    scene: &SceneState,
    node_id: NodeId,
    world_delta: Vec3,
) -> Result<Vec3, CoreError> {
    if !world_delta.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let node = scene
        .nodes
        .get(&node_id)
        .ok_or(CoreError::NodeNotFound(node_id))?;
    let Some(parent_id) = node.parent else {
        return Ok(world_delta);
    };
    let parent_mat = scene.node_world_matrix(parent_id);
    if parent_mat.determinant().abs() <= 1e-8 || !parent_mat.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let local_delta = parent_mat.inverse().transform_vector3(world_delta);
    if !local_delta.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    Ok(local_delta)
}

enum CachedGeometry {
    Mesh(MeshBvh),
    Voxel,
}

struct CachedRaycastTarget {
    node_id: NodeId,
    world_mat: Mat4,
    inv_world: Mat4,
    normal_mat: Mat4,
    world_bounds: (Vec3, Vec3),
    geom: CachedGeometry,
}

/// Precomputed BVH and world-transform acceleration cache for multi-ray queries
/// (e.g. 5-probe terrain grounding and bulk glob grounding).
pub struct SceneRaycastCache {
    targets: Vec<CachedRaycastTarget>,
    bounds_y: Option<(f32, f32)>,
}

impl SceneRaycastCache {
    /// Builds a reusable raycast acceleration structure for the filtered 3D nodes in `scene`.
    pub fn build(
        scene: &SceneState,
        include_nodes: Option<&BTreeSet<NodeId>>,
        include_hidden: bool,
    ) -> Self {
        let expanded_include = include_nodes.map(|set| expand_node_subtrees(scene, set));
        let mut targets = Vec::new();
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        for (&id, node) in &scene.nodes {
            if let Some(ref inc) = expanded_include {
                if !inc.contains(&id) {
                    continue;
                }
            }
            if !include_hidden && !is_node_effectively_visible(scene, id) {
                continue;
            }
            if !matches!(node.kind, NodeKind::LowPolyMesh | NodeKind::VoxelVolume) {
                continue;
            }
            let Some(world_bounds) = scene.node_world_bounds(id) else {
                continue;
            };
            let world_mat = scene.node_world_matrix(id);
            if world_mat.determinant().abs() <= 1e-10 || !world_mat.is_finite() {
                continue;
            }
            let inv_world = world_mat.inverse();
            let normal_mat = inv_world.transpose();
            let geom = match node.kind {
                NodeKind::LowPolyMesh => {
                    let Some(mesh) = scene.lowpoly_meshes.get(&id) else {
                        continue;
                    };
                    if mesh.faces.is_empty() || mesh.vertices.is_empty() {
                        continue;
                    }
                    CachedGeometry::Mesh(MeshBvh::from_mesh(mesh))
                }
                NodeKind::VoxelVolume => {
                    let Some(vol) = scene.voxel_volumes.get(&id) else {
                        continue;
                    };
                    if vol.is_empty() {
                        continue;
                    }
                    CachedGeometry::Voxel
                }
                _ => continue,
            };
            min_y = min_y.min(world_bounds.0.y);
            max_y = max_y.max(world_bounds.1.y);
            targets.push(CachedRaycastTarget {
                node_id: id,
                world_mat,
                inv_world,
                normal_mat,
                world_bounds,
                geom,
            });
        }

        let bounds_y = (min_y.is_finite() && max_y.is_finite()).then_some((min_y, max_y));
        Self { targets, bounds_y }
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    pub fn y_bounds(&self) -> Option<(f32, f32)> {
        self.bounds_y
    }

    /// Casts a single ray against the cached targets, skipping any node in `expanded_ignore`.
    pub fn raycast(
        &self,
        scene: &SceneState,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        expanded_ignore: &BTreeSet<NodeId>,
    ) -> Result<Option<SceneRayHit>, CoreError> {
        if !origin.is_finite() || !direction.is_finite() || !max_distance.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
        let dir_len = direction.length();
        if dir_len <= 1e-6 || max_distance <= 0.0 {
            return Err(CoreError::OutOfBounds);
        }
        let ray_dir = direction / dir_len;

        let mut best_hit: Option<SceneRayHit> = None;
        let mut best_dist = max_distance;

        for target in &self.targets {
            if expanded_ignore.contains(&target.node_id) {
                continue;
            }
            if ray_aabb_distance(
                origin,
                ray_dir,
                target.world_bounds.0,
                target.world_bounds.1,
                best_dist,
            )
            .is_none()
            {
                continue;
            }
            let local_origin = target.inv_world.transform_point3(origin);
            let local_dir_unnorm = target.inv_world.transform_vector3(ray_dir);
            let local_dir_len = local_dir_unnorm.length();
            if local_dir_len <= 1e-8 || !local_origin.is_finite() || !local_dir_unnorm.is_finite() {
                continue;
            }
            let local_dir = local_dir_unnorm / local_dir_len;

            match &target.geom {
                CachedGeometry::Mesh(bvh) => {
                    if let Some(hit) = bvh.raycast(local_origin, local_dir) {
                        let world_point = target.world_mat.transform_point3(hit.point);
                        let dist = (world_point - origin).dot(ray_dir);
                        if dist > 1e-5 && dist < best_dist && world_point.is_finite() {
                            let mut world_normal = target
                                .normal_mat
                                .transform_vector3(hit.normal)
                                .normalize_or_zero();
                            if world_normal.length_squared() <= 1e-8 {
                                world_normal = -ray_dir;
                            }
                            if world_normal.dot(ray_dir) > 0.0 {
                                world_normal = -world_normal;
                            }
                            best_dist = dist;
                            best_hit = Some(SceneRayHit {
                                node_id: target.node_id,
                                distance: dist,
                                point: world_point,
                                normal: world_normal,
                                face_id: Some(hit.face_id),
                            });
                        }
                    }
                }
                CachedGeometry::Voxel => {
                    let Some(vol) = scene.voxel_volumes.get(&target.node_id) else {
                        continue;
                    };
                    let s = scene.unit_scale;
                    if !s.is_finite() || s <= 0.0 {
                        continue;
                    }
                    let local_max_t = best_dist * local_dir_len;
                    if let Some((lp, ln)) =
                        raycast_voxel_volume_chunked(vol, s, local_origin, local_dir, local_max_t)
                    {
                        let world_point = target.world_mat.transform_point3(lp);
                        let dist = (world_point - origin).dot(ray_dir);
                        if dist > 1e-5 && dist < best_dist && world_point.is_finite() {
                            let mut world_normal =
                                target.normal_mat.transform_vector3(ln).normalize_or_zero();
                            if world_normal.length_squared() <= 1e-8 {
                                world_normal = -ray_dir;
                            }
                            if world_normal.dot(ray_dir) > 0.0 {
                                world_normal = -world_normal;
                            }
                            best_dist = dist;
                            best_hit = Some(SceneRayHit {
                                node_id: target.node_id,
                                distance: dist,
                                point: world_point,
                                normal: world_normal,
                                face_id: None,
                            });
                        }
                    }
                }
            }
        }

        Ok(best_hit)
    }
}

fn expand_node_subtrees(scene: &SceneState, set: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
    let mut out = BTreeSet::new();
    for &id in set {
        for nid in scene.collect_subtree_postorder(id) {
            out.insert(nid);
        }
    }
    out
}

/// Chunk-culled raycast against a `VoxelVolume` in local space: rejects entire `16×16×16` chunks
/// before scanning occupied voxels, sorting intersected chunks front-to-back for early exit.
fn raycast_voxel_volume_chunked(
    vol: &crate::voxel::VoxelVolume,
    unit_scale: f32,
    local_origin: Vec3,
    local_dir: Vec3,
    max_t: f32,
) -> Option<(Vec3, Vec3)> {
    let chunk_span = (CHUNK_SIZE as f32) * unit_scale;
    let mut candidate_chunks: Vec<(f32, crate::voxel::ChunkCoord)> = Vec::new();
    for &cc in vol.chunks().keys() {
        let cmin = Vec3::new(cc.x as f32, cc.y as f32, cc.z as f32) * chunk_span;
        let cmax = cmin + Vec3::splat(chunk_span);
        if let Some(entry_t) = ray_aabb_distance(local_origin, local_dir, cmin, cmax, max_t) {
            candidate_chunks.push((entry_t, cc));
        }
    }
    candidate_chunks.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut local_best_t = max_t;
    let mut local_best: Option<(Vec3, Vec3)> = None;

    for (chunk_entry_t, cc) in candidate_chunks {
        if chunk_entry_t > local_best_t {
            break;
        }
        let Some(chunk) = vol.chunks().get(&cc) else {
            continue;
        };
        let ox = cc.x.saturating_mul(CHUNK_SIZE as i32);
        let oy = cc.y.saturating_mul(CHUNK_SIZE as i32);
        let oz = cc.z.saturating_mul(CHUNK_SIZE as i32);
        for y in 0..CHUNK_SIZE {
            for z in 0..CHUNK_SIZE {
                for x in 0..CHUNK_SIZE {
                    if chunk.get(x, y, z).is_none() {
                        continue;
                    }
                    let gx = ox.saturating_add(x as i32);
                    let gy = oy.saturating_add(y as i32);
                    let gz = oz.saturating_add(z as i32);
                    let vmin = Vec3::new(gx as f32, gy as f32, gz as f32) * unit_scale;
                    let vmax = vmin + Vec3::splat(unit_scale);
                    if let Some((t, n)) =
                        ray_aabb_hit_with_normal(local_origin, local_dir, vmin, vmax, local_best_t)
                    {
                        if t > 1e-5 && t < local_best_t {
                            local_best_t = t;
                            local_best = Some((local_origin + local_dir * t, n));
                        }
                    }
                }
            }
        }
    }
    local_best
}

/// Casts a world-space ray `(origin, direction)` against 3D nodes in `scene`.
///
/// - `include_nodes`: if `Some`, restricts hit tests to those node IDs (and their descendants if a Group).
/// - `ignore_nodes`: node IDs (and their descendants if a Group) to skip.
pub fn raycast_scene(
    scene: &SceneState,
    origin: Vec3,
    direction: Vec3,
    max_distance: f32,
    include_nodes: Option<&BTreeSet<NodeId>>,
    ignore_nodes: &BTreeSet<NodeId>,
    include_hidden: bool,
) -> Result<Option<SceneRayHit>, CoreError> {
    if !origin.is_finite() || !direction.is_finite() || !max_distance.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    if direction.length_squared() <= 1e-12 || max_distance <= 0.0 {
        return Err(CoreError::OutOfBounds);
    }
    let expanded_ignore = expand_node_subtrees(scene, ignore_nodes);
    let cache = SceneRaycastCache::build(scene, include_nodes, include_hidden);
    cache.raycast(scene, origin, direction, max_distance, &expanded_ignore)
}

/// Computes a new local [`Transform`] that snaps `node_id` onto the first surface hit along `ray_dir`.
///
/// When `align_normal` is `true`, rotates the node FIRST and evaluates the post-rotation support
/// point so the rotated geometry rests flush on the surface with zero sinking or floating.
#[allow(clippy::too_many_arguments)]
pub fn compute_snap_to_surface_transform(
    scene: &SceneState,
    node_id: NodeId,
    target_nodes: Option<&BTreeSet<NodeId>>,
    custom_origin: Option<Vec3>,
    direction: Vec3,
    max_distance: f32,
    offset: f32,
    align_normal: bool,
) -> Result<(Transform, SceneRayHit), CoreError> {
    if !direction.is_finite() || !max_distance.is_finite() || !offset.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let dir_len = direction.length();
    if dir_len <= 1e-6 || max_distance <= 0.0 {
        return Err(CoreError::OutOfBounds);
    }
    let ray_dir = direction / dir_len;
    let node = scene
        .nodes
        .get(&node_id)
        .ok_or(CoreError::NodeNotFound(node_id))?;

    let bounds = scene.node_world_bounds(node_id);
    let node_world_pos = scene
        .node_world_matrix(node_id)
        .transform_point3(Vec3::ZERO);
    let (center, half_ext) = match bounds {
        Some((wmin, wmax)) => ((wmin + wmax) * 0.5, (wmax - wmin) * 0.5),
        None => (node_world_pos, Vec3::ZERO),
    };

    let pre_support_dist = half_ext.abs().dot(ray_dir.abs());
    let pre_contact_point = center + ray_dir * pre_support_dist;
    let (origin, effective_max_dist) = match custom_origin {
        Some(o) => {
            if !o.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            (o, max_distance)
        }
        None => {
            let back_pad = pre_support_dist.max(0.05) + 0.05;
            (
                center - ray_dir * back_pad,
                max_distance + back_pad + pre_support_dist,
            )
        }
    };

    let mut ignore = BTreeSet::new();
    ignore.insert(node_id);

    let hit = raycast_scene(
        scene,
        origin,
        ray_dir,
        effective_max_dist,
        target_nodes,
        &ignore,
        false,
    )?
    .ok_or(CoreError::OutOfBounds)?;

    // Enforce user's max_distance relative to the node's facing surface when using auto origin.
    if custom_origin.is_none() {
        let gap = (hit.point - pre_contact_point).dot(ray_dir);
        if gap > max_distance + 1e-4 {
            return Err(CoreError::OutOfBounds);
        }
    }

    let mut next_transform = node.transform;

    // 1. Apply surface-normal rotation FIRST so post-rotation geometry extents are exact.
    if align_normal && hit.normal.is_finite() && hit.normal.length_squared() > 1e-8 {
        let parent_rot = node
            .parent
            .map(|pid| extract_world_rotation(scene.node_world_matrix(pid)))
            .unwrap_or(Quat::IDENTITY);
        let current_world_rot = safe_quat_normalize(parent_rot * next_transform.rotation);
        let current_up = (current_world_rot * Vec3::Y).normalize_or_zero();
        let target_up = hit.normal.normalize();
        if current_up.length_squared() > 1e-8 {
            let align_q = Quat::from_rotation_arc(current_up, target_up);
            let target_world_rot = safe_quat_normalize(align_q * current_world_rot);
            next_transform.rotation = safe_quat_normalize(parent_rot.inverse() * target_world_rot);
        }
    }

    // 2. Compute exact post-rotation contact shift so rotated geometry sits flush on the hit surface.
    let desired_contact = hit.point + hit.normal * offset;
    let world_delta = if align_normal
        && hit.normal.is_finite()
        && hit.normal.length_squared() > 1e-8
    {
        let surf_n = hit.normal.normalize();
        let (post_center, min_proj_along_normal) = match (
            node_world_bounds_with_override(scene, node_id, next_transform),
            node_world_support_extent(scene, node_id, next_transform, -surf_n),
        ) {
            (Some((pmin, pmax)), Some((max_neg_proj, _))) => ((pmin + pmax) * 0.5, -max_neg_proj),
            _ => (node_world_pos, node_world_pos.dot(surf_n)),
        };
        // Move post-rotation center onto the ray/hit point laterally, and shift along surf_n
        // so the lowest vertex along surf_n lies strictly at desired_contact.dot(surf_n).
        let lateral_to_hit =
            (desired_contact - post_center) - surf_n * (desired_contact - post_center).dot(surf_n);
        let normal_shift = (desired_contact.dot(surf_n) - min_proj_along_normal) * surf_n;
        lateral_to_hit + normal_shift
    } else {
        let contact_point = match node_world_support_extent(scene, node_id, next_transform, ray_dir)
        {
            Some((max_proj, _)) => {
                // Keep lateral position aligned with ray/center while bringing extreme face onto desired_contact
                let center_proj = center.dot(ray_dir);
                center + ray_dir * (max_proj - center_proj)
            }
            None => pre_contact_point,
        };
        desired_contact - contact_point
    };

    let local_delta = world_delta_to_local_translation(scene, node_id, world_delta)?;
    next_transform.translation += local_delta;

    Ok((next_transform, hit))
}

/// Computes a new local [`Transform`] that grounds `node_id` so its world AABB `min.y` rests at `ground_y + margin`.
///
/// When `surface_nodes` is `Some`, uses `cache` (or builds one) to raycast downward onto those surfaces
/// from above BOTH the node and the target surfaces so elevated terrain above the node is never missed.
/// Fails closed if `surface_nodes` is `Some` and empty or yields no hit.
pub fn compute_ground_node_transform(
    scene: &SceneState,
    node_id: NodeId,
    target_y: f32,
    surface_nodes: Option<&BTreeSet<NodeId>>,
    margin: f32,
) -> Result<(Transform, f32), CoreError> {
    let cache = match surface_nodes {
        Some(surfaces) => {
            if surfaces.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            Some(SceneRaycastCache::build(scene, Some(surfaces), false))
        }
        None => None,
    };
    compute_ground_node_transform_cached(scene, node_id, target_y, cache.as_ref(), margin)
}

/// Cached variant of [`compute_ground_node_transform`] that reuses a prebuilt [`SceneRaycastCache`]
/// across bulk glob grounding operations.
pub fn compute_ground_node_transform_cached(
    scene: &SceneState,
    node_id: NodeId,
    target_y: f32,
    surface_cache: Option<&SceneRaycastCache>,
    margin: f32,
) -> Result<(Transform, f32), CoreError> {
    if !target_y.is_finite() || !margin.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let node = scene
        .nodes
        .get(&node_id)
        .ok_or(CoreError::NodeNotFound(node_id))?;
    let (wmin, wmax) = scene
        .node_world_bounds(node_id)
        .ok_or(CoreError::OutOfBounds)?;

    let ground_y = if let Some(cache) = surface_cache {
        if cache.is_empty() {
            return Err(CoreError::OutOfBounds);
        }
        let ignore: BTreeSet<NodeId> = scene
            .collect_subtree_postorder(node_id)
            .into_iter()
            .collect();
        let (surf_min_y, surf_max_y) = cache.y_bounds().unwrap_or((wmin.y, wmax.y));
        let cx = (wmin.x + wmax.x) * 0.5;
        let cz = (wmin.z + wmax.z) * 0.5;
        let start_y = wmax.y.max(surf_max_y) + 1.0;
        let lowest_y = wmin.y.min(surf_min_y);
        let max_d = (start_y - lowest_y).abs() + 2000.0;

        let hx = ((wmax.x - wmin.x) * 0.4).max(0.0);
        let hz = ((wmax.z - wmin.z) * 0.4).max(0.0);
        let probes = [
            Vec3::new(cx, start_y, cz),
            Vec3::new(cx - hx, start_y, cz - hz),
            Vec3::new(cx + hx, start_y, cz - hz),
            Vec3::new(cx - hx, start_y, cz + hz),
            Vec3::new(cx + hx, start_y, cz + hz),
        ];
        let mut highest_y: Option<f32> = None;
        for probe in probes {
            if let Some(hit) = cache.raycast(scene, probe, Vec3::NEG_Y, max_d, &ignore)? {
                highest_y = Some(highest_y.map_or(hit.point.y, |prev| prev.max(hit.point.y)));
            }
        }
        highest_y.ok_or(CoreError::OutOfBounds)?
    } else {
        target_y
    };

    let dy = (ground_y + margin) - wmin.y;
    let local_delta = world_delta_to_local_translation(scene, node_id, Vec3::new(0.0, dy, 0.0))?;
    let mut next = node.transform;
    next.translation += local_delta;
    Ok((next, ground_y + margin))
}

/// Computes a new local [`Transform`] placing `node_id` flush against `side` of `reference_id` + `margin`,
/// optionally centering along the orthogonal axes specified by `center_axes` (`[x, y, z]`).
pub fn compute_align_to_node_transform(
    scene: &SceneState,
    node_id: NodeId,
    reference_id: NodeId,
    side: AlignSide,
    margin: f32,
    center_axes: [bool; 3],
) -> Result<Transform, CoreError> {
    if !margin.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let node = scene
        .nodes
        .get(&node_id)
        .ok_or(CoreError::NodeNotFound(node_id))?;
    if !scene.nodes.contains_key(&reference_id) {
        return Err(CoreError::NodeNotFound(reference_id));
    }
    if is_ancestor_or_self(scene, node_id, reference_id) {
        return Err(CoreError::OutOfBounds);
    }
    let (a_min, a_max) = scene
        .node_world_bounds(node_id)
        .ok_or(CoreError::OutOfBounds)?;
    let (r_min, r_max) = scene
        .node_world_bounds(reference_id)
        .ok_or(CoreError::OutOfBounds)?;

    let a_center = (a_min + a_max) * 0.5;
    let r_center = (r_min + r_max) * 0.5;
    let mut delta = Vec3::ZERO;

    let primary_axis = match side {
        AlignSide::PosX => {
            delta.x = (r_max.x + margin) - a_min.x;
            0
        }
        AlignSide::NegX => {
            delta.x = (r_min.x - margin) - a_max.x;
            0
        }
        AlignSide::PosY => {
            delta.y = (r_max.y + margin) - a_min.y;
            1
        }
        AlignSide::NegY => {
            delta.y = (r_min.y - margin) - a_max.y;
            1
        }
        AlignSide::PosZ => {
            delta.z = (r_max.z + margin) - a_min.z;
            2
        }
        AlignSide::NegZ => {
            delta.z = (r_min.z - margin) - a_max.z;
            2
        }
    };

    for (axis, &align) in center_axes.iter().enumerate() {
        if align && axis != primary_axis {
            delta[axis] = r_center[axis] - a_center[axis];
        }
    }

    let local_delta = world_delta_to_local_translation(scene, node_id, delta)?;
    let mut next = node.transform;
    next.translation += local_delta;
    Ok(next)
}

/// Checks pairwise world-space AABB overlaps between 3D nodes in `scene`.
///
/// Only reports pairs whose penetration strictly exceeds `epsilon` on all 3 axes (touching faces are ignored).
/// When `filter_nodes` is `Some`, reports all overlapping pairs where at least one node is in `filter_nodes`
/// (so passing a single node finds everything that node collides with).
pub fn check_scene_overlaps(
    scene: &SceneState,
    filter_nodes: Option<&BTreeSet<NodeId>>,
    epsilon: f32,
    max_pairs: usize,
    ignore_parent_child: bool,
) -> Result<Vec<SceneOverlapPair>, CoreError> {
    if !epsilon.is_finite() || epsilon < 0.0 {
        return Err(CoreError::OutOfBounds);
    }
    let limit = max_pairs.clamp(1, 512);
    let expanded_filter = filter_nodes.map(|set| expand_node_subtrees(scene, set));

    let mut items: Vec<(NodeId, Vec3, Vec3)> = Vec::new();
    for (&id, node) in &scene.nodes {
        if !matches!(node.kind, NodeKind::LowPolyMesh | NodeKind::VoxelVolume) {
            continue;
        }
        if !is_node_effectively_visible(scene, id) {
            continue;
        }
        if let Some((wmin, wmax)) = scene.node_world_bounds(id) {
            items.push((id, wmin, wmax));
        }
    }

    let mut pairs = Vec::new();
    for i in 0..items.len() {
        let (id_a, a_min, a_max) = items[i];
        let a_in_filter = expanded_filter
            .as_ref()
            .is_none_or(|flt| flt.contains(&id_a));
        for &(id_b, b_min, b_max) in &items[(i + 1)..] {
            if let Some(ref flt) = expanded_filter {
                if !a_in_filter && !flt.contains(&id_b) {
                    continue;
                }
            }
            if ignore_parent_child
                && (is_ancestor_or_self(scene, id_a, id_b)
                    || is_ancestor_or_self(scene, id_b, id_a))
            {
                continue;
            }
            let o_min = a_min.max(b_min);
            let o_max = a_max.min(b_max);
            let pen = o_max - o_min;
            if pen.x > epsilon && pen.y > epsilon && pen.z > epsilon {
                let vol = pen.x * pen.y * pen.z;
                pairs.push(SceneOverlapPair {
                    node_a: id_a,
                    node_b: id_b,
                    overlap_min: o_min,
                    overlap_max: o_max,
                    penetration: pen,
                    volume: vol,
                });
            }
        }
    }

    pairs.sort_by(|a, b| {
        b.volume
            .total_cmp(&a.volume)
            .then_with(|| a.node_a.cmp(&b.node_a))
            .then_with(|| a.node_b.cmp(&b.node_b))
    });
    pairs.truncate(limit);
    Ok(pairs)
}

fn transform_aabb_finite(mat: Mat4, min: Vec3, max: Vec3) -> Option<(Vec3, Vec3)> {
    let mut wmin = Vec3::splat(f32::INFINITY);
    let mut wmax = Vec3::splat(f32::NEG_INFINITY);
    for dx in [min.x, max.x] {
        for dy in [min.y, max.y] {
            for dz in [min.z, max.z] {
                let p = mat.transform_point3(Vec3::new(dx, dy, dz));
                if !p.is_finite() {
                    return None;
                }
                wmin = wmin.min(p);
                wmax = wmax.max(p);
            }
        }
    }
    (wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax))
}

fn extract_world_rotation(mat: Mat4) -> Quat {
    let (_s, rot, _t) = crate::character::safe_decompose_trs(mat);
    safe_quat_normalize(rot)
}

fn ray_aabb_distance(origin: Vec3, dir: Vec3, bmin: Vec3, bmax: Vec3, max_t: f32) -> Option<f32> {
    let mut tmin = 0.0_f32;
    let mut tmax = max_t;
    for axis in 0..3 {
        let d = dir[axis];
        if d.abs() <= 1e-12 {
            if origin[axis] < bmin[axis] || origin[axis] > bmax[axis] {
                return None;
            }
            continue;
        }
        let inv = 1.0 / d;
        let mut t0 = (bmin[axis] - origin[axis]) * inv;
        let mut t1 = (bmax[axis] - origin[axis]) * inv;
        if t0 > t1 {
            std::mem::swap(&mut t0, &mut t1);
        }
        tmin = tmin.max(t0);
        tmax = tmax.min(t1);
        if tmax < tmin {
            return None;
        }
    }
    (tmax >= 0.0).then_some(tmin)
}

fn ray_aabb_hit_with_normal(
    origin: Vec3,
    dir: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    let mut tmin = 0.0_f32;
    let mut tmax = max_t;
    let mut hit_axis = 0usize;
    let mut hit_sign = -1.0_f32;
    let mut exit_axis = 0usize;
    let mut exit_sign = 1.0_f32;

    for axis in 0..3 {
        let d = dir[axis];
        if d.abs() <= 1e-12 {
            if origin[axis] < bmin[axis] || origin[axis] > bmax[axis] {
                return None;
            }
            continue;
        }
        let inv = 1.0 / d;
        let (t0, t1, enter_s, exit_s) = if inv >= 0.0 {
            (
                (bmin[axis] - origin[axis]) * inv,
                (bmax[axis] - origin[axis]) * inv,
                -1.0,
                1.0,
            )
        } else {
            (
                (bmax[axis] - origin[axis]) * inv,
                (bmin[axis] - origin[axis]) * inv,
                1.0,
                -1.0,
            )
        };
        if t0 > tmin {
            tmin = t0;
            hit_axis = axis;
            hit_sign = enter_s;
        }
        if t1 < tmax {
            tmax = t1;
            exit_axis = axis;
            exit_sign = exit_s;
        }
        if tmax < tmin {
            return None;
        }
    }
    if tmax < 0.0 || tmin > max_t {
        return None;
    }
    if tmin > 1e-5 {
        let mut normal = Vec3::ZERO;
        normal[hit_axis] = hit_sign;
        Some((tmin, normal))
    } else if tmax > 1e-5 && tmax <= max_t {
        // Ray started inside the voxel: report exit face consistently with MeshBvh.
        let mut normal = Vec3::ZERO;
        normal[exit_axis] = -exit_sign;
        Some((tmax, normal))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{ops as mesh_ops, PrimitiveKind};
    use crate::palette::PaletteIndex;
    use crate::scene::SceneNode;

    fn add_cube(scene: &mut SceneState, name: &str, pos: Vec3, size: f32) -> NodeId {
        let id = scene.allocate_node_id();
        let mesh =
            mesh_ops::create_primitive(PrimitiveKind::Cube, size, PaletteIndex::DEFAULT_ACTIVE);
        scene.nodes.insert(
            id,
            SceneNode {
                id,
                name: name.into(),
                kind: NodeKind::LowPolyMesh,
                visible: true,
                parent: None,
                transform: Transform {
                    translation: pos,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            },
        );
        scene.lowpoly_meshes.insert(id, mesh);
        id
    }

    #[test]
    fn raycast_hits_closest_mesh_and_reports_world_normal() {
        let mut scene = SceneState::new();
        let floor = add_cube(&mut scene, "Floor", Vec3::new(0.0, 0.0, 0.0), 4.0);
        let _far = add_cube(&mut scene, "Far", Vec3::new(0.0, -5.0, 0.0), 4.0);

        let hit = raycast_scene(
            &scene,
            Vec3::new(0.0, 10.0, 0.0),
            Vec3::NEG_Y,
            100.0,
            None,
            &BTreeSet::new(),
            false,
        )
        .unwrap()
        .expect("should hit floor");
        assert_eq!(hit.node_id, floor);
        assert!((hit.point.y - 4.0).abs() < 1e-3);
        assert!((hit.normal - Vec3::Y).length() < 1e-3);

        // Ignoring a parent Group ignores its child meshes as well (Audit F-14)
        let grp = scene.allocate_node_id();
        scene.nodes.insert(
            grp,
            SceneNode {
                id: grp,
                name: "FloorGroup".into(),
                kind: NodeKind::Group,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        scene.nodes.get_mut(&floor).unwrap().parent = Some(grp);
        let mut ignore = BTreeSet::new();
        ignore.insert(grp);
        let after_ignore = raycast_scene(
            &scene,
            Vec3::new(0.0, 10.0, 0.0),
            Vec3::NEG_Y,
            100.0,
            None,
            &ignore,
            false,
        )
        .unwrap()
        .expect("should hit far cube when floor group is ignored");
        assert_ne!(after_ignore.node_id, floor);
    }

    #[test]
    fn snap_ground_align_and_overlaps_work_deterministically() {
        let mut scene = SceneState::new();
        let base = add_cube(&mut scene, "Base", Vec3::new(0.0, 0.5, 0.0), 1.0);
        let prop = add_cube(&mut scene, "Prop", Vec3::new(0.0, 5.0, 0.0), 1.0);

        let (grounded, gy) = compute_ground_node_transform(&scene, prop, 0.0, None, 0.0).unwrap();
        assert!((gy - 0.0).abs() < 1e-5);
        assert!((grounded.translation.y - 0.0).abs() < 1e-4);

        let mut target = BTreeSet::new();
        target.insert(base);
        let (snapped, hit) = compute_snap_to_surface_transform(
            &scene,
            prop,
            Some(&target),
            None,
            Vec3::NEG_Y,
            50.0,
            0.0,
            false,
        )
        .unwrap();
        assert_eq!(hit.node_id, base);
        assert!((snapped.translation.y - 1.5).abs() < 1e-3);

        let aligned = compute_align_to_node_transform(
            &scene,
            prop,
            base,
            AlignSide::PosX,
            0.25,
            [false, true, true],
        )
        .unwrap();
        assert!((aligned.translation.x - 1.25).abs() < 1e-3);
        assert!((aligned.translation.y - 0.5).abs() < 1e-3);

        // Single-node overlap filter detects collisions with any other node (Audit F-18)
        scene.nodes.get_mut(&prop).unwrap().transform = aligned;
        let mut only_prop = BTreeSet::new();
        only_prop.insert(prop);
        assert!(
            check_scene_overlaps(&scene, Some(&only_prop), 1e-3, 64, true)
                .unwrap()
                .is_empty()
        );

        scene.nodes.get_mut(&prop).unwrap().transform.translation = Vec3::new(0.5, 0.5, 0.0);
        let overlaps = check_scene_overlaps(&scene, Some(&only_prop), 1e-3, 64, true).unwrap();
        assert_eq!(overlaps.len(), 1);
        assert!((overlaps[0].penetration.x - 0.5).abs() < 1e-3);
    }

    #[test]
    fn snap_align_normal_on_vertical_wall_and_tall_node_short_max_distance() {
        // Audit F-01: Bottom-anchored 1x2x1 box snapped horizontally onto a vertical wall at x=0 (normal=+X)
        // with align_normal=true must sit flush at x in [0, 2] with zero penetration or floating.
        let mut scene = SceneState::new();
        let wall = add_cube(&mut scene, "Wall", Vec3::new(-1.0, 0.0, 0.0), 2.0); // x in [-2, 0], y in [0, 2]
        let box_id = add_cube(&mut scene, "TallBox", Vec3::new(3.0, 0.5, 0.0), 1.0);
        scene.nodes.get_mut(&box_id).unwrap().transform.scale = Vec3::new(1.0, 2.0, 1.0);

        let mut target = BTreeSet::new();
        target.insert(wall);
        let (tr, hit) = compute_snap_to_surface_transform(
            &scene,
            box_id,
            Some(&target),
            None,
            Vec3::NEG_X,
            20.0,
            0.0,
            true,
        )
        .unwrap();
        assert_eq!(hit.node_id, wall);
        let (bmin, bmax) = node_world_bounds_with_override(&scene, box_id, tr).unwrap();
        assert!(
            (bmin.x - 0.0).abs() < 1e-3,
            "expected flush x=0, got bmin={bmin:?}"
        );
        assert!(
            (bmax.x - 2.0).abs() < 1e-3,
            "expected x_max=2, got bmax={bmax:?}"
        );

        // Audit F-10: Tall 4m box 0.1m above floor snapped with max_distance=1.0 must succeed
        let floor = add_cube(&mut scene, "Floor", Vec3::new(10.0, -1.0, 0.0), 4.0); // top at y=3.0
        let house = add_cube(&mut scene, "TallHouse", Vec3::new(10.0, 3.1, 0.0), 4.0); // bottom at y=3.1
        let mut floor_set = BTreeSet::new();
        floor_set.insert(floor);
        let (gtr, _) = compute_snap_to_surface_transform(
            &scene,
            house,
            Some(&floor_set),
            None,
            Vec3::NEG_Y,
            1.0,
            0.0,
            false,
        )
        .unwrap();
        let (hmin, _) = node_world_bounds_with_override(&scene, house, gtr).unwrap();
        assert!((hmin.y - 3.0).abs() < 1e-3, "hmin = {hmin:?}");
    }

    #[test]
    fn ground_node_handles_elevated_terrain_above_node_and_rejects_empty_surfaces() {
        // Audit F-03: Node at y=0..1, terrain slab above it at y=8..10 -> grounding onto terrain lifts node to y=10!
        let mut scene = SceneState::new();
        let hill = add_cube(&mut scene, "Hill", Vec3::new(0.0, 8.0, 0.0), 4.0); // y in [8, 12]
        let prop = add_cube(&mut scene, "BuriedProp", Vec3::new(0.0, 0.0, 0.0), 1.0);
        let mut surf = BTreeSet::new();
        surf.insert(hill);
        let (tr, gy) = compute_ground_node_transform(&scene, prop, 0.0, Some(&surf), 0.0).unwrap();
        assert!((gy - 12.0).abs() < 1e-3, "expected hill top y=12, got {gy}");
        assert!((tr.translation.y - 12.0).abs() < 1e-3);

        // Empty surface set fails closed instead of falling back to target_y
        let empty = BTreeSet::new();
        assert!(compute_ground_node_transform(&scene, prop, 0.0, Some(&empty), 0.0).is_err());

        // Audit F-15: Aligning an ancestor group to its own descendant is rejected
        let grp = scene.allocate_node_id();
        scene.nodes.insert(
            grp,
            SceneNode {
                id: grp,
                name: "ParentGrp".into(),
                kind: NodeKind::Group,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        scene.nodes.get_mut(&prop).unwrap().parent = Some(grp);
        assert!(compute_align_to_node_transform(
            &scene,
            grp,
            prop,
            AlignSide::PosX,
            0.0,
            [false; 3]
        )
        .is_err());
    }
}
