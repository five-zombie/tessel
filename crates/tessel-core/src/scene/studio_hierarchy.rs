//! Pure domain validator and hierarchy helpers enforcing the strict `TesselStudio`
//! 3-level invariant: `MainGroup (group-scenes/<main>) -> ChildGroup (group-scenes/<main>/<child>) -> Object`.
//!
//! Unit anchor for studio hierarchy rules (SRP):
//! - Standalone `.tessel` assets (`group-scene` or no studio workspace) stay free (`Group -> Item` or ungrouped).
//! - `.tesselstudio` scenes strictly forbid ungrouped root objects, objects placed directly inside
//!   a `MainGroup`, unregistered groups, and `group-scenes/*` paths of depth >= 4.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::CoreError;
use crate::scene::{
    is_ancestor_or_self, validate_node_name, GroupPath, GroupTypeFile, NodeId, NodeKind,
    RenderRefEntry, SceneNode, SceneState, Transform, MAX_NODE_HIERARCHY_DEPTH, MAX_NODE_NAME_LEN,
};

fn studio_err(msg: impl Into<String>) -> CoreError {
    CoreError::StudioHierarchyViolation(msg.into())
}

/// Returns `Some(main_group_path)` when `node_id` is the registered root `Group` anchor
/// of a top-level studio `MainGroup` (`group-scenes/<main>`).
pub fn is_node_studio_main_group_root(scene: &SceneState, node_id: NodeId) -> Option<GroupPath> {
    scene.render_refs.iter().find_map(|(gp, entry)| {
        (gp.is_studio_main_group() && entry.root_node_id == Some(node_id)).then(|| gp.clone())
    })
}

/// Returns `Some(child_group_path)` when `node_id` is the registered root `Group` anchor
/// of a direct studio `ChildGroup` (`group-scenes/<main>/<child>`).
pub fn is_node_studio_child_group_root(scene: &SceneState, node_id: NodeId) -> Option<GroupPath> {
    scene.render_refs.iter().find_map(|(gp, entry)| {
        (gp.is_studio_direct_child_group() && entry.root_node_id == Some(node_id))
            .then(|| gp.clone())
    })
}

/// Resolves the enclosing direct studio `ChildGroup` (`group-scenes/<main>/<child>`) for `node_id`
/// (either the `ChildGroup` anchor itself or any descendant inside it), or `None` if `node_id` is
/// a `MainGroup` root, at root, or unassigned.
pub fn resolve_studio_child_group_for_node(
    scene: &SceneState,
    node_id: NodeId,
) -> Option<GroupPath> {
    let mut curr = Some(node_id);
    let mut hops = 0usize;
    while let Some(nid) = curr {
        if hops >= MAX_NODE_HIERARCHY_DEPTH {
            break;
        }
        if let Some(child_gp) = is_node_studio_child_group_root(scene, nid) {
            return Some(child_gp);
        }
        if is_node_studio_main_group_root(scene, nid).is_some() {
            return None;
        }
        curr = scene.nodes.get(&nid).and_then(|n| n.parent);
        hops += 1;
    }
    scene
        .group_path_for_node(node_id)
        .filter(|gp| gp.is_studio_direct_child_group())
        .cloned()
}

/// Resolves the enclosing top-level studio `MainGroup` (`group-scenes/<main>`) for `node_id`
/// whether `node_id` is a `MainGroup`, a `ChildGroup`, or an object inside a `ChildGroup`.
pub fn resolve_studio_main_group_for_node(
    scene: &SceneState,
    node_id: NodeId,
) -> Option<GroupPath> {
    scene
        .group_path_for_node(node_id)
        .and_then(GroupPath::studio_main_group)
}

/// Allocates the next unused studio [`GroupPath`] either as a new top-level `MainGroup`
/// (`parent_or_member == None`) or as a direct `ChildGroup` under the enclosing `MainGroup`
/// normalized via [`GroupPath::studio_main_group`] (never producing depth >= 4).
pub fn next_unique_studio_group_path(
    scene: &SceneState,
    parent_or_member: Option<&GroupPath>,
    base_segment: &str,
) -> Result<GroupPath, CoreError> {
    let normalized_main = match parent_or_member {
        Some(raw_parent) => Some(raw_parent.studio_main_group().ok_or_else(|| {
            studio_err(format!(
                "group path '{}' is not a valid TesselStudio group under 'group-scenes/<main>'",
                raw_parent.as_str()
            ))
        })?),
        None => None,
    };

    let clean_base = sanitize_studio_segment(base_segment);
    let first = match &normalized_main {
        Some(main_gp) => main_gp.join(&clean_base)?,
        None => GroupPath::studio_group(&clean_base)?,
    };
    if !scene.render_refs.contains_key(&first) {
        return Ok(first);
    }
    for idx in 2u32..100_000 {
        let seg = format!("{clean_base}_{idx}");
        let cand = match &normalized_main {
            Some(main_gp) => main_gp.join(&seg)?,
            None => GroupPath::studio_group(&seg)?,
        };
        if !scene.render_refs.contains_key(&cand) {
            return Ok(cand);
        }
    }
    Err(CoreError::OutOfBounds)
}

