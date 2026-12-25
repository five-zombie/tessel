//! File-scoped internal Causal Graph, Multi-Hop Traversal, Cycle Detection, Dirty Propagation &
//! Command Lineage (`M3` / `§2.4`).
//!
//! 100% Pure Rust, deterministic (`BTreeMap`/`BTreeSet`), zero external database or daemon.
//! Follows the lifecycle of a single [`SceneState`] (`.tessel` / `.tesselstudio`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::character::BoneId;
use crate::command::{Command, HistoryStack};
use crate::error::CoreError;
use crate::palette::PaletteIndex;
use crate::scene::{
    decal_node_world_matrix, is_decal_node_effectively_visible, is_light_node_effectively_visible,
    is_node_effectively_visible, light_direction_from_world_matrix, light_node_world_matrix,
    NodeId, NodeKind, SceneLightKind, SceneState,
};

/// Maximum hops allowed in a single multi-hop causal traversal query.
pub const MAX_CAUSAL_HOPS: usize = 16;

/// Nano-Unit: Deterministic identifier for any entity inside a file-scoped [`CausalGraph`] (`§2.4`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum CausalEntityId {
    MainGroup(String),
    ChildGroup(String),
    Node(NodeId),
    MaterialSlot(PaletteIndex),
    Prefab(String),
    Bone(BoneId),
    DecalTexture(String),
}

impl CausalEntityId {
    /// Canonical string representation (e.g. `"node:4"`, `"material:2"`, `"bone:1"`,
    /// `"main_group:group-scenes/city"`, `"child_group:group-scenes/city/house"`).
    pub fn to_key_string(&self) -> String {
        match self {
            Self::MainGroup(p) => format!("main_group:{p}"),
            Self::ChildGroup(p) => format!("child_group:{p}"),
            Self::Node(id) => format!("node:{}", id.0),
            Self::MaterialSlot(idx) => format!("material:{}", idx.get()),
            Self::Prefab(name) => format!("prefab:{name}"),
            Self::Bone(id) => format!("bone:{}", id.0),
            Self::DecalTexture(id) => format!("decal_texture:{id}"),
        }
    }

    /// Parses a canonical entity key string produced by [`Self::to_key_string`] using strict
    /// Level-1 exact string rules (no regex; rejects `+`, leading zeros, control chars, BOM,
    /// NBSP, and zero-width characters, `D09-02`).
    pub fn parse_key(raw: &str) -> Result<Self, CoreError> {
        let is_forbidden_char = |c: char| {
            c.is_control()
                || matches!(
                    c,
                    '\u{00A0}' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'
                )
        };
        if raw.contains(is_forbidden_char) {
            return Err(CoreError::OutOfBounds);
        }
        let trimmed = raw.trim_matches([' ', '\t']);
        let Some((prefix, rest)) = trimmed.split_once(':') else {
            return Err(CoreError::OutOfBounds);
        };
        let val = rest.trim_matches([' ', '\t']);
        if val.is_empty() {
            return Err(CoreError::OutOfBounds);
        }
        let is_canonical_uint = |s: &str, allow_zero: bool| -> bool {
            !s.is_empty()
                && s.bytes().all(|b| b.is_ascii_digit())
                && !(s.len() > 1 && s.starts_with('0'))
                && (allow_zero || s != "0")
        };
        match prefix
            .trim_matches([' ', '\t'])
            .to_ascii_lowercase()
            .as_str()
        {
            "main_group" => Ok(Self::MainGroup(val.to_string())),
            "child_group" => Ok(Self::ChildGroup(val.to_string())),
            "node" => {
                if !is_canonical_uint(val, false) {
                    return Err(CoreError::OutOfBounds);
                }
                let id: u64 = val.parse().map_err(|_| CoreError::OutOfBounds)?;
                Ok(Self::Node(NodeId(id)))
            }
            "material" | "material_slot" | "palette" => {
                if !is_canonical_uint(val, false) {
                    return Err(CoreError::OutOfBounds);
                }
                let raw_idx: u8 = val.parse().map_err(|_| CoreError::OutOfBounds)?;
                PaletteIndex::new(raw_idx).map(Self::MaterialSlot)
            }
            "prefab" => Ok(Self::Prefab(val.to_string())),
            "bone" => {
                if !is_canonical_uint(val, true) {
                    return Err(CoreError::OutOfBounds);
                }
                let id: u32 = val.parse().map_err(|_| CoreError::OutOfBounds)?;
                Ok(Self::Bone(BoneId(id)))
            }
            "decal_texture" => Ok(Self::DecalTexture(val.to_string())),
            _ => Err(CoreError::OutOfBounds),
        }
    }
}

impl fmt::Display for CausalEntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_key_string())
    }
}

/// Directed structural or causal relationship between two [`CausalEntityId`]s (`§2.4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CausalRelation {
    /// `MainGroup → ChildGroup` hierarchy ownership.
    ContainsGroup,
    /// `Group → Node` or `Parent Node → Child Node` containment.
    ContainsObject,
    /// `Node → MaterialSlot` (or `Decal Node → DecalTexture`) material usage.
    UsesMaterial,
    /// `Node → Prefab` reusable template instancing lineage.
    InstancesPrefab,
    /// `Node → Bone` (skinning/socket/parent-switch) or `Child Bone → Parent Bone`.
    AttachedToBone,
    /// `Decal Node → Target Node` spatial projection intersection.
    ProjectsOnto,
    /// `Light Node → Target Node` illumination coverage.
    Illuminates,
    /// Explicit custom dependency (`dependent → dependency`).
    DependsOn,
}

impl CausalRelation {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "contains_group" => Some(Self::ContainsGroup),
            "contains_object" => Some(Self::ContainsObject),
            "uses_material" => Some(Self::UsesMaterial),
            "instances_prefab" => Some(Self::InstancesPrefab),
            "attached_to_bone" => Some(Self::AttachedToBone),
            "projects_onto" => Some(Self::ProjectsOnto),
            "illuminates" => Some(Self::Illuminates),
            "depends_on" => Some(Self::DependsOn),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ContainsGroup => "contains_group",
            Self::ContainsObject => "contains_object",
            Self::UsesMaterial => "uses_material",
            Self::InstancesPrefab => "instances_prefab",
            Self::AttachedToBone => "attached_to_bone",
            Self::ProjectsOnto => "projects_onto",
            Self::Illuminates => "illuminates",
            Self::DependsOn => "depends_on",
        }
    }
}

/// Directed edge stored inside [`CausalGraph`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CausalEdge {
    pub from: CausalEntityId,
    pub to: CausalEntityId,
    pub relation: CausalRelation,
}

/// Traversal direction for multi-hop graph queries (`§2.4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraversalDirection {
    In,
    Out,
    #[default]
    Both,
}

impl TraversalDirection {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "in" | "incoming" => Some(Self::In),
            "out" | "outgoing" => Some(Self::Out),
            "both" | "all" => Some(Self::Both),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Out => "out",
            Self::Both => "both",
        }
    }
}

/// Direction tag indicating how a node was reached during [`CausalGraph::trace`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceVia {
    Center,
    In,
    Out,
    InOut,
}

/// A single entity visited during multi-hop [`CausalGraph::trace`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CausalTraceNode {
    pub entity: CausalEntityId,
    pub label: String,
    pub hop: usize,
    pub via: TraceVia,
}

/// Multi-hop lineage / neighborhood query result (`§2.4`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CausalTraceResult {
    pub center: CausalEntityId,
    pub direction: TraversalDirection,
    pub max_hops: usize,
    pub nodes: Vec<CausalTraceNode>,
    pub edges: Vec<CausalEdge>,
    pub truncated: bool,
}

/// Deterministic causal dirty-propagation & blast-radius report (`§2.4`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirtyPropagationReport {
    pub sources: Vec<CausalEntityId>,
    pub impacted_entities: Vec<CausalEntityId>,
    pub dirty_nodes: Vec<NodeId>,
    pub dirty_groups: Vec<String>,
    pub dirty_lights: Vec<NodeId>,
    pub dirty_decals: Vec<NodeId>,
    pub topological_order: Vec<CausalEntityId>,
    pub has_cycles: bool,
    pub cycles: Vec<Vec<CausalEntityId>>,
}

/// Deterministic mutation lineage entry extracted from [`Command`] history (`§2.4`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CausalLineageEntry {
    pub history_index: usize,
    pub command_kind: String,
    pub entities: Vec<CausalEntityId>,
}

