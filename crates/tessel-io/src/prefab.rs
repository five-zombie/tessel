use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tessel_core::{NodeId, PaletteEntry, PaletteIndex, PrefabSubtreeNode, SceneState};

use crate::error::IoError;

/// Current `.tesselprefab.json` schema version (`D3a`).
pub const PREFAB_SCHEMA_VERSION: u32 = 1;
/// Hard file size ceiling for local prefab files (32 MiB) to prevent memory exhaustion.
const MAX_PREFAB_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// File extension suffix used by local Tessel prefab library files.
pub const PREFAB_FILE_SUFFIX: &str = ".tesselprefab.json";

/// Reusable local prefab file storing a self-contained node subtree and its referenced palette entries (`D3a`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrefabFile {
    pub schema_version: u32,
    pub name: String,
    pub palette_entries: BTreeMap<PaletteIndex, PaletteEntry>,
    pub nodes: Vec<PrefabSubtreeNode>,
}

/// Extracts `root_node_id` and all of its descendant nodes from `scene` into a self-contained [`PrefabFile`].
pub fn extract_prefab_from_scene(
    scene: &SceneState,
    root_node_id: NodeId,
    prefab_name: &str,
) -> Result<PrefabFile, IoError> {
    let trimmed = prefab_name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > tessel_core::MAX_NODE_NAME_LEN {
        return Err(IoError::InvalidFormat(
            "prefab name must be 1..=128 non-empty characters".into(),
        ));
    }
    if !scene.nodes.contains_key(&root_node_id) {
        return Err(IoError::InvalidFormat(format!(
            "root node {} not found in scene",
            root_node_id.0
        )));
    }

    // Collect root + all descendants in deterministic BFS order so parents always precede children.
    let mut subtree_ids = Vec::new();
    let mut visited = BTreeSet::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(root_node_id);
    visited.insert(root_node_id);
    while let Some(curr) = queue.pop_front() {
        subtree_ids.push(curr);
        for (&child_id, child_node) in &scene.nodes {
            if child_node.parent == Some(curr) && visited.insert(child_id) {
                queue.push_back(child_id);
            }
        }
    }

    let mut used_palette = BTreeSet::new();
    let mut nodes = Vec::with_capacity(subtree_ids.len());
    for nid in &subtree_ids {
        let Some(node) = scene.nodes.get(nid) else {
            continue;
        };
        let parent_local_id = if *nid == root_node_id {
            None
        } else {
            node.parent.map(|p| p.0)
        };
        scene.collect_node_palette_indices(*nid, &mut used_palette);
        let lowpoly_mesh = scene.lowpoly_meshes.get(nid).map(|m| (**m).clone());
        let voxel_volume = scene.voxel_volumes.get(nid).cloned();
        let pixel_canvas = scene.pixel_canvases.get(nid).cloned();
        nodes.push(PrefabSubtreeNode {
            local_id: nid.0,
            name: node.name.clone(),
            kind: node.kind,
            visible: node.visible,
            parent_local_id,
            transform: node.transform,
            lowpoly_mesh,
            voxel_volume,
            pixel_canvas,
            material_override: scene.node_material_overrides.get(nid).copied(),
            extras: scene.node_extras.get(nid).cloned(),
            collision_hull: scene.collision_hulls.get(nid).cloned(),
            mesh_instances: scene.mesh_instances.get(nid).cloned(),
            scene_light: scene.scene_lights.get(nid).copied(),
            decal: scene.decals.get(nid).cloned(),
        });
    }

    let mut palette_entries = BTreeMap::new();
    for idx in used_palette {
        if let Some(entry) = scene.palette.get(idx) {
            palette_entries.insert(idx, entry.clone());
        }
    }

    Ok(PrefabFile {
        schema_version: PREFAB_SCHEMA_VERSION,
        name: trimmed.to_string(),
        palette_entries,
        nodes,
    })
}

