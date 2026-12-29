//! Git-friendly deterministic canonical JSON manifest (`studio/manifest.json`) for `.tesselstudio`
//! bundles (`TS2`, Issue #23).
//!
//! Single Responsibility:
//! - Mirror the authoritative `studio/ref` + studio settings metadata into a human-readable,
//!   lexicographically sorted, byte-for-byte deterministic JSON file so Git diffs and code reviews
//!   highlight only changed groups, items, hashes, and locks without binary MsgPack noise.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use tessel_core::{AppMode, GroupLoadState, GroupTypeFile, NodeKind, SceneState};

use crate::error::IoError;

use super::codec::BUNDLE_SCHEMA_VERSION;
use super::schema::StudioRefFile;

/// Relative filename inside `<bundle>.tesselstudio/studio/`.
pub const STUDIO_MANIFEST_FILENAME: &str = "manifest.json";
/// Format discriminator inside `studio/manifest.json`.
pub const STUDIO_MANIFEST_FORMAT: &str = "tessel-studio-manifest-v1";
/// Schema version of `studio/manifest.json`.
pub const STUDIO_MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Canonicalize a finite `f32` to 6 decimal places with `-0.0` normalized to `0.0` so JSON diffs
/// stay bit-for-bit reproducible across platforms.
fn canonical_f32(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    let rounded = (f64::from(v) * 1_000_000.0).round() / 1_000_000.0;
    let out = rounded as f32;
    if out == 0.0 {
        0.0
    } else {
        out
    }
}

fn canonical_vec3(v: [f32; 3]) -> [f32; 3] {
    [
        canonical_f32(v[0]),
        canonical_f32(v[1]),
        canonical_f32(v[2]),
    ]
}

fn hex_u64(hash: u64) -> String {
    format!("{hash:016x}")
}

/// Deterministic per-item record inside [`StudioManifestGroupEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioManifestItemEntry {
    pub node_id: u64,
    pub name: String,
    pub kind: NodeKind,
    pub content_hash: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

/// Deterministic per-animation record inside [`StudioManifestGroupEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioManifestAnimEntry {
    pub file_name: String,
    pub content_hash: String,
}

/// Deterministic linked external module record inside [`StudioManifestGroupEntry`] (`TS3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioManifestLinkedModule {
    pub source_path: String,
    pub source_hash: String,
    pub source_commit_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

/// Deterministic per-group record inside [`StudioCanonicalManifest`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioManifestGroupEntry {
    pub group_path: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_group: Option<String>,
    pub type_file: GroupTypeFile,
    pub type_file_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_node_id: Option<u64>,
    pub locked: bool,
    #[serde(default)]
    pub load_state: GroupLoadState,
    pub visible: bool,
    pub world_aabb_min: [f32; 3],
    pub world_aabb_max: [f32; 3],
    #[serde(default)]
    pub items: BTreeMap<String, StudioManifestItemEntry>,
    pub has_rig: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub animations: Vec<StudioManifestAnimEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_module: Option<StudioManifestLinkedModule>,
}

/// Deterministic, Git-friendly canonical JSON manifest persisted at `<bundle>.tesselstudio/studio/manifest.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioCanonicalManifest {
    pub format: String,
    pub schema_version: u32,
    pub bundle_schema_version: u32,
    pub commit_seq: u64,
    pub revision: u64,
    pub next_node_id: u64,
    pub active_mode: AppMode,
    pub unit_scale: f32,
    pub group_count: usize,
    pub node_count: usize,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub locked_nodes: BTreeSet<u64>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub group_palette_namespaces: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_scenario: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub scenarios: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub scoped_rig_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub master_sequencer_tracks: usize,
    #[serde(default)]
    pub groups: BTreeMap<String, StudioManifestGroupEntry>,
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

