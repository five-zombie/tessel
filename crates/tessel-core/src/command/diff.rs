use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::scene::{AppMode, NodeId, NodeKind, SceneState};

/// Maximum number of named checkpoints retained in memory per `HistoryStack`.
pub const MAX_CHECKPOINTS: usize = 32;
/// Maximum number of lightweight revision snapshots retained for `scene_diff`.
pub const MAX_DIFF_SNAPSHOTS: usize = 64;
/// Maximum character length of a checkpoint name.
pub const MAX_CHECKPOINT_NAME_LEN: usize = 64;

/// Named snapshot entry stored inside `HistoryStack`.
#[derive(Debug, Clone)]
pub struct SceneCheckpoint {
    pub name: String,
    pub revision: u64,
    pub order: u64,
    pub node_count: usize,
    pub triangle_count: usize,
    pub snapshot: Arc<SceneState>,
}

/// Public summary metadata for a named checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointMeta {
    pub name: String,
    pub revision: u64,
    pub node_count: usize,
    pub triangle_count: usize,
}

impl SceneCheckpoint {
    pub fn meta(&self) -> CheckpointMeta {
        CheckpointMeta {
            name: self.name.clone(),
            revision: self.revision,
            node_count: self.node_count,
            triangle_count: self.triangle_count,
        }
    }
}

/// Strictly `O(1)` per-node metadata captured for `scene_diff` (zero vertex/voxel/texture loops).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeDiffMeta {
    pub id: NodeId,
    pub name: String,
    pub kind: NodeKind,
    pub visible: bool,
    pub parent: Option<NodeId>,
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub vertices: usize,
    pub faces: usize,
    pub voxels: usize,
    pub frames: usize,
    /// Compact material/texture signature so in-place material/texture edits show up in diffs.
    pub material_sig: u64,
}

/// Lightweight scene snapshot captured per revision for `scene_diff`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneDiffSnapshot {
    pub revision: u64,
    pub active_mode: AppMode,
    pub selected_node: Option<NodeId>,
    pub has_character_rig: bool,
    pub nodes: BTreeMap<NodeId, NodeDiffMeta>,
}

impl SceneDiffSnapshot {
    /// Captures an `O(N)` snapshot of scene structure and transforms without scanning vertices or voxels.
    pub fn capture(scene: &SceneState) -> Self {
        let mut nodes = BTreeMap::new();
        for (&id, node) in &scene.nodes {
            let (vertices, faces, mut material_sig) =
                scene.lowpoly_meshes.get(&id).map_or((0, 0, 0), |m| {
                    let sig = compute_mesh_material_sig(m);
                    (m.vertices.len(), m.faces.len(), sig)
                });
            if let Some(light) = scene.scene_lights.get(&id) {
                material_sig = compute_scene_light_sig(light);
            }
            if let Some(decal) = scene.decals.get(&id) {
                material_sig = compute_decal_sig(decal);
            }
            let voxels = scene.voxel_volumes.get(&id).map_or(0, |v| v.voxel_count());
            let frames = scene.pixel_canvases.get(&id).map_or(0, |c| c.frames.len());
            nodes.insert(
                id,
                NodeDiffMeta {
                    id,
                    name: node.name.clone(),
                    kind: node.kind,
                    visible: node.visible,
                    parent: node.parent,
                    translation: node.transform.translation,
                    rotation: node.transform.rotation,
                    scale: node.transform.scale,
                    vertices,
                    faces,
                    voxels,
                    frames,
                    material_sig,
                },
            );
        }
        Self {
            revision: scene.revision,
            active_mode: scene.active_mode,
            selected_node: scene.selected_node,
            has_character_rig: scene.character_rig.is_some(),
            nodes,
        }
    }
}

