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
    #[serde(alias = "LowPoly")]
    Poly,
    Character,
}

impl AppMode {
    pub const ALL: [Self; 4] = [Self::Pixel, Self::Voxel, Self::Poly, Self::Character];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pixel => "Pixel",
            Self::Voxel => "Voxel",
            Self::Poly => "Poly",
            Self::Character => "Character",
        }
    }

    /// Returns a tier-aware display label that distinguishes the four polygonal tiers
    /// (`Low-Poly`, `Low-Mid-Poly`, `Mid-Poly`, `Mid-High-Poly`) instead of collapsing
    /// them into `"Poly"` (`PE-01`, `PN1`).
    pub const fn label_for_tier(self, tier: Option<super::GroupTypeFile>) -> &'static str {
        match (self, tier) {
            (Self::Poly, Some(tf)) if tf.is_poly() => tf.label(),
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
    #[serde(alias = "LowPolyMesh")]
    PolyMesh,
    RigRoot,
    Light,
    Decal,
}

impl NodeKind {
    /// Returns a tier-explicit entity kind label for reports and inspection (`PE-01`, `PE-02`, `PN1`).
    /// For polygonal mesh nodes, returns `PolyMesh`, `LowMidPolyMesh`, `MidPolyMesh`,
    /// or `MidHighPolyMesh` according to the owning group's `GroupTypeFile`, falling back to
    /// `"PolyMesh"` when no specific polygonal tier is provided.
    pub const fn entity_label_for_tier(self, tier: Option<super::GroupTypeFile>) -> &'static str {
        match self {
            Self::Group => "Group",
            Self::PixelCanvas => "PixelCanvas",
            Self::VoxelVolume => "VoxelVolume",
            Self::PolyMesh => match tier {
                Some(tf) if tf.is_poly() => tf.mesh_entity_kind(),
                _ => "PolyMesh",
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::GroupTypeFile;

    #[test]
    fn pn1_poly_labels_and_tier_fallbacks() {
        assert_eq!(AppMode::Poly.label(), "Poly");
        assert_eq!(AppMode::Poly.label_for_tier(None), "Poly");
        assert_eq!(
            AppMode::Poly.label_for_tier(Some(GroupTypeFile::LowPoly)),
            "Low-Poly"
        );
        assert_eq!(
            AppMode::Poly.label_for_tier(Some(GroupTypeFile::MidPoly)),
            "Mid-Poly"
        );

        assert_eq!(NodeKind::PolyMesh.entity_label_for_tier(None), "PolyMesh");
        assert_eq!(
            NodeKind::PolyMesh.entity_label_for_tier(Some(GroupTypeFile::Voxel)),
            "PolyMesh"
        );
        assert_eq!(
            NodeKind::PolyMesh.entity_label_for_tier(Some(GroupTypeFile::LowPoly)),
            "LowPolyMesh"
        );
        assert_eq!(
            NodeKind::PolyMesh.entity_label_for_tier(Some(GroupTypeFile::MidHighPoly)),
            "MidHighPolyMesh"
        );
    }
}
