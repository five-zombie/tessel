use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::{Mat4, Vec3};

use crate::error::CoreError;
use crate::mesh::MeshBvh;
use crate::scene::{
    CollisionProfile, GroupPath, NodeId, NodeKind, OccluderRole, RenderRefEntry, SceneRayHit,
    SceneState, WorldMatrixTable, MAX_NODE_HIERARCHY_DEPTH,
};

use super::spatial::{
    is_node_effectively_visible, ray_aabb_distance, raycast_voxel_volume_chunked,
};

const MAX_TLAS_LEAF_ENTRIES: usize = 4;

#[derive(Debug, Clone, Copy)]
struct TlasNode {
    aabb_min: Vec3,
    aabb_max: Vec3,
    /// If `count > 0`, index of first entry in `entries`; else index of left child (`right = left + 1`).
    left_or_first: u32,
    /// Number of entries in leaf, or `0` for internal node.
    count: u32,
}

#[derive(Debug, Clone)]
enum BvhGeometryRef {
    Mesh(Arc<MeshBvh>),
    Voxel,
}

#[derive(Debug, Clone)]
struct TlasEntry {
    node_id: NodeId,
    visible: bool,
    group_path: Option<GroupPath>,
    collision_profile: CollisionProfile,
    occluder_role: OccluderRole,
    world_mat: Mat4,
    inv_world: Mat4,
    normal_mat: Mat4,
    world_bounds: (Vec3, Vec3),
    centroid: Vec3,
    geom: BvhGeometryRef,
}

impl TlasEntry {
    const fn is_collidable(&self) -> bool {
        !matches!(self.collision_profile, CollisionProfile::None)
            || matches!(
                self.occluder_role,
                OccluderRole::Occluder | OccluderRole::TransparentDivider
            )
    }
}

/// Broadphase collider candidate returned by [`TwoLevelBvh::query_colliders_aabb`] for
/// `Spawn Character Helper` physics (wall blocking, stair step-up, jump grounding).
#[derive(Debug, Clone)]
pub struct BvhColliderCandidate {
    pub node_id: NodeId,
    pub group_path: Option<GroupPath>,
    pub collision_profile: CollisionProfile,
    pub occluder_role: OccluderRole,
    pub world_mat: Mat4,
    pub inv_world: Mat4,
    pub world_bounds: (Vec3, Vec3),
    pub mesh_bvh: Option<Arc<MeshBvh>>,
    pub is_voxel: bool,
}

/// Persistent Two-Level Bounding Volume Hierarchy (`O3`, `A5`):
///
/// - **Top-Level (TLAS):** Flat AABB tree over active 3D scene nodes' world-space AABBs
///   (enriched with `studio/ref` group path, occlusion role, and collision profile).
/// - **Bottom-Level (BLAS):** Persistent `Arc<MeshBvh>` cache keyed by `(NodeId, MeshVersion)`
///   so editing or moving one node never rebuilds untouched meshes' BVHs.
/// - **World Matrices:** Internal [`WorldMatrixTable`] synced in O(1) via `(scene_uid, transform_gen)`.
#[derive(Debug, Clone, Default)]
pub struct TwoLevelBvh {
    scene_uid: u64,
    geometry_gen: u64,
    transform_gen: u64,
    world_matrices: WorldMatrixTable,
    blas_cache: BTreeMap<NodeId, (u64, Arc<MeshBvh>)>,
    tlas_nodes: Vec<TlasNode>,
    entries: Vec<TlasEntry>,
    bounds_y: Option<(f32, f32)>,
}

impl TwoLevelBvh {
    pub fn new() -> Self {
        Self {
            scene_uid: 0,
            geometry_gen: 0,
            transform_gen: 0,
            world_matrices: WorldMatrixTable::new(true),
            blas_cache: BTreeMap::new(),
            tlas_nodes: Vec::new(),
            entries: Vec::new(),
            bounds_y: None,
        }
    }

    /// Builds a persistent `TwoLevelBvh` from `scene`.
    pub fn build(scene: &SceneState) -> Self {
        let mut bvh = Self::new();
        bvh.force_rebuild(scene);
        bvh
    }

