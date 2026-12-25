mod character_cmd;
mod mesh_cmd;
mod pixel_cmd;
mod revert;
mod scene_cmd;
#[cfg(test)]
mod tests;
mod voxel_cmd;

use std::sync::Arc;

use glam::Quat;
use serde::{Deserialize, Serialize};

mod arc_scene_serde {
    use std::sync::Arc;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::scene::SceneState;

    pub fn serialize<S: Serializer>(val: &Arc<SceneState>, s: S) -> Result<S::Ok, S::Error> {
        val.as_ref().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<SceneState>, D::Error> {
        SceneState::deserialize(d).map(Arc::new)
    }
}

use crate::character::{
    AnimationClip, Bone, BoneId, CharacterRig, ClipLayer, Keyframe, SkinBinding,
};
use crate::error::CoreError;
use crate::mesh::{
    FaceId, MeshMaterial, MeshPaintLayer, MeshTexture, PolyMesh, PrimitiveKind, UvProjection,
};
use crate::palette::{PaletteEntry, PaletteIndex, Rgba8};
use crate::pixel::{
    FrameIndex, LayerId, PixelCanvas, PixelCoord, PixelEdit, PixelFrame, PixelLayer,
};
use crate::scene::{AppMode, NodeId, NodeKind, SceneNode, SceneState, Transform};
use crate::voxel::{VoxelCoord, VoxelEdit, VoxelVolume};

/// Explicit tri-state patch for nullable properties so JSON serialization preserves
/// the distinction between leaving a field unchanged vs clearing it to `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "op", content = "value", rename_all = "snake_case")]
pub enum PropertyPatch<T> {
    #[default]
    Unchanged,
    Clear,
    Set(T),
}

fn default_paint_falloff() -> crate::mesh::SculptFalloff {
    crate::mesh::SculptFalloff::Constant
}

use crate::math::default_one_f32;

/// Single Command Bus: every mutation from UI, Direct AI, or MCP flows through this enum.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Command {
    SetMode(AppMode),
    CreateNode {
        name: String,
        kind: NodeKind,
        transform: Transform,
    },
    CreatePixelCanvas {
        name: String,
        width: u32,
        height: u32,
    },
    ResizePixelCanvas {
        node_id: NodeId,
        width: u32,
        height: u32,
    },
    DeleteNode(NodeId),
    SelectNode(Option<NodeId>),
    SetNodeTransform {
        node_id: NodeId,
        transform: Transform,
    },
    SetNodeParent {
        node_id: NodeId,
        parent: Option<NodeId>,
    },
    SetLightDirection {
        azimuth: f32,
        elevation: f32,
    },
    SetShadingMode(crate::scene::ViewportShadingMode),
    SetDraftMode(bool),
    SetPaletteEntry {
        index: PaletteIndex,
        entry: PaletteEntry,
    },
    DrawPixels {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        edits: Vec<PixelEdit>,
    },
    FloodFillPixels {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        start: PixelCoord,
        color: Option<PaletteIndex>,
        #[serde(default)]
        global: bool,
    },
    AddPixelLayer {
        node_id: NodeId,
        frame: FrameIndex,
        name: String,
    },
    SetPixelLayerVisible {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        visible: bool,
    },
    AddPixelFrame {
        node_id: NodeId,
    },
    SetActivePixelFrame {
        node_id: NodeId,
        frame: FrameIndex,
    },
    SetActivePixelLayer {
        node_id: NodeId,
        frame: FrameIndex,
        layer_index: usize,
    },
    SetPixelFps {
        node_id: NodeId,
        fps: u16,
    },
    CreateVoxelVolume {
        name: String,
    },
    ImportVoxelVolume {
        name: String,
        volume: Box<VoxelVolume>,
    },
    SetVoxels {
        node_id: NodeId,
        edits: Vec<VoxelEdit>,
    },
    FillVoxelBox {
        node_id: NodeId,
        min: VoxelCoord,
        max: VoxelCoord,
        color: Option<PaletteIndex>,
        hollow: bool,
    },
    ConvertPixelToVoxel {
        pixel_node_id: NodeId,
        depth: u32,
        name: String,
    },
    /// Partitions a monolithic `VoxelVolume` into rigid per-bone child `VoxelVolume` parts and
    /// binds each part rigidly to its assigned bone on `CharacterRig` (`RV-02`).
    SplitVoxelVolumeByRig {
        node_id: NodeId,
        #[serde(default)]
        regions: Vec<crate::voxel::VoxelBoneRegion>,
        #[serde(default)]
        hide_source: bool,
    },
    /// Adds a new frame (blank or duplicated from current) to a `VoxelVolume`'s flipbook (`RV-02`).
    AddVoxelFlipbookFrame {
        node_id: NodeId,
        name: Option<String>,
        duplicate_current: bool,
    },
    /// Removes a frame from a `VoxelVolume`'s flipbook (must retain >= 1 frame) (`RV-02`).
    RemoveVoxelFlipbookFrame {
        node_id: NodeId,
        frame_index: usize,
    },
    /// Switches the active frame of a `VoxelVolume`'s flipbook, persisting edits on the outgoing frame (`RV-02`).
    SetVoxelFlipbookFrame {
        node_id: NodeId,
        frame_index: usize,
    },
    /// Updates playback FPS and looping flag for a `VoxelVolume`'s flipbook (`RV-02`).
    SetVoxelFlipbookFps {
        node_id: NodeId,
        fps: f32,
        looping: bool,
    },
    CreatePrimitiveMesh {
        name: String,
        kind: PrimitiveKind,
        size: f32,
        material: PaletteIndex,
    },
    CreateTerrainMesh {
        name: String,
        params: crate::mesh::TerrainParams,
        transform: Transform,
    },
    CreateCurveTubeMesh {
        name: String,
        points: Vec<glam::Vec3>,
        radius: f32,
        #[serde(default)]
        radii: Option<Vec<f32>>,
        flatness: f32,
        material: PaletteIndex,
    },
    /// Sweeps a 2D cross-section profile along a 3D path with minimized-twist framing (`D1a`).
    CreateSweepMesh {
        name: String,
        profile: Vec<[f32; 2]>,
        path: Vec<glam::Vec3>,
        closed_profile: bool,
        cap_ends: bool,
        smooth_path: bool,
        scale_end: f32,
        material: PaletteIndex,
    },
    ImportLowPolyMesh {
        name: String,
        mesh: Box<PolyMesh>,
    },
    /// Replaces an existing `PolyMesh` payload atomically with full undo support (`M2`).
    ReplaceLowPolyMesh {
        node_id: NodeId,
        mesh: Box<PolyMesh>,
    },
    /// Creates a crossed-plane or camera-facing alpha billboard card (`D2b`).
    CreateBillboardMesh {
        name: String,
        params: crate::mesh::BillboardParams,
        #[serde(default)]
        transform: Transform,
    },
    ConvertVoxelToLowPoly {
        voxel_node_id: NodeId,
        name: String,
        #[serde(default)]
        remesh: crate::mesh::VoxelRemeshParams,
    },
    ExtrudeMeshFace {
        node_id: NodeId,
        face_id: FaceId,
        distance: f32,
    },
    /// Region-aware multi-face extrusion with optional live X-symmetry (`D2a`).
    ExtrudeMeshFaces {
        node_id: NodeId,
        face_ids: Vec<FaceId>,
        distance: f32,
        #[serde(default)]
        mirror_x: bool,
    },
    InsetMeshFace {
        node_id: NodeId,
        face_id: FaceId,
        factor: f32,
    },
    /// Multi-face inset with optional live X-symmetry (`D2a`).
    InsetMeshFaces {
        node_id: NodeId,
        face_ids: Vec<FaceId>,
        factor: f32,
        #[serde(default)]
        mirror_x: bool,
    },
    TranslateMeshFace {
        node_id: NodeId,
        face_id: FaceId,
        delta: glam::Vec3,
    },
    MoveMeshVertices {
        node_id: NodeId,
        vertex_ids: Vec<usize>,
        delta: glam::Vec3,
        #[serde(default)]
        falloff_radius: Option<f32>,
        #[serde(default)]
        falloff_type: crate::mesh::ProportionalFalloff,
        #[serde(default)]
        mirror_x: bool,
    },
    SetMeshVertex {
        node_id: NodeId,
        vertex_id: usize,
        position: glam::Vec3,
    },
    SetMeshVerticesBatch {
        node_id: NodeId,
        updates: Vec<(usize, glam::Vec3)>,
    },
    SetMeshFaceMaterials {
        node_id: NodeId,
        face_ids: Vec<FaceId>,
        material: PaletteIndex,
    },
    MirrorLowPolyMesh {
        node_id: NodeId,
        axis: u8,
        merge_original: bool,
    },
    TaperLowPolyMesh {
        node_id: NodeId,
        axis: u8,
        start_scale: f32,
        end_scale: f32,
    },
    BendLowPolyMesh {
        node_id: NodeId,
        bend_axis: u8,
        curve_axis: u8,
        angle_rad: f32,
    },
    SetMeshOrigin {
        node_id: NodeId,
        origin_local: glam::Vec3,
    },
    ApplyMeshTransform {
        node_id: NodeId,
    },
    WeldMeshVertices {
        node_id: NodeId,
        tolerance: f32,
    },
    FlipMeshNormals {
        node_id: NodeId,
        face_ids: Option<Vec<FaceId>>,
    },
    RecalculateMeshNormals {
        node_id: NodeId,
        inside: bool,
    },
    JoinLowPolyMeshes {
        target_node_id: NodeId,
        source_node_ids: Vec<NodeId>,
    },
    SetMeshFaceUvs {
        node_id: NodeId,
        face_id: FaceId,
        uvs: Vec<[f32; 2]>,
    },
    SetMeshVertexWeights {
        node_id: NodeId,
        vertex_ids: Vec<usize>,
        joints: [u16; 4],
        weights: [f32; 4],
    },
    PaintMeshWeights {
        node_id: NodeId,
        hit_point: [f32; 3],
        radius: f32,
        bone_id: BoneId,
        strength: f32,
    },
    ClearMeshVertexWeights {
        node_id: NodeId,
        vertex_ids: Option<Vec<usize>>,
    },
    /// Runs a weight-paint utility (`Normalize`, `Smooth`, `MirrorX`) on a `PolyMesh` (`RV-04`).
    ProcessMeshSkinWeights {
        node_id: NodeId,
        op: crate::mesh::MeshWeightOp,
    },
    AddMorphDelta {
        node_id: NodeId,
        name: String,
        vertex_ids: Vec<usize>,
        delta: glam::Vec3,
    },
    ClearMorphs {
        node_id: NodeId,
        name: Option<String>,
    },
    SmoothSubdivideMesh {
        node_id: NodeId,
        #[serde(default)]
        max_triangles: Option<usize>,
    },
    BevelMesh {
        node_id: NodeId,
        amount: f32,
    },
    DecimateMesh {
        node_id: NodeId,
        ratio: f32,
    },
    SetMeshSmoothShading {
        node_id: NodeId,
        smooth: bool,
        #[serde(default)]
        auto_smooth_angle_deg: Option<f32>,
    },
    SetMeshMaterial {
        node_id: NodeId,
        material: MeshMaterial,
    },
    PaintMeshTexture {
        node_id: NodeId,
        uv: [f32; 2],
        radius_px: f32,
        color: Rgba8,
        #[serde(default = "default_paint_falloff")]
        falloff: crate::mesh::SculptFalloff,
        #[serde(default = "default_one_f32")]
        hardness: f32,
        #[serde(default = "default_one_f32")]
        opacity: f32,
    },
    PaintMeshSpot3D {
        node_id: NodeId,
        center: glam::Vec3,
        radius: f32,
        color: Rgba8,
        brush_normal: Option<glam::Vec3>,
        camera_pos: Option<glam::Vec3>,
        #[serde(default = "default_paint_falloff")]
        falloff: crate::mesh::SculptFalloff,
        #[serde(default = "default_one_f32")]
        hardness: f32,
        #[serde(default = "default_one_f32")]
        opacity: f32,
    },
    PaintMeshLine {
        node_id: NodeId,
        uv_start: [f32; 2],
        uv_end: [f32; 2],
        width_px: f32,
        color: Rgba8,
    },
    PaintMeshRect {
        node_id: NodeId,
        uv_min: [f32; 2],
        uv_max: [f32; 2],
        color: Rgba8,
    },
    ProjectMeshUvs {
        node_id: NodeId,
        mode: UvProjection,
    },
    /// Angle-based automatic UV unwrap + non-overlapping Skyline island packing (`D2c`).
    AutoUnwrapMesh {
        node_id: NodeId,
        params: crate::mesh::AutoUnwrapParams,
    },
    SubdivideMeshFace {
        node_id: NodeId,
        face_id: FaceId,
    },
    FillMeshTexture {
        node_id: NodeId,
        color: Rgba8,
    },
    SetMeshTexture {
        node_id: NodeId,
        texture: Option<MeshTexture>,
    },
    SetMeshNormalMap {
        node_id: NodeId,
        normal_map: Option<MeshTexture>,
    },
    SetMeshAoMap {
        node_id: NodeId,
        ao_map: Option<MeshTexture>,
    },
    /// Sets or clears a per-texel roughness map for glTF 2.0 ORM export (`AR4.1`).
    SetMeshRoughnessMap {
        node_id: NodeId,
        roughness_map: Option<MeshTexture>,
    },
    SetMeshLightmap {
        node_id: NodeId,
        lightmap: Option<MeshTexture>,
    },
    SetMeshNprSlot {
        node_id: NodeId,
        slot: crate::mesh::NprTextureSlot,
        texture: Option<MeshTexture>,
    },
    SetMeshUvSeams {
        node_id: NodeId,
        edges: Vec<(usize, usize)>,
        replace: bool,
        unwrap: bool,
    },
    NormalizeMeshTexelDensity {
        node_id: NodeId,
        texture_size: u32,
        target_px_per_unit: Option<f32>,
        padding_uv: f32,
    },
    SculptMeshStroke {
        node_id: NodeId,
        params: crate::mesh::SculptStrokeParams,
    },
    AddMeshPaintLayer {
        node_id: NodeId,
        name: String,
        opacity: f32,
        fill_color: Option<Rgba8>,
    },
    SetMeshPaintLayer {
        node_id: NodeId,
        layer_id: u32,
        name: Option<String>,
        visible: Option<bool>,
        opacity: Option<f32>,
        set_active: bool,
    },
    DeleteMeshPaintLayer {
        node_id: NodeId,
        layer_id: u32,
    },
    SetMeshVertexColors {
        node_id: NodeId,
        updates: Vec<(usize, [f32; 4])>,
    },
    ClearMeshVertexColors {
        node_id: NodeId,
    },
    SetMeshCreaseEdges {
        node_id: NodeId,
        edges: Vec<(usize, usize)>,
    },
    SetMeshProxyNormals {
        node_id: NodeId,
        normals: Vec<(usize, glam::Vec3)>,
        clear: bool,
    },
    SetPixelLayerOpacity {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        opacity: f32,
    },
    SetPixelOnionSkin {
        node_id: NodeId,
        enabled: bool,
    },
    SetPixelOnionSkinSettings {
        node_id: NodeId,
        enabled: bool,
        settings: crate::pixel::OnionSkinSettings,
    },
    DeletePixelLayer {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
    },
    RenamePixelLayer {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        name: String,
    },
    ReorderPixelLayer {
        node_id: NodeId,
        frame: FrameIndex,
        from_index: usize,
        to_index: usize,
    },
    MergePixelLayerDown {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
    },
    DeletePixelFrame {
        node_id: NodeId,
        frame: FrameIndex,
    },
    DuplicatePixelFrame {
        node_id: NodeId,
        frame: FrameIndex,
    },
    ReorderPixelFrame {
        node_id: NodeId,
        from_index: usize,
        to_index: usize,
    },
    ClearPixelRect {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        rect: crate::pixel::PixelRect,
    },
    MovePixelRect {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        src: crate::pixel::PixelRect,
        dest: PixelCoord,
    },
    FlipPixelRect {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        rect: crate::pixel::PixelRect,
        axis: crate::pixel::PixelFlipAxis,
    },
    PastePixelClipboard {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        dest: PixelCoord,
        width: u32,
        height: u32,
        pixels: Vec<Option<PaletteIndex>>,
    },
    UpdateAnimationClipMeta {
        clip_index: usize,
        name: Option<String>,
        duration_secs: Option<f32>,
    },
    ApplyBipedRig,
    ApplyHumanoidRig,
    SetCharacterRig {
        rig: Option<CharacterRig>,
    },
    AddBone {
        name: String,
        parent: Option<BoneId>,
        position: glam::Vec3,
    },
    RenameBone {
        bone_id: BoneId,
        name: String,
    },
    ReparentBone {
        bone_id: BoneId,
        parent: Option<BoneId>,
    },
    SetBoneRestPosition {
        bone_id: BoneId,
        position: glam::Vec3,
    },
    SetBoneRestRotation {
        bone_id: BoneId,
        rotation: Quat,
    },
    SetBoneRotation {
        bone_id: BoneId,
        rotation: Quat,
    },
    SetBoneTranslation {
        bone_id: BoneId,
        translation: glam::Vec3,
    },
    SolveTwoBoneIk {
        root_bone: BoneId,
        mid_bone: BoneId,
        end_bone: BoneId,
        target: glam::Vec3,
        pole: glam::Vec3,
    },
    BindNodeToBone {
        node_id: NodeId,
        bone_id: Option<BoneId>,
    },
    SetNodeBoneMask {
        node_id: NodeId,
        bone_ids: Option<Vec<BoneId>>,
    },
    SetNodeRigSkinned {
        node_id: NodeId,
        skinned: bool,
    },
    AddAnimationClip {
        name: String,
        duration_secs: f32,
    },
    SetAnimationKeyframe {
        clip_index: usize,
        bone_id: BoneId,
        keyframe: Keyframe,
    },
    RemoveAnimationKeyframe {
        clip_index: usize,
        bone_id: BoneId,
        time_secs: f32,
    },
    SetMorphWeightKeyframe {
        clip_index: usize,
        node_id: NodeId,
        target: String,
        time_secs: f32,
        weight: f32,
    },
    RemoveMorphWeightKeyframe {
        clip_index: usize,
        node_id: NodeId,
        target: String,
        time_secs: f32,
    },
    SetVisibilityKeyframe {
        clip_index: usize,
        node_id: NodeId,
        time_secs: f32,
        visible: bool,
    },
    RemoveVisibilityKeyframe {
        clip_index: usize,
        node_id: NodeId,
        time_secs: f32,
    },
    SetParentSwitchKeyframe {
        clip_index: usize,
        node_id: NodeId,
        key: crate::ParentSwitchKey,
    },
    RemoveParentSwitchKeyframe {
        clip_index: usize,
        node_id: NodeId,
        time_secs: f32,
    },
    SetClipLayers {
        layers: Vec<ClipLayer>,
    },
    UpsertAnimationClip {
        clip: AnimationClip,
        activate: bool,
    },
    ReplaceAnimationClip {
        clip_index: usize,
        clip: AnimationClip,
        activate: bool,
    },
    SetActiveAnimationClip {
        clip_index: usize,
    },
    RemoveAnimationClip {
        clip_index: usize,
    },
    RemoveBone {
        bone_id: BoneId,
    },
    CreateGroupNode {
        name: String,
        transform: Transform,
        parent: Option<NodeId>,
    },
    SetNodeTransformKeyframe {
        clip_index: usize,
        node_id: NodeId,
        keyframe: Keyframe,
    },
    RemoveNodeTransformKeyframe {
        clip_index: usize,
        node_id: NodeId,
        time_secs: f32,
    },
    DuplicateNode {
        node_id: NodeId,
        name: Option<String>,
    },
    SetNodeVisibility {
        node_id: NodeId,
        visible: bool,
    },
    /// Locks or unlocks a specific node (and transitively its descendants) against edits (`TS1`).
    SetNodeLocked {
        node_id: NodeId,
        locked: bool,
    },
    /// Locks or unlocks a studio group (`MainGroup` or `ChildGroup`) against edits (`TS1`).
    SetGroupLocked {
        group_path: crate::scene::GroupPath,
        locked: bool,
    },
    /// Deterministically repairs structural `.tesselstudio` hierarchy, `render_refs`, `type_file`,
    /// and duplicate sibling names atomically (`TS2`).
    RepairStudioScene,
    /// Attaches, updates non-destructive overrides on, or detaches (`None` = localize) an external
    /// `.tessel` module link on a studio ChildGroup (`TS3`).
    SetLinkedModule {
        group_path: crate::scene::GroupPath,
        linked_module: Option<crate::scene::LinkedModuleRef>,
    },
    /// Atomically reloads a linked `.tessel` ChildGroup from fresh external module payloads while
    /// preserving local non-destructive overrides (transform, visibility, material tint/shading,
    /// variant) and studio group policies (`TS3`).
    ReloadLinkedModuleGroup {
        group_path: crate::scene::GroupPath,
        type_file: crate::scene::GroupTypeFile,
        nodes: Vec<crate::scene::PrefabSubtreeNode>,
        palette_entries: Vec<(PaletteIndex, PaletteEntry)>,
        rig: Option<Box<CharacterRig>>,
        replace_existing_rig: bool,
        linked_module: crate::scene::LinkedModuleRef,
    },
    /// Updates or removes a single slot in a `MainGroup`'s namespaced palette (`TS4`).
    SetGroupPaletteEntry {
        group_path: crate::scene::GroupPath,
        index: PaletteIndex,
        entry: Option<PaletteEntry>,
    },
    /// Replaces or clears an entire `MainGroup` namespaced palette (`TS4`).
    SetGroupPalette {
        group_path: crate::scene::GroupPath,
        palette: Option<crate::palette::Palette>,
    },
    /// Saves or updates a named non-destructive Studio Scenario overlay (`TS4`).
    UpsertStudioScenario(Box<crate::scene::StudioScenario>),
    /// Removes a saved Studio Scenario overlay by name (`TS4`).
    RemoveStudioScenario {
        name: String,
    },
    /// Switches the active non-destructive Studio Scenario (`None` = base scene; permitted in View Renderer, `TS4`).
    SetActiveStudioScenario(Option<String>),
    RenameNode {
        node_id: NodeId,
        name: String,
    },
    ClearScene,
    SetAnimationPlaybackTime {
        clip_index: Option<usize>,
        time_secs: f32,
        playing: Option<bool>,
    },
    ResetCharacterPose,
    ClearMeshTexture {
        node_id: NodeId,
        clear_color: bool,
        clear_normal: bool,
    },
    /// Batches multiple commands into one atomic undoable transaction.
    CreateBoneGrid {
        spec: crate::character::BoneGridSpec,
        bind_node: Option<NodeId>,
    },
    BakeClothGridAnimation {
        bone_prefix: String,
        params: crate::character::ClothWindParams,
    },
    SetMorphTargetDeltas {
        node_id: NodeId,
        name: String,
        position_deltas: Vec<(usize, glam::Vec3)>,
        normal_deltas: Vec<(usize, glam::Vec3)>,
        replace: bool,
    },
    SetMorphDefaultWeight {
        node_id: NodeId,
        name: String,
        weight: f32,
    },
    ApplyProxyCageDeform {
        node_id: NodeId,
        divisions: [usize; 3],
        control_deltas: Vec<(usize, glam::Vec3)>,
        floor_y: Option<f32>,
        bake_as_morph: Option<String>,
    },
    BakeProceduralRibbon {
        params: crate::mesh::RibbonParams,
    },
    ApplyStickGizmoPose {
        params: crate::character::StickGizmoParams,
    },
    SetBoneScale {
        bone_id: BoneId,
        scale: glam::Vec3,
    },
    SetBoneProperties {
        bone_id: BoneId,
        rotation_limits_deg: PropertyPatch<([f32; 3], [f32; 3])>,
        inherit_rotation: Option<bool>,
        inherit_scale: Option<bool>,
        connected: Option<bool>,
        deform: Option<bool>,
        spring_stiffness: Option<f32>,
        spring_damping: Option<f32>,
        lod_level: Option<u8>,
        physics_collider: PropertyPatch<crate::character::BoneColliderMeta>,
    },
    SetChainPole {
        end_bone_id: BoneId,
        pole: Option<glam::Vec3>,
    },
    SolveChainIk {
        bone_ids: Vec<BoneId>,
        target: glam::Vec3,
        max_iterations: u32,
        tolerance: f32,
        pole: Option<glam::Vec3>,
    },
    UpsertRigConstraint {
        constraint: crate::character::BoneConstraint,
    },
    RemoveRigConstraint {
        name: String,
    },
    UpsertRigSocket {
        socket: crate::character::RigSocket,
    },
    RemoveRigSocket {
        name: String,
    },
    UpsertBoneGroup {
        group: crate::character::BoneGroup,
    },
    SavePosePreset {
        name: String,
    },
    ApplyPosePreset {
        name: String,
        flipped: bool,
    },
    DeletePosePreset {
        name: String,
    },
    MirrorRigPose {
        left_to_right: bool,
    },
    AddAnimationEvent {
        clip_index: usize,
        event: crate::character::AnimationEventKey,
    },
    RemoveAnimationEvent {
        clip_index: usize,
        event_index: usize,
    },
    ApplyFootRoll {
        heel_id: BoneId,
        ball_id: BoneId,
        toe_id: BoneId,
        roll_deg: f32,
    },
    CleanupMesh {
        node_id: NodeId,
        weld_epsilon: f32,
    },
    AddMeshModifier {
        node_id: NodeId,
        modifier: crate::mesh::MeshModifier,
    },
    RemoveMeshModifier {
        node_id: NodeId,
        index: usize,
    },
    MoveMeshModifier {
        node_id: NodeId,
        from_index: usize,
        to_index: usize,
    },
    ApplyMeshModifiers {
        node_id: NodeId,
    },
    ArrayLinearMesh {
        node_id: NodeId,
        params: crate::mesh::LinearArrayParams,
    },
    ArrayRadialMesh {
        node_id: NodeId,
        params: crate::mesh::RadialArrayParams,
    },
    LoopCutMesh {
        node_id: NodeId,
        params: crate::mesh::LoopCutParams,
    },
    DisplaceMeshNoise {
        node_id: NodeId,
        params: crate::mesh::DisplaceNoiseParams,
    },
    /// Manifold-safe CSG Boolean (`Union`, `Difference`, `Intersection`) between two LowPoly meshes (`D2a`).
    BooleanLowPolyMesh {
        target_node_id: NodeId,
        operand_node_id: NodeId,
        operation: crate::mesh::CsgOperation,
        delete_operand: bool,
        #[serde(default)]
        output_name: Option<String>,
    },
    /// Bridges/stitches edge loops or performs local SDF voxel-remesh smooth union (`D2a`).
    BridgeLowPolyMeshes {
        target_node_id: NodeId,
        other_node_id: Option<NodeId>,
        params: crate::mesh::MeshBridgeParams,
        delete_other: bool,
        #[serde(default)]
        output_name: Option<String>,
    },
    SetNodeExtras {
        node_id: NodeId,
        extras: std::collections::BTreeMap<String, String>,
    },
    SetCollisionHull {
        node_id: NodeId,
        hull: Option<crate::mesh::CollisionHull>,
    },
    SetMeshInstances {
        node_id: NodeId,
        transforms: Vec<Transform>,
    },
    /// Sets or clears per-instance RGBA color tints aligned with `SceneState::mesh_instances` (`AR4.2`).
    SetMeshInstanceTints {
        node_id: NodeId,
        tints: Vec<[f32; 4]>,
    },
    SetLookDevPreset {
        preset: crate::scene::LookDevPreset,
    },
    SaveCameraBookmark {
        bookmark: crate::scene::CameraBookmark,
    },
    DeleteCameraBookmark {
        index: usize,
    },
    AddReferenceImagePlane {
        plane: crate::scene::ReferenceImagePlane,
    },
    RemoveReferenceImagePlane {
        index: usize,
    },
    SetNprLookParams {
        params: crate::scene::NprLookParams,
    },
    SetPostProcess(crate::scene::PostProcessSettings),
    SetSumieSettings(crate::scene::SumieSettings),
    SetEnvironmentSettings(crate::scene::EnvironmentSettings),
    SetLightingSettings(crate::scene::LightingSettings),
    /// Adds a local/accent light node (`Point`, `Spot`, or `Rim`) to the scene graph (`C1b`).
    AddLightNode {
        name: String,
        light: crate::scene::SceneLight,
        transform: Transform,
        parent: Option<NodeId>,
    },
    /// Updates light parameters of an existing `NodeKind::Light` node (`C1b`).
    UpdateLightNode {
        node_id: NodeId,
        light: crate::scene::SceneLight,
    },
    /// Adds a projected decal volume (`Crack`, `Moss`, `Stain`, or `Custom`) to the scene graph (`C2e`).
    AddDecalNode {
        name: String,
        decal: crate::scene::DecalNode,
        transform: Transform,
        parent: Option<NodeId>,
    },
    /// Updates decal parameters of an existing `NodeKind::Decal` node (`C2e`).
    UpdateDecalNode {
        node_id: NodeId,
        decal: crate::scene::DecalNode,
    },
    /// Uploads or clears named custom RGBA albedo and/or tangent-space normal map textures
    /// referenced by `DecalNode::texture_id` (`AR3.3`).
    SetDecalTexture {
        texture_id: String,
        texture: Option<crate::mesh::MeshTexture>,
        normal_map: Option<crate::mesh::MeshTexture>,
    },
    /// Paints a directional/vertical vertex-color gradient across a `PolyMesh` (`C3b`).
    PaintMeshGradient {
        node_id: NodeId,
        params: crate::mesh::PaintGradientParams,
    },
    /// Sets or clears per-node `color_tint` & `roughness_offset` without duplicating palette slots (`C3b`).
    SetNodeMaterialOverride {
        node_id: NodeId,
        override_data: Option<crate::scene::NodeMaterialOverride>,
    },
    /// Remaps every reference to palette slot `from` -> `to` across all voxels, meshes, and pixels (`C3b`).
    RemapPaletteIndex {
        from: PaletteIndex,
        to: PaletteIndex,
        remove_source: bool,
    },
    /// Removes all palette slots unused across voxels, meshes, pixels, and `active_color` (`C3b`).
    PruneUnusedPalette,
    /// Inserts a reusable prefab subtree (nodes, payloads, optional palette entries) atomically (`D3a`).
    InsertPrefabSubtree {
        nodes: Vec<crate::scene::PrefabSubtreeNode>,
        palette_entries: Vec<(PaletteIndex, PaletteEntry)>,
        root_transform: Option<Transform>,
        overwrite_palette: bool,
    },
    /// Replaces the entire scene state (e.g. restoring a named checkpoint) while preserving `SceneUid` and Undo/Redo.
    ReplaceSceneState(#[serde(with = "arc_scene_serde")] Arc<SceneState>),
    /// Toggles strict read-only `View Renderer` walkthrough mode and/or active helper (`MF1c`, `§5.1`).
    SetViewRenderer {
        active: bool,
        helper: Option<crate::scene::ViewRendererHelper>,
    },
    /// Updates studio-wide structural clay, 3-ring view-range, and V-Fog settings (`MF1c`, `§5.2`).
    SetStudioRenderConfig(crate::scene::StudioRenderConfig),
    /// Registers or updates a modular `RenderRefEntry` (`studio/ref`) after validating `type_file` compatibility (`MF1c`).
    UpsertRenderRef(crate::scene::RenderRefEntry),
    /// Removes a modular `RenderRefEntry` by [`crate::scene::GroupPath`] (`MF1c`).
    RemoveRenderRef(crate::scene::GroupPath),
    /// Updates (or upgrades) a group's `type_file` after validating all member node kinds (`MF1c`, `§3`).
    SetGroupTypeFile {
        group_path: crate::scene::GroupPath,
        type_file: crate::scene::GroupTypeFile,
    },
    /// Imports a modular `.tessel`, `.glb`, or `.obj` asset into a target `group-scene`
    /// (standalone) or strict `.tesselstudio` `MainGroup -> ChildGroup -> Object` hierarchy
    /// atomically with `NodeId`, palette, and optional `CharacterRig` remapping (`MF3`, `SO1`).
    ImportModuleGroup {
        group_path: crate::scene::GroupPath,
        type_file: crate::scene::GroupTypeFile,
        nodes: Vec<crate::scene::PrefabSubtreeNode>,
        palette_entries: Vec<(PaletteIndex, PaletteEntry)>,
        root_parent: Option<NodeId>,
        root_transform: Option<Transform>,
        #[serde(default)]
        rig: Option<Box<CharacterRig>>,
        #[serde(default)]
        replace_existing_rig: bool,
        #[serde(default)]
        render_ref_template: Option<Box<crate::scene::RenderRefEntry>>,
        /// Optional studio Main Group label (`SO1`): when `Some(name)`, atomically creates
        /// the parent Main Group (`group-scenes/<main>`) anchor node + `RenderRefEntry` before
        /// inserting the Child Group (`group-scenes/<main>/<child>`) beneath it.
        #[serde(default)]
        create_main_group: Option<String>,
    },
    /// Marks or clears the explicit `.tesselstudio` workspace invariant flag.
    SetStudioWorkspace(bool),
    /// Atomically creates a `.tesselstudio` Main Group (`group-scenes/<main>`) or Child Group
    /// (`group-scenes/<main>/<child>`) along with its anchor `Group` node and `RenderRefEntry`.
    CreateStudioGroup {
        group_path: crate::scene::GroupPath,
        name: String,
        type_file: crate::scene::GroupTypeFile,
        transform: Transform,
    },
    /// Atomically executes a single-node creation command inside a registered `.tesselstudio`
    /// Child Group (`group-scenes/<main>/<child>`), parenting the node and updating `member_node_ids`.
    CreateInStudioChildGroup {
        child_group_path: crate::scene::GroupPath,
        #[serde(default)]
        parent_node: Option<NodeId>,
        command: Box<Command>,
    },
    /// Swaps Left <-> Right bone poses simultaneously across X (`CH-06`).
    SwapRigPoseLR,
    /// Retargets Mixamo-named bone channels onto the active `CharacterRig` (`CH-04`).
    RetargetClipFromMixamo {
        tracks: Vec<(String, Vec<Keyframe>)>,
        clip_name: String,
        duration_secs: f32,
        height_scale: f32,
        activate: bool,
    },
    /// Creates a standalone [`crate::scene::SceneClip`] on `SceneState::scene_animation` without creating a rig (`CH-01`).
    AddSceneClip {
        name: String,
        duration_secs: f32,
        activate: bool,
    },
    /// Updates metadata (`name`, `duration_secs`, `looping`, `stepped_fps`) of a standalone [`crate::scene::SceneClip`] (`CH-01`).
    UpdateSceneClipMeta {
        clip_index: usize,
        name: Option<String>,
        duration_secs: Option<f32>,
        looping: Option<bool>,
        stepped_fps: Option<Option<f32>>,
    },
    /// Replaces a standalone [`crate::scene::SceneClip`] wholesale (e.g. after Dope Sheet keyframe drag/paste) (`CH-01`, `CH-05`).
    ReplaceSceneClip {
        clip_index: usize,
        clip: crate::scene::SceneClip,
        activate: bool,
    },
    /// Removes a standalone [`crate::scene::SceneClip`] by index (`CH-01`).
    RemoveSceneClip {
        clip_index: usize,
    },
    /// Selects the active standalone [`crate::scene::SceneClip`] (`CH-01`).
    SetActiveSceneClip {
        clip_index: usize,
    },
    /// Scrubs or toggles playback on `SceneState::scene_animation` (`CH-01`).
    SetScenePlayback {
        time_secs: f32,
        playing: Option<bool>,
    },
    /// Upserts a node transform keyframe on a standalone [`crate::scene::SceneClip`] (`CH-01`).
    SetSceneNodeTransformKeyframe {
        clip_index: usize,
        node_id: NodeId,
        keyframe: Keyframe,
    },
    /// Removes a node transform keyframe from a standalone [`crate::scene::SceneClip`] (`CH-01`).
    RemoveSceneNodeTransformKeyframe {
        clip_index: usize,
        node_id: NodeId,
        time_secs: f32,
    },
    /// Upserts a visibility keyframe on a standalone [`crate::scene::SceneClip`] (`CH-01`).
    SetSceneVisibilityKeyframe {
        clip_index: usize,
        node_id: NodeId,
        time_secs: f32,
        visible: bool,
    },
    /// Removes a visibility keyframe from a standalone [`crate::scene::SceneClip`] (`CH-01`).
    RemoveSceneVisibilityKeyframe {
        clip_index: usize,
        node_id: NodeId,
        time_secs: f32,
    },
    /// Upserts a morph target weight keyframe on a standalone [`crate::scene::SceneClip`] (`CH-01`).
    SetSceneMorphWeightKeyframe {
        clip_index: usize,
        node_id: NodeId,
        target: String,
        time_secs: f32,
        weight: f32,
    },
    /// Removes a morph target weight keyframe from a standalone [`crate::scene::SceneClip`] (`CH-01`).
    RemoveSceneMorphWeightKeyframe {
        clip_index: usize,
        node_id: NodeId,
        target: String,
        time_secs: f32,
    },
    /// Upserts a camera pose keyframe on a standalone [`crate::scene::SceneClip`] (`CH-01`).
    SetSceneCameraKeyframe {
        clip_index: usize,
        keyframe: crate::scene::CameraKeyframe,
    },
    /// Removes a camera pose keyframe from a standalone [`crate::scene::SceneClip`] (`CH-01`).
    RemoveSceneCameraKeyframe {
        clip_index: usize,
        time_secs: f32,
    },
    /// Appends an event marker on a standalone [`crate::scene::SceneClip`] (`CH-01`).
    AddSceneClipEvent {
        clip_index: usize,
        event: crate::character::AnimationEventKey,
    },
    /// Removes an event marker from a standalone [`crate::scene::SceneClip`] (`CH-01`).
    RemoveSceneClipEvent {
        clip_index: usize,
        event_index: usize,
    },
    /// Inserts or replaces an isolated group-scoped [`CharacterRig`] (`TS5`).
    UpsertScopedRig {
        rig_id: String,
        group_path: crate::scene::GroupPath,
        rig: Box<CharacterRig>,
    },
    /// Removes a group-scoped [`CharacterRig`] by `rig_id` (`TS5`).
    RemoveScopedRig {
        rig_id: String,
    },
    /// Updates playback clip/time/playing state on a group-scoped [`CharacterRig`] and evaluates its pose (`TS5`).
    SetScopedRigPlayback {
        rig_id: String,
        clip_index: Option<usize>,
        time_secs: Option<f32>,
        playing: Option<bool>,
    },
    /// Rotates a bone on a group-scoped [`CharacterRig`] (`TS5`).
    SetScopedRigBoneRotation {
        rig_id: String,
        bone_id: BoneId,
        rotation: glam::Quat,
    },
    /// Upserts a synchronized track on [`crate::scene::MasterSequencerState`] (`TS5`).
    UpsertMasterSequencerTrack(crate::scene::MasterSequencerTrack),
    /// Removes a track by `track_id` from [`crate::scene::MasterSequencerState`] (`TS5`).
    RemoveMasterSequencerTrack {
        track_id: String,
    },
    /// Updates Master Sequencer playback state (`time_secs`, `playing`, `duration_secs`, `looping`)
    /// and evaluates all synchronized tracks (`TS5`).
    SetMasterSequencerPlayback {
        time_secs: Option<f32>,
        playing: Option<bool>,
        duration_secs: Option<f32>,
        looping: Option<bool>,
    },
    /// Updates streaming residency state (`loaded` / `proxy_bbox` / `unloaded`) for a studio group (`TS6`).
    SetGroupLoadState {
        group_path: crate::scene::GroupPath,
        load_state: crate::scene::GroupLoadState,
    },
    /// Non-destructively isolates a studio `MainGroup` or `ChildGroup` for review, or clears solo when `None` (`TS7`).
    SetSoloGroup(Option<crate::scene::GroupPath>),
    /// Configures the real-time world-space GPU section clipping plane (`TS7`).
    SetSectionPlane(crate::scene::SectionPlaneState),
    Transaction(Vec<Command>),
}

/// Minimal inverse operation captured when applying a `Command`.
#[derive(Debug, Clone, PartialEq)]
pub enum UndoDelta {
    RestoreMode(AppMode),
    RemoveNode {
        id: NodeId,
        previous_selection: Option<NodeId>,
    },
    RestoreNode {
        node: Box<SceneNode>,
        pixel_canvas: Option<Box<PixelCanvas>>,
        voxel_volume: Option<Arc<VoxelVolume>>,
        voxel_flipbook: Option<Box<crate::voxel::VoxelFlipbook>>,
        lowpoly_mesh: Option<Arc<PolyMesh>>,
        previous_selection: Option<NodeId>,
        previous_selected_face: Option<FaceId>,
        orphaned_children: Vec<NodeId>,
        previous_rig: Option<Box<CharacterRig>>,
        previous_extras: Option<std::collections::BTreeMap<String, String>>,
        previous_collision_hull: Option<crate::mesh::CollisionHull>,
        previous_mesh_instances: Option<Vec<Transform>>,
        previous_mesh_instance_tints: Option<Vec<[f32; 4]>>,
        previous_material_override: Option<crate::scene::NodeMaterialOverride>,
        previous_light: Option<crate::scene::SceneLight>,
        previous_decal: Option<crate::scene::DecalNode>,
        previous_render_refs: Vec<(crate::scene::GroupPath, bool, bool)>,
        removed_render_ref: Option<(crate::scene::GroupPath, Box<crate::scene::RenderRefEntry>)>,
        previous_locked: bool,
    },
    RestoreSelection(Option<NodeId>),
    RestoreNodeTransform {
        node_id: NodeId,
        previous: Transform,
    },
    RestoreNodeParent {
        node_id: NodeId,
        previous: Option<NodeId>,
        moved_render_refs: Vec<(
            NodeId,
            Option<crate::scene::GroupPath>,
            crate::scene::GroupPath,
        )>,
        previous_name: Option<String>,
    },
    RestoreLightDirection {
        azimuth: f32,
        elevation: f32,
    },
    RestoreShadingMode(crate::scene::ViewportShadingMode),
    RestoreDraftMode(bool),
    RestorePaletteEntry {
        index: PaletteIndex,
        previous: Option<PaletteEntry>,
    },
    RestorePixels {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        previous_pixels: Vec<PixelEdit>,
    },
    RemovePixelLayer {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        previous_active: usize,
    },
    RestorePixelLayerVisible {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        previous: bool,
    },
    RestorePixelTiles {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        tiles: Vec<crate::pixel::PixelTileSnapshot>,
    },
    PopPixelFrame {
        node_id: NodeId,
        previous_active: usize,
    },
    RestoreActivePixelFrame {
        node_id: NodeId,
        previous_active: usize,
    },
    RestoreActivePixelLayer {
        node_id: NodeId,
        frame: FrameIndex,
        previous_active: usize,
    },
    RestorePixelFps {
        node_id: NodeId,
        previous: u16,
    },
    RestoreVoxels {
        node_id: NodeId,
        previous_voxels: Vec<VoxelEdit>,
    },
    RestoreLowPolyMesh {
        node_id: NodeId,
        previous_mesh: Arc<PolyMesh>,
    },
    RestoreMeshTexturePixels {
        node_id: NodeId,
        was_none: bool,
        previous_pixels: Vec<(usize, [u8; 4])>,
    },
    RestoreMeshTextureFull {
        node_id: NodeId,
        previous: Option<Arc<MeshTexture>>,
    },
    RestoreMeshNormalMap {
        node_id: NodeId,
        previous: Option<Arc<MeshTexture>>,
    },
    RestoreMeshAoMap {
        node_id: NodeId,
        previous: Option<Arc<MeshTexture>>,
    },
    RestoreMeshRoughnessMap {
        node_id: NodeId,
        previous: Option<Arc<MeshTexture>>,
    },
    RestoreMeshLightmap {
        node_id: NodeId,
        previous: Option<Arc<MeshTexture>>,
    },
    RestoreMeshNprSlot {
        node_id: NodeId,
        slot: crate::mesh::NprTextureSlot,
        previous: Option<Arc<MeshTexture>>,
    },
    RestoreMeshVertexPositions {
        node_id: NodeId,
        previous: Vec<(usize, glam::Vec3)>,
    },
    RestoreMeshPaintLayers {
        node_id: NodeId,
        previous_layers: Vec<MeshPaintLayer>,
        previous_active: Option<u32>,
        previous_texture: Option<Arc<MeshTexture>>,
    },
    RestoreMeshPaintLayerPixels {
        node_id: NodeId,
        layer_id: u32,
        previous_pixels: Vec<(usize, [u8; 4])>,
    },
    RestoreMeshVertexColors {
        node_id: NodeId,
        previous: std::collections::BTreeMap<usize, [f32; 4]>,
    },
    RestoreMeshCreaseEdges {
        node_id: NodeId,
        previous: Vec<(usize, usize)>,
    },
    RestoreMeshSmoothShading {
        node_id: NodeId,
        previous: bool,
        previous_auto_smooth_angle_deg: Option<f32>,
    },
    RestoreMeshMaterial {
        node_id: NodeId,
        previous: MeshMaterial,
    },
    RestoreCharacterRig(Option<CharacterRig>),
    RestoreAnimationPlayback {
        previous_active_animation: usize,
        previous_playback_time: f32,
        previous_playing: bool,
        previous_bone_poses: Vec<(BoneId, Transform)>,
        previous_morph_weights: std::collections::BTreeMap<(NodeId, String), f32>,
        previous_node_visibility: std::collections::BTreeMap<NodeId, bool>,
        previous_node_parent_overrides:
            std::collections::BTreeMap<NodeId, crate::character::ParentSwitchKey>,
        previous_node_transform_overrides: std::collections::BTreeMap<NodeId, Keyframe>,
    },
    RestoreBoneName {
        bone_id: BoneId,
        previous: String,
    },
    RestoreBoneRotation {
        bone_id: BoneId,
        previous: Quat,
    },
    RestoreBoneRotations(Vec<(BoneId, Quat)>),
    RestoreMorphDefaultWeight {
        node_id: NodeId,
        name: String,
        previous_mesh: Arc<PolyMesh>,
        previous_rig_weight: Option<Option<f32>>,
    },
    RestoreBoneTranslation {
        bone_id: BoneId,
        previous: glam::Vec3,
    },
    RestoreBoneScale {
        bone_id: BoneId,
        previous: glam::Vec3,
    },
    RestoreBone {
        bone_id: BoneId,
        previous: Box<Bone>,
    },
    RestoreSelectedBone(Option<BoneId>),
    RestoreBoneRestPosition {
        bone_id: BoneId,
        previous_rest: glam::Vec3,
        previous_pose: glam::Vec3,
    },
    RestoreBoneRestRotation {
        bone_id: BoneId,
        previous_rest: Quat,
        previous_pose: Quat,
    },
    RestoreClipLayers(Vec<ClipLayer>),
    RestoreNodeBoneBinding {
        node_id: NodeId,
        previous: Option<BoneId>,
    },
    RestoreNodeRigSkinned {
        node_id: NodeId,
        previous_unrigged: bool,
        previous_voxel_smooth: bool,
    },
    RevertSplitVoxelByRig {
        source_node_id: NodeId,
        previous_source_visible: bool,
        created_nodes: Vec<NodeId>,
        previous_selection: Option<NodeId>,
        previous_bindings: Vec<SkinBinding>,
        previous_render_ref_members:
            Option<(crate::scene::GroupPath, std::collections::BTreeSet<NodeId>)>,
    },
    RestoreVoxelFlipbook {
        node_id: NodeId,
        previous_volume: Arc<VoxelVolume>,
        previous_flipbook: Option<Box<crate::voxel::VoxelFlipbook>>,
    },
    PopAnimationClip {
        previous_active: usize,
        previous_time: f32,
    },
    RestoreAnimationClip {
        clip_index: usize,
        previous: AnimationClip,
    },
    RestoreNodeVisibility {
        node_id: NodeId,
        previous: bool,
    },
    RestoreNodeLocked {
        node_id: NodeId,
        previous: bool,
    },
    RestoreGroupLocked {
        group_path: crate::scene::GroupPath,
        previous: bool,
    },
    RestoreNodeName {
        node_id: NodeId,
        previous: String,
    },
    RestorePixelLayerOpacity {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        previous: f32,
    },
    RestorePixelOnionSkin {
        node_id: NodeId,
        previous: bool,
    },
    RestorePixelOnionSkinSettings {
        node_id: NodeId,
        previous_enabled: bool,
        previous_settings: crate::pixel::OnionSkinSettings,
    },
    RestorePixelCanvas {
        node_id: NodeId,
        previous: Box<PixelCanvas>,
    },
    RestorePixelLayer {
        node_id: NodeId,
        frame: FrameIndex,
        index: usize,
        layer: Box<PixelLayer>,
        previous_active: usize,
    },
    RestorePixelLayerName {
        node_id: NodeId,
        frame: FrameIndex,
        layer_id: LayerId,
        previous: String,
    },
    RestorePixelLayerOrder {
        node_id: NodeId,
        frame: FrameIndex,
        from_index: usize,
        to_index: usize,
        previous_active: usize,
    },
    RestorePixelFrame {
        node_id: NodeId,
        frame: FrameIndex,
        previous: Box<PixelFrame>,
    },
    RestoreDeletedPixelFrame {
        node_id: NodeId,
        index: usize,
        frame: Box<PixelFrame>,
        previous_active: usize,
    },
    RemoveInsertedPixelFrame {
        node_id: NodeId,
        index: usize,
        previous_active: usize,
    },
    RestorePixelFrameOrder {
        node_id: NodeId,
        from_index: usize,
        to_index: usize,
        previous_active: usize,
    },
    RestoreMeshProxyNormals {
        node_id: NodeId,
        previous: std::collections::BTreeMap<usize, glam::Vec3>,
    },
    MoveMeshModifier {
        node_id: NodeId,
        from_index: usize,
        to_index: usize,
    },
    RestoreNodeExtras {
        node_id: NodeId,
        previous: Option<std::collections::BTreeMap<String, String>>,
    },
    RestoreCollisionHull {
        node_id: NodeId,
        previous: Option<crate::mesh::CollisionHull>,
    },
    RestoreMeshInstances {
        node_id: NodeId,
        previous: Option<Vec<Transform>>,
    },
    RestoreMeshInstanceTints {
        node_id: NodeId,
        previous: Option<Vec<[f32; 4]>>,
    },
    RestoreLookDevPreset(crate::scene::LookDevPreset),
    RestoreCameraBookmarks(Vec<crate::scene::CameraBookmark>),
    RestoreReferencePlanes(Vec<crate::scene::ReferenceImagePlane>),
    RestoreNprLookParams {
        previous: crate::scene::NprLookParams,
        previous_post_process: crate::scene::PostProcessSettings,
    },
    RestorePostProcess {
        previous: crate::scene::PostProcessSettings,
        previous_npr_bloom: f32,
    },
    RestoreSumieSettings(crate::scene::SumieSettings),
    RestoreEnvironmentSettings(crate::scene::EnvironmentSettings),
    RestoreLightingSettings(crate::scene::LightingSettings),
    RestoreLightNode {
        node_id: NodeId,
        previous: crate::scene::SceneLight,
    },
    RestoreDecalNode {
        node_id: NodeId,
        previous: crate::scene::DecalNode,
    },
    RestoreDecalTexture {
        texture_id: String,
        previous_texture: Option<crate::mesh::MeshTexture>,
        previous_normal_map: Option<crate::mesh::MeshTexture>,
    },
    RestoreNodeMaterialOverride {
        node_id: NodeId,
        previous: Option<crate::scene::NodeMaterialOverride>,
    },
    RestorePaletteRemap {
        from: PaletteIndex,
        voxel_coords: Vec<(NodeId, VoxelCoord)>,
        mesh_faces: Vec<(NodeId, usize)>,
        pixel_cells: Vec<(NodeId, usize, usize, usize)>,
        previous_active_color: PaletteIndex,
        removed_entry: Option<PaletteEntry>,
    },
    RestorePrunedPalette(Vec<(PaletteIndex, PaletteEntry)>),
    RemovePrefabSubtree {
        inserted_ids: Vec<NodeId>,
        previous_selection: Option<NodeId>,
        previous_palette: Vec<(PaletteIndex, Option<PaletteEntry>)>,
    },
    RestoreSceneState(Arc<SceneState>),
    RestoreViewRenderer(crate::scene::ViewRendererState),
    RestoreStudioRenderConfig(crate::scene::StudioRenderConfig),
    RestoreRenderRef {
        group_path: crate::scene::GroupPath,
        previous: Option<crate::scene::RenderRefEntry>,
    },
    RestoreGroupTypeFile {
        group_path: crate::scene::GroupPath,
        previous: crate::scene::GroupTypeFile,
    },
    RemoveImportedModuleGroup {
        inserted_ids: Vec<NodeId>,
        group_path: crate::scene::GroupPath,
        previous_render_ref: Option<Box<crate::scene::RenderRefEntry>>,
        main_group_path: Option<crate::scene::GroupPath>,
        previous_main_render_ref: Option<Box<crate::scene::RenderRefEntry>>,
        previous_selection: Option<NodeId>,
        previous_palette: Vec<(PaletteIndex, Option<PaletteEntry>)>,
        previous_rig: Option<Box<CharacterRig>>,
        rig_was_modified: bool,
        previous_studio_workspace: bool,
    },
    RestoreStudioWorkspace(bool),
    RemoveStudioGroup {
        id: NodeId,
        group_path: crate::scene::GroupPath,
        previous_selection: Option<NodeId>,
        previous_studio_workspace: bool,
    },
    RestoreSceneAnimation(Box<crate::scene::SceneAnimationState>),
    RestoreGroupPalette {
        group_path: crate::scene::GroupPath,
        previous: Option<crate::palette::Palette>,
    },
    RestoreStudioScenarios(Box<crate::scene::StudioScenarioState>),
    RestoreScopedRig {
        rig_id: String,
        previous: Option<Box<crate::scene::ScopedRig>>,
    },
    RestoreMasterSequencer {
        previous: Box<crate::scene::MasterSequencerState>,
        previous_scoped_rigs: Option<std::collections::BTreeMap<String, crate::scene::ScopedRig>>,
        previous_global_rig: Option<Option<Box<CharacterRig>>>,
        previous_scene_anim: Option<Box<crate::scene::SceneAnimationState>>,
    },
    RestoreGroupLoadState {
        group_path: crate::scene::GroupPath,
        previous: crate::scene::GroupLoadState,
    },
    RestoreSoloGroup(Option<crate::scene::GroupPath>),
    RestoreSectionPlane(crate::scene::SectionPlaneState),
    Transaction(Vec<UndoDelta>),
}

pub(super) fn insert_validated_scene_node(
    scene: &mut SceneState,
    raw_name: &str,
    kind: NodeKind,
    parent: Option<NodeId>,
    transform: Transform,
) -> Result<(NodeId, Option<NodeId>), CoreError> {
    let name = if scene.is_studio_workspace() && !scene.bypass_studio_create_guard {
        crate::scene::allocate_unique_sibling_name(scene, parent, raw_name, None)?
    } else {
        crate::scene::validate_node_name(raw_name)?
    };
    let studio_target_child_gp = if scene.is_studio_workspace() && !scene.bypass_studio_create_guard
    {
        let Some(pid) = parent else {
            return Err(CoreError::StudioHierarchyViolation(format!(
                "cannot create '{name}' ({kind:?}) at scene root in TesselStudio; place objects inside a Child Group (or create groups via Command::CreateStudioGroup)"
            )));
        };
        if let Some(main_gp) = crate::scene::is_node_studio_main_group_root(scene, pid) {
            return Err(CoreError::StudioHierarchyViolation(format!(
                "cannot create '{name}' ({kind:?}) directly under Main Group '{}'; place objects inside a Child Group (or create Child Groups via Command::CreateStudioGroup)",
                main_gp.as_str()
            )));
        }
        let Some(child_gp) = crate::scene::resolve_studio_child_group_for_node(scene, pid) else {
            return Err(CoreError::StudioHierarchyViolation(format!(
                "parent node {} is not inside a registered TesselStudio Child Group ('group-scenes/<main>/<child>')",
                pid.0
            )));
        };
        if let Some(entry) = scene.render_refs.get(&child_gp) {
            if !entry.type_file.allows_node_kind(kind) {
                return Err(CoreError::GroupTypeMismatch {
                    group_path: child_gp.to_string(),
                    expected: entry.type_file.to_string(),
                    kind,
                });
            }
        }
        Some(child_gp)
    } else {
        None
    };

    let id = scene.allocate_node_id();
    let previous_selection = scene.selected_node;
    scene.nodes.insert(
        id,
        SceneNode {
            id,
            name,
            kind,
            visible: true,
            parent,
            transform,
        },
    );
    if let Some(child_gp) = studio_target_child_gp {
        if let Some(entry) = scene.render_refs.get_mut(&child_gp) {
            entry.member_node_ids.insert(id);
            entry.dirty = true;
        }
        let _ = scene.recompute_render_ref_bounds(&child_gp);
    }
    scene.selected_node = Some(id);
    scene.selected_face = None;
    scene.mesh_selection.clear();
    if kind != NodeKind::PolyMesh {
        scene.mesh_edit_mode = crate::mesh::MeshEditMode::Object;
    }
    Ok((id, previous_selection))
}

impl Command {
    /// Returns `true` when this command is permitted while strict read-only `View Renderer` mode is active.
    pub const fn allowed_in_view_renderer(&self) -> bool {
        matches!(
            self,
            Self::SetViewRenderer { .. }
                | Self::SetActiveStudioScenario(_)
                | Self::SetSoloGroup(_)
                | Self::SetSectionPlane(_)
        )
    }

