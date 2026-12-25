use std::collections::BTreeSet;

use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::character::safe_quat_normalize;
use crate::error::CoreError;
use crate::mesh::FaceId;
use crate::scene::{
    NodeId, NodeKind, SceneState, Transform, TwoLevelBvh, WorldMatrixTable,
    MAX_NODE_HIERARCHY_DEPTH,
};
use crate::voxel::CHUNK_SIZE;

/// World-space raycast hit against a 3D scene node (`PolyMesh` or `VoxelVolume`).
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
    /// Parses a canonical alignment side following Tessel's right-handed world convention
    /// (`.knowledges/docs/conventions.md`: `+Y` up, `+Z` front, `+X` left, `-X` right).
    /// Rejects control characters, NBSP, BOM, and zero-width characters (`D03-02`, `D03-03`).
    pub fn parse(raw: &str) -> Option<Self> {
        if raw.contains(|c: char| {
            (c.is_control() && c != '\t')
                || matches!(
                    c,
                    '\u{00A0}' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'
                )
        }) {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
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

/// Computes the union of world-space AABBs across all effectively visible 3D nodes
/// using a single-pass [`WorldMatrixTable`] (`A5`).
pub fn scene_visible_world_bounds(scene: &SceneState) -> Option<(Vec3, Vec3)> {
    let table = WorldMatrixTable::build(scene, true);
    let mut wmin = Vec3::splat(f32::INFINITY);
    let mut wmax = Vec3::splat(f32::NEG_INFINITY);
    let mut any = false;
    for (&id, node) in &scene.nodes {
        if !matches!(node.kind, NodeKind::PolyMesh | NodeKind::VoxelVolume) {
            continue;
        }
        if !is_node_effectively_visible(scene, id) {
            continue;
        }
        if let Some((nmin, nmax)) = scene.node_world_bounds_with_table(id, &table) {
            wmin = wmin.min(nmin);
            wmax = wmax.max(nmax);
            any = true;
        }
    }
    (any && wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax))
}

/// Computes the world-space AABB `(min, max)` for `node_id` if its local `Transform` were
/// replaced with `override_transform` (supports `PolyMesh`, `VoxelVolume`, and `Group` subtrees).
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
        NodeKind::PolyMesh => {
            let mesh = scene.lowpoly_meshes.get(&id)?;
            if mesh.vertices.is_empty() {
                return None;
            }
            let (lmin, lmax) = mesh.bounds();
            transform_aabb_finite(world_mat, lmin, lmax)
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
        NodeKind::Decal => {
            let decal = scene.decals.get(&id)?;
            let (lmin, lmax) = decal.local_aabb();
            transform_aabb_finite(world_mat, lmin, lmax)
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
        NodeKind::PolyMesh => {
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
        NodeKind::Decal => {
            if let Some(decal) = scene.decals.get(&id) {
                let (lmin, lmax) = decal.local_aabb();
                for dx in [lmin.x, lmax.x] {
                    for dy in [lmin.y, lmax.y] {
                        for dz in [lmin.z, lmax.z] {
                            consider(world_mat.transform_point3(Vec3::new(dx, dy, dz)));
                        }
                    }
                }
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

/// Precomputed Two-Level BVH and world-transform acceleration cache for multi-ray queries
/// (e.g. 5-probe terrain grounding and bulk glob grounding, `O3`).
pub struct SceneRaycastCache {
    bvh: TwoLevelBvh,
    expanded_include: Option<BTreeSet<NodeId>>,
    include_hidden: bool,
    filtered_empty: bool,
    filtered_bounds_y: Option<(f32, f32)>,
}

impl SceneRaycastCache {
    /// Builds a reusable Two-Level BVH raycast acceleration structure for the filtered 3D nodes in `scene`.
    pub fn build(
        scene: &SceneState,
        include_nodes: Option<&BTreeSet<NodeId>>,
        include_hidden: bool,
    ) -> Self {
        let expanded_include = include_nodes.map(|set| expand_node_subtrees(scene, set));
        let bvh = TwoLevelBvh::build(scene);
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut any = false;
        bvh.for_each_entry(|node_id, wb, visible| {
            if !include_hidden && !visible {
                return;
            }
            if let Some(ref inc) = expanded_include {
                if !inc.contains(&node_id) {
                    return;
                }
            }
            min_y = min_y.min(wb.0.y);
            max_y = max_y.max(wb.1.y);
            any = true;
        });
        let filtered_bounds_y =
            (any && min_y.is_finite() && max_y.is_finite()).then_some((min_y, max_y));
        Self {
            bvh,
            expanded_include,
            include_hidden,
            filtered_empty: !any,
            filtered_bounds_y,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.filtered_empty
    }

    pub fn y_bounds(&self) -> Option<(f32, f32)> {
        self.filtered_bounds_y
    }

    /// Casts a single ray against the cached Two-Level BVH, skipping any node in `expanded_ignore`.
    pub fn raycast(
        &self,
        scene: &SceneState,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        expanded_ignore: &BTreeSet<NodeId>,
    ) -> Result<Option<SceneRayHit>, CoreError> {
        self.bvh.raycast(
            scene,
            origin,
            direction,
            max_distance,
            self.expanded_include.as_ref(),
            expanded_ignore,
            self.include_hidden,
        )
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
pub(crate) fn raycast_voxel_volume_chunked(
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

/// Checks pairwise world-space AABB overlaps between 3D nodes in `scene` using a TLAS (`O3`).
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
    let bvh = TwoLevelBvh::build(scene);

    let mut items: Vec<(NodeId, Vec3, Vec3)> = Vec::new();
    bvh.for_each_entry(|id, (wmin, wmax), visible| {
        if visible {
            items.push((id, wmin, wmax));
        }
    });
    items.sort_by_key(|(id, _, _)| *id);

    let mut pairs = Vec::new();
    let mut seen = BTreeSet::new();
    for &(id_a, a_min, a_max) in &items {
        if let Some(ref flt) = expanded_filter {
            if !flt.contains(&id_a) {
                continue;
            }
        }
        bvh.visit_aabb_entries(a_min, a_max, |id_b, (b_min, b_max), visible| {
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
            let o_min = a_min.max(b_min);
            let o_max = a_max.min(b_max);
            let pen = o_max - o_min;
            if pen.x > epsilon && pen.y > epsilon && pen.z > epsilon {
                let vol = pen.x * pen.y * pen.z;
                pairs.push(SceneOverlapPair {
                    node_a: canonical.0,
                    node_b: canonical.1,
                    overlap_min: o_min,
                    overlap_max: o_max,
                    penetration: pen,
                    volume: vol,
                });
            }
        });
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

use crate::math::transform_aabb_finite;

/// Diagnostic metrics for a verified coplanar overlapping face pair that can cause GPU z-fighting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoplanarZFightingHit {
    pub coplanar_face_pairs: usize,
    pub min_plane_distance: f32,
    pub max_normal_dot: f32,
    pub max_overlap_area: f32,
}

#[derive(Clone, Copy)]
struct WorldTri {
    verts: [Vec3; 3],
    normal: Vec3,
    plane_d: f32,
    aabb_min: Vec3,
    aabb_max: Vec3,
}

const MAX_ZFIGHT_CANDIDATE_TRIS: usize = 512;
const ZFIGHT_NORMAL_PARALLEL_MIN_DOT: f32 = 0.998;
const ZFIGHT_MIN_OVERLAP_AREA: f32 = 1e-6;

fn build_world_tri(v0: Vec3, v1: Vec3, v2: Vec3) -> Option<WorldTri> {
    if !v0.is_finite() || !v1.is_finite() || !v2.is_finite() {
        return None;
    }
    let cross = (v1 - v0).cross(v2 - v0);
    let len_sq = cross.length_squared();
    if len_sq <= 1e-12 {
        return None;
    }
    let normal = cross / len_sq.sqrt();
    let plane_d = normal.dot(v0);
    let aabb_min = v0.min(v1).min(v2);
    let aabb_max = v0.max(v1).max(v2);
    Some(WorldTri {
        verts: [v0, v1, v2],
        normal,
        plane_d,
        aabb_min,
        aabb_max,
    })
}

fn aabbs_overlap_padded(a_min: Vec3, a_max: Vec3, b_min: Vec3, b_max: Vec3, eps: f32) -> bool {
    a_min.x <= b_max.x + eps
        && b_min.x <= a_max.x + eps
        && a_min.y <= b_max.y + eps
        && b_min.y <= a_max.y + eps
        && a_min.z <= b_max.z + eps
        && b_min.z <= a_max.z + eps
}

fn collect_world_tris_in_region(
    scene: &SceneState,
    node_id: NodeId,
    world_table: &WorldMatrixTable,
    region_min: Vec3,
    region_max: Vec3,
    pad: f32,
) -> (Vec<WorldTri>, bool) {
    if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
        let mat = world_table.matrix_or_identity(node_id);
        let flip_winding = mat.determinant() < 0.0;
        let mut tris = Vec::new();
        for face in &mesh.faces {
            if face.vertices.len() < 3 {
                continue;
            }
            let Some(&p0_local) = mesh.vertices.get(face.vertices[0]) else {
                continue;
            };
            let v0 = mat.transform_point3(p0_local);
            for idx in 1..(face.vertices.len() - 1) {
                let (Some(&p1_local), Some(&p2_local)) = (
                    mesh.vertices.get(face.vertices[idx]),
                    mesh.vertices.get(face.vertices[idx + 1]),
                ) else {
                    continue;
                };
                let (v1, v2) = if flip_winding {
                    (
                        mat.transform_point3(p2_local),
                        mat.transform_point3(p1_local),
                    )
                } else {
                    (
                        mat.transform_point3(p1_local),
                        mat.transform_point3(p2_local),
                    )
                };
                if let Some(tri) = build_world_tri(v0, v1, v2) {
                    if aabbs_overlap_padded(tri.aabb_min, tri.aabb_max, region_min, region_max, pad)
                    {
                        tris.push(tri);
                        if tris.len() >= MAX_ZFIGHT_CANDIDATE_TRIS {
                            return (tris, mesh.material.double_sided);
                        }
                    }
                }
            }
        }
        return (tris, mesh.material.double_sided);
    }

    // Fallback for VoxelVolume nodes: test against the 12 outward triangles of their world AABB.
    if let Some((bmin, bmax)) = scene.node_world_bounds_with_table(node_id, world_table) {
        let c = [
            Vec3::new(bmin.x, bmin.y, bmax.z), // 0
            Vec3::new(bmax.x, bmin.y, bmax.z), // 1
            Vec3::new(bmax.x, bmax.y, bmax.z), // 2
            Vec3::new(bmin.x, bmax.y, bmax.z), // 3
            Vec3::new(bmin.x, bmin.y, bmin.z), // 4
            Vec3::new(bmax.x, bmin.y, bmin.z), // 5
            Vec3::new(bmax.x, bmax.y, bmin.z), // 6
            Vec3::new(bmin.x, bmax.y, bmin.z), // 7
        ];
        let quads = [
            [0, 1, 2, 3], // +Z
            [5, 4, 7, 6], // -Z
            [1, 5, 6, 2], // +X
            [4, 0, 3, 7], // -X
            [3, 2, 6, 7], // +Y
            [4, 5, 1, 0], // -Y
        ];
        let mut tris = Vec::with_capacity(12);
        for [i0, i1, i2, i3] in quads {
            for [a, b, d] in [[i0, i1, i2], [i0, i2, i3]] {
                if let Some(tri) = build_world_tri(c[a], c[b], c[d]) {
                    if aabbs_overlap_padded(tri.aabb_min, tri.aabb_max, region_min, region_max, pad)
                    {
                        tris.push(tri);
                    }
                }
            }
        }
        return (tris, false);
    }

    (Vec::new(), false)
}

fn cross_2d(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Computes the 2D intersection area of two coplanar triangles projected into a plane basis `(u, v)`.
fn coplanar_triangle_overlap_area_2d(a: [Vec3; 3], b: [Vec3; 3], origin: Vec3, n: Vec3) -> f32 {
    let seed = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let u = seed.cross(n).normalize_or_zero();
    let v = n.cross(u).normalize_or_zero();
    if u.length_squared() < 1e-6 || v.length_squared() < 1e-6 {
        return 0.0;
    }
    let proj = |p: Vec3| -> [f32; 2] {
        let d = p - origin;
        [d.dot(u), d.dot(v)]
    };

    let mut poly: Vec<[f32; 2]> = vec![proj(a[0]), proj(a[1]), proj(a[2])];
    let mut clip: [[f32; 2]; 3] = [proj(b[0]), proj(b[1]), proj(b[2])];
    // Ensure clip triangle is CCW in (u, v) so left-of-edge is interior.
    if cross_2d(clip[0], clip[1], clip[2]) < 0.0 {
        clip.swap(1, 2);
    }

    for i in 0..3 {
        if poly.is_empty() {
            return 0.0;
        }
        let e0 = clip[i];
        let e1 = clip[(i + 1) % 3];
        let mut next = Vec::with_capacity(poly.len() + 1);
        let mut prev = *poly.last().unwrap_or(&poly[0]);
        let mut prev_in = cross_2d(e0, e1, prev) >= -1e-6;
        for &curr in &poly {
            let curr_in = cross_2d(e0, e1, curr) >= -1e-6;
            if curr_in {
                if !prev_in {
                    if let Some(hit) = intersect_segment_line_2d(prev, curr, e0, e1) {
                        next.push(hit);
                    }
                }
                next.push(curr);
            } else if prev_in {
                if let Some(hit) = intersect_segment_line_2d(prev, curr, e0, e1) {
                    next.push(hit);
                }
            }
            prev = curr;
            prev_in = curr_in;
        }
        poly = next;
    }

    if poly.len() < 3 {
        return 0.0;
    }
    let mut area2 = 0.0f32;
    for i in 0..poly.len() {
        let p0 = poly[i];
        let p1 = poly[(i + 1) % poly.len()];
        area2 += p0[0] * p1[1] - p1[0] * p0[1];
    }
    0.5 * area2.abs()
}

fn intersect_segment_line_2d(
    p0: [f32; 2],
    p1: [f32; 2],
    l0: [f32; 2],
    l1: [f32; 2],
) -> Option<[f32; 2]> {
    let d0 = cross_2d(l0, l1, p0);
    let d1 = cross_2d(l0, l1, p1);
    let denom = d0 - d1;
    if denom.abs() <= 1e-10 {
        return None;
    }
    let t = (d0 / denom).clamp(0.0, 1.0);
    Some([p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t])
}

/// Detects true coplanar overlapping face pairs between `id_a` and `id_b` using world-space
/// face plane distance (`<= plane_eps`), normal parallelism (`dot >= 0.998`, or `|dot| >= 0.998`
/// when either mesh is `double_sided`), and exact 2D polygon intersection area (`> 1e-6 m²`).
///
/// Non-coplanar intersecting solids, flush opposite-facing stacked boxes, and spheres resting on
/// flat floors return `None`, eliminating AABB-proximity false positives (`ER2`, `#11`).
pub fn detect_coplanar_z_fighting_pair(
    scene: &SceneState,
    id_a: NodeId,
    id_b: NodeId,
    world_table: &WorldMatrixTable,
    plane_eps: f32,
) -> Option<CoplanarZFightingHit> {
    if id_a == id_b || !plane_eps.is_finite() || plane_eps <= 0.0 {
        return None;
    }
    let (a_min, a_max) = scene.node_world_bounds_with_table(id_a, world_table)?;
    let (b_min, b_max) = scene.node_world_bounds_with_table(id_b, world_table)?;
    if !aabbs_overlap_padded(a_min, a_max, b_min, b_max, plane_eps) {
        return None;
    }

    let inter_min = a_min.max(b_min) - Vec3::splat(plane_eps);
    let inter_max = a_max.min(b_max) + Vec3::splat(plane_eps);
    let (tris_a, ds_a) =
        collect_world_tris_in_region(scene, id_a, world_table, inter_min, inter_max, plane_eps);
    if tris_a.is_empty() {
        return None;
    }
    let (tris_b, ds_b) =
        collect_world_tris_in_region(scene, id_b, world_table, inter_min, inter_max, plane_eps);
    if tris_b.is_empty() {
        return None;
    }
    let double_sided = ds_a || ds_b;

    let mut pairs = 0usize;
    let mut min_plane_dist = f32::INFINITY;
    let mut max_normal_dot = 0.0f32;
    let mut max_overlap_area = 0.0f32;

    for ta in &tris_a {
        for tb in &tris_b {
            if !aabbs_overlap_padded(
                ta.aabb_min,
                ta.aabb_max,
                tb.aabb_min,
                tb.aabb_max,
                plane_eps,
            ) {
                continue;
            }
            let dot = ta.normal.dot(tb.normal);
            let parallel_ok = if double_sided {
                dot.abs() >= ZFIGHT_NORMAL_PARALLEL_MIN_DOT
            } else {
                dot >= ZFIGHT_NORMAL_PARALLEL_MIN_DOT
            };
            if !parallel_ok {
                continue;
            }

            let dist_b_to_a = tb
                .verts
                .iter()
                .map(|&v| (ta.normal.dot(v) - ta.plane_d).abs())
                .fold(0.0f32, f32::max);
            if dist_b_to_a > plane_eps {
                continue;
            }
            let dist_a_to_b = ta
                .verts
                .iter()
                .map(|&v| (tb.normal.dot(v) - tb.plane_d).abs())
                .fold(0.0f32, f32::max);
            if dist_a_to_b > plane_eps {
                continue;
            }

            let area =
                coplanar_triangle_overlap_area_2d(ta.verts, tb.verts, ta.verts[0], ta.normal);
            if area > ZFIGHT_MIN_OVERLAP_AREA {
                pairs += 1;
                min_plane_dist = min_plane_dist.min(dist_b_to_a.max(dist_a_to_b));
                max_normal_dot = max_normal_dot.max(dot.abs());
                max_overlap_area = max_overlap_area.max(area);
            }
        }
    }

    (pairs > 0).then_some(CoplanarZFightingHit {
        coplanar_face_pairs: pairs,
        min_plane_distance: min_plane_dist,
        max_normal_dot,
        max_overlap_area,
    })
}

fn extract_world_rotation(mat: Mat4) -> Quat {
    let (_s, rot, _t) = crate::character::safe_decompose_trs(mat);
    safe_quat_normalize(rot)
}

pub(crate) use crate::math::ray_aabb_distance;

fn ray_aabb_hit_with_normal(
    origin: Vec3,
    dir: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    crate::math::ray_aabb(
        crate::math::Ray3 { origin, dir },
        &crate::math::Aabb3 {
            min: bmin,
            max: bmax,
        },
        max_t,
    )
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
                kind: NodeKind::PolyMesh,
                visible: true,
                parent: None,
                transform: Transform {
                    translation: pos,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            },
        );
        scene.lowpoly_meshes.insert(id, std::sync::Arc::new(mesh));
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

    #[test]
    fn d03_02_03_enum_parsers_reject_control_and_invisible_chars_and_match_conventions() {
        use crate::scene::{DecalBlendMode, DecalPreset, GroupTypeFile};

        // D03-02: AlignSide follows conventions.md (+X = Left, -X = Right).
        assert_eq!(AlignSide::parse(" left\t"), Some(AlignSide::PosX));
        assert_eq!(AlignSide::parse("right"), Some(AlignSide::NegX));

        // D03-03: Reject \n, \r\n, NBSP, BOM, ZWSP across D03 enum parsers.
        for bad in [
            "left\n",
            "left\r\n",
            "\u{00A0}left",
            "\u{FEFF}left",
            "left\u{200B}",
        ] {
            assert_eq!(AlignSide::parse(bad), None);
        }
        assert_eq!(DecalPreset::parse(" crack "), Ok(DecalPreset::Crack));
        assert!(DecalPreset::parse("crack\n").is_err());
        assert!(DecalPreset::parse("\u{00A0}moss").is_err());

        assert_eq!(DecalBlendMode::parse(" alpha "), Ok(DecalBlendMode::Alpha));
        assert!(DecalBlendMode::parse("alpha\n").is_err());
        assert!(DecalBlendMode::parse("add\u{200B}").is_err());

        assert_eq!(
            GroupTypeFile::parse(" low-poly "),
            Ok(GroupTypeFile::LowPoly)
        );
        assert!(GroupTypeFile::parse("low-poly\n").is_err());
        assert!(GroupTypeFile::parse("\u{FEFF}voxel").is_err());
    }

    #[test]
    fn er2_coplanar_z_fighting_separates_true_coplanar_faces_from_non_coplanar_overlaps() {
        let mut scene = SceneState::new();
        let floor = add_cube(&mut scene, "Floor", Vec3::new(0.0, 0.0, 0.0), 2.0);
        let stacked = add_cube(&mut scene, "Stacked", Vec3::new(0.0, 2.0, 0.0), 1.0);
        let coincident = add_cube(&mut scene, "Coincident", Vec3::new(0.0, 0.0, 0.0), 2.0);
        let side_by_side = add_cube(&mut scene, "Adjacent", Vec3::new(2.0, 0.0, 0.0), 2.0);

        let sphere_id = scene.allocate_node_id();
        let sphere_mesh =
            mesh_ops::create_primitive(PrimitiveKind::Sphere, 1.0, PaletteIndex::DEFAULT_ACTIVE);
        scene.nodes.insert(
            sphere_id,
            SceneNode {
                id: sphere_id,
                name: "Sphere".into(),
                kind: NodeKind::PolyMesh,
                visible: true,
                parent: None,
                transform: Transform {
                    translation: Vec3::new(0.0, 2.0, 0.0),
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            },
        );
        scene
            .lowpoly_meshes
            .insert(sphere_id, std::sync::Arc::new(sphere_mesh));

        let table = scene.cached_world_matrices();

        // Coincident cubes share 6 same-facing coplanar faces -> true z-fighting.
        let hit = detect_coplanar_z_fighting_pair(&scene, floor, coincident, table, 1e-3)
            .expect("coincident cubes must trigger z-fighting");
        assert!(hit.coplanar_face_pairs >= 6);
        assert!(hit.min_plane_distance <= 1e-4);
        assert!(hit.max_normal_dot >= 0.999);
        assert!(hit.max_overlap_area > 0.5);

        // Flush stacked single-sided cubes (+Y vs -Y) -> ZERO z-fighting.
        assert!(detect_coplanar_z_fighting_pair(&scene, floor, stacked, table, 1e-3).is_none());

        // Sphere resting on floor top at y=2 -> ZERO z-fighting.
        assert!(detect_coplanar_z_fighting_pair(&scene, floor, sphere_id, table, 1e-3).is_none());

        // Adjacent side-by-side cubes touching along x=1 (opposite normals +X vs -X) -> ZERO z-fighting.
        assert!(
            detect_coplanar_z_fighting_pair(&scene, floor, side_by_side, table, 1e-3).is_none()
        );
    }
}
