use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::Vec3;
use serde::{Deserialize, Serialize};
use tessel_core::{
    AnimationClip, AppMode, Bone, BoneConstraint, BoneGroup, BoneId, CameraBookmark, CharacterRig,
    ClipLayer, CollisionHull, DecalNode, EnvironmentSettings, FaceId, GroupPath, GroupTypeFile,
    Keyframe, LightingSettings, LookDevPreset, NodeId, NodeMaterialOverride, NprLookParams,
    Palette, PaletteIndex, ParentSwitchKey, PixelCanvas, PixelTool, PolyMesh, PostProcessSettings,
    ReferenceImagePlane, RenderRefEntry, RigSocket, SceneLight, SceneNode, SceneState,
    SculptBrushKind, SculptFalloff, SkinBinding, StickGizmoSettings, StudioRenderConfig,
    SumieSettings, Symmetry2D, Symmetry3D, Transform, ViewRendererState, ViewportShadingMode,
    VoxelTool, VoxelVolume,
};

/// Maximum number of reference image planes retained when loading a bundle snapshot (`DP-01`).
pub const MAX_REFERENCE_PLANES: usize = 16;

/// Returns `true` iff `raw` is a safe relative reference-plane path: non-empty/non-whitespace,
/// free of NUL bytes, no leading `/` or `\`, no Windows drive prefix (e.g. `C:` or `c:\`),
/// and no `..` path component when split on `/` or `\` (`DP-01`).
pub fn is_safe_reference_plane_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || raw.contains('\0') {
        return false;
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    !trimmed.split(['/', '\\']).any(|segment| segment == "..")
}

/// Scene-wide workspace settings persisted once in `meta` (`.tessel`) or `studio/config` (`.tesselstudio`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneSettingsSnapshot {
    #[serde(default)]
    pub active_mode: AppMode,
    #[serde(default = "default_unit_scale")]
    pub unit_scale: f32,
    #[serde(default = "default_light_azimuth")]
    pub light_azimuth: f32,
    #[serde(default = "default_light_elevation")]
    pub light_elevation: f32,
    #[serde(default)]
    pub shading_mode: ViewportShadingMode,
    #[serde(default)]
    pub draft_mode: bool,
    #[serde(default = "Palette::studio_default")]
    pub palette: Palette,
    #[serde(default = "default_active_color")]
    pub active_color: PaletteIndex,
    #[serde(default = "default_pixel_tool")]
    pub pixel_tool: PixelTool,
    #[serde(default)]
    pub pixel_symmetry: Symmetry2D,
    #[serde(default = "default_voxel_tool")]
    pub voxel_tool: VoxelTool,
    #[serde(default)]
    pub voxel_symmetry: Symmetry3D,
    #[serde(default = "default_voxel_ellipsoid_radius")]
    pub voxel_ellipsoid_radius: u8,
    #[serde(default)]
    pub lowpoly_paint_mode: bool,
    #[serde(default)]
    pub lowpoly_mirror_x: bool,
    #[serde(default = "default_lowpoly_brush_radius")]
    pub lowpoly_brush_radius: f32,
    #[serde(default)]
    pub sculpt_mode: bool,
    #[serde(default = "default_sculpt_brush")]
    pub sculpt_brush: SculptBrushKind,
    #[serde(default = "default_sculpt_falloff")]
    pub sculpt_falloff: SculptFalloff,
    #[serde(default = "default_sculpt_radius")]
    pub sculpt_radius: f32,
    #[serde(default = "default_sculpt_strength")]
    pub sculpt_strength: f32,
    #[serde(default)]
    pub weight_paint_mode: bool,
    #[serde(default = "default_weight_brush_radius")]
    pub weight_brush_radius: f32,
    #[serde(default = "default_weight_brush_strength")]
    pub weight_brush_strength: f32,
    #[serde(default)]
    pub stick_gizmo: StickGizmoSettings,
    #[serde(default)]
    pub lookdev_preset: LookDevPreset,
    #[serde(default)]
    pub camera_bookmarks: Vec<CameraBookmark>,
    #[serde(default)]
    pub reference_planes: Vec<ReferenceImagePlane>,
    #[serde(default)]
    pub npr_look: NprLookParams,
    #[serde(default)]
    pub post_process: PostProcessSettings,
    #[serde(default)]
    pub sumie: SumieSettings,
    #[serde(default)]
    pub environment: EnvironmentSettings,
    #[serde(default)]
    pub lighting: LightingSettings,
    #[serde(default)]
    pub studio_render_config: StudioRenderConfig,
    #[serde(default)]
    pub view_renderer: ViewRendererState,
    #[serde(
        default,
        skip_serializing_if = "tessel_core::SceneAnimationState::is_empty"
    )]
    pub scene_animation: tessel_core::SceneAnimationState,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub locked_nodes: BTreeSet<NodeId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub group_palettes: BTreeMap<GroupPath, Palette>,
    #[serde(
        default,
        skip_serializing_if = "tessel_core::StudioScenarioState::is_empty"
    )]
    pub studio_scenarios: tessel_core::StudioScenarioState,
    #[serde(
        default,
        skip_serializing_if = "tessel_core::MasterSequencerState::is_empty"
    )]
    pub master_sequencer: tessel_core::MasterSequencerState,
}