fn sanitize_studio_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    let mut prev_underscore = false;
    for ch in raw.trim().chars() {
        if out.len() >= 48 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' {
            out.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "group".to_string()
    } else {
        trimmed
    }
}

/// Allocates a deterministic sibling-unique node name under `parent` (`TS1`).
///
/// Validates `desired` with [`validate_node_name`], returning it unchanged if no sibling node
/// under `parent` (excluding `exclude_node`) already uses that exact name; otherwise appends
/// `_2`, `_3`, ... while respecting [`MAX_NODE_NAME_LEN`].
pub fn allocate_unique_sibling_name(
    scene: &SceneState,
    parent: Option<NodeId>,
    desired: &str,
    exclude_node: Option<NodeId>,
) -> Result<String, CoreError> {
    let base = validate_node_name(desired)?;
    let taken = |cand: &str| -> bool {
        scene
            .nodes
            .iter()
            .any(|(&nid, n)| exclude_node != Some(nid) && n.parent == parent && n.name == cand)
    };
    if !taken(&base) {
        return Ok(base);
    }
    for suffix in 2u32..100_000 {
        let tail = format!("_{suffix}");
        let max_base = MAX_NODE_NAME_LEN.saturating_sub(tail.len());
        let prefix: String = base.chars().take(max_base).collect();
        let candidate = format!("{prefix}{tail}");
        if !taken(&candidate) {
            return Ok(candidate);
        }
    }
    Err(CoreError::OutOfBounds)
}

/// Pure domain validator verifying that no two sibling nodes under the same `parent` share
/// the same name in a `.tesselstudio` scene (`TS1`).
pub fn validate_studio_unique_sibling_names(scene: &SceneState) -> Result<(), CoreError> {
    let mut seen: BTreeMap<(Option<NodeId>, &str), NodeId> = BTreeMap::new();
    for (&nid, node) in &scene.nodes {
        let key = (node.parent, node.name.as_str());
        if let Some(prev_id) = seen.insert(key, nid) {
            return Err(studio_err(format!(
                "duplicate sibling node name '{}' under parent {:?} (nodes {} and {})",
                node.name, node.parent, prev_id.0, nid.0
            )));
        }
    }
    Ok(())
}

