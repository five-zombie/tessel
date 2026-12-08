use std::collections::BTreeSet;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use super::lowpoly::LowPolyMesh;
use super::nano::{EdgeId, FaceId, SubElementMode, VertexId};

/// Collects all unique canonical undirected edges belonging to valid faces of `mesh` (`UX3`).
pub fn mesh_unique_edges(mesh: &LowPolyMesh) -> Vec<EdgeId> {
    let vlen = mesh.vertices.len();
    let mut set = BTreeSet::new();
    for face in &mesh.faces {
        let n = face.vertices.len();
        if n < 2 {
            continue;
        }
        for i in 0..n {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % n];
            if a != b && a < vlen && b < vlen {
                set.insert(EdgeId::new(a, b));
            }
        }
    }
    set.into_iter().collect()
}

/// Sub-Unit: Multi-selection state for Low-Poly Edit Mode (`Vertex`, `Edge`, `Face`) (`UX3`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MeshSelection {
    #[serde(default)]
    pub vertices: BTreeSet<VertexId>,
    #[serde(default)]
    pub edges: BTreeSet<EdgeId>,
    #[serde(default)]
    pub faces: BTreeSet<FaceId>,
    #[serde(default)]
    pub active_face: Option<FaceId>,
}

impl MeshSelection {
    pub fn is_empty(&self) -> bool {
        self.vertices.is_empty() && self.edges.is_empty() && self.faces.is_empty()
    }

    pub fn is_empty_for_mode(&self, mode: SubElementMode) -> bool {
        self.count_for_mode(mode) == 0
    }

    pub fn count_for_mode(&self, mode: SubElementMode) -> usize {
        match mode {
            SubElementMode::Vertex => self.vertices.len(),
            SubElementMode::Edge => self.edges.len(),
            SubElementMode::Face => self.faces.len(),
        }
    }

    pub fn clear(&mut self) {
        self.vertices.clear();
        self.edges.clear();
        self.faces.clear();
        self.active_face = None;
    }

    /// Selects a single vertex (`additive == false`) or toggles membership (`additive == true`, `Shift+Click`).
    pub fn select_vertex(&mut self, vertex: VertexId, additive: bool) {
        self.edges.clear();
        self.faces.clear();
        self.active_face = None;
        if additive {
            if !self.vertices.remove(&vertex) {
                self.vertices.insert(vertex);
            }
        } else {
            self.vertices.clear();
            self.vertices.insert(vertex);
        }
    }

    /// Selects a single edge (`additive == false`) or toggles membership (`additive == true`, `Shift+Click`).
    pub fn select_edge(&mut self, edge: EdgeId, additive: bool) {
        let canonical = EdgeId::new(edge.0, edge.1);
        self.vertices.clear();
        self.faces.clear();
        self.active_face = None;
        if additive {
            if !self.edges.remove(&canonical) {
                self.edges.insert(canonical);
            }
        } else {
            self.edges.clear();
            self.edges.insert(canonical);
        }
    }

    /// Selects a single face (`additive == false`) or toggles membership (`additive == true`, `Shift+Click`).
    pub fn select_face(&mut self, face: FaceId, additive: bool) {
        self.vertices.clear();
        self.edges.clear();
        if additive {
            if self.faces.remove(&face) {
                if self.active_face == Some(face) {
                    self.active_face = self.faces.iter().next_back().copied();
                }
            } else {
                self.faces.insert(face);
                self.active_face = Some(face);
            }
        } else {
            self.faces.clear();
            self.faces.insert(face);
            self.active_face = Some(face);
        }
    }

    /// Replaces face selection with `face` (or clears all face selections when `None`).
    pub fn set_single_face(&mut self, face: Option<FaceId>) {
        self.faces.clear();
        self.active_face = face;
        if let Some(f) = face {
            self.faces.insert(f);
        }
    }

    /// Selects every valid sub-element of `mesh` for the active `mode`.
    pub fn select_all_for_mode(&mut self, mesh: &LowPolyMesh, mode: SubElementMode) {
        self.clear();
        match mode {
            SubElementMode::Vertex => {
                for vi in 0..mesh.vertices.len() {
                    self.vertices.insert(VertexId(vi));
                }
            }
            SubElementMode::Edge => {
                for edge in mesh_unique_edges(mesh) {
                    self.edges.insert(edge);
                }
            }
            SubElementMode::Face => {
                for fi in 0..mesh.faces.len() {
                    self.faces.insert(FaceId(fi));
                }
                self.active_face = mesh.faces.len().checked_sub(1).map(|_| FaceId(0));
            }
        }
    }

    /// Returns `true` when every valid sub-element of `mesh` for `mode` is currently selected.
    pub fn is_all_selected_for_mode(&self, mesh: &LowPolyMesh, mode: SubElementMode) -> bool {
        match mode {
            SubElementMode::Vertex => {
                !mesh.vertices.is_empty() && self.vertices.len() >= mesh.vertices.len()
            }
            SubElementMode::Edge => {
                let all_edges = mesh_unique_edges(mesh);
                !all_edges.is_empty() && all_edges.iter().all(|e| self.edges.contains(e))
            }
            SubElementMode::Face => !mesh.faces.is_empty() && self.faces.len() >= mesh.faces.len(),
        }
    }