fn default_unit_scale() -> f32 {
    0.1
}
fn default_light_azimuth() -> f32 {
    0.72
}
fn default_light_elevation() -> f32 {
    0.92
}
fn default_active_color() -> PaletteIndex {
    PaletteIndex::DEFAULT_ACTIVE
}
fn default_pixel_tool() -> PixelTool {
    PixelTool::Pencil
}
fn default_voxel_tool() -> VoxelTool {
    VoxelTool::Place
}
fn default_voxel_ellipsoid_radius() -> u8 {
    2
}
fn default_lowpoly_brush_radius() -> f32 {
    10.0
}
fn default_sculpt_brush() -> SculptBrushKind {
    SculptBrushKind::Smooth
}
fn default_sculpt_falloff() -> SculptFalloff {
    SculptFalloff::Smooth
}
fn default_sculpt_radius() -> f32 {
    0.35
}
fn default_sculpt_strength() -> f32 {
    0.5
}
fn default_weight_brush_radius() -> f32 {
    0.35
}
fn default_weight_brush_strength() -> f32 {
    0.5
}

impl SceneSettingsSnapshot {
    pub fn from_scene(scene: &SceneState) -> Self {
        Self {
            active_mode: scene.active_mode,
            unit_scale: scene.unit_scale,
            light_azimuth: scene.light_azimuth,
            light_elevation: scene.light_elevation,
            shading_mode: scene.shading_mode,
            draft_mode: scene.draft_mode,
            palette: scene.palette.clone(),
            active_color: scene.active_color,
            pixel_tool: scene.pixel_tool,
            pixel_symmetry: scene.pixel_symmetry,
            voxel_tool: scene.voxel_tool,
            voxel_symmetry: scene.voxel_symmetry,
            voxel_ellipsoid_radius: scene.voxel_ellipsoid_radius,
            lowpoly_paint_mode: scene.lowpoly_paint_mode,
            lowpoly_mirror_x: scene.lowpoly_mirror_x,
            lowpoly_brush_radius: scene.lowpoly_brush_radius,
            sculpt_mode: scene.sculpt_mode,
            sculpt_brush: scene.sculpt_brush,
            sculpt_falloff: scene.sculpt_falloff,
            sculpt_radius: scene.sculpt_radius,
            sculpt_strength: scene.sculpt_strength,
            weight_paint_mode: scene.weight_paint_mode,
            weight_brush_radius: scene.weight_brush_radius,
            weight_brush_strength: scene.weight_brush_strength,
            stick_gizmo: scene.stick_gizmo,
            lookdev_preset: scene.lookdev_preset,
            camera_bookmarks: scene.camera_bookmarks.clone(),
            reference_planes: scene.reference_planes.clone(),
            npr_look: scene.npr_look,
            post_process: scene.post_process,
            sumie: scene.sumie,
            environment: scene.environment,
            lighting: scene.lighting,
            studio_render_config: scene.studio_render_config,
            view_renderer: scene.view_renderer,
            scene_animation: scene.scene_animation.clone(),
            locked_nodes: scene.locked_nodes.clone(),
            group_palettes: scene.group_palettes.clone(),
            studio_scenarios: scene.studio_scenarios.clone(),
            master_sequencer: scene.master_sequencer.clone(),
        }
    }