    /// Incrementally synchronizes this `TwoLevelBvh` with `scene`.
    ///
    /// Returns `false` in O(1) when `(scene_uid, geometry_gen, transform_gen)` is unchanged.
    /// Otherwise updates cached world matrices, reuses unchanged `Arc<MeshBvh>` BLAS instances,
    /// prunes deleted nodes, and rebuilds the compact TLAS.
    pub fn sync(&mut self, scene: &SceneState) -> bool {
        if self.scene_uid == scene.scene_uid()
            && self.geometry_gen == scene.geometry_gen()
            && self.transform_gen == scene.transform_gen()
        {
            return false;
        }
        self.world_matrices.sync(scene);
        self.rebuild_tlas_preserving_blas(scene);
        true
    }

    /// Unconditionally rebuilds world matrices and TLAS (preserving matching-version BLAS entries).
    pub fn force_rebuild(&mut self, scene: &SceneState) {
        self.world_matrices.rebuild(scene);
        self.rebuild_tlas_preserving_blas(scene);
    }

    fn rebuild_tlas_preserving_blas(&mut self, scene: &SceneState) {
        self.scene_uid = scene.scene_uid();
        self.geometry_gen = scene.geometry_gen();
        self.transform_gen = scene.transform_gen();

        // Prune BLAS cache entries for nodes that no longer host a LowPolyMesh.
        self.blas_cache
            .retain(|id, _| scene.lowpoly_meshes.contains_key(id));

        // Build direct node -> RenderRefEntry index once when modular refs are present.
        let direct_refs = build_direct_ref_lookup(scene);

        self.entries.clear();
        self.tlas_nodes.clear();
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        for (&id, node) in &scene.nodes {
            if !matches!(node.kind, NodeKind::LowPolyMesh | NodeKind::VoxelVolume) {
                continue;
            }
            let world_mat = self.world_matrices.matrix_or_identity(id);
            if world_mat.determinant().abs() <= 1e-10 || !world_mat.is_finite() {
                continue;
            }
            let (world_bounds, geom) = match node.kind {
                NodeKind::LowPolyMesh => {
                    let Some(mesh) = scene.lowpoly_meshes.get(&id) else {
                        continue;
                    };
                    if mesh.faces.is_empty() || mesh.vertices.is_empty() {
                        continue;
                    }
                    let (lmin, lmax) = mesh.bounds();
                    let Some(wb) = transform_aabb_finite(world_mat, lmin, lmax) else {
                        continue;
                    };
                    let ver = mesh.version();
                    let blas = match self.blas_cache.get(&id) {
                        Some((cached_ver, cached_bvh)) if *cached_ver == ver => {
                            Arc::clone(cached_bvh)
                        }
                        _ => {
                            let built = mesh.bvh();
                            self.blas_cache.insert(id, (ver, Arc::clone(&built)));
                            built
                        }
                    };
                    (wb, BvhGeometryRef::Mesh(blas))
                }
                NodeKind::VoxelVolume => {
                    let Some(vol) = scene.voxel_volumes.get(&id) else {
                        continue;
                    };
                    let Some((bmin, bmax)) = vol.bounds() else {
                        continue;
                    };
                    let s = scene.unit_scale;
                    let lmin = Vec3::new(bmin.x as f32, bmin.y as f32, bmin.z as f32) * s;
                    let lmax = Vec3::new(
                        (bmax.x + 1) as f32,
                        (bmax.y + 1) as f32,
                        (bmax.z + 1) as f32,
                    ) * s;
                    let Some(wb) = transform_aabb_finite(world_mat, lmin, lmax) else {
                        continue;
                    };
                    (wb, BvhGeometryRef::Voxel)
                }
                _ => continue,
            };

            let inv_world = world_mat.inverse();
            let normal_mat = inv_world.transpose();
            let visible = is_node_effectively_visible(scene, id);
            let ref_entry = resolve_ref_for_node(scene, &direct_refs, id);
            let (group_path, collision_profile, occluder_role) = match ref_entry {
                Some(entry) => (
                    Some(entry.group_path.clone()),
                    entry.collision_profile,
                    entry.occluder_role,
                ),
                None => (None, CollisionProfile::None, OccluderRole::Occludee),
            };

            min_y = min_y.min(world_bounds.0.y);
            max_y = max_y.max(world_bounds.1.y);
            let centroid = (world_bounds.0 + world_bounds.1) * 0.5;
            self.entries.push(TlasEntry {
                node_id: id,
                visible,
                group_path,
                collision_profile,
                occluder_role,
                world_mat,
                inv_world,
                normal_mat,
                world_bounds,
                centroid,
                geom,
            });
        }

        self.bounds_y = (min_y.is_finite() && max_y.is_finite()).then_some((min_y, max_y));
        if self.entries.is_empty() {
            return;
        }

        let root_count = self.entries.len() as u32;
        self.tlas_nodes
            .reserve(self.entries.len().saturating_mul(2).min(65_536));
        self.tlas_nodes.push(TlasNode {
            aabb_min: Vec3::splat(f32::INFINITY),
            aabb_max: Vec3::splat(f32::NEG_INFINITY),
            left_or_first: 0,
            count: root_count,
        });
        self.update_tlas_bounds(0);
        self.subdivide_tlas(0, 0);
    }