/// Unit Anchor: File-scoped deterministic Causal Graph built from a single [`SceneState`] (`§2.4`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CausalGraph {
    labels: BTreeMap<CausalEntityId, String>,
    outgoing: BTreeMap<CausalEntityId, BTreeSet<(CausalRelation, CausalEntityId)>>,
    incoming: BTreeMap<CausalEntityId, BTreeSet<(CausalRelation, CausalEntityId)>>,
}

impl CausalGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an entity with a human-readable label (updates label if already present).
    pub fn add_entity(&mut self, id: CausalEntityId, label: impl Into<String>) {
        self.labels.insert(id.clone(), label.into());
        self.outgoing.entry(id.clone()).or_default();
        self.incoming.entry(id).or_default();
    }

    /// Registers a directed edge `from --[relation]--> to`, auto-creating missing entity entries.
    pub fn add_edge(&mut self, from: CausalEntityId, relation: CausalRelation, to: CausalEntityId) {
        self.labels
            .entry(from.clone())
            .or_insert_with(|| from.to_key_string());
        self.labels
            .entry(to.clone())
            .or_insert_with(|| to.to_key_string());
        self.outgoing
            .entry(from.clone())
            .or_default()
            .insert((relation, to.clone()));
        self.incoming
            .entry(to)
            .or_default()
            .insert((relation, from));
    }

    pub fn contains_entity(&self, id: &CausalEntityId) -> bool {
        self.labels.contains_key(id)
    }

    pub fn label_of(&self, id: &CausalEntityId) -> String {
        self.labels
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.to_key_string())
    }

    pub fn entity_count(&self) -> usize {
        self.labels.len()
    }

    pub fn edge_count(&self) -> usize {
        self.outgoing.values().map(BTreeSet::len).sum()
    }

    pub fn entities(&self) -> impl Iterator<Item = (&CausalEntityId, &String)> {
        self.labels.iter()
    }

    pub fn all_edges(&self) -> Vec<CausalEdge> {
        let mut edges = Vec::with_capacity(self.edge_count());
        for (from, targets) in &self.outgoing {
            for (relation, to) in targets {
                edges.push(CausalEdge {
                    from: from.clone(),
                    to: to.clone(),
                    relation: *relation,
                });
            }
        }
        edges
    }

    /// Builds the complete file-scoped [`CausalGraph`] directly from `scene` in deterministic order (`§2.4`).
    pub fn from_scene(scene: &SceneState) -> Self {
        let mut graph = Self::new();
        let world_table = scene.cached_world_matrices();

        // 1. Register all SceneNodes and parent->child containment edges.
        for (&nid, node) in &scene.nodes {
            graph.add_entity(CausalEntityId::Node(nid), node.name.clone());
        }
        for (&nid, node) in &scene.nodes {
            if let Some(pid) = node.parent {
                if scene.nodes.contains_key(&pid) {
                    graph.add_edge(
                        CausalEntityId::Node(pid),
                        CausalRelation::ContainsObject,
                        CausalEntityId::Node(nid),
                    );
                }
            }
        }

        // 2. Register MainGroup -> ChildGroup -> Object hierarchy from `render_refs`.
        for (gp, entry) in &scene.render_refs {
            let group_entity = if gp.is_studio_direct_child_group() {
                let child = CausalEntityId::ChildGroup(gp.as_str().to_string());
                graph.add_entity(child.clone(), gp.leaf().to_string());
                if let Some(parent_gp) = gp.parent() {
                    let main = CausalEntityId::MainGroup(parent_gp.as_str().to_string());
                    graph.add_entity(main.clone(), parent_gp.leaf().to_string());
                    graph.add_edge(main, CausalRelation::ContainsGroup, child.clone());
                }
                child
            } else {
                let main = CausalEntityId::MainGroup(gp.as_str().to_string());
                graph.add_entity(main.clone(), gp.leaf().to_string());
                main
            };

            if let Some(root_id) = entry.root_node_id {
                if scene.nodes.contains_key(&root_id) {
                    graph.add_edge(
                        group_entity.clone(),
                        CausalRelation::ContainsObject,
                        CausalEntityId::Node(root_id),
                    );
                }
            }
            for &member_id in &entry.member_node_ids {
                if scene.nodes.contains_key(&member_id) {
                    graph.add_edge(
                        group_entity.clone(),
                        CausalRelation::ContainsObject,
                        CausalEntityId::Node(member_id),
                    );
                }
            }
        }

        // 3. `UsesMaterial` edges: PolyMesh faces, VoxelVolume voxels, PixelCanvas pixels.
        let register_material = |g: &mut Self, nid: NodeId, idx: PaletteIndex| {
            let mat_id = CausalEntityId::MaterialSlot(idx);
            if !g.contains_entity(&mat_id) {
                let label = scene
                    .palette
                    .get(idx)
                    .map(|e| format!("{} (#{})", e.name, idx.get()))
                    .unwrap_or_else(|| format!("Palette #{}", idx.get()));
                g.add_entity(mat_id.clone(), label);
            }
            g.add_edge(
                CausalEntityId::Node(nid),
                CausalRelation::UsesMaterial,
                mat_id,
            );
        };

        for (&nid, mesh) in &scene.lowpoly_meshes {
            let mut used: BTreeSet<PaletteIndex> = BTreeSet::new();
            for face in &mesh.faces {
                used.insert(face.material);
            }
            for idx in used {
                register_material(&mut graph, nid, idx);
            }
        }
        for (&nid, vol) in &scene.voxel_volumes {
            let mut used: BTreeSet<PaletteIndex> = BTreeSet::new();
            for (_, idx) in vol.iter_voxels() {
                used.insert(idx);
            }
            for idx in used {
                register_material(&mut graph, nid, idx);
            }
        }
        let max_palette_slots = scene.palette.len().clamp(1, 255);
        for (&nid, canvas) in &scene.pixel_canvases {
            let mut seen_bits = [0u64; 4];
            let mut seen_count = 0usize;
            'canvas_scan: for frame in &canvas.frames {
                for layer in &frame.layers {
                    for idx in layer.pixels().iter().flatten() {
                        let raw = idx.get() as usize;
                        let word = raw >> 6;
                        let bit = 1u64 << (raw & 63);
                        if (seen_bits[word] & bit) == 0 {
                            seen_bits[word] |= bit;
                            seen_count += 1;
                            if seen_count >= max_palette_slots {
                                break 'canvas_scan;
                            }
                        }
                    }
                }
            }
            for raw in 1u8..=255u8 {
                let word = (raw as usize) >> 6;
                let bit = 1u64 << ((raw as usize) & 63);
                if (seen_bits[word] & bit) != 0 {
                    if let Ok(idx) = PaletteIndex::new(raw) {
                        register_material(&mut graph, nid, idx);
                    }
                }
            }
        }

        // 4. `InstancesPrefab` edges from `node_extras` prefab metadata.
        for (&nid, extras) in &scene.node_extras {
            if !scene.nodes.contains_key(&nid) {
                continue;
            }
            for key in ["prefab", "prefab_id", "prefab_name", "source_prefab"] {
                if let Some(prefab_name) = extras.get(key) {
                    let trimmed = prefab_name.trim();
                    if !trimmed.is_empty() {
                        let pref_id = CausalEntityId::Prefab(trimmed.to_string());
                        graph.add_entity(pref_id.clone(), trimmed.to_string());
                        graph.add_edge(
                            CausalEntityId::Node(nid),
                            CausalRelation::InstancesPrefab,
                            pref_id,
                        );
                    }
                }
            }
        }

        // 5. `AttachedToBone` edges from `CharacterRig` (bone hierarchy, bindings, masks, sockets, parent overrides).
        if let Some(rig) = &scene.character_rig {
            for bone in &rig.bones {
                graph.add_entity(CausalEntityId::Bone(bone.id), bone.name.clone());
            }
            for bone in &rig.bones {
                if let Some(parent_bone) = bone.parent {
                    graph.add_edge(
                        CausalEntityId::Bone(bone.id),
                        CausalRelation::AttachedToBone,
                        CausalEntityId::Bone(parent_bone),
                    );
                }
            }
            for binding in &rig.bindings {
                if scene.nodes.contains_key(&binding.node_id) {
                    graph.add_edge(
                        CausalEntityId::Node(binding.node_id),
                        CausalRelation::AttachedToBone,
                        CausalEntityId::Bone(binding.bone_id),
                    );
                }
            }
            for (&nid, bones) in &rig.node_bone_masks {
                if scene.nodes.contains_key(&nid) {
                    for &bid in bones {
                        graph.add_edge(
                            CausalEntityId::Node(nid),
                            CausalRelation::AttachedToBone,
                            CausalEntityId::Bone(bid),
                        );
                    }
                }
            }
            for (&nid, ov) in &rig.node_parent_overrides {
                if scene.nodes.contains_key(&nid) {
                    if let Some(bid) = ov.bone_id {
                        graph.add_edge(
                            CausalEntityId::Node(nid),
                            CausalRelation::AttachedToBone,
                            CausalEntityId::Bone(bid),
                        );
                    }
                }
            }
        }

        // Precompute world AABBs for visible geometry nodes once for `ProjectsOnto` and `Illuminates`.
        let mut geom_bounds: Vec<(NodeId, Vec3, Vec3)> = Vec::new();
        for (&nid, node) in &scene.nodes {
            if !matches!(node.kind, NodeKind::PolyMesh | NodeKind::VoxelVolume) {
                continue;
            }
            if !is_node_effectively_visible(scene, nid) {
                continue;
            }
            if let Some((wmin, wmax)) = scene.node_world_bounds_with_table(nid, world_table) {
                geom_bounds.push((nid, wmin, wmax));
            }
        }

        // 6. `ProjectsOnto` & Decal texture usage from `scene.decals`.
        for (&did, decal) in &scene.decals {
            if !scene.nodes.contains_key(&did) {
                continue;
            }
            if let Some(tex_id) = decal
                .texture_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let dt = CausalEntityId::DecalTexture(tex_id.to_string());
                graph.add_entity(dt.clone(), tex_id.to_string());
                graph.add_edge(CausalEntityId::Node(did), CausalRelation::UsesMaterial, dt);
            }
            if !is_decal_node_effectively_visible(scene, did) {
                continue;
            }
            let world_mat = decal_node_world_matrix(scene, did);
            let he = Vec3::from_array(decal.box_extents) * 0.5;
            let mut dmin = Vec3::splat(f32::INFINITY);
            let mut dmax = Vec3::splat(f32::NEG_INFINITY);
            for sx in [-1.0f32, 1.0] {
                for sy in [-1.0f32, 1.0] {
                    for sz in [-1.0f32, 1.0] {
                        let corner =
                            world_mat.transform_point3(Vec3::new(sx * he.x, sy * he.y, sz * he.z));
                        dmin = dmin.min(corner);
                        dmax = dmax.max(corner);
                    }
                }
            }
            for &(gid, gmin, gmax) in &geom_bounds {
                if dmin.x <= gmax.x
                    && dmax.x >= gmin.x
                    && dmin.y <= gmax.y
                    && dmax.y >= gmin.y
                    && dmin.z <= gmax.z
                    && dmax.z >= gmin.z
                {
                    graph.add_edge(
                        CausalEntityId::Node(did),
                        CausalRelation::ProjectsOnto,
                        CausalEntityId::Node(gid),
                    );
                }
            }
        }

        // 7. `Illuminates` edges from `scene.scene_lights`.
        for (&lid, light) in &scene.scene_lights {
            if !scene.nodes.contains_key(&lid) || !is_light_node_effectively_visible(scene, lid) {
                continue;
            }
            let world_mat = light_node_world_matrix(scene, lid);
            let light_pos = world_mat.transform_point3(Vec3::ZERO);
            let light_dir = light_direction_from_world_matrix(world_mat);
            let range_sq = light.range * light.range;
            let cos_outer = light.outer_cone_deg.clamp(1.0, 89.5).to_radians().cos();

            for &(gid, gmin, gmax) in &geom_bounds {
                let illuminates = match light.kind {
                    SceneLightKind::Rim => true,
                    SceneLightKind::Point => {
                        let closest = light_pos.clamp(gmin, gmax);
                        (closest - light_pos).length_squared() <= range_sq
                    }
                    SceneLightKind::Spot => {
                        let closest = light_pos.clamp(gmin, gmax);
                        let delta = closest - light_pos;
                        let dist_sq = delta.length_squared();
                        if dist_sq > range_sq {
                            false
                        } else if dist_sq <= 1e-8 {
                            true
                        } else {
                            let center_dir = ((gmin + gmax) * 0.5 - light_pos).normalize_or_zero();
                            let closest_dir = delta / dist_sq.sqrt();
                            if closest_dir.dot(light_dir) >= cos_outer
                                || center_dir.dot(light_dir) >= cos_outer
                            {
                                true
                            } else {
                                // Check whether the spotlight center axis ray hits the AABB within
                                // range (handles large walls/floors whose center & closest corner
                                // sit outside the cone) or any AABB corner lies inside the cone.
                                let axis_hit = super::ray::ray_aabb_distance(
                                    light_pos,
                                    light_dir,
                                    gmin,
                                    gmax,
                                    light.range,
                                )
                                .is_some();
                                if axis_hit {
                                    true
                                } else {
                                    let mut corner_hit = false;
                                    'corners: for cx in [gmin.x, gmax.x] {
                                        for cy in [gmin.y, gmax.y] {
                                            for cz in [gmin.z, gmax.z] {
                                                let cd = Vec3::new(cx, cy, cz) - light_pos;
                                                let cd_sq = cd.length_squared();
                                                if cd_sq <= range_sq
                                                    && cd_sq > 1e-8
                                                    && (cd / cd_sq.sqrt()).dot(light_dir)
                                                        >= cos_outer
                                                {
                                                    corner_hit = true;
                                                    break 'corners;
                                                }
                                            }
                                        }
                                    }
                                    corner_hit
                                }
                            }
                        }
                    }
                };
                if illuminates {
                    graph.add_edge(
                        CausalEntityId::Node(lid),
                        CausalRelation::Illuminates,
                        CausalEntityId::Node(gid),
                    );
                }
            }
        }

        graph
    }

    /// Runs a deterministic multi-hop BFS traversal (`in` / `out` / `both`) bounded by `max_hops`
    /// and an optional relation filter (`§2.4`).
    pub fn trace(
        &self,
        center: &CausalEntityId,
        direction: TraversalDirection,
        max_hops: usize,
        relation_filter: Option<&[CausalRelation]>,
    ) -> Result<CausalTraceResult, CoreError> {
        if !self.contains_entity(center) {
            return Err(CoreError::OutOfBounds);
        }
        let clamped_hops = max_hops.clamp(1, MAX_CAUSAL_HOPS);
        let allows = |rel: CausalRelation| -> bool {
            relation_filter.is_none_or(|list| list.is_empty() || list.contains(&rel))
        };

        let mut visited: BTreeMap<CausalEntityId, (usize, TraceVia)> = BTreeMap::new();
        let mut edges_set: BTreeSet<CausalEdge> = BTreeSet::new();
        let mut queue: VecDeque<(CausalEntityId, usize)> = VecDeque::new();
        let mut truncated = false;

        visited.insert(center.clone(), (0, TraceVia::Center));
        queue.push_back((center.clone(), 0));

        while let Some((cur, hop)) = queue.pop_front() {
            let can_expand = hop < clamped_hops;
            if matches!(
                direction,
                TraversalDirection::Out | TraversalDirection::Both
            ) {
                if let Some(outs) = self.outgoing.get(&cur) {
                    for (rel, to) in outs {
                        if !allows(*rel) {
                            continue;
                        }
                        if !can_expand {
                            if !visited.contains_key(to) {
                                truncated = true;
                            }
                            continue;
                        }
                        edges_set.insert(CausalEdge {
                            from: cur.clone(),
                            to: to.clone(),
                            relation: *rel,
                        });
                        match visited.get_mut(to) {
                            Some((_, via)) => {
                                if *via == TraceVia::In {
                                    *via = TraceVia::InOut;
                                }
                            }
                            None => {
                                visited.insert(to.clone(), (hop + 1, TraceVia::Out));
                                queue.push_back((to.clone(), hop + 1));
                            }
                        }
                    }
                }
            }

            if matches!(direction, TraversalDirection::In | TraversalDirection::Both) {
                if let Some(ins) = self.incoming.get(&cur) {
                    for (rel, from) in ins {
                        if !allows(*rel) {
                            continue;
                        }
                        if !can_expand {
                            if !visited.contains_key(from) {
                                truncated = true;
                            }
                            continue;
                        }
                        edges_set.insert(CausalEdge {
                            from: from.clone(),
                            to: cur.clone(),
                            relation: *rel,
                        });
                        match visited.get_mut(from) {
                            Some((_, via)) => {
                                if *via == TraceVia::Out {
                                    *via = TraceVia::InOut;
                                }
                            }
                            None => {
                                visited.insert(from.clone(), (hop + 1, TraceVia::In));
                                queue.push_back((from.clone(), hop + 1));
                            }
                        }
                    }
                }
            }
        }

        let mut nodes: Vec<CausalTraceNode> = visited
            .into_iter()
            .map(|(entity, (hop, via))| CausalTraceNode {
                label: self.label_of(&entity),
                entity,
                hop,
                via,
            })
            .collect();
        nodes.sort_by(|a, b| a.hop.cmp(&b.hop).then_with(|| a.entity.cmp(&b.entity)));

        Ok(CausalTraceResult {
            center: center.clone(),
            direction,
            max_hops: clamped_hops,
            nodes,
            edges: edges_set.into_iter().collect(),
            truncated,
        })
    }

    /// Builds the directed causal-impact adjacency (`source -> directly_impacted`) used for
    /// topological sorting, cycle detection, and dirty propagation (`§2.4` / `IM-11`).
    ///
    /// Structural containment (`MainGroup -> ChildGroup -> Node -> ChildNode`), lighting, and
    /// decals propagate downward; dependencies (`UsesMaterial`, `InstancesPrefab`,
    /// `AttachedToBone`, `DependsOn`) propagate from dependency to dependent.
    fn build_impact_adjacency(&self) -> BTreeMap<CausalEntityId, BTreeSet<CausalEntityId>> {
        let mut adj: BTreeMap<CausalEntityId, BTreeSet<CausalEntityId>> = BTreeMap::new();
        for id in self.labels.keys() {
            adj.entry(id.clone()).or_default();
        }
        for (from, targets) in &self.outgoing {
            for (rel, to) in targets {
                match rel {
                    // Forward impact:
                    // - MainGroup -> ChildGroup -> Member Node -> Child Node
                    // - Light -> illuminated Node
                    // - Decal -> projected Node
                    CausalRelation::ContainsGroup
                    | CausalRelation::ContainsObject
                    | CausalRelation::Illuminates
                    | CausalRelation::ProjectsOnto => {
                        adj.entry(from.clone()).or_default().insert(to.clone());
                    }
                    // Reverse impact (dependency -> dependent):
                    // - MaterialSlot/DecalTexture -> Node
                    // - Prefab -> Node
                    // - Bone -> attached Node or child Bone
                    // - Dependency -> Dependent (`DependsOn`)
                    CausalRelation::UsesMaterial
                    | CausalRelation::InstancesPrefab
                    | CausalRelation::AttachedToBone
                    | CausalRelation::DependsOn => {
                        adj.entry(to.clone()).or_default().insert(from.clone());
                    }
                }
            }
        }
        adj
    }

    /// Detects all elementary cycles in the directed causal-impact graph deterministically (`§2.4`).
    pub fn detect_cycles(&self) -> Vec<Vec<CausalEntityId>> {
        let adj = self.build_impact_adjacency();
        detect_cycles_in_adj(&adj)
    }

    /// Computes a deterministic Kahn topological sort over the causal-impact graph (`§2.4`).
    /// Returns `Err(remaining_cyclic_entities)` if the graph contains one or more cycles.
    pub fn topological_order(&self) -> Result<Vec<CausalEntityId>, Vec<CausalEntityId>> {
        let adj = self.build_impact_adjacency();
        kahn_topological_sort(&adj)
    }

    /// Propagates dirty flags from `dirty_sources` along causal impact edges, returning affected
    /// nodes, modular groups, lights, decals, dependency-first topological order, and any cycles (`§2.4`).
    pub fn propagate_dirty(
        &self,
        dirty_sources: &[CausalEntityId],
        max_hops: Option<usize>,
        scene: Option<&SceneState>,
    ) -> Result<DirtyPropagationReport, CoreError> {
        if dirty_sources.is_empty() {
            return Err(CoreError::OutOfBounds);
        }
        let mut unique_sources = BTreeSet::new();
        for src in dirty_sources {
            if !self.contains_entity(src) {
                return Err(CoreError::OutOfBounds);
            }
            unique_sources.insert(src.clone());
        }

        let adj = self.build_impact_adjacency();
        let hop_limit = max_hops
            .unwrap_or(MAX_CAUSAL_HOPS)
            .clamp(1, MAX_CAUSAL_HOPS);

        let mut visited: BTreeSet<CausalEntityId> = BTreeSet::new();
        let mut queue: VecDeque<(CausalEntityId, usize)> = VecDeque::new();
        for src in &unique_sources {
            visited.insert(src.clone());
            queue.push_back((src.clone(), 0));
        }

        while let Some((cur, hop)) = queue.pop_front() {
            if hop >= hop_limit {
                continue;
            }
            if let Some(nexts) = adj.get(&cur) {
                for nxt in nexts {
                    if visited.insert(nxt.clone()) {
                        queue.push_back((nxt.clone(), hop + 1));
                    }
                }
            }
        }

        // Induce subgraph over impacted entities for local topological order & cycle check.
        let mut sub_adj: BTreeMap<CausalEntityId, BTreeSet<CausalEntityId>> = BTreeMap::new();
        for ent in &visited {
            let entry = sub_adj.entry(ent.clone()).or_default();
            if let Some(nexts) = adj.get(ent) {
                for nxt in nexts {
                    if visited.contains(nxt) {
                        entry.insert(nxt.clone());
                    }
                }
            }
        }

        let cycles = detect_cycles_in_adj(&sub_adj);
        let has_cycles = !cycles.is_empty();
        let topological_order = match kahn_topological_sort(&sub_adj) {
            Ok(order) => order,
            Err(_) => {
                // Best-effort partial order: Kahn prefix followed by remaining cyclic entities.
                let mut order = Vec::with_capacity(visited.len());
                let mut indeg: BTreeMap<CausalEntityId, usize> =
                    sub_adj.keys().map(|k| (k.clone(), 0)).collect();
                for targets in sub_adj.values() {
                    for t in targets {
                        if let Some(d) = indeg.get_mut(t) {
                            *d += 1;
                        }
                    }
                }
                let mut ready: BTreeSet<CausalEntityId> = indeg
                    .iter()
                    .filter(|(_, &d)| d == 0)
                    .map(|(k, _)| k.clone())
                    .collect();
                while let Some(node) = ready.pop_first() {
                    order.push(node.clone());
                    if let Some(targets) = sub_adj.get(&node) {
                        for t in targets {
                            if let Some(d) = indeg.get_mut(t) {
                                *d = d.saturating_sub(1);
                                if *d == 0 {
                                    ready.insert(t.clone());
                                }
                            }
                        }
                    }
                }
                let in_order: BTreeSet<CausalEntityId> = order.iter().cloned().collect();
                for ent in &visited {
                    if !in_order.contains(ent) {
                        order.push(ent.clone());
                    }
                }
                order
            }
        };

        // Collect owning modular groups (`ChildGroup -> MainGroup`) whose render-ref caches are
        // invalidated whenever any member node or child group is impacted (without introducing
        // upward edges into the acyclic impact DAG, `IM-11`).
        let mut owning_groups: BTreeSet<CausalEntityId> = BTreeSet::new();
        let mut up_queue: VecDeque<CausalEntityId> = visited.iter().cloned().collect();
        while let Some(cur) = up_queue.pop_front() {
            if let Some(ins) = self.incoming.get(&cur) {
                for (rel, parent) in ins {
                    if matches!(
                        (rel, parent),
                        (
                            CausalRelation::ContainsObject | CausalRelation::ContainsGroup,
                            CausalEntityId::ChildGroup(_) | CausalEntityId::MainGroup(_)
                        )
                    ) && !visited.contains(parent)
                        && owning_groups.insert(parent.clone())
                    {
                        up_queue.push_back(parent.clone());
                    }
                }
            }
        }

        let mut all_impacted = visited;
        let mut final_order = topological_order;
        for grp in &owning_groups {
            all_impacted.insert(grp.clone());
            final_order.push(grp.clone());
        }

        let mut dirty_nodes = Vec::new();
        let mut dirty_groups = Vec::new();
        let mut dirty_lights = Vec::new();
        let mut dirty_decals = Vec::new();

        for ent in &final_order {
            match ent {
                CausalEntityId::Node(nid) => {
                    dirty_nodes.push(*nid);
                    if let Some(sc) = scene {
                        if sc.scene_lights.contains_key(nid) {
                            dirty_lights.push(*nid);
                        }
                        if sc.decals.contains_key(nid) {
                            dirty_decals.push(*nid);
                        }
                    }
                }
                CausalEntityId::MainGroup(p) | CausalEntityId::ChildGroup(p) => {
                    dirty_groups.push(p.clone());
                }
                _ => {}
            }
        }

        Ok(DirtyPropagationReport {
            sources: unique_sources.into_iter().collect(),
            impacted_entities: all_impacted.into_iter().collect(),
            dirty_nodes,
            dirty_groups,
            dirty_lights,
            dirty_decals,
            topological_order: final_order,
            has_cycles,
            cycles,
        })
    }
}

