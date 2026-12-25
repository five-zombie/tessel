use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use crate::error::CoreError;
use crate::scene::{GroupPath, SceneState};

use super::bus::{Command, UndoDelta};
use super::diff::{
    CheckpointMeta, SceneCheckpoint, SceneDiffSnapshot, MAX_CHECKPOINTS, MAX_CHECKPOINT_NAME_LEN,
    MAX_DIFF_SNAPSHOTS,
};
use super::memory::{estimate_command_bytes, estimate_undo_delta_bytes, DEFAULT_MAX_HISTORY_BYTES};
use super::tessel_change::{ChangeId, TesselChangeHistory};

const DEFAULT_MAX_HISTORY: usize = 256;

#[derive(Debug, Clone)]
struct HistoryRecord {
    command: Command,
    delta: UndoDelta,
    estimated_bytes: usize,
    tessel_change_id: Option<ChangeId>,
    seq: u64,
}

impl HistoryRecord {
    fn new(command: Command, delta: UndoDelta, seq: u64) -> Self {
        Self::with_change_id(command, delta, None, seq)
    }

    fn with_change_id(
        command: Command,
        delta: UndoDelta,
        tessel_change_id: Option<ChangeId>,
        seq: u64,
    ) -> Self {
        let estimated_bytes =
            estimate_command_bytes(&command).saturating_add(estimate_undo_delta_bytes(&delta));
        Self {
            command,
            delta,
            estimated_bytes,
            tessel_change_id,
            seq,
        }
    }
}

#[derive(Debug, Clone)]
struct RedoRecord {
    command: Command,
    tessel_change_id: Option<ChangeId>,
    seq: u64,
}

#[derive(Debug, Clone)]
enum RollbackBatchOp {
    Execute {
        cleared_redo: Vec<RedoRecord>,
    },
    Undo,
    Redo,
    SaveCheckpoint {
        name: String,
        previous: Option<SceneCheckpoint>,
        evicted: Option<(String, SceneCheckpoint)>,
        previous_next_order: u64,
    },
    DeleteCheckpoint {
        name: String,
        previous: SceneCheckpoint,
    },
}

#[derive(Debug, Clone, Default)]
struct HistoryRollbackBatch {
    ops: Vec<RollbackBatchOp>,
    previous_tessel_change_history: Option<TesselChangeHistory>,
}

/// Deterministic Undo/Redo stack bound to the single Command Bus, with bounded memory byte cap
/// (`A7`, default `128 MiB`), zero-clone Delta-Journal atomic batch rollback (`B1`), bounded
/// in-memory named checkpoints (`project_checkpoint`/`project_restore`), and lightweight
/// revision snapshots (`scene_diff`).
///
/// Note: This is a bounded, mutable in-memory editor history (`DEFAULT_MAX_HISTORY = 256`,
/// `DEFAULT_MAX_HISTORY_BYTES = 128 MiB`, oldest entries evicted FIFO) for interactive undo/redo —
/// it is **not** a durable, append-only security or compliance audit trail.
#[derive(Debug, Clone)]
pub struct HistoryStack {
    undo_stack: Vec<HistoryRecord>,
    redo_stack: Vec<RedoRecord>,
    max_depth: usize,
    max_bytes: usize,
    undo_bytes: usize,
    checkpoints: BTreeMap<String, SceneCheckpoint>,
    next_checkpoint_order: u64,
    diff_snapshots: VecDeque<SceneDiffSnapshot>,
    diff_batch_depth: usize,
    rollback_batch: Option<HistoryRollbackBatch>,
    tessel_change_history: TesselChangeHistory,
    execute_seq: u64,
}