    pub fn apply_to_scene(self, scene: &mut SceneState) {
        scene.active_mode = self.active_mode;
        scene.unit_scale = self.unit_scale;
        scene.light_azimuth = self.light_azimuth;
        scene.light_elevation = self.light_elevation;
        scene.shading_mode = self.shading_mode;
        scene.draft_mode = self.draft_mode;
        scene.palette = self.palette;
        scene.active_color = self.active_color;
        scene.pixel_tool = self.pixel_tool;
        scene.pixel_symmetry = self.pixel_symmetry;
        scene.voxel_tool = self.voxel_tool;
        scene.voxel_symmetry = self.voxel_symmetry;
        scene.voxel_ellipsoid_radius = self.voxel_ellipsoid_radius;
        scene.lowpoly_paint_mode = self.lowpoly_paint_mode;
        scene.lowpoly_mirror_x = self.lowpoly_mirror_x;
        scene.lowpoly_brush_radius = self.lowpoly_brush_radius;
        scene.sculpt_mode = self.sculpt_mode;
        scene.sculpt_brush = self.sculpt_brush;
        scene.sculpt_falloff = self.sculpt_falloff;
        scene.sculpt_radius = self.sculpt_radius;
        scene.sculpt_strength = self.sculpt_strength;
        scene.weight_paint_mode = self.weight_paint_mode;
        scene.weight_brush_radius = self.weight_brush_radius;
        scene.weight_brush_strength = self.weight_brush_strength;
        scene.stick_gizmo = self.stick_gizmo;
        scene.lookdev_preset = self.lookdev_preset;
        scene.camera_bookmarks = self.camera_bookmarks;
        let original_plane_count = self.reference_planes.len();
        let mut safe_planes: Vec<ReferenceImagePlane> = self
            .reference_planes
            .into_iter()
            .filter(|p| is_safe_reference_plane_path(&p.path))
            .collect();
        let dropped_unsafe = original_plane_count.saturating_sub(safe_planes.len());
        if dropped_unsafe > 0 {
            tracing::warn!(
                dropped_unsafe,
                "Dropped untrusted reference plane path(s) from bundle settings snapshot"
            );
        }
        if safe_planes.len() > MAX_REFERENCE_PLANES {
            tracing::warn!(
                original = safe_planes.len(),
                max = MAX_REFERENCE_PLANES,
                "Capped reference planes from bundle settings snapshot to safety limit"
            );
            safe_planes.truncate(MAX_REFERENCE_PLANES);
        }
        scene.reference_planes = safe_planes;
        scene.npr_look = self.npr_look;
        scene.post_process = self.post_process;
        scene.sumie = self.sumie;
        scene.environment = self.environment;
        scene.lighting = self.lighting;
        scene.studio_render_config = self.studio_render_config;
        scene.view_renderer = self.view_renderer;
        scene.scene_animation = self.scene_animation;
        scene.locked_nodes = self.locked_nodes;
        scene.group_palettes = self.group_palettes;
        scene.studio_scenarios = self.studio_scenarios;
        scene.master_sequencer = self.master_sequencer;
    }
}

