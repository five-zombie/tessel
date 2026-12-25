//! Non-destructive Studio Scenarios / Variants (`TS4`, Issue #23).
//!
//! Single Responsibility:
//! - Define named non-destructive visual/lighting/visibility/material overlays (`Day`, `Sunset`,
//!   `Night`, `Rain`, `Damaged`, `Layout_A`, custom) stored in `SceneState::studio_scenarios`.
//! - Switching `active_scenario` NEVER duplicates geometry or clobbers base `node.visible` /
//!   `node_material_overrides` / base `lighting`, so switching scenarios is O(1), undoable, and
//!   safe even inside strict read-only `View Renderer` review mode.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::scene::{
    EnvironmentSettings, GroupPath, LightingSettings, NodeMaterialOverride, PostProcessSettings,
    SkyPreset, ViewportBackgroundMode,
};

/// Maximum number of named Studio Scenarios persisted per scene (`TS4`).
pub const MAX_STUDIO_SCENARIOS: usize = 32;

/// Named non-destructive lighting, sky/environment, post-process, group visibility, and group
/// material override preset (`TS4`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioScenario {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_azimuth: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_elevation: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighting: Option<LightingSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<EnvironmentSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_process: Option<PostProcessSettings>,
    /// Non-destructive visibility overrides keyed by `MainGroup` or `ChildGroup` path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub group_visibility: BTreeMap<GroupPath, bool>,
    /// Non-destructive tint/roughness/SSS/dissolve overrides keyed by `MainGroup` or `ChildGroup`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub group_material_overrides: BTreeMap<GroupPath, NodeMaterialOverride>,
}