impl HistoryStack {
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_HISTORY, DEFAULT_MAX_HISTORY_BYTES)
    }

    /// Creates a `HistoryStack` with explicit depth and heap byte limits (`A7`).
    pub fn with_limits(max_depth: usize, max_bytes: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_depth: max_depth.max(1),
            max_bytes,
            undo_bytes: 0,
            checkpoints: BTreeMap::new(),
            next_checkpoint_order: 1,
            diff_snapshots: VecDeque::new(),
            diff_batch_depth: 0,
            rollback_batch: None,
            tessel_change_history: TesselChangeHistory::with_max_bytes(max_bytes),
            execute_seq: 0,
        }
    }

    /// Monotonic counter incremented on every [`Self::execute`] call, remaining accurate even
    /// after `undo_stack` reaches `max_depth` (`#12`).
    pub const fn execute_seq(&self) -> u64 {
        self.execute_seq
    }

    /// Returns `true` when executing inside an open diff/rollback batch (`tessel_change`/`scene_batch`).
    pub const fn is_in_diff_batch(&self) -> bool {
        self.diff_batch_depth > 0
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

    /// Begins a zero-clone Delta-Journal rollback batch (`B1`).
    ///
    /// While active, FIFO eviction is deferred and every history mutation (`execute`, `undo`,
    /// `redo`, checkpoint save/delete) is journaled by move without cloning `HistoryStack` or
    /// `SceneState`. Call [`Self::commit_rollback_batch`] on success or [`Self::rollback_batch`]
    /// on failure to restore both `scene` and `self` losslessly.
    pub fn begin_rollback_batch(&mut self, scene: &SceneState) -> Result<(), CoreError> {
        if self.rollback_batch.is_some() {
            return Err(CoreError::RollbackBatchAlreadyActive);
        }
        self.begin_diff_batch(scene);
        self.rollback_batch = Some(HistoryRollbackBatch::default());
        Ok(())
    }

    /// Returns `true` when an atomic Delta-Journal rollback batch is currently open.
    pub const fn is_in_rollback_batch(&self) -> bool {
        self.rollback_batch.is_some()
    }

    /// Commits the active rollback batch, applying deferred depth/byte FIFO limits and closing
    /// the diff batch (`B1`, `A7`).
    pub fn commit_rollback_batch(&mut self, scene: &SceneState) -> Result<(), CoreError> {
        if self.rollback_batch.take().is_none() {
            return Err(CoreError::RollbackBatchNotActive);
        }
        self.enforce_limits();
        self.end_diff_batch(scene);
        Ok(())
    }

    /// Aborts the active rollback batch, reverting every journaled mutation in exact reverse
    /// order and restoring pre-batch `undo_stack`, `redo_stack`, and `checkpoints` without ever
    /// cloning `HistoryStack` or `SceneState` (`B1`).
    pub fn rollback_batch(&mut self, scene: &mut SceneState) -> Result<usize, CoreError> {
        let batch = self
            .rollback_batch
            .take()
            .ok_or(CoreError::RollbackBatchNotActive)?;
        let mut reverted = 0usize;
        let mut first_err: Option<CoreError> = None;

        for op in batch.ops.into_iter().rev() {
            match op {
                RollbackBatchOp::Execute { cleared_redo } => {
                    if let Some(record) = self.undo_stack.pop() {
                        self.undo_bytes = self.undo_bytes.saturating_sub(record.estimated_bytes);
                        if let Err(err) = record.delta.revert(scene) {
                            if first_err.is_none() {
                                first_err = Some(err);
                            }
                        } else {
                            reverted += 1;
                        }
                    }
                    self.redo_stack = cleared_redo;
                }
                RollbackBatchOp::Undo => {
                    if let Some(redo_rec) = self.redo_stack.pop() {
                        match redo_rec.command.apply(scene) {
                            Ok(delta) => {
                                if let Some(cid) = redo_rec.tessel_change_id {
                                    self.tessel_change_history
                                        .mark_redone_by_id(cid, delta.clone());
                                }
                                let rec = HistoryRecord::with_change_id(
                                    redo_rec.command,
                                    delta,
                                    redo_rec.tessel_change_id,
                                    redo_rec.seq,
                                );
                                self.undo_bytes =
                                    self.undo_bytes.saturating_add(rec.estimated_bytes);
                                self.undo_stack.push(rec);
                                reverted += 1;
                            }
                            Err(err) => {
                                self.redo_stack.push(redo_rec);
                                if first_err.is_none() {
                                    first_err = Some(err);
                                }
                            }
                        }
                    }
                }
                RollbackBatchOp::Redo => {
                    if let Some(record) = self.undo_stack.pop() {
                        self.undo_bytes = self.undo_bytes.saturating_sub(record.estimated_bytes);
                        if let Err(err) = record.delta.revert(scene) {
                            if first_err.is_none() {
                                first_err = Some(err);
                            }
                        } else {
                            if let Some(cid) = record.tessel_change_id {
                                self.tessel_change_history.mark_undone_by_id(cid);
                            }
                            reverted += 1;
                        }
                        self.redo_stack.push(RedoRecord {
                            command: record.command,
                            tessel_change_id: record.tessel_change_id,
                            seq: record.seq,
                        });
                    }
                }
                RollbackBatchOp::SaveCheckpoint {
                    name,
                    previous,
                    evicted,
                    previous_next_order,
                } => {
                    self.next_checkpoint_order = previous_next_order;
                    match previous {
                        Some(prev) => {
                            self.checkpoints.insert(name, prev);
                        }
                        None => {
                            self.checkpoints.remove(&name);
                        }
                    }
                    if let Some((ev_name, ev_cp)) = evicted {
                        self.checkpoints.insert(ev_name, ev_cp);
                    }
                    reverted += 1;
                }
                RollbackBatchOp::DeleteCheckpoint { name, previous } => {
                    self.checkpoints.insert(name, previous);
                    reverted += 1;
                }
            }
        }

        if let Some(prev_tc) = batch.previous_tessel_change_history {
            self.tessel_change_history = prev_tc;
        }

        self.diff_batch_depth = self.diff_batch_depth.saturating_sub(1);
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(reverted)
    }

    /// Executes closure `f` inside a zero-clone atomic Delta-Journal rollback batch (`B1`),
    /// committing on `Ok` or rolling back all mutations on `Err`.
    pub fn run_atomic_batch<T, E, F>(&mut self, scene: &mut SceneState, f: F) -> Result<T, E>
    where
        E: From<CoreError>,
        F: FnOnce(&mut SceneState, &mut Self) -> Result<T, E>,
    {
        self.begin_rollback_batch(scene)?;
        match f(scene, self) {
            Ok(val) => {
                self.commit_rollback_batch(scene)?;
                Ok(val)
            }
            Err(err) => {
                let _ = self.rollback_batch(scene);
                Err(err)
            }
        }
    }

    fn enforce_limits(&mut self) {
        if self.rollback_batch.is_some() {
            return;
        }
        while self.undo_stack.len() > self.max_depth
            || (self.undo_bytes > self.max_bytes && self.undo_stack.len() > 1)
        {
            let evicted = self.undo_stack.remove(0);
            self.undo_bytes = self.undo_bytes.saturating_sub(evicted.estimated_bytes);
        }
    }

    pub fn execute(&mut self, scene: &mut SceneState, command: Command) -> Result<(), CoreError> {
        if self.diff_batch_depth == 0 && self.diff_snapshots.is_empty() {
            self.record_diff_snapshot(scene);
        }
        let replaces_whole_scene = matches!(command, Command::ReplaceSceneState(_));
        let delta = command.apply(scene)?;
        let cleared_redo = if self.rollback_batch.is_some() {
            std::mem::take(&mut self.redo_stack)
        } else {
            self.redo_stack.clear();
            Vec::new()
        };
        if replaces_whole_scene {
            if let Some(batch) = self.rollback_batch.as_mut() {
                if batch.previous_tessel_change_history.is_none() {
                    batch.previous_tessel_change_history = Some(self.tessel_change_history.clone());
                }
            }
            self.tessel_change_history.clear();
        } else if self.tessel_change_history.can_redo() {
            if let Some(batch) = self.rollback_batch.as_mut() {
                if batch.previous_tessel_change_history.is_none() {
                    batch.previous_tessel_change_history = Some(self.tessel_change_history.clone());
                }
            }
            self.tessel_change_history.truncate_redo();
        }
        self.execute_seq = self.execute_seq.saturating_add(1);
        let tessel_change_id = if !replaces_whole_scene
            && self.diff_batch_depth == 0
            && self.rollback_batch.is_none()
        {
            let inferred_gp = super::studio_gate::infer_command_group_path(scene, &command, &delta);
            let ts_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            Some(self.tessel_change_history.record_committed_turn(
                inferred_gp,
                command.clone(),
                delta.clone(),
                ts_ms,
            ))
        } else {
            None
        };
        let record =
            HistoryRecord::with_change_id(command, delta, tessel_change_id, self.execute_seq);
        self.undo_bytes = self.undo_bytes.saturating_add(record.estimated_bytes);
        self.undo_stack.push(record);
        if let Some(batch) = self.rollback_batch.as_mut() {
            batch.ops.push(RollbackBatchOp::Execute { cleared_redo });
        } else {
            self.enforce_limits();
        }
        if self.diff_batch_depth == 0 {
            self.record_diff_snapshot(scene);
        }
        Ok(())
    }

    /// Coalesces `undo_stack[start_idx..]` (when 2+ commands were pushed by a single logical tool
    /// call, e.g. `CreateInStudioChildGroup` + `SetNodeTransform`) into 1 atomic `Transaction`
    /// entry so both `project(undo)` and `tessel_change(history, undo)` revert it in 1 step (`#31`).
    pub fn coalesce_undo_range(&mut self, start_idx: usize) -> usize {
        if start_idx >= self.undo_stack.len() {
            return 0;
        }
        let count = self.undo_stack.len() - start_idx;
        if count <= 1 {
            return count;
        }
        let drained: Vec<HistoryRecord> = self.undo_stack.drain(start_idx..).collect();
        let mut cmds = Vec::with_capacity(count);
        let mut deltas = Vec::with_capacity(count);
        let mut last_seq = self.execute_seq;
        for rec in drained {
            self.undo_bytes = self.undo_bytes.saturating_sub(rec.estimated_bytes);
            last_seq = rec.seq;
            cmds.push(rec.command);
            deltas.push(rec.delta);
        }
        let merged = HistoryRecord::new(
            Command::Transaction(cmds),
            UndoDelta::Transaction(deltas),
            last_seq,
        );
        self.undo_bytes = self.undo_bytes.saturating_add(merged.estimated_bytes);
        self.undo_stack.push(merged);

        if let Some(batch) = self.rollback_batch.as_mut() {
            let can_coalesce_ops = batch.ops.len() >= count
                && batch.ops[batch.ops.len() - count..]
                    .iter()
                    .all(|op| matches!(op, RollbackBatchOp::Execute { .. }));
            if can_coalesce_ops {
                let first_idx = batch.ops.len() - count;
                let first_cleared_redo = match batch.ops.drain(first_idx..).next() {
                    Some(RollbackBatchOp::Execute { cleared_redo }) => cleared_redo,
                    _ => Vec::new(),
                };
                batch.ops.push(RollbackBatchOp::Execute {
                    cleared_redo: first_cleared_redo,
                });
            }
        }
        1
    }

    /// Counts total modified texture pixels recorded in the most recent undo delta (`#29`).
    pub fn last_painted_pixels(&self) -> usize {
        self.undo_stack
            .last()
            .map_or(0, |rec| count_delta_painted_pixels(&rec.delta))
    }

    pub fn undo(&mut self, scene: &mut SceneState) -> Result<(), CoreError> {
        let record = self.undo_stack.pop().ok_or(CoreError::EmptyHistory)?;
        if let Err(err) = record.delta.revert(scene) {
            self.undo_stack.push(record);
            return Err(err);
        }
        self.undo_bytes = self.undo_bytes.saturating_sub(record.estimated_bytes);
        if let Some(cid) = record.tessel_change_id {
            self.tessel_change_history.mark_undone_by_id(cid);
        }
        self.redo_stack.push(RedoRecord {
            command: record.command,
            tessel_change_id: record.tessel_change_id,
            seq: record.seq,
        });
        if let Some(batch) = self.rollback_batch.as_mut() {
            batch.ops.push(RollbackBatchOp::Undo);
        }
        if self.diff_batch_depth == 0 {
            self.record_diff_snapshot(scene);
        }
        Ok(())
    }

    pub fn redo(&mut self, scene: &mut SceneState) -> Result<(), CoreError> {
        let redo_rec = self.redo_stack.pop().ok_or(CoreError::EmptyHistory)?;
        let delta = match redo_rec.command.apply(scene) {
            Ok(d) => d,
            Err(err) => {
                self.redo_stack.push(redo_rec);
                return Err(err);
            }
        };
        if let Some(cid) = redo_rec.tessel_change_id {
            self.tessel_change_history
                .mark_redone_by_id(cid, delta.clone());
        }
        let record = HistoryRecord::with_change_id(
            redo_rec.command,
            delta,
            redo_rec.tessel_change_id,
            redo_rec.seq,
        );
        self.undo_bytes = self.undo_bytes.saturating_add(record.estimated_bytes);
        self.undo_stack.push(record);
        if let Some(batch) = self.rollback_batch.as_mut() {
            batch.ops.push(RollbackBatchOp::Redo);
        } else {
            self.enforce_limits();
        }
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

    /// Read-only iterator over applied commands in chronological undo-stack order (`M3` lineage).
    pub fn undo_commands(&self) -> impl Iterator<Item = &Command> {
        self.undo_stack.iter().map(|rec| &rec.command)
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    pub const fn undo_bytes(&self) -> usize {
        self.undo_bytes
    }

    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub const fn max_depth(&self) -> usize {
        self.max_depth
    }

    /// Updates the undo heap byte cap (`A7`) and immediately evicts oldest entries FIFO if needed.
    pub fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes;
        self.tessel_change_history.set_max_bytes(max_bytes);
        self.enforce_limits();
    }

    /// Read-only view of the two-tier group-aware [`TesselChangeHistory`] (`AR5`).
    pub fn tessel_change_history(&self) -> &TesselChangeHistory {
        &self.tessel_change_history
    }

    /// Mutable access to the two-tier group-aware [`TesselChangeHistory`] (`AR5`).
    pub fn tessel_change_history_mut(&mut self) -> &mut TesselChangeHistory {
        &mut self.tessel_change_history
    }

    /// Mirrors committed `undo_stack[start_idx..end_idx]` entries into `tessel_change_history`
    /// under `group_path` (or `StudioGlobal` when `None`) without re-executing commands (`AR5`),
    /// linking each entry's `ChangeId` for unified `project(undo/redo)` <-> `tessel_change(history)`
    /// synchronization (`#31`).
    pub fn record_undo_range_to_tessel_change(
        &mut self,
        start_idx: usize,
        end_idx: usize,
        group_path: Option<GroupPath>,
        timestamp_ms: u64,
    ) -> Vec<ChangeId> {
        let clamped_end = end_idx.min(self.undo_stack.len());
        if start_idx >= clamped_end {
            return Vec::new();
        }
        let entries: Vec<(Command, UndoDelta)> = self.undo_stack[start_idx..clamped_end]
            .iter()
            .map(|r| (r.command.clone(), r.delta.clone()))
            .collect();
        let mut ids = Vec::with_capacity(entries.len());
        for (offset, (cmd, delta)) in entries.into_iter().enumerate() {
            let cid = self.tessel_change_history.record_committed_turn(
                group_path.clone(),
                cmd,
                delta,
                timestamp_ms,
            );
            if let Some(rec) = self.undo_stack.get_mut(start_idx + offset) {
                rec.tessel_change_id = Some(cid);
            }
            ids.push(cid);
        }
        ids
    }

    /// Coalesces all trailing `undo_stack` records whose `seq > since_seq` into 1 atomic
    /// `Transaction` entry, remaining exact even when `undo_stack` is saturated at `max_depth` (`#12`).
    pub fn coalesce_undo_since_seq(&mut self, since_seq: u64) -> usize {
        let Some(start_idx) = self.undo_stack.iter().position(|r| r.seq > since_seq) else {
            return 0;
        };
        self.coalesce_undo_range(start_idx)
    }

    /// Mirrors all unrecorded `undo_stack` entries with `start_seq < rec.seq <= end_seq` into
    /// `tessel_change_history` under `group_path` (or `StudioGlobal` when `None`), remaining exact
    /// even when `undo_stack` evicts oldest entries at `max_depth` (`#12`).
    pub fn record_undo_since_seq_to_tessel_change(
        &mut self,
        start_seq: u64,
        end_seq: u64,
        group_path: Option<GroupPath>,
        timestamp_ms: u64,
    ) -> Vec<ChangeId> {
        if start_seq >= end_seq {
            return Vec::new();
        }
        let indices: Vec<usize> = self
            .undo_stack
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                (r.seq > start_seq && r.seq <= end_seq && r.tessel_change_id.is_none()).then_some(i)
            })
            .collect();
        let mut ids = Vec::with_capacity(indices.len());
        for idx in indices {
            let (cmd, delta) = (
                self.undo_stack[idx].command.clone(),
                self.undo_stack[idx].delta.clone(),
            );
            let cid = self.tessel_change_history.record_committed_turn(
                group_path.clone(),
                cmd,
                delta,
                timestamp_ms,
            );
            self.undo_stack[idx].tessel_change_id = Some(cid);
            ids.push(cid);
        }
        ids
    }

    /// Unified undo for `tessel_change(action="history", history_action="undo")` (`#31`).
    ///
    /// - When `group_path` is `None`: undoes the chronologically latest entry on the unified stack
    ///   (falling back to standalone `tessel_change_history` if `undo_stack` is empty), keeping
    ///   `undo_stack`, `redo_stack`, and `tessel_change_history` in lockstep.
    /// - When `group_path` is `Some(gp)`: performs isolated per-group undo on `tessel_change_history`
    ///   and reconciles the matching `ChangeId` out of `undo_stack` into `redo_stack`.
    pub fn undo_tessel_change(
        &mut self,
        scene: &mut SceneState,
        group_path: Option<&GroupPath>,
    ) -> Result<ChangeId, CoreError> {
        match group_path {
            Some(gp) => {
                let cid = self.tessel_change_history.undo_group(scene, gp)?;
                if let Some(pos) = self
                    .undo_stack
                    .iter()
                    .rposition(|r| r.tessel_change_id == Some(cid))
                {
                    let removed = self.undo_stack.remove(pos);
                    self.undo_bytes = self.undo_bytes.saturating_sub(removed.estimated_bytes);
                    self.redo_stack.push(RedoRecord {
                        command: removed.command,
                        tessel_change_id: removed.tessel_change_id,
                        seq: removed.seq,
                    });
                }
                if self.diff_batch_depth == 0 {
                    self.record_diff_snapshot(scene);
                }
                Ok(cid)
            }
            None => {
                if !self.tessel_change_history.can_undo() {
                    return Err(CoreError::EmptyHistory);
                }
                if let Some(top) = self.undo_stack.last() {
                    let cid = top.tessel_change_id;
                    self.undo(scene)?;
                    Ok(cid.unwrap_or(ChangeId(0)))
                } else {
                    self.tessel_change_history.undo(scene)
                }
            }
        }
    }

    /// Unified redo for `tessel_change(action="history", history_action="redo")` (`#31`).
    ///
    /// - When `group_path` is `None`: redoes the chronologically next undone entry on the unified
    ///   stack (keeping `undo_stack`, `redo_stack`, and `tessel_change_history` in lockstep).
    /// - When `group_path` is `Some(gp)`: performs isolated per-group redo on `tessel_change_history`
    ///   and restores the re-applied record onto `undo_stack`.
    pub fn redo_tessel_change(
        &mut self,
        scene: &mut SceneState,
        group_path: Option<&GroupPath>,
    ) -> Result<ChangeId, CoreError> {
        match group_path {
            Some(gp) => {
                let cid = self.tessel_change_history.redo_group(scene, gp)?;
                let restored_seq = if let Some(pos) = self
                    .redo_stack
                    .iter()
                    .rposition(|r| r.tessel_change_id == Some(cid))
                {
                    self.redo_stack.remove(pos).seq
                } else {
                    self.execute_seq = self.execute_seq.saturating_add(1);
                    self.execute_seq
                };
                if let Some((cmd, fresh_delta)) =
                    self.tessel_change_history.get_turn_command_and_delta(cid)
                {
                    let rec =
                        HistoryRecord::with_change_id(cmd, fresh_delta, Some(cid), restored_seq);
                    self.undo_bytes = self.undo_bytes.saturating_add(rec.estimated_bytes);
                    self.undo_stack.push(rec);
                    self.enforce_limits();
                }
                if self.diff_batch_depth == 0 {
                    self.record_diff_snapshot(scene);
                }
                Ok(cid)
            }
            None => {
                if let Some(top) = self.redo_stack.last() {
                    let cid = top.tessel_change_id;
                    self.redo(scene)?;
                    Ok(cid.unwrap_or(ChangeId(0)))
                } else {
                    self.tessel_change_history.redo(scene)
                }
            }
        }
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
        let mut evicted: Option<(String, SceneCheckpoint)> = None;
        if !self.checkpoints.contains_key(name) && self.checkpoints.len() >= MAX_CHECKPOINTS {
            if let Some(oldest_key) = self
                .checkpoints
                .iter()
                .min_by_key(|(_, cp)| cp.order)
                .map(|(k, _)| k.clone())
            {
                if let Some(ev) = self.checkpoints.remove(&oldest_key) {
                    evicted = Some((oldest_key, ev));
                }
            }
        }
        let previous_next_order = self.next_checkpoint_order;
        let order = self.next_checkpoint_order;
        self.next_checkpoint_order = self.next_checkpoint_order.saturating_add(1);
        let triangle_count = scene
            .lowpoly_meshes
            .values()
            .map(|m| m.triangle_count())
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
        let previous = self.checkpoints.insert(name.to_string(), entry);
        if let Some(batch) = self.rollback_batch.as_mut() {
            batch.ops.push(RollbackBatchOp::SaveCheckpoint {
                name: name.to_string(),
                previous,
                evicted,
                previous_next_order,
            });
        }
        Ok(meta)
    }

    /// Returns a saved checkpoint by exact name.
    pub fn get_checkpoint(&self, name: &str) -> Option<&SceneCheckpoint> {
        self.checkpoints.get(name.trim())
    }

    /// Removes a saved checkpoint by name. Returns `true` if one existed.
    pub fn delete_checkpoint(&mut self, name: &str) -> bool {
        let key = name.trim();
        if let Some(previous) = self.checkpoints.remove(key) {
            if let Some(batch) = self.rollback_batch.as_mut() {
                batch.ops.push(RollbackBatchOp::DeleteCheckpoint {
                    name: key.to_string(),
                    previous,
                });
            }
            true
        } else {
            false
        }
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

fn count_delta_painted_pixels(delta: &UndoDelta) -> usize {
    match delta {
        UndoDelta::RestoreMeshTexturePixels {
            previous_pixels, ..
        }
        | UndoDelta::RestoreMeshPaintLayerPixels {
            previous_pixels, ..
        } => previous_pixels.len(),
        UndoDelta::Transaction(deltas) => deltas.iter().map(count_delta_painted_pixels).sum(),
        _ => 0,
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
                Command::SmoothSubdivideMesh {
                    node_id: mesh_id,
                    max_triangles: None,
                },
            )
            .unwrap();
        assert_eq!(scene.lowpoly_meshes[&mesh_id].faces.len(), 24);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.lowpoly_meshes[&mesh_id].faces.len(), 6);

        history
            .execute(
                &mut scene,
                Command::AutoUnwrapMesh {
                    node_id: mesh_id,
                    params: crate::mesh::AutoUnwrapParams::default(),
                },
            )
            .unwrap();
        assert!(scene.lowpoly_meshes[&mesh_id]
            .faces
            .iter()
            .all(|f| f.uvs.len() == f.vertices.len()));
        history.undo(&mut scene).unwrap();
        assert!(scene.lowpoly_meshes[&mesh_id]
            .faces
            .iter()
            .all(|f| f.uvs.is_empty()));
        history.redo(&mut scene).unwrap();
        assert!(scene.lowpoly_meshes[&mesh_id]
            .faces
            .iter()
            .all(|f| f.uvs.len() == f.vertices.len()));
        history.undo(&mut scene).unwrap();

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
                    falloff: crate::mesh::SculptFalloff::Constant,
                    hardness: 1.0,
                    opacity: 1.0,
                },
            )
            .unwrap();
        assert!(scene.lowpoly_meshes[&id].texture.is_some());

        history.undo(&mut scene).unwrap();
        assert!(scene.lowpoly_meshes[&id].texture.is_none());

        history.redo(&mut scene).unwrap();
        assert!(scene.lowpoly_meshes[&id].texture.is_some());
    }

    #[test]
    fn mf1c_view_renderer_read_only_lock_and_modular_commands_roundtrip() {
        use crate::scene::{
            GroupPath, GroupTypeFile, OccluderRole, RenderRefEntry, StudioRenderConfig,
            ViewRendererHelper,
        };

        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let mat = PaletteIndex::new(4).unwrap();

        // 1. StudioRenderConfig Undo/Redo roundtrip.
        let studio_cfg = StudioRenderConfig::studio_default();
        history
            .execute(&mut scene, Command::SetStudioRenderConfig(studio_cfg))
            .unwrap();
        assert!(scene.studio_render_config.structural_clay_only);
        history.undo(&mut scene).unwrap();
        assert!(!scene.studio_render_config.structural_clay_only);
        history.redo(&mut scene).unwrap();
        assert!(scene.studio_render_config.structural_clay_only);

        // 2. RenderRefEntry + GroupTypeFile validation, 1-click upgrade, and DeleteNode restoration.
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "Chassis".into(),
                    kind: crate::mesh::PrimitiveKind::Cube,
                    size: 1.0,
                    material: mat,
                },
            )
            .unwrap();
        let mesh_id = scene.selected_node.unwrap();

        let car_path = GroupPath::studio_group("showroom")
            .unwrap()
            .join("sports_coupe")
            .unwrap();
        let mut car_ref = RenderRefEntry::new(car_path.clone(), GroupTypeFile::LowPoly);
        car_ref.member_node_ids.insert(mesh_id);
        car_ref.occluder_role = OccluderRole::Occludee;
        history
            .execute(&mut scene, Command::UpsertRenderRef(car_ref))
            .unwrap();
        assert_eq!(scene.group_path_for_node(mesh_id), Some(&car_path));

        // Incompatible type_file switch (LowPolyMesh group -> Pixel) is rejected.
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::SetGroupTypeFile {
                    group_path: car_path.clone(),
                    type_file: GroupTypeFile::Pixel,
                },
            ),
            Err(CoreError::GroupTypeMismatch { .. })
        ));

        // Compatible 1-click upgrade (LowPoly -> LowMidPoly) succeeds and roundtrips.
        history
            .execute(
                &mut scene,
                Command::SetGroupTypeFile {
                    group_path: car_path.clone(),
                    type_file: GroupTypeFile::LowMidPoly,
                },
            )
            .unwrap();
        assert_eq!(
            scene.render_refs[&car_path].type_file,
            GroupTypeFile::LowMidPoly
        );
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.render_refs[&car_path].type_file,
            GroupTypeFile::LowPoly
        );

        // DeleteNode removes member_node_ids reference and Undo restores it.
        history
            .execute(&mut scene, Command::DeleteNode(mesh_id))
            .unwrap();
        assert!(!scene.render_refs[&car_path]
            .member_node_ids
            .contains(&mesh_id));
        history.undo(&mut scene).unwrap();
        assert!(scene.render_refs[&car_path]
            .member_node_ids
            .contains(&mesh_id));

        // 3. View Renderer read-only lock blocks all mutations, gizmo preview, and undo/redo.
        history
            .execute(
                &mut scene,
                Command::SetViewRenderer {
                    active: true,
                    helper: Some(ViewRendererHelper::CameraWalkNoclip),
                },
            )
            .unwrap();
        assert!(scene.is_view_renderer_locked());
        assert_eq!(
            scene.view_renderer.active_helper,
            ViewRendererHelper::CameraWalkNoclip
        );

        assert_eq!(
            history.execute(&mut scene, Command::SetMode(AppMode::Pixel)),
            Err(CoreError::ViewRendererReadOnly)
        );
        assert_eq!(
            history.execute(&mut scene, Command::DeleteNode(mesh_id)),
            Err(CoreError::ViewRendererReadOnly)
        );

        // Gizmo preview is strictly blocked while View Renderer is active.
        scene.preview_node_transform(
            mesh_id,
            Transform {
                translation: glam::Vec3::new(9.0, 0.0, 0.0),
                ..Transform::default()
            },
        );
        assert_eq!(scene.nodes[&mesh_id].transform.translation.x, 0.0);

        // Switching active walkthrough helper is allowed while locked.
        history
            .execute(
                &mut scene,
                Command::SetViewRenderer {
                    active: true,
                    helper: Some(ViewRendererHelper::SpawnCharacterHelper),
                },
            )
            .unwrap();
        assert_eq!(
            scene.view_renderer.active_helper,
            ViewRendererHelper::SpawnCharacterHelper
        );

        // Undoing the helper switch (remains locked), then undoing entry unlocks it!
        history.undo(&mut scene).unwrap();
        assert!(scene.is_view_renderer_locked());
        assert_eq!(
            scene.view_renderer.active_helper,
            ViewRendererHelper::CameraWalkNoclip
        );
        history.undo(&mut scene).unwrap();
        assert!(!scene.is_view_renderer_locked());

        // Transaction entering ViewRenderer followed by a mutation rolls back atomically.
        let tx_err = history
            .execute(
                &mut scene,
                Command::Transaction(vec![
                    Command::SetMode(AppMode::Poly),
                    Command::SetViewRenderer {
                        active: true,
                        helper: None,
                    },
                    Command::CreateNode {
                        name: "Forbidden".into(),
                        kind: NodeKind::Group,
                        transform: Transform::default(),
                    },
                ]),
            )
            .unwrap_err();
        assert_eq!(tx_err, CoreError::ViewRendererReadOnly);
        assert!(!scene.is_view_renderer_locked());
        assert_eq!(scene.active_mode, AppMode::Voxel);

        // Direct lock without Undo entry blocks HistoryStack::undo and redo of non-ViewRenderer edits.
        history
            .execute(&mut scene, Command::SetMode(AppMode::Pixel))
            .unwrap();
        history.undo(&mut scene).unwrap();
        scene.set_view_renderer_state(crate::scene::ViewRendererState {
            active: true,
            active_helper: ViewRendererHelper::SpawnCharacterHelper,
        });
        assert_eq!(
            history.undo(&mut scene),
            Err(CoreError::ViewRendererReadOnly)
        );
        assert_eq!(
            history.redo(&mut scene),
            Err(CoreError::ViewRendererReadOnly)
        );
        scene.set_view_renderer_state(crate::scene::ViewRendererState {
            active: false,
            active_helper: ViewRendererHelper::CameraWalkNoclip,
        });
        history.redo(&mut scene).unwrap();
        assert_eq!(scene.active_mode, AppMode::Pixel);
    }

    #[test]
    fn mf1c_history_byte_cap_and_zero_clone_delta_journal_rollback() {
        use crate::command::DeltaJournal;

        let mut scene = SceneState::new();
        // Tight depth (3) + byte cap to verify both A7 eviction and B1 lossless rollback.
        let mut history = HistoryStack::with_limits(3, 8 * 1024);

        // Fill undo stack to max_depth = 3 and create a non-empty redo stack + checkpoint.
        history
            .execute(&mut scene, Command::SetMode(AppMode::Pixel))
            .unwrap();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Poly))
            .unwrap();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Character))
            .unwrap();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Voxel))
            .unwrap();
        assert_eq!(history.undo_len(), 3); // oldest evicted FIFO
        history.undo(&mut scene).unwrap();
        assert_eq!(history.undo_len(), 2);
        assert_eq!(history.redo_len(), 1);
        history.save_checkpoint("baseline", &scene).unwrap();

        let undo_len_before = history.undo_len();
        let redo_len_before = history.redo_len();
        let undo_bytes_before = history.undo_bytes();
        let mode_before = scene.active_mode;

        // Run an atomic batch that exceeds max_depth, alters checkpoints, creates nodes, then fails!
        let err = history
            .run_atomic_batch(&mut scene, |s, h| -> Result<(), CoreError> {
                h.execute(s, Command::SetMode(AppMode::Pixel))?;
                h.execute(
                    s,
                    Command::CreatePrimitiveMesh {
                        name: "Temp1".into(),
                        kind: crate::mesh::PrimitiveKind::Cube,
                        size: 1.0,
                        material: PaletteIndex::DEFAULT_ACTIVE,
                    },
                )?;
                h.execute(
                    s,
                    Command::CreatePrimitiveMesh {
                        name: "Temp2".into(),
                        kind: crate::mesh::PrimitiveKind::Sphere,
                        size: 1.0,
                        material: PaletteIndex::DEFAULT_ACTIVE,
                    },
                )?;
                h.save_checkpoint("ephemeral", s)?;
                h.delete_checkpoint("baseline");
                h.execute(s, Command::DeleteNode(NodeId(9999)))?;
                Ok(())
            })
            .unwrap_err();

        assert_eq!(err, CoreError::NodeNotFound(NodeId(9999)));
        assert!(!history.is_in_rollback_batch());
        assert!(scene.nodes.is_empty());
        assert_eq!(scene.active_mode, mode_before);
        assert_eq!(history.undo_len(), undo_len_before);
        assert_eq!(history.redo_len(), redo_len_before);
        assert_eq!(history.undo_bytes(), undo_bytes_before);
        assert!(history.get_checkpoint("baseline").is_some());
        assert!(history.get_checkpoint("ephemeral").is_none());

        // Redo from pre-batch state still works cleanly after rollback!
        history.redo(&mut scene).unwrap();
        assert_eq!(scene.active_mode, AppMode::Voxel);

        // Byte-cap eviction (`A7`): heavy mesh creations stay bounded under a small byte budget.
        let mut byte_capped = HistoryStack::with_limits(64, 4 * 1024);
        for i in 0..6 {
            byte_capped
                .execute(
                    &mut scene,
                    Command::CreatePrimitiveMesh {
                        name: format!("Sphere_{i}"),
                        kind: crate::mesh::PrimitiveKind::Sphere,
                        size: 1.0,
                        material: PaletteIndex::DEFAULT_ACTIVE,
                    },
                )
                .unwrap();
        }
        assert!(byte_capped.undo_len() >= 1);
        assert!(byte_capped.undo_len() < 6);
        assert!(byte_capped.undo_bytes() <= byte_capped.max_bytes() || byte_capped.undo_len() == 1);

        // Standalone DeltaJournal rollback test (`B1`).
        let count_before = scene.nodes.len();
        let mut journal = DeltaJournal::new();
        journal
            .apply(
                &mut scene,
                &Command::CreateVoxelVolume {
                    name: "JournalVox".into(),
                },
            )
            .unwrap();
        journal
            .apply(&mut scene, &Command::SetMode(AppMode::Pixel))
            .unwrap();
        assert_eq!(scene.nodes.len(), count_before + 1);
        assert_eq!(journal.len(), 2);
        let reverted = journal.rollback(&mut scene).unwrap();
        assert_eq!(reverted, 2);
        assert_eq!(scene.nodes.len(), count_before);
        assert_eq!(scene.active_mode, AppMode::Voxel);
    }
}