    /// Converts the active sub-element selection when switching between `Vertex`, `Edge`, and `Face` modes.
    pub fn convert_mode(&mut self, mesh: &LowPolyMesh, from: SubElementMode, to: SubElementMode) {
        if from == to {
            return;
        }
        let vlen = mesh.vertices.len();
        let mut next_vertices = BTreeSet::new();
        let mut next_edges = BTreeSet::new();
        let mut next_faces = BTreeSet::new();

        match (from, to) {
            (SubElementMode::Face, SubElementMode::Vertex) => {
                for &fid in &self.faces {
                    if let Some(face) = mesh.faces.get(fid.0) {
                        for &vi in &face.vertices {
                            if vi < vlen {
                                next_vertices.insert(VertexId(vi));
                            }
                        }
                    }
                }
            }
            (SubElementMode::Face, SubElementMode::Edge) => {
                for &fid in &self.faces {
                    if let Some(face) = mesh.faces.get(fid.0) {
                        let n = face.vertices.len();
                        for i in 0..n {
                            let a = face.vertices[i];
                            let b = face.vertices[(i + 1) % n];
                            if a != b && a < vlen && b < vlen {
                                next_edges.insert(EdgeId::new(a, b));
                            }
                        }
                    }
                }
            }
            (SubElementMode::Edge, SubElementMode::Vertex) => {
                for &edge in &self.edges {
                    if edge.0 < vlen {
                        next_vertices.insert(VertexId(edge.0));
                    }
                    if edge.1 < vlen {
                        next_vertices.insert(VertexId(edge.1));
                    }
                }
            }
            (SubElementMode::Edge, SubElementMode::Face) => {
                for (fi, face) in mesh.faces.iter().enumerate() {
                    let n = face.vertices.len();
                    if n < 3 {
                        continue;
                    }
                    let all_edges_selected = (0..n).all(|i| {
                        let a = face.vertices[i];
                        let b = face.vertices[(i + 1) % n];
                        a != b && self.edges.contains(&EdgeId::new(a, b))
                    });
                    if all_edges_selected {
                        next_faces.insert(FaceId(fi));
                    }
                }
            }
            (SubElementMode::Vertex, SubElementMode::Edge) => {
                for edge in mesh_unique_edges(mesh) {
                    if self.vertices.contains(&VertexId(edge.0))
                        && self.vertices.contains(&VertexId(edge.1))
                    {
                        next_edges.insert(edge);
                    }
                }
            }
            (SubElementMode::Vertex, SubElementMode::Face) => {
                for (fi, face) in mesh.faces.iter().enumerate() {
                    if face.vertices.len() >= 3
                        && face
                            .vertices
                            .iter()
                            .all(|&vi| self.vertices.contains(&VertexId(vi)))
                    {
                        next_faces.insert(FaceId(fi));
                    }
                }
            }
            _ => {}
        }

        self.vertices = next_vertices;
        self.edges = next_edges;
        self.faces = next_faces;
        self.active_face = self.faces.iter().next_back().copied();
    }

    /// Removes out-of-bounds vertex, edge, and face indices after topology edits or Undo/Redo.
    pub fn prune_for_mesh(&mut self, mesh: &LowPolyMesh) {
        let vlen = mesh.vertices.len();
        let flen = mesh.faces.len();
        self.vertices.retain(|v| v.0 < vlen);
        self.faces.retain(|f| f.0 < flen);
        if !self.edges.is_empty() {
            let valid_edges: BTreeSet<EdgeId> = mesh_unique_edges(mesh).into_iter().collect();
            self.edges
                .retain(|e| valid_edges.contains(&EdgeId::new(e.0, e.1)));
        }
        if let Some(af) = self.active_face {
            if af.0 >= flen || !self.faces.contains(&af) {
                self.active_face = self.faces.iter().next_back().copied();
            }
        } else if !self.faces.is_empty() {
            self.active_face = self.faces.iter().next_back().copied();
        }
    }

    /// Resolves all valid, deduplicated, deterministically sorted `LowPolyMesh::vertices` indices
    /// driven by the current selection under `mode`.
    pub fn resolved_vertex_indices(&self, mesh: &LowPolyMesh, mode: SubElementMode) -> Vec<usize> {
        let vlen = mesh.vertices.len();
        let mut out = BTreeSet::new();
        match mode {
            SubElementMode::Vertex => {
                for &v in &self.vertices {
                    if v.0 < vlen {
                        out.insert(v.0);
                    }
                }
            }
            SubElementMode::Edge => {
                for &e in &self.edges {
                    if e.0 < vlen && e.1 < vlen && e.0 != e.1 {
                        out.insert(e.0);
                        out.insert(e.1);
                    }
                }
            }
            SubElementMode::Face => {
                for &fid in &self.faces {
                    if let Some(face) = mesh.faces.get(fid.0) {
                        for &vi in &face.vertices {
                            if vi < vlen {
                                out.insert(vi);
                            }
                        }
                    }
                }
            }
        }
        out.into_iter().collect()
    }