impl StudioScenario {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            light_azimuth: None,
            light_elevation: None,
            lighting: None,
            environment: None,
            post_process: None,
            group_visibility: BTreeMap::new(),
            group_material_overrides: BTreeMap::new(),
        }
    }

    /// Returns a curated built-in scenario preset (`day`, `sunset`, `night`, `rain`) with coherent
    /// directional light, sky/IBL environment, and atmospheric fog/bloom defaults.
    pub fn preset(raw_name: &str) -> Option<Self> {
        let key = raw_name.trim().to_ascii_lowercase();
        match key.as_str() {
            "day" | "daylight" => Some(Self {
                name: "Day".into(),
                light_azimuth: Some(42.0_f32.to_radians()),
                light_elevation: Some(56.0_f32.to_radians()),
                lighting: Some(LightingSettings {
                    shadow_strength: 0.55,
                    key_light_color: [1.0, 0.98, 0.94],
                    key_intensity: 1.15,
                    ambient_intensity: 1.0,
                    fill_intensity: 0.30,
                    rim_intensity: 0.14,
                }),
                environment: Some(EnvironmentSettings {
                    background_mode: ViewportBackgroundMode::Sky,
                    sky_preset: SkyPreset::Daylight,
                    ibl_enabled: true,
                    ibl_intensity: 0.55,
                    ..EnvironmentSettings::default()
                }),
                post_process: Some(PostProcessSettings {
                    exposure: 1.0,
                    aces_enabled: true,
                    fog_enabled: false,
                    ..PostProcessSettings::default()
                }),
                group_visibility: BTreeMap::new(),
                group_material_overrides: BTreeMap::new(),
            }),
            "sunset" | "dusk" => Some(Self {
                name: "Sunset".into(),
                light_azimuth: Some(25.0_f32.to_radians()),
                light_elevation: Some(18.0_f32.to_radians()),
                lighting: Some(LightingSettings {
                    shadow_strength: 0.68,
                    key_light_color: [1.0, 0.62, 0.36],
                    key_intensity: 1.25,
                    ambient_intensity: 0.72,
                    fill_intensity: 0.24,
                    rim_intensity: 0.32,
                }),
                environment: Some(EnvironmentSettings {
                    background_mode: ViewportBackgroundMode::Sky,
                    sky_preset: SkyPreset::Sunset,
                    sky_sun_glow: 0.85,
                    ibl_enabled: true,
                    ibl_intensity: 0.48,
                    ..EnvironmentSettings::default()
                }),
                post_process: Some(PostProcessSettings {
                    bloom_enabled: true,
                    bloom_intensity: 0.30,
                    exposure: 1.02,
                    aces_enabled: true,
                    fog_enabled: true,
                    fog_color: [0.34, 0.20, 0.16],
                    fog_density: 0.014,
                    fog_start: 18.0,
                    ..PostProcessSettings::default()
                }),
                group_visibility: BTreeMap::new(),
                group_material_overrides: BTreeMap::new(),
            }),
            "night" | "midnight" => Some(Self {
                name: "Night".into(),
                light_azimuth: Some(-35.0_f32.to_radians()),
                light_elevation: Some(34.0_f32.to_radians()),
                lighting: Some(LightingSettings {
                    shadow_strength: 0.78,
                    key_light_color: [0.58, 0.72, 1.0],
                    key_intensity: 0.42,
                    ambient_intensity: 0.35,
                    fill_intensity: 0.15,
                    rim_intensity: 0.28,
                }),
                environment: Some(EnvironmentSettings {
                    background_mode: ViewportBackgroundMode::Sky,
                    sky_preset: SkyPreset::Night,
                    sky_sun_glow: 0.15,
                    ibl_enabled: true,
                    ibl_intensity: 0.22,
                    ..EnvironmentSettings::default()
                }),
                post_process: Some(PostProcessSettings {
                    bloom_enabled: true,
                    bloom_threshold: 0.9,
                    bloom_intensity: 0.45,
                    exposure: 0.92,
                    aces_enabled: true,
                    fog_enabled: true,
                    fog_color: [0.04, 0.06, 0.12],
                    fog_density: 0.022,
                    fog_start: 12.0,
                    ..PostProcessSettings::default()
                }),
                group_visibility: BTreeMap::new(),
                group_material_overrides: BTreeMap::new(),
            }),
            "rain" | "overcast" => Some(Self {
                name: "Rain".into(),
                light_azimuth: Some(60.0_f32.to_radians()),
                light_elevation: Some(48.0_f32.to_radians()),
                lighting: Some(LightingSettings {
                    shadow_strength: 0.30,
                    key_light_color: [0.76, 0.82, 0.90],
                    key_intensity: 0.70,
                    ambient_intensity: 0.88,
                    fill_intensity: 0.40,
                    rim_intensity: 0.18,
                }),
                environment: Some(EnvironmentSettings {
                    background_mode: ViewportBackgroundMode::Gradient,
                    background_color: [0.22, 0.26, 0.32],
                    background_secondary_color: [0.12, 0.15, 0.20],
                    ibl_enabled: true,
                    ibl_intensity: 0.42,
                    ..EnvironmentSettings::default()
                }),
                post_process: Some(PostProcessSettings {
                    exposure: 0.94,
                    aces_enabled: true,
                    fog_enabled: true,
                    fog_color: [0.18, 0.22, 0.28],
                    fog_density: 0.032,
                    fog_start: 8.0,
                    saturation: 0.82,
                    ..PostProcessSettings::default()
                }),
                group_visibility: BTreeMap::new(),
                group_material_overrides: BTreeMap::new(),
            }),
            _ => None,
        }
    }

    pub fn validated(mut self) -> Result<Self, CoreError> {
        let trimmed = self.name.trim();
        if trimmed.is_empty()
            || trimmed.chars().count() > 64
            || self.name.chars().any(char::is_control)
        {
            return Err(CoreError::InvalidGroupPath(format!(
                "invalid studio scenario name '{}'",
                self.name
            )));
        }
        self.name = trimmed.to_string();
        if let Some(az) = self.light_azimuth {
            if !az.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
        }
        if let Some(el) = self.light_elevation {
            if !el.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            self.light_elevation = Some(el.clamp(0.05, 1.52));
        }
        if let Some(l) = self.lighting {
            self.lighting = Some(l.validated()?);
        }
        if let Some(e) = self.environment {
            self.environment = Some(e.validated()?);
        }
        if let Some(p) = self.post_process {
            self.post_process = Some(p.validated()?);
        }
        for ov in self.group_material_overrides.values_mut() {
            *ov = ov.validated()?;
        }
        Ok(self)
    }
}

/// Container persisted on `SceneState` holding named [`StudioScenario`] overlays and the currently
/// active non-destructive scenario name (`TS4`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StudioScenarioState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_scenario: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub scenarios: BTreeMap<String, StudioScenario>,
}

impl StudioScenarioState {
    pub fn is_empty(&self) -> bool {
        self.active_scenario.is_none() && self.scenarios.is_empty()
    }

    pub fn active(&self) -> Option<&StudioScenario> {
        self.active_scenario
            .as_deref()
            .and_then(|name| self.scenarios.get(name))
    }

    pub fn validated(mut self) -> Result<Self, CoreError> {
        if self.scenarios.len() > MAX_STUDIO_SCENARIOS {
            return Err(CoreError::OutOfBounds);
        }
        let mut clean = BTreeMap::new();
        for (_, sc) in self.scenarios {
            let v = sc.validated()?;
            clean.insert(v.name.clone(), v);
        }
        self.scenarios = clean;
        if let Some(ref active) = self.active_scenario {
            if !self.scenarios.contains_key(active) {
                self.active_scenario = None;
            }
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, HistoryStack};
    use crate::mesh::PrimitiveKind;
    use crate::palette::{PaletteEntry, PaletteIndex, Rgba8};
    use crate::scene::{GroupPath, GroupTypeFile, SceneState, Transform};

    #[test]
    fn ts4_group_palette_namespacing_supports_over_255_distinct_colors_and_scenario_overlays() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetStudioWorkspace(true))
            .unwrap();