fn kahn_topological_sort(
    adj: &BTreeMap<CausalEntityId, BTreeSet<CausalEntityId>>,
) -> Result<Vec<CausalEntityId>, Vec<CausalEntityId>> {
    let mut indeg: BTreeMap<CausalEntityId, usize> = adj.keys().map(|k| (k.clone(), 0)).collect();
    for targets in adj.values() {
        for t in targets {
            if let Some(d) = indeg.get_mut(t) {
                *d += 1;
            }
        }
    }
    let mut ready: BTreeSet<CausalEntityId> = indeg
        .iter()
        .filter(|(_, &d)| d == 0)
        .map(|(k, _)| k.clone())
        .collect();
    let mut order = Vec::with_capacity(adj.len());

    while let Some(node) = ready.pop_first() {
        order.push(node.clone());
        if let Some(targets) = adj.get(&node) {
            for t in targets {
                if let Some(d) = indeg.get_mut(t) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        ready.insert(t.clone());
                    }
                }
            }
        }
    }

    if order.len() == adj.len() {
        Ok(order)
    } else {
        let resolved: BTreeSet<CausalEntityId> = order.into_iter().collect();
        let cyclic: Vec<CausalEntityId> = adj
            .keys()
            .filter(|k| !resolved.contains(*k))
            .cloned()
            .collect();
        Err(cyclic)
    }
}

