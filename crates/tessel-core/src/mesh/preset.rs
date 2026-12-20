use serde::{Deserialize, Serialize};

use crate::palette::{PaletteEntry, Rgba8};

use super::lowpoly::MeshMaterial;
use super::smart_material::SmartMaterialNoiseKind;

/// Built-in physically-motivated PBR material presets for rapid look-dev (`C3a`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PbrMaterialPreset {
    StoneWeathered,
    Terracotta,
    DarkIron,
    OrganicMatte,
    Water,
}

impl PbrMaterialPreset {
    /// Complete ordered list of all built-in PBR material presets.
    pub const ALL: [Self; 5] = [
        Self::StoneWeathered,
        Self::Terracotta,
        Self::DarkIron,
        Self::OrganicMatte,
        Self::Water,
    ];

    /// Parses a preset identifier case-insensitively (`stone_weathered`, `terracotta`, `dark_iron`, `organic_matte`, `water`).
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = super::normalize_strict_enum_token(raw)?;
        match norm.as_str() {
            "stone_weathered" | "weathered_stone" | "stone" => Some(Self::StoneWeathered),
            "terracotta" | "clay_tile" => Some(Self::Terracotta),
            "dark_iron" | "iron" => Some(Self::DarkIron),
            "organic_matte" | "organic" => Some(Self::OrganicMatte),
            "water" => Some(Self::Water),
            _ => None,
        }
    }

    /// Canonical snake_case identifier matching the MCP JSON schema enum.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StoneWeathered => "stone_weathered",
            Self::Terracotta => "terracotta",
            Self::DarkIron => "dark_iron",
            Self::OrganicMatte => "organic_matte",
            Self::Water => "water",
        }
    }

    /// Human-readable display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::StoneWeathered => "Stone Weathered",
            Self::Terracotta => "Terracotta",
            Self::DarkIron => "Dark Iron",
            Self::OrganicMatte => "Organic Matte",
            Self::Water => "Water",
        }
    }

    /// Default sRGB base albedo color (`Rgba8`).
    pub const fn base_color(self) -> Rgba8 {
        match self {
            Self::StoneWeathered => Rgba8::rgb(138, 134, 126),
            Self::Terracotta => Rgba8::rgb(178, 92, 62),
            Self::DarkIron => Rgba8::rgb(64, 68, 74),
            Self::OrganicMatte => Rgba8::rgb(174, 108, 92),
            Self::Water => Rgba8::rgba(52, 136, 168, 220),
        }
    }

    /// Recommended procedural noise kind when pairing this preset with Smart Material generation.
    pub const fn recommended_noise_kind(self) -> SmartMaterialNoiseKind {
        match self {
            Self::StoneWeathered => SmartMaterialNoiseKind::StoneGrain,
            Self::Terracotta => SmartMaterialNoiseKind::Plaster,
            Self::DarkIron => SmartMaterialNoiseKind::StoneGrain,
            Self::OrganicMatte => SmartMaterialNoiseKind::OrganicMuscle,
            Self::Water => SmartMaterialNoiseKind::None,
        }
    }

    /// Recommended auto-normal/bump strength for Smart Material baking (`0.0` disables bump).
    pub const fn recommended_bump_strength(self) -> f32 {
        match self {
            Self::StoneWeathered => 0.85,
            Self::Terracotta => 0.55,
            Self::DarkIron => 0.45,
            Self::OrganicMatte => 0.65,
            Self::Water => 0.0,
        }
    }

    /// Constructs a [`PaletteEntry`] pre-populated with this preset's color and physical PBR properties.
    pub fn to_palette_entry(self, custom_name: Option<String>) -> PaletteEntry {
        let name = custom_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.label().to_string());
        let mut entry = PaletteEntry::matte(name, self.base_color());
        match self {
            Self::StoneWeathered => {
                entry.roughness = 0.90;
                entry.metallic = 0.0;
                entry.ior = 1.50;
            }
            Self::Terracotta => {
                entry.roughness = 0.82;
                entry.metallic = 0.0;
                entry.ior = 1.52;
            }
            Self::DarkIron => {
                entry.roughness = 0.42;
                entry.metallic = 0.88;
                entry.ior = 1.50;
            }
            Self::OrganicMatte => {
                entry.roughness = 0.76;
                entry.metallic = 0.0;
                entry.ior = 1.42;
                entry.wrap_sss_strength = 0.35;
                entry.sss_tint = [0.95, 0.35, 0.22];
            }
            Self::Water => {
                entry.roughness = 0.08;
                entry.metallic = 0.0;
                entry.transmission = 0.82;
                entry.ior = 1.333;
            }
        }
        entry
    }

    /// Applies this preset's physical PBR, optical, and wrap/SSS fields onto an existing [`PaletteEntry`]
    /// while preserving its `name` and base `color`.
    pub fn apply_to_palette_entry(self, entry: &mut PaletteEntry) {
        let template = self.to_palette_entry(None);
        entry.roughness = template.roughness;
        entry.metallic = template.metallic;
        entry.emissive = template.emissive;
        entry.transmission = template.transmission;
        entry.ior = template.ior;
        entry.wrap_sss_strength = template.wrap_sss_strength;
        entry.sss_tint = template.sss_tint;
    }

    /// Applies this preset's physical PBR, optical, and wrap/SSS properties onto `mat`
    /// while preserving shadow/culling/triplanar flags already configured on the mesh.
    pub fn apply_to_mesh_material(self, mat: &mut MeshMaterial) {
        let template = self.to_palette_entry(None);
        mat.metallic = template.metallic;
        mat.roughness = template.roughness;
        mat.emissive = [0.0, 0.0, 0.0];
        mat.emissive_intensity = 1.0;
        mat.transmission = template.transmission;
        mat.ior = template.ior;
        mat.wrap_sss_strength = template.wrap_sss_strength;
        mat.sss_tint = template.sss_tint;
    }

    /// Builds a fresh [`MeshMaterial`] configured with this preset.
    pub fn to_mesh_material(self) -> MeshMaterial {
        let mut mat = MeshMaterial::default();
        self.apply_to_mesh_material(&mut mat);
        mat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbr_presets_roundtrip_parse_and_physical_bounds() {
        for preset in PbrMaterialPreset::ALL {
            assert_eq!(PbrMaterialPreset::parse(preset.as_str()), Some(preset));
            let entry = preset.to_palette_entry(None);
            assert!((0.05..=1.0).contains(&entry.roughness));
            assert!((0.0..=1.0).contains(&entry.metallic));
            assert!((0.0..=1.0).contains(&entry.transmission));
            assert!((1.0..=2.5).contains(&entry.ior));
            assert!((0.0..=1.0).contains(&entry.wrap_sss_strength));

            let mat = preset.to_mesh_material();
            assert!((mat.roughness - entry.roughness).abs() < 1e-6);
            assert!((mat.metallic - entry.metallic).abs() < 1e-6);
            assert!((mat.transmission - entry.transmission).abs() < 1e-6);
            assert!((mat.ior - entry.ior).abs() < 1e-6);
        }

        let iron = PbrMaterialPreset::DarkIron.to_mesh_material();
        assert!(iron.metallic >= 0.8 && iron.roughness <= 0.5);
        let water = PbrMaterialPreset::Water.to_mesh_material();
        assert!(
            water.transmission >= 0.7
                && water.roughness <= 0.15
                && (water.ior - 1.333).abs() < 0.01
        );
        let organic = PbrMaterialPreset::OrganicMatte.to_mesh_material();
        assert!(organic.wrap_sss_strength > 0.2);
    }
}