/// Pure domain validator enforcing the strict `.tesselstudio` 3-level hierarchy:
/// `MainGroup (group-scenes/<main>) -> ChildGroup (group-scenes/<main>/<child>) -> Object`.
///
/// An empty studio scene (`nodes.is_empty() && render_refs.is_empty()`) is valid.
pub fn validate_studio_hierarchy(scene: &SceneState) -> Result<(), CoreError> {
    if scene.nodes.is_empty() && scene.render_refs.is_empty() {
        return Ok(());
    }

    let mut main_roots: BTreeMap<GroupPath, NodeId> = BTreeMap::new();
    let mut child_roots: BTreeMap<GroupPath, (NodeId, GroupPath, GroupTypeFile)> = BTreeMap::new();
    let mut seen_root_ids: BTreeMap<NodeId, GroupPath> = BTreeMap::new();
    let mut seen_member_owners: BTreeMap<NodeId, GroupPath> = BTreeMap::new();

    // Pass 1: Validate every RenderRefEntry path shape, metadata, and MainGroup / ChildGroup root anchors.
    for (gp, entry) in &scene.render_refs {
        if &entry.group_path != gp {
            return Err(studio_err(format!(
                "render_ref key '{}' does not match entry.group_path '{}'",
                gp.as_str(),
                entry.group_path.as_str()
            )));
        }
        entry.validated()?;

        if !gp.is_studio_main_group() && !gp.is_studio_direct_child_group() {
            return Err(studio_err(format!(
                "group path '{}' violates TesselStudio 3-level hierarchy; expected 'group-scenes/<main>' or 'group-scenes/<main>/<child>'",
                gp.as_str()
            )));
        }

        let root_id = entry.root_node_id.ok_or_else(|| {
            studio_err(format!(
                "studio group '{}' is missing its anchor Group node (root_node_id is None)",
                gp.as_str()
            ))
        })?;
        let root_node = scene.nodes.get(&root_id).ok_or_else(|| {
            studio_err(format!(
                "studio group '{}' references missing root_node_id {}",
                gp.as_str(),
                root_id.0
            ))
        })?;
        if root_node.kind != NodeKind::Group {
            return Err(studio_err(format!(
                "studio group '{}' root node {} ('{}') must have kind Group, got {:?}",
                gp.as_str(),
                root_id.0,
                root_node.name,
                root_node.kind
            )));
        }
        if let Some(prev_gp) = seen_root_ids.insert(root_id, gp.clone()) {
            return Err(studio_err(format!(
                "node {} is registered as root_node_id for both '{}' and '{}'",
                root_id.0,
                prev_gp.as_str(),
                gp.as_str()
            )));
        }

        if gp.is_studio_main_group() {
            if root_node.parent.is_some() {
                return Err(studio_err(format!(
                    "Main Group '{}' root node {} ('{}') must sit at root (parent: None)",
                    gp.as_str(),
                    root_id.0,
                    root_node.name
                )));
            }
            for &mid in &entry.member_node_ids {
                if mid != root_id {
                    let detail = scene
                        .nodes
                        .get(&mid)
                        .map(|n| format!("'{}' ({:?})", n.name, n.kind))
                        .unwrap_or_else(|| "missing node".to_string());
                    return Err(studio_err(format!(
                        "Main Group '{}' directly contains node {} ({detail}); objects must reside inside a Child Group ('group-scenes/<main>/<child>')",
                        gp.as_str(),
                        mid.0
                    )));
                }
            }
            main_roots.insert(gp.clone(), root_id);
        } else {
            let main_gp = gp.parent().ok_or_else(|| {
                studio_err(format!(
                    "Child Group '{}' has no parent Main Group path",
                    gp.as_str()
                ))
            })?;
            child_roots.insert(gp.clone(), (root_id, main_gp, entry.type_file));
        }
    }

    // Pass 2: Validate every ChildGroup's parent MainGroup link and member_node_ids ownership.
    for (child_gp, (child_root_id, main_gp, type_file)) in &child_roots {
        let Some(&main_root_id) = main_roots.get(main_gp) else {
            return Err(studio_err(format!(
                "Child Group '{}' references missing parent Main Group '{}'",
                child_gp.as_str(),
                main_gp.as_str()
            )));
        };
        let child_node = &scene.nodes[child_root_id];
        if child_node.parent != Some(main_root_id) {
            return Err(studio_err(format!(
                "Child Group '{}' root node {} ('{}') must be parented directly under Main Group '{}' root node {}",
                child_gp.as_str(),
                child_root_id.0,
                child_node.name,
                main_gp.as_str(),
                main_root_id.0
            )));
        }
        let entry = &scene.render_refs[child_gp];
        for &mid in &entry.member_node_ids {
            let member = scene.nodes.get(&mid).ok_or_else(|| {
                studio_err(format!(
                    "Child Group '{}' member_node_ids references missing node {}",
                    child_gp.as_str(),
                    mid.0
                ))
            })?;
            if !type_file.allows_node_kind(member.kind) {
                return Err(CoreError::GroupTypeMismatch {
                    group_path: child_gp.to_string(),
                    expected: type_file.to_string(),
                    kind: member.kind,
                });
            }
            if !is_ancestor_or_self(scene, *child_root_id, mid) {
                return Err(studio_err(format!(
                    "node {} ('{}') is listed in Child Group '{}' but is not parented under its root node {}",
                    mid.0,
                    member.name,
                    child_gp.as_str(),
                    child_root_id.0
                )));
            }
            if let Some(prev_gp) = seen_member_owners.insert(mid, child_gp.clone()) {
                return Err(studio_err(format!(
                    "node {} is listed in multiple groups ('{}' and '{}')",
                    mid.0,
                    prev_gp.as_str(),
                    child_gp.as_str()
                )));
            }
        }
    }

    // Record MainGroup self-membership uniqueness as well.
    for (main_gp, &main_root_id) in &main_roots {
        if let Some(prev_gp) = seen_member_owners.insert(main_root_id, main_gp.clone()) {
            return Err(studio_err(format!(
                "Main Group root node {} is also listed as a member of '{}'",
                main_root_id.0,
                prev_gp.as_str()
            )));
        }
    }

    let main_root_set: BTreeSet<NodeId> = main_roots.values().copied().collect();
    let child_root_to_gp: BTreeMap<NodeId, GroupPath> = child_roots
        .iter()
        .map(|(gp, (rid, _, _))| (*rid, gp.clone()))
        .collect();

    // Pass 3: Every node in `scene.nodes` must be a MainGroup root, ChildGroup root,
    // or a descendant of exactly one registered ChildGroup with compatible `type_file`.
    for (&nid, node) in &scene.nodes {
        if main_root_set.contains(&nid) || child_root_to_gp.contains_key(&nid) {
            continue;
        }
        if node.parent.is_none() {
            return Err(studio_err(format!(
                "node {} ('{}', {:?}) sits at scene root; TesselStudio requires MainGroup -> ChildGroup -> Object",
                nid.0, node.name, node.kind
            )));
        }
        let mut curr = node.parent;
        let mut hops = 0usize;
        let mut owning_child_gp: Option<&GroupPath> = None;
        while let Some(pid) = curr {
            if hops >= MAX_NODE_HIERARCHY_DEPTH {
                return Err(studio_err(format!(
                    "node {} ('{}') exceeds maximum hierarchy depth or has a parent cycle",
                    nid.0, node.name
                )));
            }
            if let Some(cgp) = child_root_to_gp.get(&pid) {
                owning_child_gp = Some(cgp);
                break;
            }
            if main_root_set.contains(&pid) {
                return Err(studio_err(format!(
                    "node {} ('{}', {:?}) is placed directly under Main Group node {} without a Child Group",
                    nid.0, node.name, node.kind, pid.0
                )));
            }
            let Some(pnode) = scene.nodes.get(&pid) else {
                return Err(studio_err(format!(
                    "node {} ('{}') references missing parent {}",
                    nid.0, node.name, pid.0
                )));
            };
            curr = pnode.parent;
            hops += 1;
        }

        let Some(child_gp) = owning_child_gp else {
            return Err(studio_err(format!(
                "node {} ('{}', {:?}) is not inside any registered Child Group ('group-scenes/<main>/<child>')",
                nid.0, node.name, node.kind
            )));
        };
        let entry = &scene.render_refs[child_gp];
        if !entry.type_file.allows_node_kind(node.kind) {
            return Err(CoreError::GroupTypeMismatch {
                group_path: child_gp.to_string(),
                expected: entry.type_file.to_string(),
                kind: node.kind,
            });
        }
    }

    Ok(())
}