/// Enumerates elementary directed cycles deterministically up to a bounded cap (`64`) using
/// ordered-start backtracking so overlapping cycles sharing nodes are not missed (`IM-15`).
fn detect_cycles_in_adj(
    adj: &BTreeMap<CausalEntityId, BTreeSet<CausalEntityId>>,
) -> Vec<Vec<CausalEntityId>> {
    const MAX_REPORTED_CYCLES: usize = 64;
    let nodes: Vec<CausalEntityId> = adj.keys().cloned().collect();
    let mut seen_cycles: BTreeSet<Vec<CausalEntityId>> = BTreeSet::new();

    fn backtrack(
        start: &CausalEntityId,
        curr: &CausalEntityId,
        adj: &BTreeMap<CausalEntityId, BTreeSet<CausalEntityId>>,
        path: &mut Vec<CausalEntityId>,
        in_path: &mut BTreeSet<CausalEntityId>,
        seen_cycles: &mut BTreeSet<Vec<CausalEntityId>>,
    ) {
        if seen_cycles.len() >= MAX_REPORTED_CYCLES {
            return;
        }
        let Some(targets) = adj.get(curr) else {
            return;
        };
        for next in targets {
            if seen_cycles.len() >= MAX_REPORTED_CYCLES {
                return;
            }
            if next < start {
                // Only traverse subgraph >= start so each elementary cycle is found once from its min node.
                continue;
            }
            if next == start {
                seen_cycles.insert(path.clone());
            } else if !in_path.contains(next) && path.len() < MAX_CAUSAL_HOPS {
                in_path.insert(next.clone());
                path.push(next.clone());
                backtrack(start, next, adj, path, in_path, seen_cycles);
                path.pop();
                in_path.remove(next);
            }
        }
    }

    for start in &nodes {
        if seen_cycles.len() >= MAX_REPORTED_CYCLES {
            break;
        }
        let mut path = vec![start.clone()];
        let mut in_path = BTreeSet::new();
        in_path.insert(start.clone());
        backtrack(start, start, adj, &mut path, &mut in_path, &mut seen_cycles);
    }

    seen_cycles.into_iter().collect()
}

