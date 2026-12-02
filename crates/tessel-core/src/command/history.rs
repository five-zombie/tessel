use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use crate::error::CoreError;
use crate::scene::SceneState;

use super::bus::{Command, UndoDelta};
use super::diff::{
    CheckpointMeta, SceneCheckpoint, SceneDiffSnapshot, MAX_CHECKPOINTS, MAX_CHECKPOINT_NAME_LEN,
    MAX_DIFF_SNAPSHOTS,
};

const DEFAULT_MAX_HISTORY: usize = 256;

#[derive(Debug, Clone)]
struct HistoryRecord {
    command: Command,
    delta: UndoDelta,
}

/// Deterministic Undo/Redo stack bound to the single Command Bus, plus bounded
/// in-memory named checkpoints (`project_checkpoint`/`project_restore`) and
/// lightweight revision snapshots (`scene_diff`).
///
/// Note: This is a bounded, mutable in-memory editor history (`DEFAULT_MAX_HISTORY = 256`,
/// oldest entries evicted FIFO) for interactive undo/redo — it is **not** a durable,
/// append-only security or compliance audit trail.
#[derive(Debug, Clone)]
pub struct HistoryStack {
    undo_stack: Vec<HistoryRecord>,
    redo_stack: Vec<Command>,
    max_depth: usize,
    checkpoints: BTreeMap<String, SceneCheckpoint>,
    next_checkpoint_order: u64,
    diff_snapshots: VecDeque<SceneDiffSnapshot>,
    diff_batch_depth: usize,
}