/// Serializes a [`PrefabFile`] to deterministic pretty JSON bytes.
pub fn encode_prefab_json(prefab: &PrefabFile) -> Result<Vec<u8>, IoError> {
    Ok(serde_json::to_vec_pretty(prefab)?)
}

/// Decodes and validates a [`PrefabFile`] from JSON bytes.
pub fn decode_prefab_json(bytes: &[u8]) -> Result<PrefabFile, IoError> {
    if bytes.len() as u64 > MAX_PREFAB_FILE_BYTES {
        return Err(IoError::PayloadTooLarge(format!(
            "prefab file exceeds {} byte limit",
            MAX_PREFAB_FILE_BYTES
        )));
    }
    let mut prefab: PrefabFile = serde_json::from_slice(bytes)?;
    if prefab.schema_version != PREFAB_SCHEMA_VERSION {
        return Err(IoError::UnsupportedSchemaVersion(prefab.schema_version));
    }
    if prefab.nodes.is_empty() || prefab.nodes.len() > 2048 {
        return Err(IoError::InvalidFormat(
            "prefab node count must be in 1..=2048".into(),
        ));
    }
    let mut ids = BTreeSet::new();
    let mut parents = BTreeMap::new();
    let mut light_count = 0usize;
    let mut decal_count = 0usize;
    for node in &mut prefab.nodes {
        if !ids.insert(node.local_id) {
            return Err(IoError::InvalidFormat(format!(
                "duplicate local_id {} in prefab",
                node.local_id
            )));
        }
        if let Some(light) = node.scene_light.as_mut() {
            if node.kind != tessel_core::NodeKind::Light {
                return Err(IoError::InvalidFormat(format!(
                    "prefab node {} carries scene_light payload on non-light kind {:?}",
                    node.local_id, node.kind
                )));
            }
            *light = light.validated().map_err(|e| {
                IoError::InvalidFormat(format!("invalid prefab scene_light {}: {e}", node.local_id))
            })?;
        }
        if let Some(decal) = node.decal.as_mut() {
            if node.kind != tessel_core::NodeKind::Decal {
                return Err(IoError::InvalidFormat(format!(
                    "prefab node {} carries decal payload on non-decal kind {:?}",
                    node.local_id, node.kind
                )));
            }
            *decal = decal.clone().validated().map_err(|e| {
                IoError::InvalidFormat(format!("invalid prefab decal {}: {e}", node.local_id))
            })?;
        }
        if node.kind == tessel_core::NodeKind::Light {
            light_count = light_count.saturating_add(1);
        }
        if node.kind == tessel_core::NodeKind::Decal {
            decal_count = decal_count.saturating_add(1);
        }
        parents.insert(node.local_id, node.parent_local_id);
    }
    if light_count > tessel_core::MAX_SCENE_LIGHT_NODES {
        return Err(IoError::PayloadTooLarge(format!(
            "prefab light node count {light_count} exceeds limit {}",
            tessel_core::MAX_SCENE_LIGHT_NODES
        )));
    }
    if decal_count > tessel_core::MAX_SCENE_DECAL_NODES {
        return Err(IoError::PayloadTooLarge(format!(
            "prefab decal node count {decal_count} exceeds limit {}",
            tessel_core::MAX_SCENE_DECAL_NODES
        )));
    }
    for &lid in &ids {
        let mut curr = parents.get(&lid).copied().flatten();
        let mut hops = 0usize;
        while let Some(pid) = curr {
            if !ids.contains(&pid)
                || pid == lid
                || hops + 1 >= tessel_core::MAX_NODE_HIERARCHY_DEPTH
            {
                return Err(IoError::InvalidFormat(
                    "prefab contains invalid or cyclic parent reference".into(),
                ));
            }
            curr = parents.get(&pid).copied().flatten();
            hops += 1;
        }
    }
    Ok(prefab)
}

/// Atomically writes a [`PrefabFile`] to `path` using a unique sibling temp file (`create_new`) + rename.
pub fn save_prefab_atomic(path: &Path, prefab: &PrefabFile) -> Result<(), IoError> {
    let bytes = encode_prefab_json(prefab)?;
    crate::write_file_bytes_atomic(path, &bytes)
}