/// Validates reparenting `node_id` to `new_parent` inside a `.tesselstudio` workspace.
///
/// Returns `Ok(Some((old_child_group, target_child_group)))` for valid moves of objects or
/// internal sub-groups inside/across Child Groups, or `Ok(None)` when `node_id` keeps its exact
/// Main/Child Group anchor parent. Rejects any move that would violate `MainGroup -> ChildGroup -> Object`
/// or `type_file`.
pub fn validate_studio_reparent(
    scene: &SceneState,
    node_id: NodeId,
    new_parent: Option<NodeId>,
) -> Result<Option<(Option<GroupPath>, GroupPath)>, CoreError> {
    let node = scene
        .nodes
        .get(&node_id)
        .ok_or(CoreError::NodeNotFound(node_id))?;

    if let Some(main_gp) = is_node_studio_main_group_root(scene, node_id) {
        if new_parent.is_some() {
            return Err(studio_err(format!(
                "Main Group '{}' must remain a top-level root group (parent: None)",
                main_gp.as_str()
            )));
        }
        return Ok(None);
    }

    if let Some(child_gp) = is_node_studio_child_group_root(scene, node_id) {
        let expected_main_root = child_gp
            .parent()
            .and_then(|mgp| scene.render_refs.get(&mgp))
            .and_then(|e| e.root_node_id);
        if new_parent != expected_main_root {
            return Err(studio_err(format!(
                "Child Group '{}' must remain parented under its Main Group; reparenting a Child Group via SetNodeParent is forbidden",
                child_gp.as_str()
            )));
        }
        return Ok(None);
    }

    let Some(pid) = new_parent else {
        return Err(studio_err(format!(
            "cannot move '{}' ({:?}) to scene root in TesselStudio; objects must stay inside a Child Group",
            node.name, node.kind
        )));
    };
    if let Some(main_gp) = is_node_studio_main_group_root(scene, pid) {
        return Err(studio_err(format!(
            "cannot parent '{}' directly under Main Group '{}'; place objects inside a Child Group",
            node.name,
            main_gp.as_str()
        )));
    }
    let Some(target_child_gp) = resolve_studio_child_group_for_node(scene, pid) else {
        return Err(studio_err(format!(
            "parent node {} is not inside a registered TesselStudio Child Group",
            pid.0
        )));
    };
    let target_entry = scene
        .render_refs
        .get(&target_child_gp)
        .ok_or_else(|| CoreError::RenderRefNotFound(target_child_gp.to_string()))?;

    // Check every node in the moved subtree against `target_entry.type_file`.
    let subtree = collect_node_subtree_ids(scene, node_id);
    for sid in subtree {
        if let Some(snode) = scene.nodes.get(&sid) {
            if !target_entry.type_file.allows_node_kind(snode.kind) {
                return Err(CoreError::GroupTypeMismatch {
                    group_path: target_child_gp.to_string(),
                    expected: target_entry.type_file.to_string(),
                    kind: snode.kind,
                });
            }
        }
    }

    let old_child_gp = resolve_studio_child_group_for_node(scene, node_id);
    Ok(Some((old_child_gp, target_child_gp)))
}