impl HistoryStack {
    pub fn new() -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_depth: DEFAULT_MAX_HISTORY,
            checkpoints: BTreeMap::new(),
            next_checkpoint_order: 1,
            diff_snapshots: VecDeque::new(),
            diff_batch_depth: 0,
        }
    }

    /// Begins a multi-command batch (e.g. `scene_batch`), capturing one baseline snapshot
    /// and suppressing intermediate per-command diff captures until [`Self::end_diff_batch`].
    pub fn begin_diff_batch(&mut self, scene: &SceneState) {
        if self.diff_batch_depth == 0 {
            self.record_diff_snapshot(scene);
        }
        self.diff_batch_depth = self.diff_batch_depth.saturating_add(1);
    }

    /// Ends a multi-command batch and captures one final post-batch diff snapshot.
    pub fn end_diff_batch(&mut self, scene: &SceneState) {
        self.diff_batch_depth = self.diff_batch_depth.saturating_sub(1);
        if self.diff_batch_depth == 0 {
            self.record_diff_snapshot(scene);
        }
    }

    pub fn execute(&mut self, scene: &mut SceneState, command: Command) -> Result<(), CoreError> {
        if self.diff_batch_depth == 0 && self.diff_snapshots.is_empty() {
            self.record_diff_snapshot(scene);
        }
        let delta = command.apply(scene)?;
        self.redo_stack.clear();
        if self.undo_stack.len() >= self.max_depth {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(HistoryRecord { command, delta });
        if self.diff_batch_depth == 0 {
            self.record_diff_snapshot(scene);
        }
        Ok(())
    }

    pub fn undo(&mut self, scene: &mut SceneState) -> Result<(), CoreError> {
        let record = self.undo_stack.pop().ok_or(CoreError::EmptyHistory)?;
        if let Err(err) = record.delta.revert(scene) {
            self.undo_stack.push(record);
            return Err(err);
        }
        self.redo_stack.push(record.command);
        if self.diff_batch_depth == 0 {
            self.record_diff_snapshot(scene);
        }
        Ok(())
    }

    pub fn redo(&mut self, scene: &mut SceneState) -> Result<(), CoreError> {
        let command = self.redo_stack.pop().ok_or(CoreError::EmptyHistory)?;
        let delta = match command.apply(scene) {
            Ok(d) => d,
            Err(err) => {
                self.redo_stack.push(command);
                return Err(err);
            }
        };
        self.undo_stack.push(HistoryRecord { command, delta });
        if self.diff_batch_depth == 0 {
            self.record_diff_snapshot(scene);
        }
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    /// Saves (or overwrites) a named in-memory checkpoint of `scene`.
    /// Evicts the oldest checkpoint if `MAX_CHECKPOINTS` would be exceeded.
    pub fn save_checkpoint(
        &mut self,
        raw_name: &str,
        scene: &SceneState,
    ) -> Result<CheckpointMeta, CoreError> {
        let name = raw_name.trim();
        if name.is_empty() || name.chars().count() > MAX_CHECKPOINT_NAME_LEN {
            return Err(CoreError::OutOfBounds);
        }
        if !self.checkpoints.contains_key(name) && self.checkpoints.len() >= MAX_CHECKPOINTS {
            if let Some(oldest_key) = self
                .checkpoints
                .iter()
                .min_by_key(|(_, cp)| cp.order)
                .map(|(k, _)| k.clone())
            {
                self.checkpoints.remove(&oldest_key);
            }
        }
        let order = self.next_checkpoint_order;
        self.next_checkpoint_order = self.next_checkpoint_order.saturating_add(1);
        let triangle_count = scene
            .lowpoly_meshes
            .values()
            .map(crate::mesh::LowPolyMesh::triangle_count)
            .sum();
        let entry = SceneCheckpoint {
            name: name.to_string(),
            revision: scene.revision,
            order,
            node_count: scene.nodes.len(),
            triangle_count,
            snapshot: Arc::new(scene.clone()),
        };
        let meta = entry.meta();
        self.checkpoints.insert(name.to_string(), entry);
        Ok(meta)
    }

    /// Returns a saved checkpoint by exact name.
    pub fn get_checkpoint(&self, name: &str) -> Option<&SceneCheckpoint> {
        self.checkpoints.get(name.trim())
    }

    /// Removes a saved checkpoint by name. Returns `true` if one existed.
    pub fn delete_checkpoint(&mut self, name: &str) -> bool {
        self.checkpoints.remove(name.trim()).is_some()
    }

    /// Lists all saved checkpoints in deterministic name order.
    pub fn list_checkpoints(&self) -> Vec<CheckpointMeta> {
        self.checkpoints
            .values()
            .map(SceneCheckpoint::meta)
            .collect()
    }

    /// Records a lightweight revision snapshot (deduplicating matching trailing revision).
    pub fn record_diff_snapshot(&mut self, scene: &SceneState) {
        if self
            .diff_snapshots
            .back()
            .is_some_and(|last| last.revision == scene.revision)
        {
            if let Some(last) = self.diff_snapshots.back_mut() {
                *last = SceneDiffSnapshot::capture(scene);
            }
            return;
        }
        if self.diff_snapshots.len() >= MAX_DIFF_SNAPSHOTS {
            self.diff_snapshots.pop_front();
        }
        self.diff_snapshots
            .push_back(SceneDiffSnapshot::capture(scene));
    }

    /// Finds the snapshot recorded at exact `revision`, or the closest earlier recorded revision.
    pub fn diff_snapshot_at_or_before(&self, revision: u64) -> Option<&SceneDiffSnapshot> {
        self.diff_snapshots
            .iter()
            .rev()
            .find(|s| s.revision <= revision)
    }

    /// Returns the earliest recorded revision snapshot (baseline).
    pub fn earliest_diff_snapshot(&self) -> Option<&SceneDiffSnapshot> {
        self.diff_snapshots.front()
    }

    /// Lists all recorded revision numbers available for `scene_diff`.
    pub fn recorded_revisions(&self) -> Vec<u64> {
        self.diff_snapshots.iter().map(|s| s.revision).collect()
    }
}

impl Default for HistoryStack {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::{PaletteEntry, PaletteIndex, Rgba8};
    use crate::scene::{AppMode, NodeId, NodeKind, Transform};

    #[test]
    fn mode_switch_undo_redo_roundtrip() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        assert_eq!(scene.active_mode, AppMode::Voxel);
        history
            .execute(&mut scene, Command::SetMode(AppMode::Pixel))
            .unwrap();
        assert_eq!(scene.active_mode, AppMode::Pixel);

        history.undo(&mut scene).unwrap();
        assert_eq!(scene.active_mode, AppMode::Voxel);

        history.redo(&mut scene).unwrap();
        assert_eq!(scene.active_mode, AppMode::Pixel);
    }

    #[test]
    fn create_and_delete_node_roundtrip() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        history
            .execute(
                &mut scene,
                Command::CreateNode {
                    name: "Knight".into(),
                    kind: NodeKind::VoxelVolume,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        assert_eq!(scene.nodes.len(), 1);
        let id = scene.selected_node.unwrap();

        history
            .execute(&mut scene, Command::DeleteNode(id))
            .unwrap();
        assert!(scene.nodes.is_empty());
        assert_eq!(scene.selected_node, None);

        history.undo(&mut scene).unwrap();
        assert_eq!(scene.nodes.len(), 1);
        assert_eq!(scene.selected_node, Some(id));

        history.undo(&mut scene).unwrap();
        assert!(scene.nodes.is_empty());
        assert_eq!(scene.selected_node, None);
    }

    #[test]
    fn transaction_rolls_back_atomically_on_failure() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let idx = PaletteIndex::new(9).unwrap();

        let tx = Command::Transaction(vec![
            Command::SetMode(AppMode::Character),
            Command::SetPaletteEntry {
                index: idx,
                entry: PaletteEntry::matte("Gold", Rgba8::rgb(255, 200, 50)),
            },
            Command::DeleteNode(NodeId(999)),
        ]);

        let err = history.execute(&mut scene, tx).unwrap_err();
        assert_eq!(err, CoreError::NodeNotFound(NodeId(999)));
        assert_eq!(scene.active_mode, AppMode::Voxel);
        assert!(scene.palette.get(idx).is_none());
        assert!(!history.can_undo());
    }

    #[test]
    fn palette_index_zero_is_rejected() {
        assert_eq!(PaletteIndex::new(0), Err(CoreError::InvalidPaletteIndex));
    }

    #[test]
    fn pixel_draw_layer_and_frame_undo_redo_roundtrip() {
        use crate::pixel::{FrameIndex, PixelCoord, PixelEdit};

        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let amber = PaletteIndex::new(4).unwrap();

        history
            .execute(
                &mut scene,
                Command::CreatePixelCanvas {
                    name: "Sprite".into(),
                    width: 16,
                    height: 16,
                },
            )
            .unwrap();
        let node_id = scene.selected_node.unwrap();
        let layer_id = scene.pixel_canvases[&node_id].frames[0].layers[0].id;

        history
            .execute(
                &mut scene,
                Command::DrawPixels {
                    node_id,
                    frame: FrameIndex(0),
                    layer_id,
                    edits: vec![PixelEdit {
                        coord: PixelCoord::new(3, 4),
                        color: Some(amber),
                    }],
                },
            )
            .unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].sample_active_pixel(PixelCoord::new(3, 4)),
            Some(amber)
        );

        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].sample_active_pixel(PixelCoord::new(3, 4)),
            None
        );

        history.redo(&mut scene).unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].sample_active_pixel(PixelCoord::new(3, 4)),
            Some(amber)
        );

        history
            .execute(&mut scene, Command::AddPixelFrame { node_id })
            .unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].frames.len(), 2);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].frames.len(), 1);
    }

    #[test]
    fn voxel_fill_and_undo_redo_roundtrip() {
        use crate::voxel::VoxelCoord;

        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let amber = PaletteIndex::new(4).unwrap();

        history
            .execute(
                &mut scene,
                Command::CreateVoxelVolume {
                    name: "Block".into(),
                },
            )
            .unwrap();
        let id = scene.selected_node.unwrap();

        history
            .execute(
                &mut scene,
                Command::FillVoxelBox {
                    node_id: id,
                    min: VoxelCoord::new(0, 0, 0),
                    max: VoxelCoord::new(2, 2, 2),
                    color: Some(amber),
                    hollow: false,
                },
            )
            .unwrap();
        assert_eq!(scene.voxel_volumes[&id].voxel_count(), 27);

        history.undo(&mut scene).unwrap();
        assert_eq!(scene.voxel_volumes[&id].voxel_count(), 0);

        history.redo(&mut scene).unwrap();
        assert_eq!(scene.voxel_volumes[&id].voxel_count(), 27);
    }

    #[test]
    fn lowpoly_and_character_rig_undo_redo_roundtrip() {
        use crate::character::BoneId;
        use crate::mesh::{FaceId, PrimitiveKind};
        use glam::Quat;

        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let mat = PaletteIndex::new(4).unwrap();

        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "Cube".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: mat,
                },
            )
            .unwrap();
        let mesh_id = scene.selected_node.unwrap();
        assert_eq!(scene.lowpoly_meshes[&mesh_id].faces.len(), 6);

        history
            .execute(
                &mut scene,
                Command::ExtrudeMeshFace {
                    node_id: mesh_id,
                    face_id: FaceId(4),
                    distance: 0.4,
                },
            )
            .unwrap();
        assert_eq!(scene.lowpoly_meshes[&mesh_id].faces.len(), 10);

        history.undo(&mut scene).unwrap();
        assert_eq!(scene.lowpoly_meshes[&mesh_id].faces.len(), 6);

        history
            .execute(
                &mut scene,
                Command::InsetMeshFace {
                    node_id: mesh_id,
                    face_id: FaceId(4),
                    factor: 0.3,
                },
            )
            .unwrap();
        assert_eq!(scene.lowpoly_meshes[&mesh_id].faces.len(), 10);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.lowpoly_meshes[&mesh_id].faces.len(), 6);

        history
            .execute(
                &mut scene,
                Command::SmoothSubdivideMesh { node_id: mesh_id },
            )
            .unwrap();
        assert_eq!(scene.lowpoly_meshes[&mesh_id].faces.len(), 24);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.lowpoly_meshes[&mesh_id].faces.len(), 6);

        history.execute(&mut scene, Command::ApplyBipedRig).unwrap();
        assert!(scene.character_rig.is_some());
        history
            .execute(
                &mut scene,
                Command::SetBoneRotation {
                    bone_id: BoneId(2),
                    rotation: Quat::from_rotation_y(0.5),
                },
            )
            .unwrap();
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene
                .character_rig
                .as_ref()
                .unwrap()
                .bone(BoneId(2))
                .unwrap()
                .pose_local
                .rotation,
            Quat::IDENTITY
        );

        let moved = Transform {
            translation: glam::Vec3::new(1.5, 0.0, -0.5),
            ..Transform::default()
        };
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: mesh_id,
                    transform: moved,
                },
            )
            .unwrap();
        assert_eq!(scene.nodes[&mesh_id].transform.translation.x, 1.5);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.nodes[&mesh_id].transform.translation.x, 0.0);

        history
            .execute(
                &mut scene,
                Command::BindNodeToBone {
                    node_id: mesh_id,
                    bone_id: Some(BoneId(2)),
                },
            )
            .unwrap();
        assert_eq!(scene.character_rig.as_ref().unwrap().bindings.len(), 1);
        history.undo(&mut scene).unwrap();
        assert!(scene.character_rig.as_ref().unwrap().bindings.is_empty());

        // Custom animation clip + keyframe authoring undo/redo
        history
            .execute(
                &mut scene,
                Command::AddAnimationClip {
                    name: "Attack".into(),
                    duration_secs: 1.5,
                },
            )
            .unwrap();
        let clip_idx = scene.character_rig.as_ref().unwrap().active_animation;
        assert_eq!(clip_idx, 2);

        history
            .execute(
                &mut scene,
                Command::SetAnimationKeyframe {
                    clip_index: clip_idx,
                    bone_id: BoneId(4),
                    keyframe: crate::character::Keyframe::rotation_only(
                        0.5,
                        Quat::from_rotation_x(0.8),
                    ),
                },
            )
            .unwrap();
        assert_eq!(
            scene.character_rig.as_ref().unwrap().animations[clip_idx]
                .keyframe_times(Some(BoneId(4)))
                .len(),
            1
        );

        history
            .execute(
                &mut scene,
                Command::RemoveAnimationKeyframe {
                    clip_index: clip_idx,
                    bone_id: BoneId(4),
                    time_secs: 0.5,
                },
            )
            .unwrap();
        assert!(scene.character_rig.as_ref().unwrap().animations[clip_idx]
            .keyframe_times(Some(BoneId(4)))
            .is_empty());

        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.character_rig.as_ref().unwrap().animations[clip_idx]
                .keyframe_times(Some(BoneId(4)))
                .len(),
            1
        );
        history.undo(&mut scene).unwrap();
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.character_rig.as_ref().unwrap().animations.len(), 2);
    }

    #[test]
    fn undo_and_redo_node_and_layer_creation_preserve_deterministic_ids() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let color = PaletteIndex::new(4).unwrap();

        // 1. Node creation followed by mutation referencing that NodeId
        history
            .execute(
                &mut scene,
                Command::CreateVoxelVolume {
                    name: "Hero".into(),
                },
            )
            .unwrap();
        let voxel_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::FillVoxelBox {
                    node_id: voxel_id,
                    min: crate::voxel::VoxelCoord::new(0, 0, 0),
                    max: crate::voxel::VoxelCoord::new(1, 1, 1),
                    color: Some(color),
                    hollow: false,
                },
            )
            .unwrap();

        // Undo both, then Redo both — Redo must recreate exact same voxel_id
        history.undo(&mut scene).unwrap();
        history.undo(&mut scene).unwrap();
        assert!(scene.nodes.is_empty());

        history.redo(&mut scene).unwrap();
        assert_eq!(scene.selected_node, Some(voxel_id));
        history.redo(&mut scene).unwrap();
        assert_eq!(scene.voxel_volumes[&voxel_id].voxel_count(), 8);

        // 2. Pixel layer creation followed by draw referencing that LayerId
        history
            .execute(
                &mut scene,
                Command::CreatePixelCanvas {
                    name: "Sprite".into(),
                    width: 8,
                    height: 8,
                },
            )
            .unwrap();
        let px_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::AddPixelLayer {
                    node_id: px_id,
                    frame: crate::pixel::FrameIndex(0),
                    name: "Overlay".into(),
                },
            )
            .unwrap();
        let layer_id = scene.pixel_canvases[&px_id]
            .current_frame()
            .unwrap()
            .active_layer_id()
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::DrawPixels {
                    node_id: px_id,
                    frame: crate::pixel::FrameIndex(0),
                    layer_id,
                    edits: vec![crate::pixel::PixelEdit {
                        coord: crate::pixel::PixelCoord::new(1, 1),
                        color: Some(color),
                    }],
                },
            )
            .unwrap();

        history.undo(&mut scene).unwrap();
        history.undo(&mut scene).unwrap();
        history.redo(&mut scene).unwrap();
        history.redo(&mut scene).unwrap();
        assert_eq!(
            scene.pixel_canvases[&px_id]
                .current_frame()
                .unwrap()
                .layer(layer_id)
                .unwrap()
                .get(crate::pixel::PixelCoord::new(1, 1)),
            Some(color)
        );
    }

    #[test]
    fn paint_and_fill_mesh_texture_undo_redo_roundtrip() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let black = PaletteIndex::new(1).unwrap();

        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "CatBody".into(),
                    kind: crate::mesh::PrimitiveKind::Cube,
                    size: 1.0,
                    material: black,
                },
            )
            .unwrap();
        let id = scene.active_lowpoly_node().unwrap();
        assert!(scene.lowpoly_meshes[&id].texture.is_none());

        history
            .execute(
                &mut scene,
                Command::PaintMeshTexture {
                    node_id: id,
                    uv: [0.5, 0.5],
                    radius_px: 8.0,
                    color: Rgba8::rgb(255, 255, 255),
                },
            )
            .unwrap();
        assert!(scene.lowpoly_meshes[&id].texture.is_some());

        history.undo(&mut scene).unwrap();
        assert!(scene.lowpoly_meshes[&id].texture.is_none());

        history.redo(&mut scene).unwrap();
        assert!(scene.lowpoly_meshes[&id].texture.is_some());
    }
}
