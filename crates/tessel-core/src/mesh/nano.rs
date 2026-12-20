use serde::{Deserialize, Serialize};

/// Nano-Unit: Index into `LowPolyMesh::vertices`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct VertexId(pub usize);

/// Nano-Unit: Canonical undirected mesh edge `(min(a, b), max(a, b))` indexing `LowPolyMesh::vertices` (`UX3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EdgeId(pub usize, pub usize);

impl EdgeId {
    #[inline]
    pub const fn new(a: usize, b: usize) -> Self {
        if a <= b {
            Self(a, b)
        } else {
            Self(b, a)
        }
    }

    #[inline]
    pub const fn vertices(self) -> (usize, usize) {
        (self.0, self.1)
    }
}

/// Nano-Unit: Index into `LowPolyMesh::faces`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FaceId(pub usize);

/// Nano-Unit: Low-Poly viewport interaction mode separating whole-object transforms
/// from sub-element geometry editing (`UX3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshEditMode {
    #[default]
    Object,
    Edit,
}

impl MeshEditMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Object => "Object",
            Self::Edit => "Edit",
        }
    }
}

/// Nano-Unit: Active sub-element granularity inside Low-Poly Edit Mode (`UX3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubElementMode {
    Vertex,
    Edge,
    #[default]
    Face,
}

impl SubElementMode {
    pub const ALL: [Self; 3] = [Self::Vertex, Self::Edge, Self::Face];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Vertex => "Vertex",
            Self::Edge => "Edge",
            Self::Face => "Face",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Vertex => "Vtx",
            Self::Edge => "Edge",
            Self::Face => "Face",
        }
    }
}

/// Nano-Unit: Built-in starter low-poly primitives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PrimitiveKind {
    Cube,
    Plane,
    Cylinder,
    Cone,
    Sphere,
    Torus,
    Capsule,
}

impl PrimitiveKind {
    pub const ALL: [Self; 7] = [
        Self::Cube,
        Self::Plane,
        Self::Cylinder,
        Self::Cone,
        Self::Sphere,
        Self::Torus,
        Self::Capsule,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Cube => "Cube",
            Self::Plane => "Plane",
            Self::Cylinder => "Cylinder",
            Self::Cone => "Cone",
            Self::Sphere => "Sphere",
            Self::Torus => "Torus",
            Self::Capsule => "Capsule",
        }
    }
}

/// Nano-Unit: Vertical pivot anchor for generated low-poly primitives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimitiveAnchor {
    /// Base sits at `y = 0`, mesh extends upward (`y in [0, height]`). Default.
    #[default]
    Bottom,
    /// Bounding-box center sits at `y = 0` (`y in [-height/2, +height/2]`).
    Center,
    /// Top sits at `y = 0`, mesh hangs downward (`y in [-height, 0]`).
    Top,
}

impl PrimitiveAnchor {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Center => "center",
            Self::Top => "top",
        }
    }
}
