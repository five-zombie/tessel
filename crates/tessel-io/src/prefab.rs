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
        let lowpoly_mesh = scene.lowpoly_meshes.get(nid).cloned();
        if let Some(ref mesh) = lowpoly_mesh {
            for face in &mesh.faces {
                used_palette.insert(face.material);
            }
        }
        let voxel_volume = scene.voxel_volumes.get(nid).cloned();
        if let Some(ref vol) = voxel_volume {
            for (_, idx) in vol.iter_voxels() {
                used_palette.insert(idx);
            }
        }
        let pixel_canvas = scene.pixel_canvases.get(nid).cloned();
        if let Some(ref canvas) = pixel_canvas {
            for frame in &canvas.frames {
                for layer in &frame.layers {
                    for idx in layer.pixels().iter().flatten() {
                        used_palette.insert(*idx);
                    }
                }
            }
        }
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
    let prefab: PrefabFile = serde_json::from_slice(bytes)?;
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
    for node in &prefab.nodes {
        if !ids.insert(node.local_id) {
            return Err(IoError::InvalidFormat(format!(
                "duplicate local_id {} in prefab",
                node.local_id
            )));
        }
        parents.insert(node.local_id, node.parent_local_id);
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
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let parent_dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => fs::canonicalize(p)?,
        _ => fs::canonicalize(".")?,
    };
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("prefab");
    let final_target = parent_dir.join(file_name);
    if let Ok(meta) = fs::symlink_metadata(&final_target) {
        if meta.file_type().is_symlink() {
            return Err(IoError::ExportPathDenied(
                "cannot overwrite symlink destination".into(),
            ));
        }
    }
    let bytes = encode_prefab_json(prefab)?;
    let tmp_path = parent_dir.join(format!(".{file_name}.tmp.{}", crate::unique_temp_suffix()));
    let write_res: Result<(), IoError> = (|| {
        use std::io::Write as _;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, &final_target)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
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