/// Self-contained per-node payload stored in `<group_dir>/<scene_item_name>` (MessagePack named + Zstd).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BundleItemPayload {
    pub node: SceneNode,
    #[serde(default)]
    pub pixel_canvas: Option<PixelCanvas>,
    #[serde(default)]
    pub voxel_volume: Option<VoxelVolume>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voxel_flipbook: Option<tessel_core::VoxelFlipbook>,
    #[serde(default)]
    pub lowpoly_mesh: Option<Arc<PolyMesh>>,
    #[serde(default)]
    pub scene_light: Option<SceneLight>,
    #[serde(default)]
    pub decal: Option<DecalNode>,
    #[serde(default)]
    pub extras: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub collision_hull: Option<CollisionHull>,
    #[serde(default)]
    pub mesh_instances: Option<Vec<Transform>>,
    #[serde(default)]
    pub material_override: Option<NodeMaterialOverride>,
}

impl BundleItemPayload {
    pub fn extract_from_scene(scene: &SceneState, node_id: NodeId) -> Option<Self> {
        let node = scene.nodes.get(&node_id)?.clone();
        let voxel_volume = scene.voxel_volumes.get(&node_id).cloned();
        let mut voxel_flipbook = scene.voxel_flipbooks.get(&node_id).cloned();
        if let (Some(vol), Some(fb)) = (voxel_volume.as_ref(), voxel_flipbook.as_mut()) {
            if let Some(frame) = fb.frames.get_mut(fb.active_frame) {
                frame.volume = vol.clone();
            }
        }
        Some(Self {
            node,
            pixel_canvas: scene.pixel_canvases.get(&node_id).cloned(),
            voxel_volume,
            voxel_flipbook,
            lowpoly_mesh: scene.lowpoly_meshes.get(&node_id).cloned(),
            scene_light: scene.scene_lights.get(&node_id).copied(),
            decal: scene.decals.get(&node_id).cloned(),
            extras: scene.node_extras.get(&node_id).cloned(),
            collision_hull: scene.collision_hulls.get(&node_id).cloned(),
            mesh_instances: scene.mesh_instances.get(&node_id).cloned(),
            material_override: scene.node_material_overrides.get(&node_id).copied(),
        })
    }

    pub fn insert_into_scene(self, scene: &mut SceneState) {
        let id = self.node.id;
        scene.nodes.insert(id, self.node);
        if let Some(canvas) = self.pixel_canvas {
            scene.pixel_canvases.insert(id, canvas);
        }
        if let Some(vol) = self.voxel_volume {
            scene.voxel_volumes.insert(id, vol);
        }
        if let Some(fb) = self.voxel_flipbook {
            scene.voxel_flipbooks.insert(id, fb);
        }
        if let Some(mesh) = self.lowpoly_mesh {
            scene.lowpoly_meshes.insert(id, mesh);
        }
        if let Some(light) = self.scene_light {
            scene.scene_lights.insert(id, light);
        }
        if let Some(decal) = self.decal {
            scene.decals.insert(id, decal);
        }
        if let Some(extras) = self.extras {
            scene.node_extras.insert(id, extras);
        }
        if let Some(hull) = self.collision_hull {
            scene.collision_hulls.insert(id, hull);
        }
        if let Some(instances) = self.mesh_instances {
            scene.mesh_instances.insert(id, instances);
        }
        if let Some(mat_ov) = self.material_override {
            scene.node_material_overrides.insert(id, mat_ov);
        }
    }
}