/// Extracts affected [`CausalEntityId`]s and a concise deterministic label from any [`Command`] (`§2.4` / `IM-11`).
///
/// Exhaustive across all [`Command`] variants so newly added commands are never silently dropped into
/// an unlabeled `"Command"` bucket with empty lineage.
pub fn command_affected_entities(cmd: &Command) -> (&'static str, Vec<CausalEntityId>) {
    let mut out = Vec::new();
    let push_group = |out: &mut Vec<CausalEntityId>, gp: &crate::scene::GroupPath| {
        let s = gp.as_str().to_string();
        if gp.is_studio_direct_child_group() {
            out.push(CausalEntityId::ChildGroup(s));
        } else {
            out.push(CausalEntityId::MainGroup(s));
        }
    };

    let kind: &'static str = match cmd {
        // Scene & hierarchy mutations
        Command::SetMode(_) => "SetMode",
        Command::CreateNode { .. } => "CreateNode",
        Command::DeleteNode(node_id) => {
            out.push(CausalEntityId::Node(*node_id));
            "DeleteNode"
        }
        Command::SelectNode(opt) => {
            if let Some(nid) = opt {
                out.push(CausalEntityId::Node(*nid));
            }
            "SelectNode"
        }
        Command::SetNodeTransform { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetNodeTransform"
        }
        Command::SetNodeParent { node_id, parent } => {
            out.push(CausalEntityId::Node(*node_id));
            if let Some(pid) = parent {
                out.push(CausalEntityId::Node(*pid));
            }
            "SetNodeParent"
        }
        Command::CreateGroupNode { parent, .. } => {
            if let Some(pid) = parent {
                out.push(CausalEntityId::Node(*pid));
            }
            "CreateGroupNode"
        }
        Command::DuplicateNode { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "DuplicateNode"
        }
        Command::SetNodeVisibility { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetNodeVisibility"
        }
        Command::SetNodeLocked { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetNodeLocked"
        }
        Command::RepairStudioScene => "RepairStudioScene",
        Command::RenameNode { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RenameNode"
        }
        Command::SetNodeExtras { node_id, extras } => {
            out.push(CausalEntityId::Node(*node_id));
            for key in ["prefab", "prefab_id", "prefab_name", "source_prefab"] {
                if let Some(val) = extras.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    out.push(CausalEntityId::Prefab(val.to_string()));
                }
            }
            "SetNodeExtras"
        }
        Command::SetCollisionHull { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetCollisionHull"
        }
        Command::SetMeshInstances { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshInstances"
        }
        Command::SetMeshInstanceTints { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshInstanceTints"
        }
        Command::SetNodeMaterialOverride { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetNodeMaterialOverride"
        }
        Command::ClearScene => "ClearScene",
        Command::ReplaceSceneState(_) => "ReplaceSceneState",
        Command::SetViewRenderer { .. } => "SetViewRenderer",
        Command::InsertPrefabSubtree {
            palette_entries, ..
        } => {
            for (idx, _) in palette_entries {
                out.push(CausalEntityId::MaterialSlot(*idx));
            }
            "InsertPrefabSubtree"
        }

        // Studio groups & render refs
        Command::SetStudioWorkspace(_) => "SetStudioWorkspace",
        Command::SetStudioRenderConfig(_) => "SetStudioRenderConfig",
        Command::UpsertRenderRef(entry) => {
            push_group(&mut out, &entry.group_path);
            "UpsertRenderRef"
        }
        Command::RemoveRenderRef(gp) => {
            push_group(&mut out, gp);
            "RemoveRenderRef"
        }
        Command::SetGroupTypeFile { group_path, .. } => {
            push_group(&mut out, group_path);
            "SetGroupTypeFile"
        }
        Command::SetGroupLocked { group_path, .. } => {
            push_group(&mut out, group_path);
            "SetGroupLocked"
        }
        Command::SetGroupLoadState { group_path, .. } => {
            push_group(&mut out, group_path);
            "SetGroupLoadState"
        }
        Command::SetSoloGroup(opt) => {
            if let Some(gp) = opt {
                push_group(&mut out, gp);
            }
            "SetSoloGroup"
        }
        Command::SetSectionPlane(_) => "SetSectionPlane",
        Command::SetLinkedModule { group_path, .. } => {
            push_group(&mut out, group_path);
            "SetLinkedModule"
        }
        Command::ReloadLinkedModuleGroup {
            group_path,
            palette_entries,
            ..
        } => {
            push_group(&mut out, group_path);
            for (idx, _) in palette_entries {
                out.push(CausalEntityId::MaterialSlot(*idx));
            }
            "ReloadLinkedModuleGroup"
        }
        Command::SetGroupPaletteEntry {
            group_path, index, ..
        } => {
            push_group(&mut out, group_path);
            out.push(CausalEntityId::MaterialSlot(*index));
            "SetGroupPaletteEntry"
        }
        Command::SetGroupPalette { group_path, .. } => {
            push_group(&mut out, group_path);
            "SetGroupPalette"
        }
        Command::UpsertStudioScenario(sc) => {
            for gp in sc.group_visibility.keys() {
                push_group(&mut out, gp);
            }
            for gp in sc.group_material_overrides.keys() {
                push_group(&mut out, gp);
            }
            "UpsertStudioScenario"
        }
        Command::RemoveStudioScenario { .. } => "RemoveStudioScenario",
        Command::SetActiveStudioScenario(_) => "SetActiveStudioScenario",
        Command::UpsertScopedRig { group_path, .. } => {
            push_group(&mut out, group_path);
            "UpsertScopedRig"
        }
        Command::RemoveScopedRig { .. } => "RemoveScopedRig",
        Command::SetScopedRigPlayback { .. } => "SetScopedRigPlayback",
        Command::SetScopedRigBoneRotation { bone_id, .. } => {
            out.push(CausalEntityId::Bone(*bone_id));
            "SetScopedRigBoneRotation"
        }
        Command::UpsertMasterSequencerTrack(_) => "UpsertMasterSequencerTrack",
        Command::RemoveMasterSequencerTrack { .. } => "RemoveMasterSequencerTrack",
        Command::SetMasterSequencerPlayback { .. } => "SetMasterSequencerPlayback",
        Command::CreateStudioGroup { group_path, .. } => {
            push_group(&mut out, group_path);
            "CreateStudioGroup"
        }
        Command::ImportModuleGroup {
            group_path,
            palette_entries,
            root_parent,
            ..
        } => {
            push_group(&mut out, group_path);
            if let Some(pid) = root_parent {
                out.push(CausalEntityId::Node(*pid));
            }
            for (idx, _) in palette_entries {
                out.push(CausalEntityId::MaterialSlot(*idx));
            }
            "ImportModuleGroup"
        }
        Command::CreateInStudioChildGroup {
            child_group_path,
            parent_node,
            command,
        } => {
            push_group(&mut out, child_group_path);
            if let Some(pid) = parent_node {
                out.push(CausalEntityId::Node(*pid));
            }
            let (_, inner) = command_affected_entities(command);
            out.extend(inner);
            "CreateInStudioChildGroup"
        }

        // Lighting, decals, environment, lookdev & camera
        Command::SetLightDirection { .. } => "SetLightDirection",
        Command::SetShadingMode(_) => "SetShadingMode",
        Command::SetDraftMode(_) => "SetDraftMode",
        Command::SetLookDevPreset { .. } => "SetLookDevPreset",
        Command::SaveCameraBookmark { .. } => "SaveCameraBookmark",
        Command::DeleteCameraBookmark { .. } => "DeleteCameraBookmark",
        Command::AddReferenceImagePlane { .. } => "AddReferenceImagePlane",
        Command::RemoveReferenceImagePlane { .. } => "RemoveReferenceImagePlane",
        Command::SetNprLookParams { .. } => "SetNprLookParams",
        Command::SetPostProcess(_) => "SetPostProcess",
        Command::SetSumieSettings(_) => "SetSumieSettings",
        Command::SetEnvironmentSettings(_) => "SetEnvironmentSettings",
        Command::SetLightingSettings(_) => "SetLightingSettings",
        Command::AddLightNode { parent, .. } => {
            if let Some(pid) = parent {
                out.push(CausalEntityId::Node(*pid));
            }
            "AddLightNode"
        }
        Command::UpdateLightNode { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "UpdateLightNode"
        }
        Command::AddDecalNode { decal, parent, .. } => {
            if let Some(pid) = parent {
                out.push(CausalEntityId::Node(*pid));
            }
            if let Some(tex) = decal
                .texture_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.push(CausalEntityId::DecalTexture(tex.to_string()));
            }
            "AddDecalNode"
        }
        Command::UpdateDecalNode { node_id, decal } => {
            out.push(CausalEntityId::Node(*node_id));
            if let Some(tex) = decal
                .texture_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.push(CausalEntityId::DecalTexture(tex.to_string()));
            }
            "UpdateDecalNode"
        }
        Command::SetDecalTexture { texture_id, .. } => {
            out.push(CausalEntityId::DecalTexture(texture_id.clone()));
            "SetDecalTexture"
        }

        // Palette
        Command::SetPaletteEntry { index, .. } => {
            out.push(CausalEntityId::MaterialSlot(*index));
            "SetPaletteEntry"
        }
        Command::RemapPaletteIndex { from, to, .. } => {
            out.push(CausalEntityId::MaterialSlot(*from));
            out.push(CausalEntityId::MaterialSlot(*to));
            "RemapPaletteIndex"
        }
        Command::PruneUnusedPalette => "PruneUnusedPalette",

        // Pixel canvas
        Command::CreatePixelCanvas { .. } => "CreatePixelCanvas",
        Command::ResizePixelCanvas { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ResizePixelCanvas"
        }
        Command::DrawPixels { node_id, edits, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            for edit in edits {
                if let Some(idx) = edit.color {
                    out.push(CausalEntityId::MaterialSlot(idx));
                }
            }
            "DrawPixels"
        }
        Command::FloodFillPixels { node_id, color, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            if let Some(idx) = color {
                out.push(CausalEntityId::MaterialSlot(*idx));
            }
            "FloodFillPixels"
        }
        Command::AddPixelLayer { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "AddPixelLayer"
        }
        Command::SetPixelLayerVisible { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetPixelLayerVisible"
        }
        Command::SetPixelLayerOpacity { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetPixelLayerOpacity"
        }
        Command::SetPixelOnionSkin { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetPixelOnionSkin"
        }
        Command::SetPixelOnionSkinSettings { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetPixelOnionSkinSettings"
        }
        Command::DeletePixelLayer { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "DeletePixelLayer"
        }
        Command::RenamePixelLayer { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RenamePixelLayer"
        }
        Command::ReorderPixelLayer { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ReorderPixelLayer"
        }
        Command::MergePixelLayerDown { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "MergePixelLayerDown"
        }
        Command::AddPixelFrame { node_id } => {
            out.push(CausalEntityId::Node(*node_id));
            "AddPixelFrame"
        }
        Command::SetActivePixelFrame { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetActivePixelFrame"
        }
        Command::SetActivePixelLayer { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetActivePixelLayer"
        }
        Command::SetPixelFps { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetPixelFps"
        }
        Command::DeletePixelFrame { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "DeletePixelFrame"
        }
        Command::DuplicatePixelFrame { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "DuplicatePixelFrame"
        }
        Command::ReorderPixelFrame { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ReorderPixelFrame"
        }
        Command::ClearPixelRect { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ClearPixelRect"
        }
        Command::MovePixelRect { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "MovePixelRect"
        }
        Command::FlipPixelRect { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "FlipPixelRect"
        }
        Command::PastePixelClipboard {
            node_id, pixels, ..
        } => {
            out.push(CausalEntityId::Node(*node_id));
            for idx in pixels.iter().flatten() {
                out.push(CausalEntityId::MaterialSlot(*idx));
            }
            "PastePixelClipboard"
        }

        // Voxel volume
        Command::CreateVoxelVolume { .. } => "CreateVoxelVolume",
        Command::ImportVoxelVolume { .. } => "ImportVoxelVolume",
        Command::SetVoxels { node_id, edits } => {
            out.push(CausalEntityId::Node(*node_id));
            for edit in edits {
                if let Some(idx) = edit.color {
                    out.push(CausalEntityId::MaterialSlot(idx));
                }
            }
            "SetVoxels"
        }
        Command::FillVoxelBox { node_id, color, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            if let Some(idx) = color {
                out.push(CausalEntityId::MaterialSlot(*idx));
            }
            "FillVoxelBox"
        }
        Command::ConvertPixelToVoxel { pixel_node_id, .. } => {
            out.push(CausalEntityId::Node(*pixel_node_id));
            "ConvertPixelToVoxel"
        }
        Command::SplitVoxelVolumeByRig { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SplitVoxelVolumeByRig"
        }
        Command::AddVoxelFlipbookFrame { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "AddVoxelFlipbookFrame"
        }
        Command::RemoveVoxelFlipbookFrame { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RemoveVoxelFlipbookFrame"
        }
        Command::SetVoxelFlipbookFrame { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetVoxelFlipbookFrame"
        }
        Command::SetVoxelFlipbookFps { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetVoxelFlipbookFps"
        }

        // Low-Poly mesh creation & editing
        Command::CreatePrimitiveMesh { material, .. } => {
            out.push(CausalEntityId::MaterialSlot(*material));
            "CreatePrimitiveMesh"
        }
        Command::CreateTerrainMesh { .. } => "CreateTerrainMesh",
        Command::CreateCurveTubeMesh { material, .. } => {
            out.push(CausalEntityId::MaterialSlot(*material));
            "CreateCurveTubeMesh"
        }
        Command::CreateSweepMesh { material, .. } => {
            out.push(CausalEntityId::MaterialSlot(*material));
            "CreateSweepMesh"
        }
        Command::ImportLowPolyMesh { .. } => "ImportLowPolyMesh",
        Command::ReplaceLowPolyMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ReplaceLowPolyMesh"
        }
        Command::CreateBillboardMesh { .. } => "CreateBillboardMesh",
        Command::BakeProceduralRibbon { .. } => "BakeProceduralRibbon",
        Command::ConvertVoxelToLowPoly { voxel_node_id, .. } => {
            out.push(CausalEntityId::Node(*voxel_node_id));
            "ConvertVoxelToLowPoly"
        }
        Command::ExtrudeMeshFace { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ExtrudeMeshFace"
        }
        Command::ExtrudeMeshFaces { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ExtrudeMeshFaces"
        }
        Command::InsetMeshFace { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "InsetMeshFace"
        }
        Command::InsetMeshFaces { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "InsetMeshFaces"
        }
        Command::TranslateMeshFace { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "TranslateMeshFace"
        }
        Command::MoveMeshVertices { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "MoveMeshVertices"
        }
        Command::SetMeshVertex { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshVertex"
        }
        Command::SetMeshVerticesBatch { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshVerticesBatch"
        }
        Command::SetMeshFaceMaterials {
            node_id, material, ..
        } => {
            out.push(CausalEntityId::Node(*node_id));
            out.push(CausalEntityId::MaterialSlot(*material));
            "SetMeshFaceMaterials"
        }
        Command::MirrorLowPolyMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "MirrorLowPolyMesh"
        }
        Command::TaperLowPolyMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "TaperLowPolyMesh"
        }
        Command::BendLowPolyMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "BendLowPolyMesh"
        }
        Command::SetMeshOrigin { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshOrigin"
        }
        Command::ApplyMeshTransform { node_id } => {
            out.push(CausalEntityId::Node(*node_id));
            "ApplyMeshTransform"
        }
        Command::WeldMeshVertices { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "WeldMeshVertices"
        }
        Command::FlipMeshNormals { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "FlipMeshNormals"
        }
        Command::RecalculateMeshNormals { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RecalculateMeshNormals"
        }
        Command::JoinLowPolyMeshes {
            target_node_id,
            source_node_ids,
        } => {
            out.push(CausalEntityId::Node(*target_node_id));
            for sid in source_node_ids {
                out.push(CausalEntityId::Node(*sid));
            }
            "JoinLowPolyMeshes"
        }
        Command::SetMeshFaceUvs { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshFaceUvs"
        }
        Command::SetMeshVertexWeights { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshVertexWeights"
        }
        Command::PaintMeshWeights {
            node_id, bone_id, ..
        } => {
            out.push(CausalEntityId::Node(*node_id));
            out.push(CausalEntityId::Bone(*bone_id));
            "PaintMeshWeights"
        }
        Command::ClearMeshVertexWeights { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ClearMeshVertexWeights"
        }
        Command::ProcessMeshSkinWeights { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ProcessMeshSkinWeights"
        }
        Command::AddMorphDelta { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "AddMorphDelta"
        }
        Command::ClearMorphs { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ClearMorphs"
        }
        Command::SetMorphTargetDeltas { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMorphTargetDeltas"
        }
        Command::SetMorphDefaultWeight { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMorphDefaultWeight"
        }
        Command::ApplyProxyCageDeform { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ApplyProxyCageDeform"
        }
        Command::SmoothSubdivideMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SmoothSubdivideMesh"
        }
        Command::BevelMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "BevelMesh"
        }
        Command::DecimateMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "DecimateMesh"
        }
        Command::SetMeshSmoothShading { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshSmoothShading"
        }
        Command::SetMeshMaterial { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshMaterial"
        }
        Command::PaintMeshTexture { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "PaintMeshTexture"
        }
        Command::PaintMeshSpot3D { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "PaintMeshSpot3D"
        }
        Command::PaintMeshLine { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "PaintMeshLine"
        }
        Command::PaintMeshRect { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "PaintMeshRect"
        }
        Command::PaintMeshGradient { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "PaintMeshGradient"
        }
        Command::ProjectMeshUvs { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ProjectMeshUvs"
        }
        Command::AutoUnwrapMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "AutoUnwrapMesh"
        }
        Command::SubdivideMeshFace { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SubdivideMeshFace"
        }
        Command::FillMeshTexture { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "FillMeshTexture"
        }
        Command::ClearMeshTexture { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ClearMeshTexture"
        }
        Command::SetMeshTexture { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshTexture"
        }
        Command::SetMeshNormalMap { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshNormalMap"
        }
        Command::SetMeshAoMap { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshAoMap"
        }
        Command::SetMeshRoughnessMap { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshRoughnessMap"
        }
        Command::SetMeshLightmap { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshLightmap"
        }
        Command::SetMeshNprSlot { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshNprSlot"
        }
        Command::SetMeshUvSeams { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshUvSeams"
        }
        Command::NormalizeMeshTexelDensity { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "NormalizeMeshTexelDensity"
        }
        Command::SculptMeshStroke { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SculptMeshStroke"
        }
        Command::AddMeshPaintLayer { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "AddMeshPaintLayer"
        }
        Command::SetMeshPaintLayer { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshPaintLayer"
        }
        Command::DeleteMeshPaintLayer { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "DeleteMeshPaintLayer"
        }
        Command::SetMeshVertexColors { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshVertexColors"
        }
        Command::ClearMeshVertexColors { node_id } => {
            out.push(CausalEntityId::Node(*node_id));
            "ClearMeshVertexColors"
        }
        Command::SetMeshCreaseEdges { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshCreaseEdges"
        }
        Command::SetMeshProxyNormals { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMeshProxyNormals"
        }
        Command::CleanupMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "CleanupMesh"
        }
        Command::AddMeshModifier { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "AddMeshModifier"
        }
        Command::RemoveMeshModifier { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RemoveMeshModifier"
        }
        Command::MoveMeshModifier { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "MoveMeshModifier"
        }
        Command::ApplyMeshModifiers { node_id } => {
            out.push(CausalEntityId::Node(*node_id));
            "ApplyMeshModifiers"
        }
        Command::ArrayLinearMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ArrayLinearMesh"
        }
        Command::ArrayRadialMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "ArrayRadialMesh"
        }
        Command::LoopCutMesh { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "LoopCutMesh"
        }
        Command::DisplaceMeshNoise { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "DisplaceMeshNoise"
        }
        Command::BooleanLowPolyMesh {
            target_node_id,
            operand_node_id,
            ..
        } => {
            out.push(CausalEntityId::Node(*target_node_id));
            out.push(CausalEntityId::Node(*operand_node_id));
            "BooleanLowPolyMesh"
        }
        Command::BridgeLowPolyMeshes {
            target_node_id,
            other_node_id,
            ..
        } => {
            out.push(CausalEntityId::Node(*target_node_id));
            if let Some(oid) = other_node_id {
                out.push(CausalEntityId::Node(*oid));
            }
            "BridgeLowPolyMeshes"
        }

        // Character rig, bones & animation
        Command::ApplyBipedRig => "ApplyBipedRig",
        Command::ApplyHumanoidRig => "ApplyHumanoidRig",
        Command::SetCharacterRig { rig } => {
            if let Some(r) = rig {
                for b in &r.bones {
                    out.push(CausalEntityId::Bone(b.id));
                }
                for bind in &r.bindings {
                    out.push(CausalEntityId::Node(bind.node_id));
                }
            }
            "SetCharacterRig"
        }
        Command::AddBone { parent, .. } => {
            if let Some(pid) = parent {
                out.push(CausalEntityId::Bone(*pid));
            }
            "AddBone"
        }
        Command::RemoveBone { bone_id } => {
            out.push(CausalEntityId::Bone(*bone_id));
            "RemoveBone"
        }
        Command::RenameBone { bone_id, .. } => {
            out.push(CausalEntityId::Bone(*bone_id));
            "RenameBone"
        }
        Command::ReparentBone { bone_id, parent } => {
            out.push(CausalEntityId::Bone(*bone_id));
            if let Some(pid) = parent {
                out.push(CausalEntityId::Bone(*pid));
            }
            "ReparentBone"
        }
        Command::SetBoneRestPosition { bone_id, .. } => {
            out.push(CausalEntityId::Bone(*bone_id));
            "SetBoneRestPosition"
        }
        Command::SetBoneRestRotation { bone_id, .. } => {
            out.push(CausalEntityId::Bone(*bone_id));
            "SetBoneRestRotation"
        }
        Command::SetBoneRotation { bone_id, .. } => {
            out.push(CausalEntityId::Bone(*bone_id));
            "SetBoneRotation"
        }
        Command::SetBoneTranslation { bone_id, .. } => {
            out.push(CausalEntityId::Bone(*bone_id));
            "SetBoneTranslation"
        }
        Command::SetBoneScale { bone_id, .. } => {
            out.push(CausalEntityId::Bone(*bone_id));
            "SetBoneScale"
        }
        Command::SetBoneProperties { bone_id, .. } => {
            out.push(CausalEntityId::Bone(*bone_id));
            "SetBoneProperties"
        }
        Command::SetChainPole { end_bone_id, .. } => {
            out.push(CausalEntityId::Bone(*end_bone_id));
            "SetChainPole"
        }
        Command::SolveTwoBoneIk {
            root_bone,
            mid_bone,
            end_bone,
            ..
        } => {
            out.push(CausalEntityId::Bone(*root_bone));
            out.push(CausalEntityId::Bone(*mid_bone));
            out.push(CausalEntityId::Bone(*end_bone));
            "SolveTwoBoneIk"
        }
        Command::SolveChainIk { bone_ids, .. } => {
            for bid in bone_ids {
                out.push(CausalEntityId::Bone(*bid));
            }
            "SolveChainIk"
        }
        Command::ApplyFootRoll {
            heel_id,
            ball_id,
            toe_id,
            ..
        } => {
            out.push(CausalEntityId::Bone(*heel_id));
            out.push(CausalEntityId::Bone(*ball_id));
            out.push(CausalEntityId::Bone(*toe_id));
            "ApplyFootRoll"
        }
        Command::BindNodeToBone { node_id, bone_id } => {
            out.push(CausalEntityId::Node(*node_id));
            if let Some(bid) = bone_id {
                out.push(CausalEntityId::Bone(*bid));
            }
            "BindNodeToBone"
        }
        Command::SetNodeBoneMask { node_id, bone_ids } => {
            out.push(CausalEntityId::Node(*node_id));
            if let Some(bids) = bone_ids {
                for bid in bids {
                    out.push(CausalEntityId::Bone(*bid));
                }
            }
            "SetNodeBoneMask"
        }
        Command::SetNodeRigSkinned { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetNodeRigSkinned"
        }
        Command::CreateBoneGrid { bind_node, .. } => {
            if let Some(nid) = bind_node {
                out.push(CausalEntityId::Node(*nid));
            }
            "CreateBoneGrid"
        }
        Command::BakeClothGridAnimation { .. } => "BakeClothGridAnimation",
        Command::ApplyStickGizmoPose { .. } => "ApplyStickGizmoPose",
        Command::ResetCharacterPose => "ResetCharacterPose",
        Command::MirrorRigPose { .. } => "MirrorRigPose",
        Command::SwapRigPoseLR => "SwapRigPoseLR",
        Command::UpsertRigConstraint { .. } => "UpsertRigConstraint",
        Command::RemoveRigConstraint { .. } => "RemoveRigConstraint",
        Command::UpsertRigSocket { .. } => "UpsertRigSocket",
        Command::RemoveRigSocket { .. } => "RemoveRigSocket",
        Command::UpsertBoneGroup { .. } => "UpsertBoneGroup",
        Command::SavePosePreset { .. } => "SavePosePreset",
        Command::ApplyPosePreset { .. } => "ApplyPosePreset",
        Command::DeletePosePreset { .. } => "DeletePosePreset",
        Command::AddAnimationClip { .. } => "AddAnimationClip",
        Command::UpdateAnimationClipMeta { .. } => "UpdateAnimationClipMeta",
        Command::UpsertAnimationClip { .. } => "UpsertAnimationClip",
        Command::ReplaceAnimationClip { .. } => "ReplaceAnimationClip",
        Command::SetActiveAnimationClip { .. } => "SetActiveAnimationClip",
        Command::RemoveAnimationClip { .. } => "RemoveAnimationClip",
        Command::SetAnimationPlaybackTime { .. } => "SetAnimationPlaybackTime",
        Command::SetClipLayers { .. } => "SetClipLayers",
        Command::AddAnimationEvent { .. } => "AddAnimationEvent",
        Command::RemoveAnimationEvent { .. } => "RemoveAnimationEvent",
        Command::RetargetClipFromMixamo { .. } => "RetargetClipFromMixamo",
        Command::SetAnimationKeyframe { bone_id, .. } => {
            out.push(CausalEntityId::Bone(*bone_id));
            "SetAnimationKeyframe"
        }
        Command::RemoveAnimationKeyframe { bone_id, .. } => {
            out.push(CausalEntityId::Bone(*bone_id));
            "RemoveAnimationKeyframe"
        }
        Command::SetMorphWeightKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetMorphWeightKeyframe"
        }
        Command::RemoveMorphWeightKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RemoveMorphWeightKeyframe"
        }
        Command::SetVisibilityKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetVisibilityKeyframe"
        }
        Command::RemoveVisibilityKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RemoveVisibilityKeyframe"
        }
        Command::SetParentSwitchKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetParentSwitchKeyframe"
        }
        Command::RemoveParentSwitchKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RemoveParentSwitchKeyframe"
        }
        Command::SetNodeTransformKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetNodeTransformKeyframe"
        }
        Command::RemoveNodeTransformKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RemoveNodeTransformKeyframe"
        }

        // Standalone scene animation clips
        Command::AddSceneClip { .. } => "AddSceneClip",
        Command::UpdateSceneClipMeta { .. } => "UpdateSceneClipMeta",
        Command::ReplaceSceneClip { .. } => "ReplaceSceneClip",
        Command::RemoveSceneClip { .. } => "RemoveSceneClip",
        Command::SetActiveSceneClip { .. } => "SetActiveSceneClip",
        Command::SetScenePlayback { .. } => "SetScenePlayback",
        Command::SetSceneNodeTransformKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetSceneNodeTransformKeyframe"
        }
        Command::RemoveSceneNodeTransformKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RemoveSceneNodeTransformKeyframe"
        }
        Command::SetSceneVisibilityKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetSceneVisibilityKeyframe"
        }
        Command::RemoveSceneVisibilityKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RemoveSceneVisibilityKeyframe"
        }
        Command::SetSceneMorphWeightKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "SetSceneMorphWeightKeyframe"
        }
        Command::RemoveSceneMorphWeightKeyframe { node_id, .. } => {
            out.push(CausalEntityId::Node(*node_id));
            "RemoveSceneMorphWeightKeyframe"
        }
        Command::SetSceneCameraKeyframe { .. } => "SetSceneCameraKeyframe",
        Command::RemoveSceneCameraKeyframe { .. } => "RemoveSceneCameraKeyframe",
        Command::AddSceneClipEvent { .. } => "AddSceneClipEvent",
        Command::RemoveSceneClipEvent { .. } => "RemoveSceneClipEvent",

        // Transactions
        Command::Transaction(cmds) => {
            for sub in cmds {
                let (_, inner) = command_affected_entities(sub);
                out.extend(inner);
            }
            "Transaction"
        }
    };
    out.sort();
    out.dedup();
    (kind, out)
}

/// Extracts deterministic command lineage from `history`, optionally filtered to entries touching
/// any entity in `filter_entities` (`§2.4` / `IM-11`).
pub fn extract_command_lineage_for_entities(
    history: &HistoryStack,
    filter_entities: Option<&[CausalEntityId]>,
) -> Vec<CausalLineageEntry> {
    let mut entries = Vec::new();
    for (idx, cmd) in history.undo_commands().enumerate() {
        let (kind, entities) = command_affected_entities(cmd);
        if let Some(targets) = filter_entities {
            if !targets.is_empty() && !targets.iter().any(|t| entities.contains(t)) {
                continue;
            }
        }
        entries.push(CausalLineageEntry {
            history_index: idx,
            command_kind: kind.to_string(),
            entities,
        });
    }
    entries
}

/// Extracts deterministic command lineage from `history`, optionally filtered to entries touching
/// `filter_entity` (`§2.4`).
pub fn extract_command_lineage(
    history: &HistoryStack,
    filter_entity: Option<&CausalEntityId>,
) -> Vec<CausalLineageEntry> {
    match filter_entity {
        Some(ent) => extract_command_lineage_for_entities(history, Some(std::slice::from_ref(ent))),
        None => extract_command_lineage_for_entities(history, None),
    }
}