/// Returns all legal parent candidates for `node_id` inside a `.tesselstudio` workspace
/// (used by UI Parent selectors so illegal moves are never offered).
pub fn valid_studio_parent_candidates(
    scene: &SceneState,
    node_id: NodeId,
) -> Vec<(NodeId, String)> {
    if is_node_studio_main_group_root(scene, node_id).is_some()
        || is_node_studio_child_group_root(scene, node_id).is_some()
    {
        return Vec::new();
    }
    scene
        .nodes
        .iter()
        .filter(|(&cand_id, _)| {
            cand_id != node_id
                && !is_ancestor_or_self(scene, node_id, cand_id)
                && validate_studio_reparent(scene, node_id, Some(cand_id)).is_ok()
        })
        .map(|(&cand_id, node)| (cand_id, node.name.clone()))
        .collect()
}

/// Collects `root_id` and all of its descendants in deterministic pre-order.
pub fn collect_node_subtree_ids(scene: &SceneState, root_id: NodeId) -> Vec<NodeId> {
    let mut children_by_parent: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for (&nid, node) in &scene.nodes {
        if let Some(pid) = node.parent {
            if pid != nid && scene.nodes.contains_key(&pid) {
                children_by_parent.entry(pid).or_default().push(nid);
            }
        }
    }
    let mut out = Vec::new();
    let mut visited = BTreeSet::new();
    let mut stack = vec![(root_id, 0usize)];
    while let Some((nid, depth)) = stack.pop() {
        if !visited.insert(nid) || !scene.nodes.contains_key(&nid) {
            continue;
        }
        out.push(nid);
        if depth < MAX_NODE_HIERARCHY_DEPTH {
            if let Some(kids) = children_by_parent.get(&nid) {
                for &cid in kids.iter().rev() {
                    if !visited.contains(&cid) {
                        stack.push((cid, depth + 1));
                    }
                }
            }
        }
    }
    out
}

