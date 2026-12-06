use std::collections::BTreeMap;

use glam::Mat4;

use crate::scene::{NodeId, SceneState, MAX_NODE_HIERARCHY_DEPTH};

/// Computes a single node's local transform matrix, optionally applying live animation overrides.
pub(crate) fn compute_node_local_matrix(
    scene: &SceneState,
    id: NodeId,
    apply_anim_overrides: bool,
) -> Option<Mat4> {
    let node = scene.nodes.get(&id)?;
    let mut tr = node.transform;
    if apply_anim_overrides {
        if let Some(delta) = scene
            .character_rig
            .as_ref()
            .and_then(|r| r.node_transform_overrides.get(&id))
        {
            tr.translation += delta.translation;
            tr.rotation = crate::character::safe_quat_normalize(tr.rotation * delta.rotation);
            tr.scale *= delta.scale;
        }
    }
    Some(Mat4::from_scale_rotation_translation(
        tr.scale,
        crate::character::safe_quat_normalize(tr.rotation),
        tr.translation,
    ))
}

/// Precomputed world-space transform table for every node in a [`SceneState`] (`A5`),
/// keyed by `(scene_uid, transform_gen)`.
///
/// Built in a single memoized topological pass so every parent matrix in deep hierarchies
/// (`group-scenes` -> `child-group` -> items) is multiplied at most once.
#[derive(Debug, Clone, Default)]
pub struct WorldMatrixTable {
    scene_uid: u64,
    transform_gen: u64,
    apply_anim_overrides: bool,
    matrices: BTreeMap<NodeId, Mat4>,
}

impl WorldMatrixTable {
    /// Creates an empty table configured for either live (`apply_anim_overrides = true`) or rest-pose matrices.
    pub fn new(apply_anim_overrides: bool) -> Self {
        Self {
            scene_uid: 0,
            transform_gen: 0,
            apply_anim_overrides,
            matrices: BTreeMap::new(),
        }
    }

    /// Builds a populated table for `scene` in a single memoized pass.
    pub fn build(scene: &SceneState, apply_anim_overrides: bool) -> Self {
        let mut table = Self::new(apply_anim_overrides);
        table.rebuild(scene);
        table
    }

    /// Synchronizes this table with `scene` in O(1) when `(scene_uid, transform_gen)` is unchanged.
    /// Returns `true` if the table was rebuilt, or `false` on cache hit.
    pub fn sync(&mut self, scene: &SceneState) -> bool {
        if self.scene_uid == scene.scene_uid() && self.transform_gen == scene.transform_gen() {
            return false;
        }
        self.rebuild(scene);
        true
    }

    /// Unconditionally recomputes every node's world matrix in a single memoized pass.
    pub fn rebuild(&mut self, scene: &SceneState) {
        self.matrices.clear();
        self.scene_uid = scene.scene_uid();
        self.transform_gen = scene.transform_gen();

        let mut chain = [NodeId(0); MAX_NODE_HIERARCHY_DEPTH];

        for &root_id in scene.nodes.keys() {
            if self.matrices.contains_key(&root_id) {
                continue;
            }
            let mut chain_len = 0usize;
            let mut base_mat = Mat4::IDENTITY;
            let mut curr = Some(root_id);

            while let Some(nid) = curr {
                if let Some(&cached) = self.matrices.get(&nid) {
                    base_mat = cached;
                    break;
                }
                if chain_len >= MAX_NODE_HIERARCHY_DEPTH || chain[..chain_len].contains(&nid) {
                    break;
                }
                let Some(node) = scene.nodes.get(&nid) else {
                    break;
                };
                chain[chain_len] = nid;
                chain_len += 1;
                curr = node.parent;
            }

            let mut acc = base_mat;
            for idx in (0..chain_len).rev() {
                let nid = chain[idx];
                if let Some(local) =
                    compute_node_local_matrix(scene, nid, self.apply_anim_overrides)
                {
                    acc *= local;
                    self.matrices.insert(nid, acc);
                }
            }
        }
    }

    pub fn get(&self, id: NodeId) -> Option<Mat4> {
        self.matrices.get(&id).copied()
    }

    pub fn matrix_or_identity(&self, id: NodeId) -> Mat4 {
        self.get(id).unwrap_or(Mat4::IDENTITY)
    }

    pub fn len(&self) -> usize {
        self.matrices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.matrices.is_empty()
    }

    pub const fn scene_uid(&self) -> u64 {
        self.scene_uid
    }

    pub const fn transform_gen(&self) -> u64 {
        self.transform_gen
    }

    pub const fn apply_anim_overrides(&self) -> bool {
        self.apply_anim_overrides
    }

    pub fn iter(&self) -> impl Iterator<Item = (&NodeId, &Mat4)> {
        self.matrices.iter()
    }
}