    fn update_tlas_bounds(&mut self, node_idx: usize) {
        let Some(node) = self.tlas_nodes.get(node_idx).copied() else {
            return;
        };
        let start = node.left_or_first as usize;
        let end = start
            .saturating_add(node.count as usize)
            .min(self.entries.len());
        let mut bmin = Vec3::splat(f32::INFINITY);
        let mut bmax = Vec3::splat(f32::NEG_INFINITY);
        for entry in &self.entries[start..end] {
            bmin = bmin.min(entry.world_bounds.0);
            bmax = bmax.max(entry.world_bounds.1);
        }
        if let Some(n) = self.tlas_nodes.get_mut(node_idx) {
            n.aabb_min = bmin;
            n.aabb_max = bmax;
        }
    }

    fn subdivide_tlas(&mut self, node_idx: usize, depth: usize) {
        if depth >= 32 {
            return;
        }
        let Some(node) = self.tlas_nodes.get(node_idx).copied() else {
            return;
        };
        let count = node.count as usize;
        if count <= MAX_TLAS_LEAF_ENTRIES {
            return;
        }
        let start = node.left_or_first as usize;
        let end = start.saturating_add(count).min(self.entries.len());
        if end <= start + MAX_TLAS_LEAF_ENTRIES {
            return;
        }

        let extent = node.aabb_max - node.aabb_min;
        let axis = if extent.y > extent.x && extent.y >= extent.z {
            1
        } else if extent.z > extent.x && extent.z > extent.y {
            2
        } else {
            0
        };
        let split_pos = (node.aabb_min[axis] + node.aabb_max[axis]) * 0.5;

        let mut i = start;
        let mut j = end;
        while i < j {
            if self.entries[i].centroid[axis] < split_pos {
                i += 1;
            } else {
                j -= 1;
                self.entries.swap(i, j);
            }
        }
        let mut left_count = i - start;
        if left_count == 0 || left_count == count {
            left_count = count / 2;
        }
        let right_count = count - left_count;
        if left_count == 0 || right_count == 0 {
            return;
        }

        let left_idx = self.tlas_nodes.len();
        let right_idx = left_idx + 1;
        self.tlas_nodes.push(TlasNode {
            aabb_min: Vec3::splat(f32::INFINITY),
            aabb_max: Vec3::splat(f32::NEG_INFINITY),
            left_or_first: start as u32,
            count: left_count as u32,
        });
        self.tlas_nodes.push(TlasNode {
            aabb_min: Vec3::splat(f32::INFINITY),
            aabb_max: Vec3::splat(f32::NEG_INFINITY),
            left_or_first: (start + left_count) as u32,
            count: right_count as u32,
        });
        if let Some(n) = self.tlas_nodes.get_mut(node_idx) {
            n.left_or_first = left_idx as u32;
            n.count = 0;
        }
        self.update_tlas_bounds(left_idx);
        self.update_tlas_bounds(right_idx);
        self.subdivide_tlas(left_idx, depth + 1);
        self.subdivide_tlas(right_idx, depth + 1);
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn tlas_node_count(&self) -> usize {
        self.tlas_nodes.len()
    }

    pub fn blas_cache_len(&self) -> usize {
        self.blas_cache.len()
    }

    pub fn y_bounds(&self) -> Option<(f32, f32)> {
        self.bounds_y
    }

    pub fn world_matrices(&self) -> &WorldMatrixTable {
        &self.world_matrices
    }

    pub fn blas_for_node(&self, id: NodeId) -> Option<&Arc<MeshBvh>> {
        self.blas_cache.get(&id).map(|(_, bvh)| bvh)
    }

    /// Casts a world-space ray using front-to-back TLAS traversal and cached `Arc<MeshBvh>` BLAS.
    #[allow(clippy::too_many_arguments)]
    pub fn raycast(
        &self,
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
        let dir_len = direction.length();
        if dir_len <= 1e-6 || max_distance <= 0.0 {
            return Err(CoreError::OutOfBounds);
        }
        if self.tlas_nodes.is_empty() {
            return Ok(None);
        }
        let ray_dir = direction / dir_len;

        let Some(root) = self.tlas_nodes.first() else {
            return Ok(None);
        };
        if ray_aabb_distance(origin, ray_dir, root.aabb_min, root.aabb_max, max_distance).is_none()
        {
            return Ok(None);
        }

        let mut stack = [(0u32, 0.0_f32); 64];
        let mut sp = 1usize;
        stack[0] = (0, 0.0);

        let mut best_dist = max_distance;
        let mut best_hit: Option<SceneRayHit> = None;

        while sp > 0 {
            sp -= 1;
            let (node_idx, entry_t) = stack[sp];
            if entry_t >= best_dist {
                continue;
            }
            let Some(node) = self.tlas_nodes.get(node_idx as usize) else {
                continue;
            };
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start
                    .saturating_add(node.count as usize)
                    .min(self.entries.len());
                for entry in &self.entries[start..end] {
                    if !include_hidden && !entry.visible {
                        continue;
                    }
                    if let Some(inc) = include_nodes {
                        if !inc.contains(&entry.node_id) {
                            continue;
                        }
                    }
                    if ignore_nodes.contains(&entry.node_id) {
                        continue;
                    }
                    if ray_aabb_distance(
                        origin,
                        ray_dir,
                        entry.world_bounds.0,
                        entry.world_bounds.1,
                        best_dist,
                    )
                    .is_none()
                    {
                        continue;
                    }
                    let local_origin = entry.inv_world.transform_point3(origin);
                    let local_dir_unnorm = entry.inv_world.transform_vector3(ray_dir);
                    let local_dir_len = local_dir_unnorm.length();
                    if local_dir_len <= 1e-8
                        || !local_origin.is_finite()
                        || !local_dir_unnorm.is_finite()
                    {
                        continue;
                    }
                    let local_dir = local_dir_unnorm / local_dir_len;
                    let local_max_t = best_dist * local_dir_len;

                    match &entry.geom {
                        BvhGeometryRef::Mesh(blas) => {
                            if let Some(hit) =
                                blas.raycast_max_t(local_origin, local_dir, local_max_t)
                            {
                                let world_point = entry.world_mat.transform_point3(hit.point);
                                let dist = (world_point - origin).dot(ray_dir);
                                if dist > 1e-5 && dist < best_dist && world_point.is_finite() {
                                    let world_normal =
                                        orient_world_normal(entry.normal_mat, hit.normal, ray_dir);
                                    best_dist = dist;
                                    best_hit = Some(SceneRayHit {
                                        node_id: entry.node_id,
                                        distance: dist,
                                        point: world_point,
                                        normal: world_normal,
                                        face_id: Some(hit.face_id),
                                    });
                                }
                            }
                        }
                        BvhGeometryRef::Voxel => {
                            let Some(vol) = scene.voxel_volumes.get(&entry.node_id) else {
                                continue;
                            };
                            let s = scene.unit_scale;
                            if !s.is_finite() || s <= 0.0 {
                                continue;
                            }
                            if let Some((lp, ln)) = raycast_voxel_volume_chunked(
                                vol,
                                s,
                                local_origin,
                                local_dir,
                                local_max_t,
                            ) {
                                let world_point = entry.world_mat.transform_point3(lp);
                                let dist = (world_point - origin).dot(ray_dir);
                                if dist > 1e-5 && dist < best_dist && world_point.is_finite() {
                                    let world_normal =
                                        orient_world_normal(entry.normal_mat, ln, ray_dir);
                                    best_dist = dist;
                                    best_hit = Some(SceneRayHit {
                                        node_id: entry.node_id,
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
            } else {
                let left_idx = node.left_or_first;
                let right_idx = left_idx.saturating_add(1);
                let left_t = self.tlas_nodes.get(left_idx as usize).and_then(|n| {
                    ray_aabb_distance(origin, ray_dir, n.aabb_min, n.aabb_max, best_dist)
                });
                let right_t = self.tlas_nodes.get(right_idx as usize).and_then(|n| {
                    ray_aabb_distance(origin, ray_dir, n.aabb_min, n.aabb_max, best_dist)
                });
                match (left_t, right_t) {
                    (Some(lt), Some(rt)) if sp + 2 <= stack.len() => {
                        if lt <= rt {
                            stack[sp] = (right_idx, rt);
                            stack[sp + 1] = (left_idx, lt);
                        } else {
                            stack[sp] = (left_idx, lt);
                            stack[sp + 1] = (right_idx, rt);
                        }
                        sp += 2;
                    }
                    (Some(lt), None) if sp < stack.len() => {
                        stack[sp] = (left_idx, lt);
                        sp += 1;
                    }
                    (None, Some(rt)) if sp < stack.len() => {
                        stack[sp] = (right_idx, rt);
                        sp += 1;
                    }
                    _ => {}
                }
            }
        }

        Ok(best_hit)
    }

    /// Queries all 3D nodes whose world AABB intersects `[query_min, query_max]` in O(log N + k).
    pub fn query_aabb(
        &self,
        query_min: Vec3,
        query_max: Vec3,
        include_hidden: bool,
    ) -> Vec<NodeId> {
        let mut out = Vec::new();
        self.visit_aabb(query_min, query_max, |entry| {
            if include_hidden || entry.visible {
                out.push(entry.node_id);
            }
        });
        out.sort_unstable();
        out
    }

    /// Queries visible collider candidates overlapping `[query_min, query_max]` in O(log N + k)
    /// for `Spawn Character Helper` physics (wall collision, stair step-up, jump).
    pub fn query_colliders_aabb(
        &self,
        query_min: Vec3,
        query_max: Vec3,
        require_collision_profile: bool,
    ) -> Vec<BvhColliderCandidate> {
        let mut out = Vec::new();
        self.visit_aabb(query_min, query_max, |entry| {
            if !entry.visible {
                return;
            }
            if require_collision_profile && !entry.is_collidable() {
                return;
            }
            let (mesh_bvh, is_voxel) = match &entry.geom {
                BvhGeometryRef::Mesh(bvh) => (Some(Arc::clone(bvh)), false),
                BvhGeometryRef::Voxel => (None, true),
            };
            out.push(BvhColliderCandidate {
                node_id: entry.node_id,
                group_path: entry.group_path.clone(),
                collision_profile: entry.collision_profile,
                occluder_role: entry.occluder_role,
                world_mat: entry.world_mat,
                inv_world: entry.inv_world,
                world_bounds: entry.world_bounds,
                mesh_bvh,
                is_voxel,
            });
        });
        out.sort_by_key(|c| c.node_id);
        out
    }

    /// Queries all modular [`GroupPath`]s whose geometry overlaps `[query_min, query_max]`.
    pub fn query_groups_aabb(&self, query_min: Vec3, query_max: Vec3) -> BTreeSet<GroupPath> {
        let mut out = BTreeSet::new();
        self.visit_aabb(query_min, query_max, |entry| {
            if entry.visible {
                if let Some(gp) = &entry.group_path {
                    out.insert(gp.clone());
                }
            }
        });
        out
    }

    /// Visits all active TLAS entries directly with zero AABB filtering.
    pub(crate) fn for_each_entry<F>(&self, mut visitor: F)
    where
        F: FnMut(NodeId, (Vec3, Vec3), bool),
    {
        for entry in &self.entries {
            visitor(entry.node_id, entry.world_bounds, entry.visible);
        }
    }

    /// Visits all TLAS entries overlapping `[query_min, query_max]` with zero intermediate allocations.
    pub(crate) fn visit_aabb_entries<F>(&self, query_min: Vec3, query_max: Vec3, mut visitor: F)
    where
        F: FnMut(NodeId, (Vec3, Vec3), bool),
    {
        self.visit_aabb(query_min, query_max, |entry| {
            visitor(entry.node_id, entry.world_bounds, entry.visible);
        });
    }

    fn visit_aabb<F>(&self, query_min: Vec3, query_max: Vec3, mut visitor: F)
    where
        F: FnMut(&TlasEntry),
    {
        if self.tlas_nodes.is_empty() || !query_min.is_finite() || !query_max.is_finite() {
            return;
        }
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;

        while sp > 0 {
            sp -= 1;
            let node_idx = stack[sp] as usize;
            let Some(node) = self.tlas_nodes.get(node_idx) else {
                continue;
            };
            if !aabbs_overlap(node.aabb_min, node.aabb_max, query_min, query_max) {
                continue;
            }
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start
                    .saturating_add(node.count as usize)
                    .min(self.entries.len());
                for entry in &self.entries[start..end] {
                    if aabbs_overlap(
                        entry.world_bounds.0,
                        entry.world_bounds.1,
                        query_min,
                        query_max,
                    ) {
                        visitor(entry);
                    }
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
    }
}

fn build_direct_ref_lookup(scene: &SceneState) -> BTreeMap<NodeId, &RenderRefEntry> {
    let mut map: BTreeMap<NodeId, &RenderRefEntry> = BTreeMap::new();
    for entry in scene.render_refs.values() {
        let mut insert_if_deeper = |nid: NodeId| {
            let replace = match map.get(&nid) {
                None => true,
                Some(prev) => {
                    entry.group_path.depth() > prev.group_path.depth()
                        || (entry.group_path.depth() == prev.group_path.depth()
                            && entry.group_path.as_str() > prev.group_path.as_str())
                }
            };
            if replace {
                map.insert(nid, entry);
            }
        };
        if let Some(root_id) = entry.root_node_id {
            insert_if_deeper(root_id);
        }
        for &mid in &entry.member_node_ids {
            insert_if_deeper(mid);
        }
    }
    map
}

fn resolve_ref_for_node<'a>(
    scene: &SceneState,
    direct: &BTreeMap<NodeId, &'a RenderRefEntry>,
    node_id: NodeId,
) -> Option<&'a RenderRefEntry> {
    if direct.is_empty() {
        return None;
    }
    let mut curr = Some(node_id);
    let mut hops = 0usize;
    while let Some(nid) = curr {
        if hops >= MAX_NODE_HIERARCHY_DEPTH {
            break;
        }
        if let Some(&entry) = direct.get(&nid) {
            return Some(entry);
        }
        curr = scene.nodes.get(&nid).and_then(|n| n.parent);
        hops += 1;
    }
    None
}

#[inline]
fn orient_world_normal(normal_mat: Mat4, local_normal: Vec3, ray_dir: Vec3) -> Vec3 {
    let mut world_normal = normal_mat
        .transform_vector3(local_normal)
        .normalize_or_zero();
    if world_normal.length_squared() <= 1e-8 {
        world_normal = -ray_dir;
    }
    if world_normal.dot(ray_dir) > 0.0 {
        world_normal = -world_normal;
    }
    world_normal
}

#[inline]
fn aabbs_overlap(a_min: Vec3, a_max: Vec3, b_min: Vec3, b_max: Vec3) -> bool {
    a_min.x <= b_max.x
        && a_max.x >= b_min.x
        && a_min.y <= b_max.y
        && a_max.y >= b_min.y
        && a_min.z <= b_max.z
        && a_max.z >= b_min.z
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, HistoryStack};
    use crate::mesh::{FaceId, PrimitiveKind};
    use crate::palette::PaletteIndex;
    use crate::scene::{GroupTypeFile, Transform};
    use crate::voxel::VoxelCoord;
    use glam::Quat;

    #[test]
    fn mf1c_world_matrix_table_matches_deep_hierarchy_and_syncs_o1() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "RootGroup".into(),
                    transform: Transform {
                        translation: Vec3::new(10.0, 2.0, -4.0),
                        rotation: Quat::from_rotation_y(0.6),
                        scale: Vec3::splat(1.5),
                    },
                    parent: None,
                },
            )
            .unwrap();
        let root_id = scene.selected_node.unwrap();

        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "ChildGroup".into(),
                    transform: Transform {
                        translation: Vec3::new(0.0, 3.0, 2.0),
                        rotation: Quat::from_rotation_x(-0.3),
                        scale: Vec3::new(1.0, 2.0, 1.0),
                    },
                    parent: Some(root_id),
                },
            )
            .unwrap();
        let child_id = scene.selected_node.unwrap();

        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "Prop".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let mesh_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: mesh_id,
                    parent: Some(child_id),
                },
            )
            .unwrap();