    /// Returns all valid selected faces in deterministic order.
    pub fn resolved_faces(&self, mesh: &LowPolyMesh) -> Vec<FaceId> {
        let flen = mesh.faces.len();
        self.faces.iter().copied().filter(|f| f.0 < flen).collect()
    }

    /// Returns all valid selected canonical edges in deterministic order.
    pub fn resolved_edges(&self, mesh: &LowPolyMesh) -> Vec<EdgeId> {
        let vlen = mesh.vertices.len();
        self.edges
            .iter()
            .copied()
            .filter(|e| e.0 < vlen && e.1 < vlen && e.0 != e.1)
            .collect()
    }

    /// Computes the local-space centroid of the selected sub-elements under `mode`.
    pub fn local_centroid(&self, mesh: &LowPolyMesh, mode: SubElementMode) -> Option<Vec3> {
        let verts = self.resolved_vertex_indices(mesh, mode);
        if verts.is_empty() {
            return None;
        }
        let mut sum = Vec3::ZERO;
        let mut count = 0usize;
        for vi in verts {
            let p = mesh.vertices[vi];
            if p.is_finite() {
                sum += p;
                count += 1;
            }
        }
        if count == 0 {
            return None;
        }
        let centroid = sum / (count as f32);
        centroid.is_finite().then_some(centroid)
    }

    /// Computes the local-space AABB `(min, max)` of the selected sub-elements under `mode`.
    pub fn local_bounds(&self, mesh: &LowPolyMesh, mode: SubElementMode) -> Option<(Vec3, Vec3)> {
        let verts = self.resolved_vertex_indices(mesh, mode);
        if verts.is_empty() {
            return None;
        }
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for vi in verts {
            let p = mesh.vertices[vi];
            if p.is_finite() {
                min = min.min(p);
                max = max.max(p);
            }
        }
        (min.is_finite() && max.is_finite()).then_some((min, max))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    #[test]
    fn ux3_mesh_selection_multi_select_toggle_and_mode_conversion() {
        let cube = create_primitive(PrimitiveKind::Cube, 2.0, PaletteIndex::DEFAULT_ACTIVE);
        assert_eq!(mesh_unique_edges(&cube).len(), 12);

        let mut sel = MeshSelection::default();
        // Single & Shift+Click multi-select + toggle off for vertices.
        sel.select_vertex(VertexId(0), false);
        sel.select_vertex(VertexId(1), true);
        sel.select_vertex(VertexId(2), true);
        assert_eq!(sel.vertices.len(), 3);
        sel.select_vertex(VertexId(1), true);
        assert_eq!(sel.vertices.len(), 2);
        assert!(!sel.vertices.contains(&VertexId(1)));

        // Face multi-select -> convert to Edge -> convert to Vertex -> convert back to Face.
        sel.select_face(FaceId(0), false);
        sel.select_face(FaceId(1), true);
        assert_eq!(sel.faces.len(), 2);
        assert_eq!(sel.active_face, Some(FaceId(1)));

        sel.convert_mode(&cube, SubElementMode::Face, SubElementMode::Edge);
        assert!(sel.faces.is_empty());
        assert!(!sel.edges.is_empty());

        sel.convert_mode(&cube, SubElementMode::Edge, SubElementMode::Vertex);
        assert!(sel.edges.is_empty());
        let resolved_v = sel.resolved_vertex_indices(&cube, SubElementMode::Vertex);
        assert!(resolved_v.len() >= 4);

        // Converting back to Face recovers all faces whose corners are all selected.
        sel.convert_mode(&cube, SubElementMode::Vertex, SubElementMode::Face);
        assert!(sel.faces.contains(&FaceId(0)));
        assert!(sel.faces.contains(&FaceId(1)));

        // Centroid of single face matches average of its 4 vertices.
        sel.select_face(FaceId(0), false);
        let centroid = sel.local_centroid(&cube, SubElementMode::Face).unwrap();
        let expected: Vec3 = cube.faces[0]
            .vertices
            .iter()
            .map(|&vi| cube.vertices[vi])
            .sum::<Vec3>()
            / cube.faces[0].vertices.len() as f32;
        assert!((centroid - expected).length() < 1e-5);

        // Pruning drops out-of-bounds indices safely.
        sel.faces.insert(FaceId(999));
        sel.vertices.insert(VertexId(999));
        sel.edges.insert(EdgeId::new(0, 999));
        sel.prune_for_mesh(&cube);
        assert!(!sel.faces.contains(&FaceId(999)));
        assert!(!sel.vertices.contains(&VertexId(999)));
        assert!(!sel.edges.contains(&EdgeId::new(0, 999)));
    }
}