/// Wraps a set of existing top-level nodes (`member_ids`) in `scene` into a strict
/// `MainGroup (group-scenes/<main_segment>) -> ChildGroup (group-scenes/<main_segment>/<child_segment>) -> [members]`
/// hierarchy with anchor `Group` nodes and synchronized `RenderRefEntry` records.
///
/// Any node in `member_ids` whose parent is `None` or outside `member_ids` is parented under
/// the fresh `ChildGroup` anchor; internal parent-child edges within `member_ids` are preserved.
pub fn wrap_nodes_into_studio_main_child(
    scene: &mut SceneState,
    main_segment: &str,
    main_label: &str,
    child_segment: &str,
    child_label: &str,
    type_file: GroupTypeFile,
    member_ids: &BTreeSet<NodeId>,
) -> Result<(GroupPath, GroupPath, NodeId, NodeId), CoreError> {
    let main_gp = next_unique_studio_group_path(scene, None, main_segment)?;
    let child_gp = next_unique_studio_group_path(scene, Some(&main_gp), child_segment)?;
    let valid_main_label = allocate_unique_sibling_name(scene, None, main_label, None)?;
    let valid_child_label = validate_node_name(child_label)?;

    for &mid in member_ids {
        let node = scene.nodes.get(&mid).ok_or(CoreError::NodeNotFound(mid))?;
        if !type_file.allows_node_kind(node.kind) {
            return Err(CoreError::GroupTypeMismatch {
                group_path: child_gp.to_string(),
                expected: type_file.to_string(),
                kind: node.kind,
            });
        }
    }

    let main_id = scene.allocate_node_id();
    scene.nodes.insert(
        main_id,
        SceneNode {
            id: main_id,
            name: valid_main_label,
            kind: NodeKind::Group,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );

    let child_id = scene.allocate_node_id();
    scene.nodes.insert(
        child_id,
        SceneNode {
            id: child_id,
            name: valid_child_label,
            kind: NodeKind::Group,
            visible: true,
            parent: Some(main_id),
            transform: Transform::default(),
        },
    );

    for &mid in member_ids {
        if let Some(node) = scene.nodes.get_mut(&mid) {
            let keep_internal_parent = node.parent.is_some_and(|pid| member_ids.contains(&pid));
            if !keep_internal_parent {
                node.parent = Some(child_id);
            }
        }
    }

    let mut main_ref = RenderRefEntry::new(main_gp.clone(), type_file);
    main_ref.root_node_id = Some(main_id);
    main_ref.member_node_ids.insert(main_id);
    main_ref.dirty = true;
    scene.render_refs.insert(main_gp.clone(), main_ref);

    let mut child_ref = RenderRefEntry::new(child_gp.clone(), type_file);
    child_ref.root_node_id = Some(child_id);
    child_ref.member_node_ids.insert(child_id);
    for &mid in member_ids {
        child_ref.member_node_ids.insert(mid);
    }
    child_ref.dirty = true;
    scene.render_refs.insert(child_gp.clone(), child_ref);

    scene.studio_workspace = true;
    scene.invalidate_world_matrix_cache();
    let _ = scene.recompute_render_ref_bounds(&child_gp);
    let _ = scene.recompute_render_ref_bounds(&main_gp);

    Ok((main_gp, child_gp, main_id, child_id))
}

/// Wraps every existing node in `scene` into a single strict `MainGroup -> ChildGroup -> Object`
/// studio hierarchy, replacing any standalone `group-scene` `RenderRefEntry`.
pub fn wrap_scene_into_studio_main_child(
    scene: &mut SceneState,
    main_segment: &str,
    child_segment: &str,
    type_file: GroupTypeFile,
) -> Result<(GroupPath, GroupPath, NodeId, NodeId), CoreError> {
    scene.render_refs.clear();
    let all_ids: BTreeSet<NodeId> = scene.nodes.keys().copied().collect();
    wrap_nodes_into_studio_main_child(
        scene,
        main_segment,
        main_segment,
        child_segment,
        child_segment,
        type_file,
        &all_ids,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::Command;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    #[test]
    fn studio_hierarchy_validator_accepts_empty_and_strict_3_level_tree() {
        let mut scene = SceneState::new();
        scene.studio_workspace = true;
        assert!(validate_studio_hierarchy(&scene).is_ok());

        let main_gp = GroupPath::studio_group("showroom").unwrap();
        let child_gp = main_gp.join("car").unwrap();

        Command::CreateStudioGroup {
            group_path: main_gp.clone(),
            name: "Showroom".into(),
            type_file: GroupTypeFile::LowPoly,
            transform: Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        let main_id = scene.selected_node.unwrap();

        Command::CreateStudioGroup {
            group_path: child_gp.clone(),
            name: "Car".into(),
            type_file: GroupTypeFile::LowPoly,
            transform: Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        let child_id = scene.selected_node.unwrap();

        Command::CreateInStudioChildGroup {
            child_group_path: child_gp.clone(),
            parent_node: None,
            command: Box::new(Command::CreatePrimitiveMesh {
                name: "Chassis".into(),
                kind: PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::DEFAULT_ACTIVE,
            }),
        }
        .apply(&mut scene)
        .unwrap();
        let mesh_id = scene.selected_node.unwrap();

        assert_eq!(scene.nodes[&main_id].parent, None);
        assert_eq!(scene.nodes[&child_id].parent, Some(main_id));
        assert_eq!(scene.nodes[&mesh_id].parent, Some(child_id));
        assert!(validate_studio_hierarchy(&scene).is_ok());
        assert_eq!(
            resolve_studio_child_group_for_node(&scene, mesh_id),
            Some(child_gp.clone())
        );
        assert_eq!(resolve_studio_child_group_for_node(&scene, main_id), None);
        assert_eq!(
            resolve_studio_main_group_for_node(&scene, mesh_id),
            Some(main_gp.clone())
        );

        // next_unique_studio_group_path normalizes a ChildGroup path back up to MainGroup (no depth 4!).
        let sibling = next_unique_studio_group_path(&scene, Some(&child_gp), "wheel").unwrap();
        assert_eq!(sibling.as_str(), "group-scenes/showroom/wheel");
        assert!(sibling.is_studio_direct_child_group());
    }

    #[test]
    fn studio_hierarchy_validator_rejects_flat_main_group_depth4_and_orphan_root_object() {
        let mut scene = SceneState::new();
        Command::CreatePrimitiveMesh {
            name: "LooseBox".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: PaletteIndex::DEFAULT_ACTIVE,
        }
        .apply(&mut scene)
        .unwrap();
        let box_id = scene.selected_node.unwrap();

        // 1. Loose object at root with no render_refs fails studio validation.
        assert!(matches!(
            validate_studio_hierarchy(&scene),
            Err(CoreError::StudioHierarchyViolation(_))
        ));

        // 2. Main Group directly owning an object fails studio validation.
        let main_gp = GroupPath::studio_group("flat").unwrap();
        let mut main_ref = RenderRefEntry::new(main_gp.clone(), GroupTypeFile::LowPoly);
        let grp_id = scene.allocate_node_id();
        scene.nodes.insert(
            grp_id,
            SceneNode {
                id: grp_id,
                name: "FlatMain".into(),
                kind: NodeKind::Group,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        scene.nodes.get_mut(&box_id).unwrap().parent = Some(grp_id);
        main_ref.root_node_id = Some(grp_id);
        main_ref.member_node_ids.insert(grp_id);
        main_ref.member_node_ids.insert(box_id);
        scene.render_refs.insert(main_gp.clone(), main_ref);
        assert!(matches!(
            validate_studio_hierarchy(&scene),
            Err(CoreError::StudioHierarchyViolation(_))
        ));

        // 3. Depth-4 path fails studio validation.
        let depth4 = GroupPath::new("group-scenes/flat/child/grandchild").unwrap();
        scene.render_refs.insert(
            depth4.clone(),
            RenderRefEntry::new(depth4, GroupTypeFile::LowPoly),
        );
        assert!(matches!(
            validate_studio_hierarchy(&scene),
            Err(CoreError::StudioHierarchyViolation(_))
        ));
    }

    #[test]
    fn wrap_scene_into_studio_main_child_produces_valid_3_level_hierarchy() {
        let mut scene = SceneState::new();
        Command::CreatePrimitiveMesh {
            name: "Crate".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: PaletteIndex::DEFAULT_ACTIVE,
        }
        .apply(&mut scene)
        .unwrap();
        let crate_id = scene.selected_node.unwrap();

        let (main_gp, child_gp, main_id, child_id) =
            wrap_scene_into_studio_main_child(&mut scene, "main", "items", GroupTypeFile::LowPoly)
                .unwrap();
        assert_eq!(main_gp.as_str(), "group-scenes/main");
        assert_eq!(child_gp.as_str(), "group-scenes/main/items");
        assert_eq!(scene.nodes[&main_id].parent, None);
        assert_eq!(scene.nodes[&child_id].parent, Some(main_id));
        assert_eq!(scene.nodes[&crate_id].parent, Some(child_id));
        assert!(scene.is_studio_workspace());
        assert!(validate_studio_hierarchy(&scene).is_ok());
    }
    #[test]
    fn studio_command_bus_guards_block_illegal_create_reparent_duplicate_delete_and_support_undo() {
        use crate::command::HistoryStack;

        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetStudioWorkspace(true))
            .unwrap();

        // 1. Creating objects/lights/groups at root is blocked in Studio workspace.
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "LooseCube".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::DEFAULT_ACTIVE,
                },
            ),
            Err(CoreError::StudioHierarchyViolation(_))
        ));
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "LooseGroup".into(),
                    transform: Transform::default(),
                    parent: None,
                },
            ),
            Err(CoreError::StudioHierarchyViolation(_))
        ));
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::AddLightNode {
                    name: "LooseLight".into(),
                    light: crate::scene::SceneLight::default(),
                    transform: Transform::default(),
                    parent: None,
                },
            ),
            Err(CoreError::StudioHierarchyViolation(_))
        ));

        // 2. Atomic CreateStudioGroup creates MainGroup and ChildGroups cleanly (rejects depth 4).
        let main_gp = GroupPath::studio_group("zone_a").unwrap();
        let child_a_gp = main_gp.join("props_a").unwrap();
        let child_b_gp = main_gp.join("props_b").unwrap();
        let depth4_gp = child_a_gp.join("illegal_nested").unwrap();

        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: main_gp.clone(),
                    name: "Zone A".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        let main_id = scene.selected_node.unwrap();

        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: child_a_gp.clone(),
                    name: "Props A".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        let child_a_id = scene.selected_node.unwrap();

        assert!(matches!(
            history.execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: depth4_gp,
                    name: "Illegal".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            ),
            Err(CoreError::StudioHierarchyViolation(_))
        ));

        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: child_b_gp.clone(),
                    name: "Props B".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        let child_b_id = scene.selected_node.unwrap();

        // 3. Creating inside ChildGroup via CreateInStudioChildGroup succeeds; directly under MainGroup fails.
        history
            .execute(
                &mut scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: child_a_gp.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "Crate".into(),
                        kind: PrimitiveKind::Cube,
                        size: 1.0,
                        material: PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            )
            .unwrap();
        let crate_id = scene.selected_node.unwrap();
        assert!(validate_studio_hierarchy(&scene).is_ok());

        // 4. SetNodeParent to root or directly to MainGroup is rejected.
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: crate_id,
                    parent: None,
                },
            ),
            Err(CoreError::StudioHierarchyViolation(_))
        ));
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: crate_id,
                    parent: Some(main_id),
                },
            ),
            Err(CoreError::StudioHierarchyViolation(_))
        ));

        // Moving object from ChildGroup A -> ChildGroup B updates member_node_ids and Undo restores it.
        history
            .execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: crate_id,
                    parent: Some(child_b_id),
                },
            )
            .unwrap();
        assert!(!scene.render_refs[&child_a_gp]
            .member_node_ids
            .contains(&crate_id));
        assert!(scene.render_refs[&child_b_gp]
            .member_node_ids
            .contains(&crate_id));
        assert!(validate_studio_hierarchy(&scene).is_ok());

        history.undo(&mut scene).unwrap();
        assert!(scene.render_refs[&child_a_gp]
            .member_node_ids
            .contains(&crate_id));
        assert!(!scene.render_refs[&child_b_gp]
            .member_node_ids
            .contains(&crate_id));
        assert_eq!(scene.nodes[&crate_id].parent, Some(child_a_id));
        assert!(validate_studio_hierarchy(&scene).is_ok());

        // 5. DuplicateNode blocks duplicating MainGroup/ChildGroup anchors, allows duplicating object in ChildGroup.
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::DuplicateNode {
                    node_id: main_id,
                    name: None,
                },
            ),
            Err(CoreError::StudioHierarchyViolation(_))
        ));
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::DuplicateNode {
                    node_id: child_a_id,
                    name: None,
                },
            ),
            Err(CoreError::StudioHierarchyViolation(_))
        ));
        history
            .execute(
                &mut scene,
                Command::DuplicateNode {
                    node_id: crate_id,
                    name: Some("CrateCopy".into()),
                },
            )
            .unwrap();
        let copy_id = scene.selected_node.unwrap();
        assert_eq!(scene.nodes[&copy_id].parent, Some(child_a_id));
        assert!(scene.render_refs[&child_a_gp]
            .member_node_ids
            .contains(&copy_id));
        assert!(validate_studio_hierarchy(&scene).is_ok());

        // 6. Deleting non-empty MainGroup or ChildGroup is blocked; deleting children first then group works + Undo restores.
        assert!(matches!(
            history.execute(&mut scene, Command::DeleteNode(child_a_id)),
            Err(CoreError::StudioHierarchyViolation(_))
        ));
        assert!(matches!(
            history.execute(&mut scene, Command::DeleteNode(main_id)),
            Err(CoreError::StudioHierarchyViolation(_))
        ));

        history
            .execute(&mut scene, Command::DeleteNode(child_b_id))
            .unwrap();
        assert!(!scene.render_refs.contains_key(&child_b_gp));
        assert!(validate_studio_hierarchy(&scene).is_ok());

        history.undo(&mut scene).unwrap();
        assert!(scene.render_refs.contains_key(&child_b_gp));
        assert!(scene.nodes.contains_key(&child_b_id));
        assert!(validate_studio_hierarchy(&scene).is_ok());
    }
}