    /// Applies this command to `scene` through the centralized Studio Invariant Gate (`TS1`),
    /// returning an `UndoDelta` for deterministic undo and atomically rolling back on violation.
    pub fn apply(&self, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
        crate::command::studio_gate::pre_check_command(self, scene)?;
        let outer = scene.studio_gate_depth == 0;
        scene.studio_gate_depth = scene.studio_gate_depth.saturating_add(1);
        let apply_res = self.apply_inner(scene);
        scene.studio_gate_depth = scene.studio_gate_depth.saturating_sub(1);
        let delta = apply_res?;
        if outer {
            if let Err(err) = crate::command::studio_gate::post_check_studio_invariants(scene, self)
            {
                let _ = delta.revert(scene);
                return Err(err);
            }
            crate::command::studio_gate::mark_affected_groups_dirty(scene, self, &delta);
        }
        Ok(delta)
    }

    fn apply_inner(&self, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
        match self {
            Self::SetMode(..)
            | Self::CreateNode { .. }
            | Self::DeleteNode(..)
            | Self::SelectNode(..)
            | Self::SetNodeTransform { .. }
            | Self::SetNodeParent { .. }
            | Self::SetNodeLocked { .. }
            | Self::SetGroupLocked { .. }
            | Self::SetGroupLoadState { .. }
            | Self::SetSoloGroup(..)
            | Self::SetSectionPlane(..)
            | Self::RepairStudioScene
            | Self::SetLinkedModule { .. }
            | Self::ReloadLinkedModuleGroup { .. }
            | Self::SetGroupPaletteEntry { .. }
            | Self::SetGroupPalette { .. }
            | Self::UpsertStudioScenario(..)
            | Self::RemoveStudioScenario { .. }
            | Self::SetActiveStudioScenario(..)
            | Self::UpsertScopedRig { .. }
            | Self::RemoveScopedRig { .. }
            | Self::SetScopedRigPlayback { .. }
            | Self::SetScopedRigBoneRotation { .. }
            | Self::UpsertMasterSequencerTrack(..)
            | Self::RemoveMasterSequencerTrack { .. }
            | Self::SetMasterSequencerPlayback { .. }
            | Self::SetLightDirection { .. }
            | Self::SetShadingMode(..)
            | Self::SetDraftMode(..)
            | Self::SetPaletteEntry { .. }
            | Self::CreateGroupNode { .. }
            | Self::DuplicateNode { .. }
            | Self::RenameNode { .. }
            | Self::ClearScene
            | Self::ResetCharacterPose
            | Self::SetNodeExtras { .. }
            | Self::SetCollisionHull { .. }
            | Self::SetMeshInstances { .. }
            | Self::SetMeshInstanceTints { .. }
            | Self::SetLookDevPreset { .. }
            | Self::SaveCameraBookmark { .. }
            | Self::DeleteCameraBookmark { .. }
            | Self::AddReferenceImagePlane { .. }
            | Self::RemoveReferenceImagePlane { .. }
            | Self::SetNprLookParams { .. }
            | Self::SetPostProcess(..)
            | Self::SetSumieSettings(..)
            | Self::SetEnvironmentSettings(..)
            | Self::SetLightingSettings(..)
            | Self::AddLightNode { .. }
            | Self::UpdateLightNode { .. }
            | Self::AddDecalNode { .. }
            | Self::UpdateDecalNode { .. }
            | Self::SetDecalTexture { .. }
            | Self::SetNodeMaterialOverride { .. }
            | Self::RemapPaletteIndex { .. }
            | Self::PruneUnusedPalette
            | Self::InsertPrefabSubtree { .. }
            | Self::ReplaceSceneState(..)
            | Self::SetViewRenderer { .. }
            | Self::SetStudioRenderConfig(..)
            | Self::UpsertRenderRef(..)
            | Self::RemoveRenderRef(..)
            | Self::SetGroupTypeFile { .. }
            | Self::ImportModuleGroup { .. }
            | Self::SetStudioWorkspace(..)
            | Self::CreateStudioGroup { .. }
            | Self::CreateInStudioChildGroup { .. }
            | Self::AddSceneClip { .. }
            | Self::UpdateSceneClipMeta { .. }
            | Self::ReplaceSceneClip { .. }
            | Self::RemoveSceneClip { .. }
            | Self::SetActiveSceneClip { .. }
            | Self::SetScenePlayback { .. }
            | Self::SetSceneNodeTransformKeyframe { .. }
            | Self::RemoveSceneNodeTransformKeyframe { .. }
            | Self::SetSceneVisibilityKeyframe { .. }
            | Self::RemoveSceneVisibilityKeyframe { .. }
            | Self::SetSceneMorphWeightKeyframe { .. }
            | Self::RemoveSceneMorphWeightKeyframe { .. }
            | Self::SetSceneCameraKeyframe { .. }
            | Self::RemoveSceneCameraKeyframe { .. }
            | Self::AddSceneClipEvent { .. }
            | Self::RemoveSceneClipEvent { .. } => scene_cmd::apply(self, scene),
            Self::CreateVoxelVolume { .. }
            | Self::ImportVoxelVolume { .. }
            | Self::SetVoxels { .. }
            | Self::FillVoxelBox { .. }
            | Self::ConvertPixelToVoxel { .. }
            | Self::ConvertVoxelToLowPoly { .. }
            | Self::SplitVoxelVolumeByRig { .. }
            | Self::AddVoxelFlipbookFrame { .. }
            | Self::RemoveVoxelFlipbookFrame { .. }
            | Self::SetVoxelFlipbookFrame { .. }
            | Self::SetVoxelFlipbookFps { .. } => voxel_cmd::apply(self, scene),
            Self::CreatePixelCanvas { .. }
            | Self::ResizePixelCanvas { .. }
            | Self::DrawPixels { .. }
            | Self::AddPixelLayer { .. }
            | Self::SetPixelLayerVisible { .. }
            | Self::AddPixelFrame { .. }
            | Self::FloodFillPixels { .. }
            | Self::SetActivePixelFrame { .. }
            | Self::SetActivePixelLayer { .. }
            | Self::SetPixelFps { .. }
            | Self::SetPixelLayerOpacity { .. }
            | Self::SetPixelOnionSkin { .. }
            | Self::SetPixelOnionSkinSettings { .. }
            | Self::DeletePixelLayer { .. }
            | Self::RenamePixelLayer { .. }
            | Self::ReorderPixelLayer { .. }
            | Self::MergePixelLayerDown { .. }
            | Self::DeletePixelFrame { .. }
            | Self::DuplicatePixelFrame { .. }
            | Self::ReorderPixelFrame { .. }
            | Self::ClearPixelRect { .. }
            | Self::MovePixelRect { .. }
            | Self::FlipPixelRect { .. }
            | Self::PastePixelClipboard { .. } => pixel_cmd::apply(self, scene),
            Self::CreatePrimitiveMesh { .. }
            | Self::CreateTerrainMesh { .. }
            | Self::CreateCurveTubeMesh { .. }
            | Self::CreateSweepMesh { .. }
            | Self::ImportLowPolyMesh { .. }
            | Self::ReplaceLowPolyMesh { .. }
            | Self::CreateBillboardMesh { .. }
            | Self::ExtrudeMeshFace { .. }
            | Self::ExtrudeMeshFaces { .. }
            | Self::InsetMeshFace { .. }
            | Self::InsetMeshFaces { .. }
            | Self::TranslateMeshFace { .. }
            | Self::MoveMeshVertices { .. }
            | Self::SetMeshVertex { .. }
            | Self::SetMeshVerticesBatch { .. }
            | Self::SetMeshFaceMaterials { .. }
            | Self::MirrorLowPolyMesh { .. }
            | Self::TaperLowPolyMesh { .. }
            | Self::BendLowPolyMesh { .. }
            | Self::SetMeshOrigin { .. }
            | Self::ApplyMeshTransform { .. }
            | Self::WeldMeshVertices { .. }
            | Self::FlipMeshNormals { .. }
            | Self::RecalculateMeshNormals { .. }
            | Self::JoinLowPolyMeshes { .. }
            | Self::SetMeshFaceUvs { .. }
            | Self::SetMeshVertexWeights { .. }
            | Self::PaintMeshWeights { .. }
            | Self::ClearMeshVertexWeights { .. }
            | Self::ProcessMeshSkinWeights { .. }
            | Self::AddMorphDelta { .. }
            | Self::ClearMorphs { .. }
            | Self::SmoothSubdivideMesh { .. }
            | Self::BevelMesh { .. }
            | Self::DecimateMesh { .. }
            | Self::SetMeshSmoothShading { .. }
            | Self::SetMeshMaterial { .. }
            | Self::PaintMeshTexture { .. }
            | Self::PaintMeshSpot3D { .. }
            | Self::PaintMeshLine { .. }
            | Self::PaintMeshRect { .. }
            | Self::ProjectMeshUvs { .. }
            | Self::AutoUnwrapMesh { .. }
            | Self::SubdivideMeshFace { .. }
            | Self::FillMeshTexture { .. }
            | Self::SetMeshTexture { .. }
            | Self::SetMeshNormalMap { .. }
            | Self::SetMeshAoMap { .. }
            | Self::SetMeshRoughnessMap { .. }
            | Self::SetMeshLightmap { .. }
            | Self::SetMeshNprSlot { .. }
            | Self::SetMeshUvSeams { .. }
            | Self::NormalizeMeshTexelDensity { .. }
            | Self::SculptMeshStroke { .. }
            | Self::AddMeshPaintLayer { .. }
            | Self::SetMeshPaintLayer { .. }
            | Self::DeleteMeshPaintLayer { .. }
            | Self::SetMeshVertexColors { .. }
            | Self::ClearMeshVertexColors { .. }
            | Self::PaintMeshGradient { .. }
            | Self::SetMeshProxyNormals { .. }
            | Self::SetMeshCreaseEdges { .. }
            | Self::ClearMeshTexture { .. }
            | Self::SetMorphTargetDeltas { .. }
            | Self::SetMorphDefaultWeight { .. }
            | Self::ApplyProxyCageDeform { .. }
            | Self::BakeProceduralRibbon { .. }
            | Self::CleanupMesh { .. }
            | Self::AddMeshModifier { .. }
            | Self::RemoveMeshModifier { .. }
            | Self::MoveMeshModifier { .. }
            | Self::ApplyMeshModifiers { .. }
            | Self::ArrayLinearMesh { .. }
            | Self::ArrayRadialMesh { .. }
            | Self::LoopCutMesh { .. }
            | Self::DisplaceMeshNoise { .. }
            | Self::BooleanLowPolyMesh { .. }
            | Self::BridgeLowPolyMeshes { .. } => mesh_cmd::apply(self, scene),
            Self::UpdateAnimationClipMeta { .. }
            | Self::ApplyBipedRig
            | Self::ApplyHumanoidRig
            | Self::SetCharacterRig { .. }
            | Self::AddBone { .. }
            | Self::RenameBone { .. }
            | Self::ReparentBone { .. }
            | Self::SetBoneRotation { .. }
            | Self::SetBoneTranslation { .. }
            | Self::SetBoneRestPosition { .. }
            | Self::SetBoneRestRotation { .. }
            | Self::SolveTwoBoneIk { .. }
            | Self::SolveChainIk { .. }
            | Self::BindNodeToBone { .. }
            | Self::SetNodeBoneMask { .. }
            | Self::SetNodeRigSkinned { .. }
            | Self::AddAnimationClip { .. }
            | Self::SetAnimationKeyframe { .. }
            | Self::RemoveAnimationKeyframe { .. }
            | Self::SetMorphWeightKeyframe { .. }
            | Self::SetVisibilityKeyframe { .. }
            | Self::RemoveVisibilityKeyframe { .. }
            | Self::SetParentSwitchKeyframe { .. }
            | Self::RemoveParentSwitchKeyframe { .. }
            | Self::SetClipLayers { .. }
            | Self::UpsertAnimationClip { .. }
            | Self::ReplaceAnimationClip { .. }
            | Self::RemoveMorphWeightKeyframe { .. }
            | Self::SetActiveAnimationClip { .. }
            | Self::RemoveAnimationClip { .. }
            | Self::RemoveBone { .. }
            | Self::SetNodeTransformKeyframe { .. }
            | Self::RemoveNodeTransformKeyframe { .. }
            | Self::SetNodeVisibility { .. }
            | Self::SetAnimationPlaybackTime { .. }
            | Self::CreateBoneGrid { .. }
            | Self::BakeClothGridAnimation { .. }
            | Self::ApplyStickGizmoPose { .. }
            | Self::SetBoneScale { .. }
            | Self::SetBoneProperties { .. }
            | Self::SetChainPole { .. }
            | Self::UpsertRigConstraint { .. }
            | Self::RemoveRigConstraint { .. }
            | Self::UpsertRigSocket { .. }
            | Self::RemoveRigSocket { .. }
            | Self::UpsertBoneGroup { .. }
            | Self::SavePosePreset { .. }
            | Self::ApplyPosePreset { .. }
            | Self::DeletePosePreset { .. }
            | Self::MirrorRigPose { .. }
            | Self::SwapRigPoseLR
            | Self::RetargetClipFromMixamo { .. }
            | Self::AddAnimationEvent { .. }
            | Self::RemoveAnimationEvent { .. }
            | Self::ApplyFootRoll { .. } => character_cmd::apply(self, scene),
            Self::Transaction(commands) => {
                if commands.is_empty() {
                    return Err(CoreError::EmptyTransaction);
                }
                let mut applied = Vec::with_capacity(commands.len());
                for cmd in commands {
                    match cmd.apply(scene) {
                        Ok(d) => applied.push(d),
                        Err(err) => {
                            for prev_delta in applied.into_iter().rev() {
                                let _ = prev_delta.revert(scene);
                            }
                            return Err(err);
                        }
                    }
                }
                Ok(UndoDelta::Transaction(applied))
            }
        }
    }
}

/// Bumps `PolyMesh::version()` for every mesh touched by `delta` so per-node GPU caches
/// rebuild only the modified node (`A3`).
pub(super) fn bump_mesh_versions_for_delta(delta: &UndoDelta, scene: &mut SceneState) {
    match delta {
        UndoDelta::RestoreLowPolyMesh { node_id, .. }
        | UndoDelta::RestoreMeshTexturePixels { node_id, .. }
        | UndoDelta::RestoreMeshTextureFull { node_id, .. }
        | UndoDelta::RestoreMeshNormalMap { node_id, .. }
        | UndoDelta::RestoreMeshAoMap { node_id, .. }
        | UndoDelta::RestoreMeshRoughnessMap { node_id, .. }
        | UndoDelta::RestoreMeshLightmap { node_id, .. }
        | UndoDelta::RestoreMeshNprSlot { node_id, .. }
        | UndoDelta::RestoreMeshVertexPositions { node_id, .. }
        | UndoDelta::RestoreMeshPaintLayers { node_id, .. }
        | UndoDelta::RestoreMeshPaintLayerPixels { node_id, .. }
        | UndoDelta::RestoreMeshVertexColors { node_id, .. }
        | UndoDelta::RestoreMeshCreaseEdges { node_id, .. }
        | UndoDelta::RestoreMeshSmoothShading { node_id, .. }
        | UndoDelta::RestoreMeshMaterial { node_id, .. }
        | UndoDelta::RestoreMeshProxyNormals { node_id, .. }
        | UndoDelta::RestoreMorphDefaultWeight { node_id, .. } => {
            if let Some(mesh) = scene.lowpoly_meshes.get_mut(node_id) {
                PolyMesh::cow_mut(mesh).mark_dirty();
            }
            if scene.selected_node == Some(*node_id) {
                scene.prune_mesh_selection();
            }
        }
        UndoDelta::MoveMeshModifier {
            node_id,
            from_index,
            to_index,
        } if from_index != to_index => {
            if let Some(mesh) = scene.lowpoly_meshes.get_mut(node_id) {
                PolyMesh::cow_mut(mesh).mark_dirty();
            }
        }
        UndoDelta::RemoveNode { id, .. } => {
            if let Some(mesh) = scene.lowpoly_meshes.get_mut(id) {
                PolyMesh::cow_mut(mesh).mark_dirty();
            }
        }
        UndoDelta::Transaction(deltas) => {
            for d in deltas {
                bump_mesh_versions_for_delta(d, scene);
            }
        }
        _ => {}
    }
}

/// Monotonically advances domain generation counters (`A3`) touched by `delta` during both
/// `Command::apply` and `UndoDelta::revert`.
pub(super) fn bump_generation_counters_for_delta(delta: &UndoDelta, scene: &mut SceneState) {
    match delta {
        UndoDelta::RestoreLightDirection { .. }
        | UndoDelta::RestoreEnvironmentSettings(..)
        | UndoDelta::RestoreLightingSettings(..) => {
            scene.bump_lighting_gen();
            scene.bump_render_settings_gen();
        }
        UndoDelta::RestoreShadingMode(..)
        | UndoDelta::RestoreDraftMode(..)
        | UndoDelta::RestoreLookDevPreset(..)
        | UndoDelta::RestoreNprLookParams { .. }
        | UndoDelta::RestorePostProcess { .. }
        | UndoDelta::RestoreSumieSettings(..)
        | UndoDelta::RestoreViewRenderer(..)
        | UndoDelta::RestoreSectionPlane(..)
        | UndoDelta::RestoreStudioRenderConfig(..)
        | UndoDelta::RestoreNodeLocked { .. }
        | UndoDelta::RestoreGroupLocked { .. } => {
            scene.bump_render_settings_gen();
        }
        UndoDelta::RestoreRenderRef { .. }
        | UndoDelta::RestoreGroupTypeFile { .. }
        | UndoDelta::RestoreGroupLoadState { .. }
        | UndoDelta::RestoreSoloGroup(..)
        | UndoDelta::RestoreGroupPalette { .. } => {
            scene.bump_render_settings_gen();
            scene.bump_geometry_gen();
        }
        UndoDelta::RestoreStudioScenarios(..) => {
            scene.bump_lighting_gen();
            scene.bump_render_settings_gen();
            scene.bump_geometry_gen();
        }
        UndoDelta::RestoreLightNode { .. }
        | UndoDelta::RestoreDecalNode { .. }
        | UndoDelta::RestoreDecalTexture { .. }
        | UndoDelta::RestoreNodeVisibility { .. }
        | UndoDelta::RestoreAnimationPlayback { .. }
        | UndoDelta::RestoreSceneAnimation(..)
        | UndoDelta::RestoreScopedRig { .. }
        | UndoDelta::RestoreMasterSequencer { .. } => {
            scene.bump_lighting_gen();
            scene.bump_render_settings_gen();
            scene.bump_transform_gen();
            scene.bump_geometry_gen();
        }
        UndoDelta::RestoreNodeTransform { .. } | UndoDelta::RestoreNodeParent { .. } => {
            scene.bump_transform_gen();
            scene.bump_geometry_gen();
            scene.bump_lighting_gen();
            scene.bump_render_settings_gen();
        }
        UndoDelta::RemoveNode { .. } | UndoDelta::RestoreNode { .. } => {
            scene.bump_geometry_gen();
            scene.bump_transform_gen();
            scene.bump_lighting_gen();
            scene.bump_render_settings_gen();
        }
        UndoDelta::RemovePrefabSubtree { .. }
        | UndoDelta::RemoveImportedModuleGroup { .. }
        | UndoDelta::RemoveStudioGroup { .. }
        | UndoDelta::RestoreStudioWorkspace(..)
        | UndoDelta::RevertSplitVoxelByRig { .. } => {
            scene.bump_geometry_gen();
            scene.bump_transform_gen();
            scene.bump_lighting_gen();
            scene.bump_render_settings_gen();
        }
        UndoDelta::RestoreMode(..)
        | UndoDelta::RestoreSelection(..)
        | UndoDelta::RestorePaletteEntry { .. }
        | UndoDelta::RestorePixels { .. }
        | UndoDelta::RemovePixelLayer { .. }
        | UndoDelta::RestorePixelLayerVisible { .. }
        | UndoDelta::RestorePixelTiles { .. }
        | UndoDelta::PopPixelFrame { .. }
        | UndoDelta::RestoreActivePixelFrame { .. }
        | UndoDelta::RestoreActivePixelLayer { .. }
        | UndoDelta::RestorePixelFps { .. }
        | UndoDelta::RestoreVoxels { .. }
        | UndoDelta::RestoreVoxelFlipbook { .. }
        | UndoDelta::RestoreLowPolyMesh { .. }
        | UndoDelta::RestoreMeshTexturePixels { .. }
        | UndoDelta::RestoreMeshTextureFull { .. }
        | UndoDelta::RestoreMeshNormalMap { .. }
        | UndoDelta::RestoreMeshAoMap { .. }
        | UndoDelta::RestoreMeshRoughnessMap { .. }
        | UndoDelta::RestoreMeshLightmap { .. }
        | UndoDelta::RestoreMeshNprSlot { .. }
        | UndoDelta::RestoreMeshVertexPositions { .. }
        | UndoDelta::RestoreMeshPaintLayers { .. }
        | UndoDelta::RestoreMeshPaintLayerPixels { .. }
        | UndoDelta::RestoreMeshVertexColors { .. }
        | UndoDelta::RestoreMeshCreaseEdges { .. }
        | UndoDelta::RestoreMeshSmoothShading { .. }
        | UndoDelta::RestoreMeshMaterial { .. }
        | UndoDelta::RestoreCharacterRig(..)
        | UndoDelta::RestoreBoneName { .. }
        | UndoDelta::RestoreBoneRotation { .. }
        | UndoDelta::RestoreBoneRotations(..)
        | UndoDelta::RestoreMorphDefaultWeight { .. }
        | UndoDelta::RestoreBoneTranslation { .. }
        | UndoDelta::RestoreBoneScale { .. }
        | UndoDelta::RestoreBone { .. }
        | UndoDelta::RestoreSelectedBone(..)
        | UndoDelta::RestoreBoneRestPosition { .. }
        | UndoDelta::RestoreBoneRestRotation { .. }
        | UndoDelta::RestoreClipLayers(..)
        | UndoDelta::RestoreNodeBoneBinding { .. }
        | UndoDelta::RestoreNodeRigSkinned { .. }
        | UndoDelta::PopAnimationClip { .. }
        | UndoDelta::RestoreAnimationClip { .. }
        | UndoDelta::RestoreNodeName { .. }
        | UndoDelta::RestorePixelLayerOpacity { .. }
        | UndoDelta::RestorePixelOnionSkin { .. }
        | UndoDelta::RestorePixelOnionSkinSettings { .. }
        | UndoDelta::RestorePixelCanvas { .. }
        | UndoDelta::RestorePixelLayer { .. }
        | UndoDelta::RestorePixelLayerName { .. }
        | UndoDelta::RestorePixelLayerOrder { .. }
        | UndoDelta::RestorePixelFrame { .. }
        | UndoDelta::RestoreDeletedPixelFrame { .. }
        | UndoDelta::RemoveInsertedPixelFrame { .. }
        | UndoDelta::RestorePixelFrameOrder { .. }
        | UndoDelta::RestoreMeshProxyNormals { .. }
        | UndoDelta::RestoreNodeExtras { .. }
        | UndoDelta::RestoreCollisionHull { .. }
        | UndoDelta::RestoreMeshInstances { .. }
        | UndoDelta::RestoreMeshInstanceTints { .. }
        | UndoDelta::RestoreNodeMaterialOverride { .. }
        | UndoDelta::RestorePaletteRemap { .. }
        | UndoDelta::RestorePrunedPalette(..) => {
            scene.bump_geometry_gen();
        }
        UndoDelta::MoveMeshModifier {
            from_index,
            to_index,
            ..
        } => {
            if from_index != to_index {
                scene.bump_geometry_gen();
            }
        }
        UndoDelta::RestoreCameraBookmarks(_) | UndoDelta::RestoreReferencePlanes(_) => {}
        UndoDelta::RestoreSceneState(_) => {
            // `replace_preserving_uid` already advances all domain counters monotonically.
        }
        UndoDelta::Transaction(deltas) => {
            for d in deltas {
                bump_generation_counters_for_delta(d, scene);
            }
        }
    }
}

pub use scene_cmd::{
    build_standalone_project_init_command, build_studio_group_init_commands,
    build_studio_project_init_command,
};