/// Loads and validates a [`PrefabFile`] from `path` with bounded read size.
pub fn load_prefab(path: &Path) -> Result<PrefabFile, IoError> {
    let file = fs::File::open(path)?;
    let mut buf = Vec::new();
    file.take(MAX_PREFAB_FILE_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_PREFAB_FILE_BYTES {
        return Err(IoError::PayloadTooLarge(format!(
            "prefab file exceeds {} byte limit",
            MAX_PREFAB_FILE_BYTES
        )));
    }
    decode_prefab_json(&buf)
}

/// Lists all non-symlink `*.tesselprefab.json` files inside `dir`, sorted deterministically by filename.
pub fn list_prefabs_in_dir(dir: &Path) -> Result<Vec<String>, IoError> {
    let Ok(dir_meta) = fs::symlink_metadata(dir) else {
        return Ok(Vec::new());
    };
    if dir_meta.file_type().is_symlink() {
        return Err(IoError::ExportPathDenied(
            "prefabs directory cannot be a symlink".into(),
        ));
    }
    if !dir_meta.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let fname = entry.file_name();
        let Some(name_str) = fname.to_str() else {
            continue;
        };
        if name_str.ends_with(PREFAB_FILE_SUFFIX) {
            out.push(name_str.to_string());
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_core::{Command, HistoryStack, NodeKind, SceneLight, SceneLightKind, Transform};

    #[test]
    fn c1b_prefab_light_roundtrip_and_mismatched_light_rejection() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "LampPost".into(),
                    transform: Transform::default(),
                    parent: None,
                },
            )
            .unwrap();
        let group_id = scene.selected_node.unwrap();
        let spot = SceneLight {
            kind: SceneLightKind::Spot,
            color: [1.0, 0.8, 0.45],
            intensity: 9.0,
            range: 18.0,
            inner_cone_deg: 16.0,
            outer_cone_deg: 30.0,
            enabled: true,
        };
        history
            .execute(
                &mut scene,
                Command::AddLightNode {
                    name: "Bulb".into(),
                    light: spot,
                    transform: Transform {
                        translation: glam::Vec3::new(0.0, 3.0, 0.0),
                        ..Transform::default()
                    },
                    parent: Some(group_id),
                },
            )
            .unwrap();

        let prefab = extract_prefab_from_scene(&scene, group_id, "LampPost").unwrap();
        let bytes = encode_prefab_json(&prefab).unwrap();
        let decoded = decode_prefab_json(&bytes).unwrap();
        let light_entry = decoded
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Light)
            .expect("prefab must contain light child");
        assert_eq!(light_entry.scene_light, Some(spot));

        // Instantiating prefab into a fresh scene restores the light node and payload.
        let mut fresh = SceneState::new();
        let mut fresh_hist = HistoryStack::new();
        fresh_hist
            .execute(
                &mut fresh,
                Command::InsertPrefabSubtree {
                    nodes: decoded.nodes.clone(),
                    palette_entries: decoded.palette_entries.into_iter().collect(),
                    root_transform: None,
                    overwrite_palette: false,
                },
            )
            .unwrap();
        assert_eq!(fresh.scene_lights.len(), 1);
        assert_eq!(fresh.scene_lights.values().next(), Some(&spot));

        // F-01: tampered prefab attaching `scene_light` to a non-Light node must fail closed
        // in both `decode_prefab_json` and `Command::InsertPrefabSubtree`.
        let mut tampered = prefab.clone();
        tampered.nodes[0].scene_light = Some(spot);
        let tampered_bytes = encode_prefab_json(&tampered).unwrap();
        assert!(decode_prefab_json(&tampered_bytes).is_err());
        assert!(fresh_hist
            .execute(
                &mut fresh,
                Command::InsertPrefabSubtree {
                    nodes: tampered.nodes,
                    palette_entries: Vec::new(),
                    root_transform: None,
                    overwrite_palette: false,
                },
            )
            .is_err());
    }
}