fn compute_decal_sig(decal: &crate::scene::DecalNode) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mix = |acc: &mut u64, v: u64| {
        *acc ^= v;
        *acc = acc.wrapping_mul(0x100000001b3);
    };
    mix(&mut h, decal.preset as u64);
    mix(&mut h, decal.blend_mode as u64);
    mix(&mut h, u64::from(decal.enabled));
    mix(&mut h, u64::from(decal.seed));
    for v in decal.box_extents {
        mix(&mut h, u64::from(v.to_bits()));
    }
    for c in decal.color {
        mix(&mut h, u64::from(c.to_bits()));
    }
    mix(&mut h, u64::from(decal.opacity.to_bits()));
    mix(&mut h, u64::from(decal.normal_fade.to_bits()));
    if let Some(tid) = &decal.texture_id {
        for &b in tid.as_bytes() {
            mix(&mut h, u64::from(b));
        }
    }
    h
}

fn compute_scene_light_sig(light: &crate::scene::SceneLight) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mix = |acc: &mut u64, v: u64| {
        *acc ^= v;
        *acc = acc.wrapping_mul(0x100000001b3);
    };
    mix(&mut h, light.kind as u64);
    mix(&mut h, u64::from(light.enabled));
    for c in light.color {
        mix(&mut h, u64::from(c.to_bits()));
    }
    mix(&mut h, u64::from(light.intensity.to_bits()));
    mix(&mut h, u64::from(light.range.to_bits()));
    mix(&mut h, u64::from(light.inner_cone_deg.to_bits()));
    mix(&mut h, u64::from(light.outer_cone_deg.to_bits()));
    h
}

fn compute_mesh_material_sig(mesh: &crate::mesh::LowPolyMesh) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mix = |acc: &mut u64, v: u64| {
        *acc ^= v;
        *acc = acc.wrapping_mul(0x100000001b3);
    };
    mix(&mut h, u64::from(mesh.smooth_shading));
    if let Some(deg) = mesh.auto_smooth_angle_deg {
        mix(&mut h, 1);
        mix(&mut h, u64::from(deg.to_bits()));
    } else {
        mix(&mut h, 0);
    }
    mix(&mut h, u64::from(mesh.material.roughness.to_bits()));
    mix(&mut h, u64::from(mesh.material.metallic.to_bits()));
    for c in mesh.material.emissive {
        mix(&mut h, u64::from(c.to_bits()));
    }
    mix(
        &mut h,
        u64::from(mesh.material.emissive_intensity.to_bits()),
    );
    mix(&mut h, u64::from(mesh.material.cast_shadow));
    mix(&mut h, u64::from(mesh.material.receive_shadow));
    mix(&mut h, u64::from(mesh.material.unlit));
    mix(&mut h, u64::from(mesh.texture.is_some()));
    mix(&mut h, u64::from(mesh.normal_map.is_some()));
    mix(&mut h, u64::from(mesh.ao_map.is_some()));
    mix(&mut h, u64::from(mesh.roughness_map.is_some()));
    mix(&mut h, u64::from(mesh.lightmap.is_some()));
    mix(
        &mut h,
        u64::from(mesh.material.lightmap_intensity.to_bits()),
    );
    mix(
        &mut h,
        u64::from(mesh.material.lightmap_hdr_range.to_bits()),
    );
    mix(&mut h, u64::from(mesh.material.triplanar_local_space));
    mix(&mut h, mesh.paint_layers.len() as u64);
    mix(&mut h, mesh.morphs.len() as u64);
    mix(&mut h, mesh.modifiers.len() as u64);
    for m in &mesh.modifiers {
        match *m {
            crate::mesh::MeshModifier::Mirror { axis, enabled } => {
                mix(&mut h, 1);
                mix(&mut h, u64::from(axis));
                mix(&mut h, u64::from(enabled));
            }
            crate::mesh::MeshModifier::Bevel { width, enabled } => {
                mix(&mut h, 2);
                mix(&mut h, u64::from(width.to_bits()));
                mix(&mut h, u64::from(enabled));
            }
            crate::mesh::MeshModifier::Solidify { thickness, enabled } => {
                mix(&mut h, 3);
                mix(&mut h, u64::from(thickness.to_bits()));
                mix(&mut h, u64::from(enabled));
            }
            crate::mesh::MeshModifier::Decimate { ratio, enabled } => {
                mix(&mut h, 4);
                mix(&mut h, u64::from(ratio.to_bits()));
                mix(&mut h, u64::from(enabled));
            }
        }
    }
    if let Some(first_v) = mesh.vertices.first() {
        mix(&mut h, u64::from(first_v.x.to_bits()));
        mix(&mut h, u64::from(first_v.y.to_bits()));
        mix(&mut h, u64::from(first_v.z.to_bits()));
    }
    if let Some(last_v) = mesh.vertices.last() {
        mix(&mut h, u64::from(last_v.x.to_bits()));
        mix(&mut h, u64::from(last_v.y.to_bits()));
        mix(&mut h, u64::from(last_v.z.to_bits()));
    }
    h
}

