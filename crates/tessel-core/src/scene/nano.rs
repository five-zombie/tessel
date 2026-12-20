use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

/// Nano-Unit: Unique stable identifier for a scene node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NodeId(pub u64);

/// Nano-Unit: Active creative workspace mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum AppMode {
    Pixel,
    #[default]
    Voxel,
    LowPoly,
    Character,
}

impl AppMode {
    pub const ALL: [Self; 4] = [Self::Pixel, Self::Voxel, Self::LowPoly, Self::Character];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pixel => "Pixel",
            Self::Voxel => "Voxel",
            Self::LowPoly => "Low-Poly",
            Self::Character => "Character",
        }
    }

    /// Returns a tier-aware display label that distinguishes the four polygonal tiers
    /// (`Low-Poly`, `Low-Mid-Poly`, `Mid-Poly`, `Mid-High-Poly`) instead of collapsing
    /// them into `"Low-Poly"` (`PE-01`).
    pub const fn label_for_tier(self, tier: Option<super::GroupTypeFile>) -> &'static str {
        match (self, tier) {
            (Self::LowPoly, Some(tf)) if tf.is_poly() => tf.label(),
            _ => self.label(),
        }
    }
}

/// Nano-Unit: Domain kind hosted by a scene node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodeKind {
    Group,
    PixelCanvas,
    VoxelVolume,
    LowPolyMesh,
    RigRoot,
    Light,
    Decal,
}

impl NodeKind {
    /// Returns a tier-explicit entity kind label for reports and inspection (`PE-01`, `PE-02`).
    /// For polygonal mesh nodes, returns `LowPolyMesh`, `LowMidPolyMesh`, `MidPolyMesh`,
    /// or `MidHighPolyMesh` according to the owning group's `GroupTypeFile`.
    pub const fn entity_label_for_tier(self, tier: Option<super::GroupTypeFile>) -> &'static str {
        match self {
            Self::Group => "Group",
            Self::PixelCanvas => "PixelCanvas",
            Self::VoxelVolume => "VoxelVolume",
            Self::LowPolyMesh => match tier {
                Some(tf) if tf.is_poly() => tf.mesh_entity_kind(),
                _ => "LowPolyMesh",
            },
            Self::RigRoot => "RigRoot",
            Self::Light => "Light",
            Self::Decal => "Decal",
        }
    }
}

/// Nano-Unit: Right-Handed Y-Up local transform.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}