/// Builds a strictly sorted, deterministic [`StudioCanonicalManifest`] from `(scene, ref_file)`.
pub fn build_studio_canonical_manifest(
    scene: &SceneState,
    ref_file: &StudioRefFile,
) -> StudioCanonicalManifest {
    let mut groups: BTreeMap<String, StudioManifestGroupEntry> = BTreeMap::new();
    let mut total_nodes = 0usize;

    for (gp, rec) in &ref_file.groups {
        let kind = if gp.is_studio_main_group() {
            "main_group".to_string()
        } else {
            "child_group".to_string()
        };
        let parent_group = if gp.is_studio_direct_child_group() {
            gp.parent().map(|p| p.to_string())
        } else {
            None
        };

        let mut items: BTreeMap<String, StudioManifestItemEntry> = BTreeMap::new();
        for (&nid, item_rec) in &rec.items {
            let (name, node_kind) = scene
                .nodes
                .get(&nid)
                .map(|n| (n.name.clone(), n.kind))
                .unwrap_or_else(|| (format!("node_{}", nid.0), NodeKind::Group));
            items.insert(
                item_rec.file_name.clone(),
                StudioManifestItemEntry {
                    node_id: nid.0,
                    name,
                    kind: node_kind,
                    content_hash: hex_u64(item_rec.content_hash),
                    locked: scene.locked_nodes.contains(&nid),
                },
            );
            total_nodes = total_nodes.saturating_add(1);
        }

        let animations: Vec<StudioManifestAnimEntry> = rec
            .animations
            .iter()
            .map(|a| StudioManifestAnimEntry {
                file_name: a.file_name.clone(),
                content_hash: hex_u64(a.content_hash),
            })
            .collect();

        let visible = rec
            .render_ref
            .root_node_id
            .and_then(|id| scene.nodes.get(&id))
            .is_none_or(|n| n.visible);
        let linked_module =
            rec.render_ref
                .linked_module
                .as_ref()
                .map(|lm| StudioManifestLinkedModule {
                    source_path: lm.source_path.clone(),
                    source_hash: hex_u64(lm.source_hash),
                    source_commit_seq: lm.source_commit_seq,
                    variant: lm.overrides.variant.clone(),
                });
        groups.insert(
            gp.to_string(),
            StudioManifestGroupEntry {
                group_path: gp.to_string(),
                kind,
                parent_group,
                type_file: rec.render_ref.type_file,
                type_file_hash: hex_u64(rec.type_file_hash),
                root_node_id: rec.render_ref.root_node_id.map(|id| id.0),
                locked: rec.render_ref.locked,
                load_state: rec.render_ref.load_state,
                visible,
                world_aabb_min: canonical_vec3(rec.render_ref.world_aabb[0]),
                world_aabb_max: canonical_vec3(rec.render_ref.world_aabb[1]),
                items,
                has_rig: rec.rig_hash.is_some(),
                rig_id: rec.rig_id.clone(),
                rig_hash: rec.rig_hash.map(hex_u64),
                animations,
                linked_module,
            },
        );
    }

    let locked_nodes: BTreeSet<u64> = scene.locked_nodes.iter().map(|id| id.0).collect();
    let group_palette_namespaces: BTreeSet<String> = scene
        .group_palettes
        .keys()
        .map(|gp| gp.to_string())
        .collect();
    let active_scenario = scene.studio_scenarios.active_scenario.clone();
    let scenarios: BTreeSet<String> = scene.studio_scenarios.scenarios.keys().cloned().collect();

    StudioCanonicalManifest {
        format: STUDIO_MANIFEST_FORMAT.to_string(),
        schema_version: STUDIO_MANIFEST_SCHEMA_VERSION,
        bundle_schema_version: BUNDLE_SCHEMA_VERSION,
        commit_seq: ref_file.commit_seq,
        revision: ref_file.revision,
        next_node_id: ref_file.next_node_id,
        active_mode: scene.active_mode,
        unit_scale: canonical_f32(scene.unit_scale),
        group_count: groups.len(),
        node_count: total_nodes,
        locked_nodes,
        group_palette_namespaces,
        active_scenario,
        scenarios,
        scoped_rig_count: scene.scoped_rigs.len(),
        master_sequencer_tracks: scene.master_sequencer.tracks.len(),
        groups,
    }
}

/// Encodes `manifest` as deterministic 2-space pretty UTF-8 JSON ending with a single `\n`.
pub fn encode_studio_manifest_json(manifest: &StudioCanonicalManifest) -> Result<Vec<u8>, IoError> {
    let mut bytes = serde_json::to_vec_pretty(manifest)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Decodes and validates the format/schema header of a `studio/manifest.json` payload.
pub fn decode_studio_manifest_json(bytes: &[u8]) -> Result<StudioCanonicalManifest, IoError> {
    let manifest: StudioCanonicalManifest = serde_json::from_slice(bytes)?;
    if manifest.format != STUDIO_MANIFEST_FORMAT {
        return Err(IoError::InvalidFormat(format!(
            "unexpected studio manifest format '{}' (expected '{STUDIO_MANIFEST_FORMAT}')",
            manifest.format
        )));
    }
    if manifest.schema_version != STUDIO_MANIFEST_SCHEMA_VERSION {
        return Err(IoError::UnsupportedSchemaVersion(manifest.schema_version));
    }
    Ok(manifest)
}