        let main_a = GroupPath::studio_group("zone_a").unwrap();
        let child_a = main_a.join("props").unwrap();
        let main_b = GroupPath::studio_group("zone_b").unwrap();
        let child_b = main_b.join("props").unwrap();
        for (gp, name) in [
            (&main_a, "ZoneA"),
            (&child_a, "PropsA"),
            (&main_b, "ZoneB"),
            (&child_b, "PropsB"),
        ] {
            history
                .execute(
                    &mut scene,
                    Command::CreateStudioGroup {
                        group_path: gp.clone(),
                        name: name.into(),
                        type_file: GroupTypeFile::LowPoly,
                        transform: Transform::default(),
                    },
                )
                .unwrap();
        }

        // Populate 200 distinct colors in MainGroup A and 200 different distinct colors in MainGroup B
        // using overlapping slot indices 1..=200 -> 400 total distinct colors with ZERO collision!
        let mut pal_a = crate::palette::Palette::new();
        let mut pal_b = crate::palette::Palette::new();
        for raw in 1u8..=200 {
            let idx = PaletteIndex::new(raw).unwrap();
            pal_a.set(
                idx,
                PaletteEntry::matte(format!("A_{raw}"), Rgba8::rgb(raw, 20, 40)),
            );
            pal_b.set(
                idx,
                PaletteEntry::matte(format!("B_{raw}"), Rgba8::rgb(40, 20, raw)),
            );
        }
        history
            .execute(
                &mut scene,
                Command::SetGroupPalette {
                    group_path: main_a.clone(),
                    palette: Some(pal_a),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetGroupPalette {
                    group_path: main_b.clone(),
                    palette: Some(pal_b),
                },
            )
            .unwrap();

        history
            .execute(
                &mut scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: child_a.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "BoxA".into(),
                        kind: PrimitiveKind::Cube,
                        size: 1.0,
                        material: PaletteIndex::new(150).unwrap(),
                    }),
                },
            )
            .unwrap();
        let box_a = scene.selected_node.unwrap();

        history
            .execute(
                &mut scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: child_b.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "BoxB".into(),
                        kind: PrimitiveKind::Cube,
                        size: 1.0,
                        material: PaletteIndex::new(150).unwrap(),
                    }),
                },
            )
            .unwrap();
        let box_b = scene.selected_node.unwrap();

        let slot150 = PaletteIndex::new(150).unwrap();
        assert_eq!(
            scene.palette_entry_for_node(box_a, slot150).unwrap().color,
            Rgba8::rgb(150, 20, 40)
        );
        assert_eq!(
            scene.palette_entry_for_node(box_b, slot150).unwrap().color,
            Rgba8::rgb(40, 20, 150)
        );
        // Global palette was never mutated or saturated!
        assert!(scene.palette.get(slot150).is_none());

        // Non-destructive Studio Scenario (`Night`) hides zone_b and tints zone_a without mutating base state!
        let mut night = StudioScenario::preset("night").unwrap();
        night.group_visibility.insert(main_b.clone(), false);
        night.group_material_overrides.insert(
            main_a.clone(),
            NodeMaterialOverride {
                color_tint: [0.6, 0.7, 1.2],
                ..NodeMaterialOverride::default()
            },
        );
        history
            .execute(&mut scene, Command::UpsertStudioScenario(Box::new(night)))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetActiveStudioScenario(Some("Night".into())),
            )
            .unwrap();

        // Base node.visible & base lighting stay completely untouched!
        assert!(scene.nodes[&box_b].visible);
        assert_eq!(
            scene.effective_scenario_visibility_for_node(box_b),
            Some(false)
        );
        assert_eq!(scene.effective_scenario_visibility_for_node(box_a), None);
        assert_eq!(
            scene.effective_node_material_override(box_a).color_tint,
            [0.6, 0.7, 1.2]
        );
        let (_, _, eff_light, _, _) = scene.effective_lighting_and_env();
        assert!((eff_light.key_intensity - 0.42).abs() < 1e-4);

        // Switching scenario is permitted even in strict View Renderer read-only mode!
        history
            .execute(
                &mut scene,
                Command::SetViewRenderer {
                    active: true,
                    helper: None,
                },
            )
            .unwrap();
        history
            .execute(&mut scene, Command::SetActiveStudioScenario(None))
            .unwrap();
        assert_eq!(scene.studio_scenarios.active_scenario, None);
        assert_eq!(scene.effective_scenario_visibility_for_node(box_b), None);
        assert_eq!(
            scene.effective_node_material_override(box_a),
            NodeMaterialOverride::default()
        );
    }
}