/// Whole-skeleton rig file stored at `<group_dir>/rig` (MessagePack named + Zstd).
/// Animation clips are split individually into `<group_dir>/animations/<clip_file>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RigSkeletonPayload {
    #[serde(default)]
    pub bones: Vec<Bone>,
    #[serde(default)]
    pub bindings: Vec<SkinBinding>,
    #[serde(default)]
    pub active_animation: usize,
    #[serde(default)]
    pub playback_time: f32,
    #[serde(default)]
    pub playing: bool,
    #[serde(default)]
    pub node_bone_masks: BTreeMap<NodeId, Vec<BoneId>>,
    #[serde(default)]
    pub node_visibility: BTreeMap<NodeId, bool>,
    #[serde(default)]
    pub node_parent_overrides: BTreeMap<NodeId, ParentSwitchKey>,
    #[serde(default)]
    pub node_transform_overrides: BTreeMap<NodeId, Keyframe>,
    #[serde(default)]
    pub clip_layers: Vec<ClipLayer>,
    #[serde(default)]
    pub chain_poles: BTreeMap<BoneId, Vec3>,
    #[serde(default)]
    pub constraints: Vec<BoneConstraint>,
    #[serde(default)]
    pub bone_groups: BTreeMap<String, BoneGroup>,
    #[serde(default)]
    pub sockets: Vec<RigSocket>,
    #[serde(default)]
    pub pose_library: BTreeMap<String, BTreeMap<BoneId, Transform>>,
    #[serde(default)]
    pub root_motion_bone: Option<BoneId>,
    #[serde(default)]
    pub unrigged_nodes: BTreeSet<NodeId>,
    #[serde(default)]
    pub smooth_skinned_voxel_nodes: BTreeSet<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_scope: Option<Box<tessel_core::character::RigSkinScope>>,
}

impl RigSkeletonPayload {
    pub fn from_rig(rig: &CharacterRig) -> Self {
        Self {
            bones: rig.bones.clone(),
            bindings: rig.bindings.clone(),
            active_animation: rig.active_animation,
            playback_time: rig.playback_time,
            playing: rig.playing,
            node_bone_masks: rig.node_bone_masks.clone(),
            node_visibility: rig.node_visibility.clone(),
            node_parent_overrides: rig.node_parent_overrides.clone(),
            node_transform_overrides: rig.node_transform_overrides.clone(),
            clip_layers: rig.clip_layers.clone(),
            chain_poles: rig.chain_poles.clone(),
            constraints: rig.constraints.clone(),
            bone_groups: rig.bone_groups.clone(),
            sockets: rig.sockets.clone(),
            pose_library: rig.pose_library.clone(),
            root_motion_bone: rig.root_motion_bone,
            unrigged_nodes: rig.unrigged_nodes.clone(),
            smooth_skinned_voxel_nodes: rig.smooth_skinned_voxel_nodes.clone(),
            skin_scope: rig.skin_scope.clone(),
        }
    }

    pub fn into_rig(self, animations: Vec<AnimationClip>) -> CharacterRig {
        CharacterRig {
            bones: self.bones,
            bindings: self.bindings,
            animations,
            active_animation: self.active_animation,
            playback_time: self.playback_time,
            playing: self.playing,
            morph_weights: BTreeMap::new(),
            node_bone_masks: self.node_bone_masks,
            node_visibility: self.node_visibility,
            node_parent_overrides: self.node_parent_overrides,
            node_transform_overrides: self.node_transform_overrides,
            clip_layers: self.clip_layers,
            chain_poles: self.chain_poles,
            constraints: self.constraints,
            bone_groups: self.bone_groups,
            sockets: self.sockets,
            pose_library: self.pose_library,
            root_motion_bone: self.root_motion_bone,
            unrigged_nodes: self.unrigged_nodes,
            smooth_skinned_voxel_nodes: self.smooth_skinned_voxel_nodes,
            skin_scope: self.skin_scope,
        }
    }
}

/// Index record linking a stable `NodeId` to its on-disk item filename and payload hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRefRecord {
    pub file_name: String,
    pub content_hash: u64,
}

/// Ordered animation clip record inside `<group_dir>/animations/<file_name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimRefRecord {
    pub file_name: String,
    pub content_hash: u64,
}