        let mut table = WorldMatrixTable::new(true);
        assert!(table.sync(&scene));
        assert!(!table.sync(&scene)); // O(1) cache hit

        for &nid in scene.nodes.keys() {
            let expected = scene.node_world_matrix(nid);
            let actual = table.get(nid).unwrap();
            let cached = scene.cached_world_matrices().get(nid).unwrap();
            assert!(expected.abs_diff_eq(actual, 1e-5));
            assert!(expected.abs_diff_eq(cached, 1e-5));
        }

        // Mutating transform via Command invalidates both standalone and scene-cached tables.
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: child_id,
                    transform: Transform {
                        translation: Vec3::new(5.0, 0.0, 0.0),
                        ..Transform::default()
                    },
                },
            )
            .unwrap();
        assert!(table.sync(&scene));
        assert!(scene
            .node_world_matrix(mesh_id)
            .abs_diff_eq(table.get(mesh_id).unwrap(), 1e-5));
        assert!(scene
            .node_world_matrix(mesh_id)
            .abs_diff_eq(scene.cached_world_matrices().get(mesh_id).unwrap(), 1e-5));
    }

    #[test]
    fn mf1c_two_level_bvh_persists_blas_across_transforms_and_selective_edits() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let mat = PaletteIndex::DEFAULT_ACTIVE;

        let mut ids = Vec::new();
        for ix in 0..8 {
            for iz in 0..4 {
                history
                    .execute(
                        &mut scene,
                        Command::CreatePrimitiveMesh {
                            name: format!("Tile_{ix}_{iz}"),
                            kind: PrimitiveKind::Cube,
                            size: 1.0,
                            material: mat,
                        },
                    )
                    .unwrap();
                let id = scene.selected_node.unwrap();
                history
                    .execute(
                        &mut scene,
                        Command::SetNodeTransform {
                            node_id: id,
                            transform: Transform {
                                translation: Vec3::new(ix as f32 * 3.0, 0.0, iz as f32 * 3.0),
                                ..Transform::default()
                            },
                        },
                    )
                    .unwrap();
                ids.push(id);
            }
        }

        let mut bvh = TwoLevelBvh::new();
        assert!(bvh.sync(&scene));
        assert!(!bvh.sync(&scene)); // O(1) idle no-op
        assert_eq!(bvh.entry_count(), 32);
        assert_eq!(bvh.blas_cache_len(), 32);
        assert!(bvh.tlas_node_count() > 1);

        let moved_id = ids[0];
        let untouched_id = ids[15];
        let blas_moved_before = Arc::clone(bvh.blas_for_node(moved_id).unwrap());
        let blas_untouched_before = Arc::clone(bvh.blas_for_node(untouched_id).unwrap());

        // Moving a node rebuilds TLAS but preserves 100% of BLAS Arc pointers!
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: moved_id,
                    transform: Transform {
                        translation: Vec3::new(0.0, 5.0, 0.0),
                        ..Transform::default()
                    },
                },
            )
            .unwrap();
        assert!(bvh.sync(&scene));
        assert!(Arc::ptr_eq(
            &blas_moved_before,
            bvh.blas_for_node(moved_id).unwrap()
        ));
        assert!(Arc::ptr_eq(
            &blas_untouched_before,
            bvh.blas_for_node(untouched_id).unwrap()
        ));

        // Raycast hits the moved cube at its new Y height [5.0, 6.0].
        let hit = bvh
            .raycast(
                &scene,
                Vec3::new(0.0, 10.0, 0.0),
                Vec3::NEG_Y,
                50.0,
                None,
                &BTreeSet::new(),
                false,
            )
            .unwrap()
            .expect("should hit moved cube");
        assert_eq!(hit.node_id, moved_id);
        assert!((hit.point.y - 6.0).abs() < 1e-3);

        // Editing geometry of moved_id rebuilds ONLY moved_id's BLAS; untouched_id stays identical.
        history
            .execute(
                &mut scene,
                Command::ExtrudeMeshFace {
                    node_id: moved_id,
                    face_id: FaceId(4),
                    distance: 0.5,
                },
            )
            .unwrap();
        assert!(bvh.sync(&scene));
        assert!(!Arc::ptr_eq(
            &blas_moved_before,
            bvh.blas_for_node(moved_id).unwrap()
        ));
        assert!(Arc::ptr_eq(
            &blas_untouched_before,
            bvh.blas_for_node(untouched_id).unwrap()
        ));

        // Deleting a node prunes its BLAS cache entry.
        history
            .execute(&mut scene, Command::DeleteNode(moved_id))
            .unwrap();
        assert!(bvh.sync(&scene));
        assert_eq!(bvh.blas_cache_len(), 31);
        assert!(bvh.blas_for_node(moved_id).is_none());
    }

    #[test]
    fn mf1c_two_level_bvh_collider_and_aabb_queries_respect_studio_refs() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let mat = PaletteIndex::DEFAULT_ACTIVE;

        // 1. Solid wall mesh in an Occluder group with StaticTrimesh collision
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "WallMesh".into(),
                    kind: PrimitiveKind::Cube,
                    size: 2.0,
                    material: mat,
                },
            )
            .unwrap();
        let wall_id = scene.selected_node.unwrap();

        // 2. Non-collidable decorative prop nearby
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "DecorProp".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: mat,
                },
            )
            .unwrap();
        let prop_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: prop_id,
                    transform: Transform {
                        translation: Vec3::new(3.0, 0.0, 0.0),
                        ..Transform::default()
                    },
                },
            )
            .unwrap();

        // 3. Voxel step in a collidable voxel group
        history
            .execute(
                &mut scene,
                Command::CreateVoxelVolume {
                    name: "Stairs".into(),
                },
            )
            .unwrap();
        let stair_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::FillVoxelBox {
                    node_id: stair_id,
                    min: VoxelCoord::new(0, 0, 0),
                    max: VoxelCoord::new(2, 1, 2),
                    color: Some(mat),
                    hollow: false,
                },
            )
            .unwrap();

        let wall_gp = GroupPath::studio_group("walls")
            .unwrap()
            .join("items")
            .unwrap();
        let mut wall_ref = RenderRefEntry::new(wall_gp.clone(), GroupTypeFile::LowPoly);
        wall_ref.member_node_ids.insert(wall_id);
        wall_ref.occluder_role = OccluderRole::Occluder;
        wall_ref.collision_profile = CollisionProfile::StaticTrimesh;
        history
            .execute(&mut scene, Command::UpsertRenderRef(wall_ref))
            .unwrap();

        let prop_gp = GroupPath::studio_group("decor")
            .unwrap()
            .join("items")
            .unwrap();
        let mut prop_ref = RenderRefEntry::new(prop_gp.clone(), GroupTypeFile::MidPoly);
        prop_ref.member_node_ids.insert(prop_id);
        prop_ref.occluder_role = OccluderRole::Occludee;
        prop_ref.collision_profile = CollisionProfile::None;
        history
            .execute(&mut scene, Command::UpsertRenderRef(prop_ref))
            .unwrap();

        let stair_gp = GroupPath::studio_group("stairs")
            .unwrap()
            .join("items")
            .unwrap();
        let mut stair_ref = RenderRefEntry::new(stair_gp.clone(), GroupTypeFile::Voxel);
        stair_ref.member_node_ids.insert(stair_id);
        stair_ref.collision_profile = CollisionProfile::StaticTrimesh;
        history
            .execute(&mut scene, Command::UpsertRenderRef(stair_ref))
            .unwrap();

        let bvh = TwoLevelBvh::build(&scene);
        let qmin = Vec3::new(-2.0, -1.0, -2.0);
        let qmax = Vec3::new(4.0, 3.0, 2.0);

        // Strict collider query includes wall + stairs, excludes non-collidable decor prop.
        let colliders = bvh.query_colliders_aabb(qmin, qmax, true);
        let collider_ids: Vec<NodeId> = colliders.iter().map(|c| c.node_id).collect();
        assert!(collider_ids.contains(&wall_id));
        assert!(collider_ids.contains(&stair_id));
        assert!(!collider_ids.contains(&prop_id));

        // Verify local-space MeshBvh triangle query on the wall candidate.
        let wall_cand = colliders.iter().find(|c| c.node_id == wall_id).unwrap();
        let mut tris = Vec::new();
        wall_cand.mesh_bvh.as_ref().unwrap().query_aabb_triangles(
            Vec3::splat(-2.0),
            Vec3::splat(3.0),
            &mut tris,
        );
        assert_eq!(tris.len(), 12);

        // Group query returns all 3 groups overlapping the broad AABB.
        let groups = bvh.query_groups_aabb(qmin, qmax);
        assert!(groups.contains(&wall_gp));
        assert!(groups.contains(&prop_gp));
        assert!(groups.contains(&stair_gp));
    }
}