/// Summary of a node added or removed between two revisions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffNodeSummary {
    pub id: NodeId,
    pub name: String,
    pub kind: NodeKind,
}

/// Summary of a node modified between two revisions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModifiedNodeDiff {
    pub id: NodeId,
    pub name: String,
    pub kind: NodeKind,
    pub changes: Vec<String>,
}

/// Structured difference between two scene snapshots (`scene_diff`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneDiffReport {
    pub from_revision: u64,
    pub to_revision: u64,
    pub mode_changed: bool,
    pub selection_changed: bool,
    pub rig_changed: bool,
    pub added: Vec<DiffNodeSummary>,
    pub removed: Vec<DiffNodeSummary>,
    pub modified: Vec<ModifiedNodeDiff>,
}

/// Computes a deterministic structural diff between `from` and `to`.
pub fn compute_scene_diff(from: &SceneDiffSnapshot, to: &SceneDiffSnapshot) -> SceneDiffReport {
    const EPS: f32 = 1e-4;
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut modified = Vec::new();

    for (&id, after) in &to.nodes {
        match from.nodes.get(&id) {
            None => added.push(DiffNodeSummary {
                id,
                name: after.name.clone(),
                kind: after.kind,
            }),
            Some(before) => {
                let mut changes = Vec::new();
                if before.name != after.name {
                    changes.push("name".into());
                }
                if before.kind != after.kind {
                    changes.push("kind".into());
                }
                if before.visible != after.visible {
                    changes.push("visible".into());
                }
                if before.parent != after.parent {
                    changes.push("parent".into());
                }
                if (before.translation - after.translation).length_squared() > EPS * EPS {
                    changes.push("position".into());
                }
                if before.rotation.dot(after.rotation).abs() < 1.0 - 1e-5 {
                    changes.push("rotation".into());
                }
                if (before.scale - after.scale).length_squared() > EPS * EPS {
                    changes.push("scale".into());
                }
                if before.vertices != after.vertices || before.faces != after.faces {
                    changes.push("geometry".into());
                }
                if before.voxels != after.voxels {
                    changes.push("voxels".into());
                }
                if before.frames != after.frames {
                    changes.push("frames".into());
                }
                if before.material_sig != after.material_sig {
                    changes.push("material_or_mesh".into());
                }
                if !changes.is_empty() {
                    modified.push(ModifiedNodeDiff {
                        id,
                        name: after.name.clone(),
                        kind: after.kind,
                        changes,
                    });
                }
            }
        }
    }

    for (&id, before) in &from.nodes {
        if !to.nodes.contains_key(&id) {
            removed.push(DiffNodeSummary {
                id,
                name: before.name.clone(),
                kind: before.kind,
            });
        }
    }

    SceneDiffReport {
        from_revision: from.revision,
        to_revision: to.revision,
        mode_changed: from.active_mode != to.active_mode,
        selection_changed: from.selected_node != to.selected_node,
        rig_changed: from.has_character_rig != to.has_character_rig,
        added,
        removed,
        modified,
    }
}