/// Root metadata and atomic commit point persisted in `<name>.tessel/meta` (MessagePack named + Zstd).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssetMetaFile {
    pub format: String,
    pub schema_version: u32,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub commit_seq: u64,
    pub type_file: GroupTypeFile,
    pub settings: SceneSettingsSnapshot,
    #[serde(default)]
    pub selected_node: Option<NodeId>,
    #[serde(default)]
    pub selected_face: Option<FaceId>,
    #[serde(default)]
    pub selected_bone: Option<BoneId>,
    #[serde(default = "default_next_node_id")]
    pub next_node_id: u64,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub items: BTreeMap<NodeId, ItemRefRecord>,
    #[serde(default)]
    pub rig_hash: Option<u64>,
    #[serde(default)]
    pub animations: Vec<AnimRefRecord>,
    #[serde(default)]
    pub render_ref: Option<RenderRefEntry>,
}

/// Studio configuration persisted in `<name>.tesselstudio/studio/config` (MessagePack named + Zstd).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioConfigFile {
    pub format: String,
    pub schema_version: u32,
    #[serde(default)]
    pub app_version: String,
    pub settings: SceneSettingsSnapshot,
}

/// Per-group manifest record persisted inside `<name>.tesselstudio/studio/ref`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioGroupRefRecord {
    pub render_ref: RenderRefEntry,
    #[serde(default)]
    pub type_file_hash: u64,
    #[serde(default)]
    pub items: BTreeMap<NodeId, ItemRefRecord>,
    /// Lightweight `SceneNode` metadata stubs cached in `studio/ref` so streaming loads
    /// (`GroupLoadState::ProxyBbox` / `Unloaded`) avoid reading heavy item files from disk (`TS6`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub node_stubs: BTreeMap<NodeId, SceneNode>,
    #[serde(default)]
    pub rig_hash: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig_id: Option<String>,
    #[serde(default)]
    pub animations: Vec<AnimRefRecord>,
}

/// Atomic commit point persisted in `<name>.tesselstudio/studio/ref` (MessagePack named + Zstd).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioRefFile {
    pub format: String,
    pub schema_version: u32,
    #[serde(default)]
    pub commit_seq: u64,
    #[serde(default)]
    pub selected_node: Option<NodeId>,
    #[serde(default)]
    pub selected_face: Option<FaceId>,
    #[serde(default)]
    pub selected_bone: Option<BoneId>,
    #[serde(default = "default_next_node_id")]
    pub next_node_id: u64,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub groups: BTreeMap<GroupPath, StudioGroupRefRecord>,
}

fn default_next_node_id() -> u64 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_plane(name: &str, path: &str) -> ReferenceImagePlane {
        ReferenceImagePlane {
            name: name.into(),
            path: path.into(),
            position: [0.0, 0.0, 0.0],
            size: [1.0, 1.0],
            opacity: 0.5,
        }
    }

    #[test]
    fn apply_to_scene_drops_untrusted_reference_plane_paths_and_caps_count() {
        let mut snapshot = SceneSettingsSnapshot::from_scene(&SceneState::new());
        snapshot.reference_planes = vec![
            make_plane("abs_unix", "/etc/passwd"),
            make_plane("traversal", "../secret.png"),
            make_plane("win_drive", "C:\\secret.png"),
            make_plane("win_drive_lower", "c:secret.png"),
            make_plane("unc", "\\\\server\\share\\x.png"),
            make_plane("nul", "refs/hero\0.png"),
            make_plane("blank", "   "),
            make_plane("safe", "refs/hero_front.png"),
        ];

        let mut scene = SceneState::new();
        snapshot.apply_to_scene(&mut scene);

        assert_eq!(scene.reference_planes.len(), 1);
        assert_eq!(scene.reference_planes[0].path, "refs/hero_front.png");

        // Cap at MAX_REFERENCE_PLANES (16) even when all paths are valid.
        let mut capped_snapshot = SceneSettingsSnapshot::from_scene(&SceneState::new());
        capped_snapshot.reference_planes = (0..24)
            .map(|i| make_plane(&format!("p{i}"), &format!("refs/plane_{i}.png")))
            .collect();
        let mut capped_scene = SceneState::new();
        capped_snapshot.apply_to_scene(&mut capped_scene);
        assert_eq!(capped_scene.reference_planes.len(), MAX_REFERENCE_PLANES);
    }
}
