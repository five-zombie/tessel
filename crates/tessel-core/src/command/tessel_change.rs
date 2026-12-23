use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::scene::{GroupPath, SceneState};

use super::bus::{Command, UndoDelta};
use super::journal::DeltaJournal;
use super::memory::{estimate_command_bytes, estimate_undo_delta_bytes, DEFAULT_MAX_HISTORY_BYTES};

/// Default target batch page limit for global `tessel_change` calls (`§4.3`).
pub const DEFAULT_TESSEL_CHANGE_MAX_TARGETS: usize = 250;

/// Hard upper target limit per paginated `tessel_change` call (`§4.3`).
pub const HARD_MAX_TESSEL_CHANGE_TARGETS: usize = 500;

/// Maximum dirty `RenderRefEntry` GPU rebuilds permitted per viewport frame (`§4.3`).
pub const MAX_GPU_REBUILD_REFS_PER_FRAME: usize = 32;

/// Default execution deadline per paginated `tessel_change` call in milliseconds (`§4.3`).
pub const DEFAULT_EXECUTION_DEADLINE_MS: u64 = 2_500;

/// Nano-Unit: Monotonic identifier for a single recorded turn in `tessel_change` / `scene_change`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ChangeId(pub u64);

/// Sub-Unit: Single isolated edit turn stored inside a group's `scene_change` log (`§4.1`).
#[derive(Debug, Clone)]
pub struct LocalTurnRecord {
    pub change_id: ChangeId,
    pub timestamp_ms: u64,
    pub command: Command,
    pub delta: UndoDelta,
    estimated_bytes: usize,
}

impl LocalTurnRecord {
    fn new(change_id: ChangeId, timestamp_ms: u64, command: Command, delta: UndoDelta) -> Self {
        let estimated_bytes =
            estimate_command_bytes(&command).saturating_add(estimate_undo_delta_bytes(&delta));
        Self {
            change_id,
            timestamp_ms,
            command,
            delta,
            estimated_bytes,
        }
    }

    pub const fn estimated_bytes(&self) -> usize {
        self.estimated_bytes
    }

    fn refresh_bytes(&mut self) -> (usize, usize) {
        let old = self.estimated_bytes;
        let next = estimate_command_bytes(&self.command)
            .saturating_add(estimate_undo_delta_bytes(&self.delta));
        self.estimated_bytes = next;
        (old, next)
    }
}

/// Sub-Unit: Isolated local history (`scene_change`) owned by a single `group-scene` or `child-group`.
#[derive(Debug, Clone)]
pub struct SceneChangeLog {
    group_path: GroupPath,
    records: Vec<LocalTurnRecord>,
    total_bytes: usize,
}

impl SceneChangeLog {
    fn new(group_path: GroupPath) -> Self {
        Self {
            group_path,
            records: Vec::new(),
            total_bytes: 0,
        }
    }

    pub fn group_path(&self) -> &GroupPath {
        &self.group_path
    }

    pub fn records(&self) -> &[LocalTurnRecord] {
        &self.records
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub const fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn get(&self, id: ChangeId) -> Option<&LocalTurnRecord> {
        let idx = self
            .records
            .binary_search_by_key(&id, |r| r.change_id)
            .ok()?;
        self.records.get(idx)
    }

    fn get_mut(&mut self, id: ChangeId) -> Option<&mut LocalTurnRecord> {
        let idx = self
            .records
            .binary_search_by_key(&id, |r| r.change_id)
            .ok()?;
        self.records.get_mut(idx)
    }

    fn push(&mut self, record: LocalTurnRecord) {
        self.total_bytes = self.total_bytes.saturating_add(record.estimated_bytes);
        self.records.push(record);
    }

    fn remove(&mut self, id: ChangeId) -> Option<LocalTurnRecord> {
        let idx = self
            .records
            .binary_search_by_key(&id, |r| r.change_id)
            .ok()?;
        let removed = self.records.remove(idx);
        self.total_bytes = self.total_bytes.saturating_sub(removed.estimated_bytes);
        Some(removed)
    }
}

/// Global coordinator timeline block stored in `tessel_change` (`§4.1`).
///
/// Geometry/voxel/pixel payloads stay isolated in per-group [`SceneChangeLog`]s while `SceneBurst`
/// keeps only lightweight turn IDs, active cursor length, and `[start_ms, end_ms]` range.
#[derive(Debug, Clone)]
pub enum GlobalChangeNode {
    /// Studio-level mutation (group layout transform, import/delete group, view-range/fog config).
    StudioGlobal {
        change_id: ChangeId,
        time_range_ms: [u64; 2],
        command: Box<Command>,
        delta: Box<UndoDelta>,
    },
    /// Lightweight reference to a contiguous burst of turns inside one `group-scene` / `child-group`.
    SceneBurst {
        group_path: GroupPath,
        change_ids: Vec<ChangeId>,
        active_len: usize,
        time_range_ms: [u64; 2],
    },
}

/// Safeguard budget for paginated mass mutations via `tessel_change` (`§4.3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TesselChangeBudget {
    pub max_targets: usize,
    pub gpu_rebuild_budget: usize,
    pub execution_deadline_ms: u64,
    pub dry_run: bool,
}

impl Default for TesselChangeBudget {
    fn default() -> Self {
        Self {
            max_targets: DEFAULT_TESSEL_CHANGE_MAX_TARGETS,
            gpu_rebuild_budget: MAX_GPU_REBUILD_REFS_PER_FRAME,
            execution_deadline_ms: DEFAULT_EXECUTION_DEADLINE_MS,
            dry_run: false,
        }
    }
}

impl TesselChangeBudget {
    /// Validates non-zero bounds and clamps limits within hard protocol ceilings (`§4.3`).
    pub fn validated(self) -> Result<Self, CoreError> {
        if self.max_targets == 0 || self.gpu_rebuild_budget == 0 || self.execution_deadline_ms == 0
        {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            max_targets: self.max_targets.min(HARD_MAX_TESSEL_CHANGE_TARGETS),
            gpu_rebuild_budget: self.gpu_rebuild_budget.min(MAX_GPU_REBUILD_REFS_PER_FRAME),
            execution_deadline_ms: self.execution_deadline_ms,
            dry_run: self.dry_run,
        })
    }
}

/// Single target entry submitted to a paginated `tessel_change` batch (`§4.3`).
#[derive(Debug, Clone)]
pub struct TesselChangeTarget {
    /// `Some(path)` records into that group's `scene_change` / `SceneBurst`; `None` records `StudioGlobal`.
    pub group_path: Option<GroupPath>,
    pub command: Command,
}

/// Serializable summary of a single recorded turn inside a group's `scene_change` log (`AR5`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnSummary {
    pub change_id: u64,
    pub timestamp_ms: u64,
    pub active: bool,
    pub command: String,
    pub estimated_bytes: usize,
}

/// Serializable per-group history summary for MCP `TesselChangeHistory` inspection (`AR5`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupChangeSummary {
    pub group_path: String,
    pub active_turns: usize,
    pub undone_turns: usize,
    pub total_turns: usize,
    pub total_bytes: usize,
    pub recent_turns: Vec<TurnSummary>,
}

/// Result summary for a paginated `tessel_change` execution or `dry_run` preview (`§4.3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TesselChangePageResult {
    pub applied_count: usize,
    pub change_ids: Vec<ChangeId>,
    pub affected_groups: Vec<GroupPath>,
    pub next_cursor: Option<usize>,
    pub dry_run: bool,
    pub timed_out: bool,
}

/// Unit Anchor: Two-tier history coordinator (`tessel_change` <-> `scene_change`, `§4.1`–`§4.3`)
/// with deterministic non-contiguous burst grouping, cursor truncation, and FIFO byte-cap eviction (`A7`).
#[derive(Debug, Clone)]
pub struct TesselChangeHistory {
    blocks: Vec<GlobalChangeNode>,
    /// Number of active blocks (`0..=blocks.len()`).
    /// - Blocks `< active_blocks - 1` are fully active.
    /// - Block `active_blocks - 1` (when `SceneBurst`) has `1 <= active_len <= change_ids.len()`.
    /// - Blocks `>= active_blocks` are fully undone (`active_len == 0` for `SceneBurst`).
    active_blocks: usize,
    scene_changes: BTreeMap<GroupPath, SceneChangeLog>,
    next_change_id: u64,
    max_bytes: usize,
    total_bytes: usize,
}

impl Default for TesselChangeHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl TesselChangeHistory {
    pub fn new() -> Self {
        Self::with_max_bytes(DEFAULT_MAX_HISTORY_BYTES)
    }

    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            blocks: Vec::new(),
            active_blocks: 0,
            scene_changes: BTreeMap::new(),
            next_change_id: 1,
            max_bytes,
            total_bytes: 0,
        }
    }

    pub fn blocks(&self) -> &[GlobalChangeNode] {
        &self.blocks
    }

    pub const fn active_blocks(&self) -> usize {
        self.active_blocks
    }

    pub fn scene_change(&self, group_path: &GroupPath) -> Option<&SceneChangeLog> {
        self.scene_changes.get(group_path)
    }

    pub fn scene_changes(&self) -> &BTreeMap<GroupPath, SceneChangeLog> {
        &self.scene_changes
    }

    pub const fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Updates the memory byte cap (`A7`) and immediately evicts oldest history FIFO if needed.
    pub fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes;
        self.enforce_byte_cap();
    }

    /// Counts all currently active (undoable) turns across `StudioGlobal` and `SceneBurst` blocks.
    pub fn active_turn_count(&self) -> usize {
        self.blocks
            .iter()
            .take(self.active_blocks)
            .map(|b| match b {
                GlobalChangeNode::StudioGlobal { .. } => 1,
                GlobalChangeNode::SceneBurst { active_len, .. } => *active_len,
            })
            .sum()
    }

    pub fn can_undo(&self) -> bool {
        self.active_blocks > 0
    }

    pub fn can_redo(&self) -> bool {
        if self.active_blocks > 0 {
            if let Some(GlobalChangeNode::SceneBurst {
                change_ids,
                active_len,
                ..
            }) = self.blocks.get(self.active_blocks - 1)
            {
                if *active_len < change_ids.len() {
                    return true;
                }
            }
        }
        self.active_blocks < self.blocks.len()
    }

    /// Executes a studio-global command and records it as a [`GlobalChangeNode::StudioGlobal`] block.
    pub fn execute_studio_global(
        &mut self,
        scene: &mut SceneState,
        command: Command,
        timestamp_ms: u64,
    ) -> Result<ChangeId, CoreError> {
        let delta = command.apply(scene)?;
        Ok(self.commit_studio_global(command, delta, timestamp_ms))
    }

    /// Executes a group-scoped command, isolating its payload in `scene_change[group_path]` and
    /// referencing it from a contiguous [`GlobalChangeNode::SceneBurst`] block in `tessel_change`.
    pub fn execute_scene_turn(
        &mut self,
        scene: &mut SceneState,
        group_path: GroupPath,
        command: Command,
        timestamp_ms: u64,
    ) -> Result<ChangeId, CoreError> {
        let delta = command.apply(scene)?;
        if let Some(entry) = scene.render_refs.get_mut(&group_path) {
            entry.dirty = true;
        }
        Ok(self.commit_scene_turn(group_path, command, delta, timestamp_ms))
    }

    /// Executes a paginated slice of `targets` respecting `max_targets`, `execution_deadline_ms`,
    /// `dry_run`, and strict per-page atomicity (zero-clone [`DeltaJournal`] rollback on error, `§4.3`).
    pub fn execute_paginated(
        &mut self,
        scene: &mut SceneState,
        targets: &[TesselChangeTarget],
        cursor: usize,
        budget: TesselChangeBudget,
        timestamp_ms: u64,
    ) -> Result<TesselChangePageResult, CoreError> {
        let budget = budget.validated()?;
        if cursor >= targets.len() {
            return Ok(TesselChangePageResult {
                applied_count: 0,
                change_ids: Vec::new(),
                affected_groups: Vec::new(),
                next_cursor: None,
                dry_run: budget.dry_run,
                timed_out: false,
            });
        }

        let end_cap = cursor.saturating_add(budget.max_targets).min(targets.len());

        if budget.dry_run {
            let started = Instant::now();
            let mut journal = DeltaJournal::with_capacity(end_cap - cursor);
            let mut affected = BTreeSet::new();
            let mut next_idx = cursor;
            let mut timed_out = false;
            for (offset, target) in targets[cursor..end_cap].iter().enumerate() {
                if offset > 0
                    && started.elapsed().as_millis() as u64 >= budget.execution_deadline_ms
                {
                    timed_out = true;
                    break;
                }
                if let Some(gp) = &target.group_path {
                    if offset > 0
                        && !affected.contains(gp)
                        && affected.len() >= budget.gpu_rebuild_budget
                    {
                        break;
                    }
                }
                if let Err(err) = journal.apply(scene, &target.command) {
                    let _ = journal.rollback(scene);
                    return Err(err);
                }
                if let Some(gp) = &target.group_path {
                    affected.insert(gp.clone());
                }
                next_idx = cursor + offset + 1;
            }
            journal.rollback(scene)?;
            return Ok(TesselChangePageResult {
                applied_count: next_idx - cursor,
                change_ids: Vec::new(),
                affected_groups: affected.into_iter().collect(),
                next_cursor: (next_idx < targets.len()).then_some(next_idx),
                dry_run: true,
                timed_out,
            });
        }

        let started = Instant::now();
        let mut journal = DeltaJournal::with_capacity(end_cap - cursor);
        let mut staged: Vec<(Option<GroupPath>, Command)> = Vec::with_capacity(end_cap - cursor);
        let mut affected = BTreeSet::new();
        let mut next_idx = cursor;
        let mut timed_out = false;

        for (offset, target) in targets[cursor..end_cap].iter().enumerate() {
            if offset > 0 && started.elapsed().as_millis() as u64 >= budget.execution_deadline_ms {
                timed_out = true;
                break;
            }
            if let Some(gp) = &target.group_path {
                if offset > 0
                    && !affected.contains(gp)
                    && affected.len() >= budget.gpu_rebuild_budget
                {
                    break;
                }
            }
            if let Err(err) = journal.apply(scene, &target.command) {
                let _ = journal.rollback(scene);
                return Err(err);
            }
            if let Some(gp) = &target.group_path {
                affected.insert(gp.clone());
            }
            staged.push((target.group_path.clone(), target.command.clone()));
            next_idx = cursor + offset + 1;
        }

        let deltas = journal.into_deltas();
        let mut change_ids = Vec::with_capacity(deltas.len());
        for ((group_path, command), delta) in staged.into_iter().zip(deltas) {
            let cid = match group_path {
                Some(gp) => {
                    if let Some(entry) = scene.render_refs.get_mut(&gp) {
                        entry.dirty = true;
                    }
                    self.commit_scene_turn(gp, command, delta, timestamp_ms)
                }
                None => self.commit_studio_global(command, delta, timestamp_ms),
            };
            change_ids.push(cid);
        }

        Ok(TesselChangePageResult {
            applied_count: change_ids.len(),
            change_ids,
            affected_groups: affected.into_iter().collect(),
            next_cursor: (next_idx < targets.len()).then_some(next_idx),
            dry_run: false,
            timed_out,
        })
    }

    /// Clears all recorded global blocks and per-group `scene_change` logs.
    pub fn clear(&mut self) {
        self.blocks.clear();
        self.active_blocks = 0;
        self.scene_changes.clear();
        self.total_bytes = 0;
    }

    /// Truncates undone redo blocks and undone tails of partially-undone `SceneBurst`s (`#31`).
    pub fn truncate_redo(&mut self) -> bool {
        self.truncate_undone_future()
    }

    /// Marks the turn identified by `cid` as undone without reverting `scene` (used when
    /// `HistoryStack::undo` already reverted `scene` on the unified timeline, `#31`).
    pub(crate) fn mark_undone_by_id(&mut self, cid: ChangeId) -> bool {
        self.trim_empty_active_tip();
        if self.active_blocks > 0 {
            let tip_idx = self.active_blocks - 1;
            match self.blocks.get_mut(tip_idx) {
                Some(GlobalChangeNode::StudioGlobal { change_id, .. }) if *change_id == cid => {
                    self.active_blocks -= 1;
                    return true;
                }
                Some(GlobalChangeNode::SceneBurst {
                    change_ids,
                    active_len,
                    ..
                }) if *active_len > 0 && change_ids[*active_len - 1] == cid => {
                    *active_len -= 1;
                    self.trim_empty_active_tip();
                    return true;
                }
                _ => {}
            }
        }
        // Fallback when per-group undo/redo reordered bursts relative to the global tip.
        for idx in (0..self.active_blocks).rev() {
            if let Some(GlobalChangeNode::SceneBurst {
                change_ids,
                active_len,
                ..
            }) = self.blocks.get_mut(idx)
            {
                if *active_len > 0 && change_ids[*active_len - 1] == cid {
                    *active_len -= 1;
                    self.trim_empty_active_tip();
                    return true;
                }
            }
        }
        false
    }

    /// Marks the turn identified by `cid` as redone with its freshly computed `delta` without
    /// re-applying to `scene` (used when `HistoryStack::redo` already applied `scene`, `#31`).
    pub(crate) fn mark_redone_by_id(&mut self, cid: ChangeId, fresh_delta: UndoDelta) -> bool {
        // Case A: Partially undone SceneBurst at the active tip.
        if self.active_blocks > 0 {
            let tip_idx = self.active_blocks - 1;
            let matched_group = match self.blocks.get(tip_idx) {
                Some(GlobalChangeNode::SceneBurst {
                    group_path,
                    change_ids,
                    active_len,
                    ..
                }) if *active_len < change_ids.len() && change_ids[*active_len] == cid => {
                    Some(group_path.clone())
                }
                _ => None,
            };
            if let Some(gp) = matched_group {
                self.replace_scene_record_delta(&gp, cid, fresh_delta);
                if let Some(GlobalChangeNode::SceneBurst { active_len, .. }) =
                    self.blocks.get_mut(tip_idx)
                {
                    *active_len += 1;
                }
                return true;
            }
        }

        // Case B: Next fully-undone block at `active_blocks`, or scan for per-group reordered block.
        for idx in 0..self.blocks.len() {
            match self.blocks.get_mut(idx) {
                Some(GlobalChangeNode::StudioGlobal {
                    change_id,
                    command,
                    delta,
                    ..
                }) if idx >= self.active_blocks && *change_id == cid => {
                    let old_bytes = estimate_command_bytes(command)
                        .saturating_add(estimate_undo_delta_bytes(delta));
                    **delta = fresh_delta;
                    let new_bytes = estimate_command_bytes(command)
                        .saturating_add(estimate_undo_delta_bytes(delta));
                    self.total_bytes = self
                        .total_bytes
                        .saturating_sub(old_bytes)
                        .saturating_add(new_bytes);
                    self.active_blocks = self.active_blocks.max(idx + 1);
                    return true;
                }
                Some(GlobalChangeNode::SceneBurst {
                    group_path,
                    change_ids,
                    active_len,
                    ..
                }) if *active_len < change_ids.len() && change_ids[*active_len] == cid => {
                    let gp = group_path.clone();
                    *active_len += 1;
                    self.replace_scene_record_delta(&gp, cid, fresh_delta);
                    self.active_blocks = self.active_blocks.max(idx + 1);
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    /// Returns a cloned `(Command, UndoDelta)` for `cid` if present in global blocks or local logs.
    pub(crate) fn get_turn_command_and_delta(&self, cid: ChangeId) -> Option<(Command, UndoDelta)> {
        for block in &self.blocks {
            if let GlobalChangeNode::StudioGlobal {
                change_id,
                command,
                delta,
                ..
            } = block
            {
                if *change_id == cid {
                    return Some(((**command).clone(), (**delta).clone()));
                }
            }
        }
        for log in self.scene_changes.values() {
            if let Some(rec) = log.get(cid) {
                return Some((rec.command.clone(), rec.delta.clone()));
            }
        }
        None
    }

    fn trim_empty_active_tip(&mut self) {
        while self.active_blocks > 0 {
            let top_empty = matches!(
                self.blocks.get(self.active_blocks - 1),
                Some(GlobalChangeNode::SceneBurst { active_len: 0, .. })
            );
            if top_empty {
                self.active_blocks -= 1;
            } else {
                break;
            }
        }
    }

    fn replace_scene_record_delta(
        &mut self,
        group_path: &GroupPath,
        cid: ChangeId,
        fresh_delta: UndoDelta,
    ) {
        if let Some(log) = self.scene_changes.get_mut(group_path) {
            if let Some(rec) = log.get_mut(cid) {
                rec.delta = fresh_delta;
                let (old_bytes, new_bytes) = rec.refresh_bytes();
                log.total_bytes = log
                    .total_bytes
                    .saturating_sub(old_bytes)
                    .saturating_add(new_bytes);
                self.total_bytes = self
                    .total_bytes
                    .saturating_sub(old_bytes)
                    .saturating_add(new_bytes);
            }
        }
    }

    /// Records an already-applied command & undo delta into `TesselChangeHistory` without
    /// re-executing the command on `scene` (`AR5`).
    pub fn record_committed_turn(
        &mut self,
        group_path: Option<GroupPath>,
        command: Command,
        delta: UndoDelta,
        timestamp_ms: u64,
    ) -> ChangeId {
        match group_path {
            Some(gp) => self.commit_scene_turn(gp, command, delta, timestamp_ms),
            None => self.commit_studio_global(command, delta, timestamp_ms),
        }
    }

    /// Returns a deterministic summary of per-group `scene_change` logs (optionally filtered to one
    /// `GroupPath`), reporting active/undone turn counts, bytes, and up to `max_recent_turns` turns.
    pub fn inspect_groups(
        &self,
        group_filter: Option<&GroupPath>,
        max_recent_turns: usize,
    ) -> Vec<GroupChangeSummary> {
        let mut active_ids_by_group: BTreeMap<&GroupPath, BTreeSet<ChangeId>> = BTreeMap::new();
        for block in self.blocks.iter().take(self.active_blocks) {
            if let GlobalChangeNode::SceneBurst {
                group_path,
                change_ids,
                active_len,
                ..
            } = block
            {
                let set = active_ids_by_group.entry(group_path).or_default();
                for &cid in change_ids.iter().take(*active_len) {
                    set.insert(cid);
                }
            }
        }

        let mut out = Vec::new();
        for (gp, log) in &self.scene_changes {
            if let Some(filter) = group_filter {
                if gp != filter {
                    continue;
                }
            }
            let active_set = active_ids_by_group.get(gp);
            let total_turns = log.len();
            let active_turns = log
                .records()
                .iter()
                .filter(|r| active_set.is_some_and(|s| s.contains(&r.change_id)))
                .count();
            let undone_turns = total_turns.saturating_sub(active_turns);
            let skip = total_turns.saturating_sub(max_recent_turns);
            let recent_turns = log
                .records()
                .iter()
                .skip(skip)
                .map(|r| TurnSummary {
                    change_id: r.change_id.0,
                    timestamp_ms: r.timestamp_ms,
                    active: active_set.is_some_and(|s| s.contains(&r.change_id)),
                    command: command_label(&r.command),
                    estimated_bytes: r.estimated_bytes(),
                })
                .collect();
            out.push(GroupChangeSummary {
                group_path: gp.as_str().to_string(),
                active_turns,
                undone_turns,
                total_turns,
                total_bytes: log.total_bytes(),
                recent_turns,
            });
        }
        out
    }

    /// Per-group Undo (`AR5`): reverts the most recent active turn belonging to `group_path`
    /// without disturbing turns recorded in other groups.
    pub fn undo_group(
        &mut self,
        scene: &mut SceneState,
        group_path: &GroupPath,
    ) -> Result<ChangeId, CoreError> {
        let mut target_block_idx: Option<usize> = None;
        for idx in (0..self.active_blocks).rev() {
            if let Some(GlobalChangeNode::SceneBurst {
                group_path: gp,
                active_len,
                ..
            }) = self.blocks.get(idx)
            {
                if gp == group_path && *active_len > 0 {
                    target_block_idx = Some(idx);
                    break;
                }
            }
        }
        let block_idx = target_block_idx.ok_or(CoreError::EmptyHistory)?;
        let cid = match self.blocks.get(block_idx) {
            Some(GlobalChangeNode::SceneBurst {
                change_ids,
                active_len,
                ..
            }) if *active_len > 0 => *change_ids
                .get(*active_len - 1)
                .ok_or(CoreError::EmptyHistory)?,
            _ => return Err(CoreError::EmptyHistory),
        };
        let log = self
            .scene_changes
            .get(group_path)
            .ok_or(CoreError::EmptyHistory)?;
        let rec = log.get(cid).ok_or(CoreError::EmptyHistory)?;
        rec.delta.revert(scene)?;
        if let Some(entry) = scene.render_refs.get_mut(group_path) {
            entry.dirty = true;
        }
        if let Some(GlobalChangeNode::SceneBurst { active_len, .. }) =
            self.blocks.get_mut(block_idx)
        {
            *active_len -= 1;
        }
        while self.active_blocks > 0 {
            let top_empty = matches!(
                self.blocks.get(self.active_blocks - 1),
                Some(GlobalChangeNode::SceneBurst { active_len: 0, .. })
            );
            if top_empty {
                self.active_blocks -= 1;
            } else {
                break;
            }
        }
        Ok(cid)
    }

    /// Per-group Redo (`AR5`): reapplies the next undone turn belonging to `group_path`
    /// in chronological order without disturbing turns in other groups.
    pub fn redo_group(
        &mut self,
        scene: &mut SceneState,
        group_path: &GroupPath,
    ) -> Result<ChangeId, CoreError> {
        let mut target: Option<(usize, ChangeId)> = None;
        for (idx, block) in self.blocks.iter().enumerate() {
            if let GlobalChangeNode::SceneBurst {
                group_path: gp,
                change_ids,
                active_len,
                ..
            } = block
            {
                if gp == group_path && *active_len < change_ids.len() {
                    let cid = *change_ids.get(*active_len).ok_or(CoreError::EmptyHistory)?;
                    target = Some((idx, cid));
                    break;
                }
            }
        }
        let (block_idx, cid) = target.ok_or(CoreError::EmptyHistory)?;
        self.reapply_scene_record(scene, group_path, cid)?;
        if let Some(GlobalChangeNode::SceneBurst { active_len, .. }) =
            self.blocks.get_mut(block_idx)
        {
            *active_len += 1;
        }
        if block_idx >= self.active_blocks {
            self.active_blocks = block_idx + 1;
        }
        Ok(cid)
    }

    /// Global Undo (`§4.2.2`): reverts the most recent active turn, automatically stepping back
    /// across `SceneBurst` and `StudioGlobal` blocks when `active_len` reaches `0`.
    pub fn undo(&mut self, scene: &mut SceneState) -> Result<ChangeId, CoreError> {
        while self.active_blocks > 0 {
            let top_empty = matches!(
                self.blocks.get(self.active_blocks - 1),
                Some(GlobalChangeNode::SceneBurst { active_len: 0, .. })
            );
            if top_empty {
                self.active_blocks -= 1;
            } else {
                break;
            }
        }
        if self.active_blocks == 0 {
            return Err(CoreError::EmptyHistory);
        }
        let block_idx = self.active_blocks - 1;
        match self.blocks.get_mut(block_idx) {
            Some(GlobalChangeNode::StudioGlobal {
                change_id, delta, ..
            }) => {
                let cid = *change_id;
                delta.revert(scene)?;
                self.active_blocks -= 1;
                Ok(cid)
            }
            Some(GlobalChangeNode::SceneBurst {
                group_path,
                change_ids,
                active_len,
                ..
            }) => {
                if *active_len == 0 {
                    return Err(CoreError::EmptyHistory);
                }
                let cid = *change_ids
                    .get(*active_len - 1)
                    .ok_or(CoreError::EmptyHistory)?;
                let log = self
                    .scene_changes
                    .get(group_path)
                    .ok_or(CoreError::EmptyHistory)?;
                let rec = log.get(cid).ok_or(CoreError::EmptyHistory)?;
                rec.delta.revert(scene)?;
                if let Some(entry) = scene.render_refs.get_mut(group_path) {
                    entry.dirty = true;
                }
                *active_len -= 1;
                if *active_len == 0 {
                    self.active_blocks -= 1;
                }
                Ok(cid)
            }
            None => Err(CoreError::EmptyHistory),
        }
    }

    /// Global Redo (`§4.2.3`): reapplies the next undone turn inside the current partially-undone
    /// `SceneBurst` or advances to the next undone block.
    pub fn redo(&mut self, scene: &mut SceneState) -> Result<ChangeId, CoreError> {
        // Case A: Partially undone SceneBurst at the active cursor tip.
        if self.active_blocks > 0 {
            let block_idx = self.active_blocks - 1;
            let partial_target = match self.blocks.get(block_idx) {
                Some(GlobalChangeNode::SceneBurst {
                    group_path,
                    change_ids,
                    active_len,
                    ..
                }) if *active_len < change_ids.len() => Some((
                    group_path.clone(),
                    *change_ids.get(*active_len).ok_or(CoreError::EmptyHistory)?,
                )),
                _ => None,
            };
            if let Some((group_path, cid)) = partial_target {
                self.reapply_scene_record(scene, &group_path, cid)?;
                if let Some(GlobalChangeNode::SceneBurst { active_len, .. }) =
                    self.blocks.get_mut(block_idx)
                {
                    *active_len += 1;
                }
                return Ok(cid);
            }
        }

        // Case B: Advance into the next fully-undone block.
        if self.active_blocks >= self.blocks.len() {
            return Err(CoreError::EmptyHistory);
        }
        let next_idx = self.active_blocks;
        enum NextRedo {
            Global(ChangeId),
            BurstFirst(GroupPath, ChangeId),
        }
        let target = match self.blocks.get(next_idx) {
            Some(GlobalChangeNode::StudioGlobal { change_id, .. }) => NextRedo::Global(*change_id),
            Some(GlobalChangeNode::SceneBurst {
                group_path,
                change_ids,
                ..
            }) => {
                let first_id = *change_ids.first().ok_or(CoreError::EmptyHistory)?;
                NextRedo::BurstFirst(group_path.clone(), first_id)
            }
            None => return Err(CoreError::EmptyHistory),
        };

        match target {
            NextRedo::Global(cid) => {
                if let Some(GlobalChangeNode::StudioGlobal { command, delta, .. }) =
                    self.blocks.get_mut(next_idx)
                {
                    let old_bytes = estimate_command_bytes(command)
                        .saturating_add(estimate_undo_delta_bytes(delta));
                    let next_delta = command.apply(scene)?;
                    **delta = next_delta;
                    let new_bytes = estimate_command_bytes(command)
                        .saturating_add(estimate_undo_delta_bytes(delta));
                    self.total_bytes = self
                        .total_bytes
                        .saturating_sub(old_bytes)
                        .saturating_add(new_bytes);
                }
                self.active_blocks += 1;
                Ok(cid)
            }
            NextRedo::BurstFirst(group_path, cid) => {
                self.reapply_scene_record(scene, &group_path, cid)?;
                if let Some(GlobalChangeNode::SceneBurst { active_len, .. }) =
                    self.blocks.get_mut(next_idx)
                {
                    *active_len = 1;
                }
                self.active_blocks += 1;
                Ok(cid)
            }
        }
    }

    fn reapply_scene_record(
        &mut self,
        scene: &mut SceneState,
        group_path: &GroupPath,
        cid: ChangeId,
    ) -> Result<(), CoreError> {
        let log = self
            .scene_changes
            .get_mut(group_path)
            .ok_or(CoreError::EmptyHistory)?;
        let rec = log.get_mut(cid).ok_or(CoreError::EmptyHistory)?;
        let next_delta = rec.command.apply(scene)?;
        rec.delta = next_delta;
        let (old_bytes, new_bytes) = rec.refresh_bytes();
        log.total_bytes = log
            .total_bytes
            .saturating_sub(old_bytes)
            .saturating_add(new_bytes);
        self.total_bytes = self
            .total_bytes
            .saturating_sub(old_bytes)
            .saturating_add(new_bytes);
        if let Some(entry) = scene.render_refs.get_mut(group_path) {
            entry.dirty = true;
        }
        Ok(())
    }

    fn allocate_change_id(&mut self) -> ChangeId {
        let id = ChangeId(self.next_change_id);
        self.next_change_id = self.next_change_id.saturating_add(1);
        id
    }

    /// Truncates undone blocks and any undone tail of a partially-undone `SceneBurst` (`§4.2.3`).
    /// Returns `true` if any future history was truncated.
    fn truncate_undone_future(&mut self) -> bool {
        let mut truncated = false;

        // 1. Remove fully undone trailing blocks.
        if self.active_blocks < self.blocks.len() {
            truncated = true;
            let removed_blocks: Vec<GlobalChangeNode> =
                self.blocks.drain(self.active_blocks..).collect();
            for block in removed_blocks {
                match block {
                    GlobalChangeNode::StudioGlobal { command, delta, .. } => {
                        let bytes = estimate_command_bytes(&command)
                            .saturating_add(estimate_undo_delta_bytes(&delta));
                        self.total_bytes = self.total_bytes.saturating_sub(bytes);
                    }
                    GlobalChangeNode::SceneBurst {
                        group_path,
                        change_ids,
                        ..
                    } => {
                        self.remove_local_turns(&group_path, &change_ids);
                    }
                }
            }
        }

        // 2. Trim undone tail inside the active tip SceneBurst and update its `time_range_ms[1]`.
        if self.active_blocks > 0 {
            let tip_idx = self.active_blocks - 1;
            let trim_info = match self.blocks.get_mut(tip_idx) {
                Some(GlobalChangeNode::SceneBurst {
                    group_path,
                    change_ids,
                    active_len,
                    ..
                }) if *active_len < change_ids.len() => {
                    let tail = change_ids.split_off(*active_len);
                    let last_active_id = change_ids.last().copied();
                    Some((group_path.clone(), tail, last_active_id))
                }
                _ => None,
            };
            if let Some((group_path, tail, last_active_id)) = trim_info {
                truncated = true;
                self.remove_local_turns(&group_path, &tail);
                if let Some(last_ts) = last_active_id.and_then(|id| {
                    self.scene_changes
                        .get(&group_path)
                        .and_then(|log| log.get(id))
                        .map(|rec| rec.timestamp_ms)
                }) {
                    if let Some(GlobalChangeNode::SceneBurst { time_range_ms, .. }) =
                        self.blocks.get_mut(tip_idx)
                    {
                        time_range_ms[1] = last_ts;
                    }
                }
            }
        }

        truncated
    }

    fn remove_local_turns(&mut self, group_path: &GroupPath, ids: &[ChangeId]) {
        let mut is_now_empty = false;
        if let Some(log) = self.scene_changes.get_mut(group_path) {
            for &id in ids {
                if let Some(removed) = log.remove(id) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.estimated_bytes);
                }
            }
            is_now_empty = log.is_empty();
        }
        if is_now_empty {
            self.scene_changes.remove(group_path);
        }
    }

    fn commit_studio_global(
        &mut self,
        command: Command,
        delta: UndoDelta,
        timestamp_ms: u64,
    ) -> ChangeId {
        let _ = self.truncate_undone_future();
        let change_id = self.allocate_change_id();
        let bytes =
            estimate_command_bytes(&command).saturating_add(estimate_undo_delta_bytes(&delta));
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.blocks.push(GlobalChangeNode::StudioGlobal {
            change_id,
            time_range_ms: [timestamp_ms, timestamp_ms],
            command: Box::new(command),
            delta: Box::new(delta),
        });
        self.active_blocks = self.blocks.len();
        self.enforce_byte_cap();
        change_id
    }

    fn commit_scene_turn(
        &mut self,
        group_path: GroupPath,
        command: Command,
        delta: UndoDelta,
        timestamp_ms: u64,
    ) -> ChangeId {
        let truncated = self.truncate_undone_future();
        let change_id = self.allocate_change_id();
        let record = LocalTurnRecord::new(change_id, timestamp_ms, command, delta);
        let rec_bytes = record.estimated_bytes;
        self.scene_changes
            .entry(group_path.clone())
            .or_insert_with(|| SceneChangeLog::new(group_path.clone()))
            .push(record);
        self.total_bytes = self.total_bytes.saturating_add(rec_bytes);

        let can_merge = !truncated
            && self.active_blocks > 0
            && matches!(
                self.blocks.get(self.active_blocks - 1),
                Some(GlobalChangeNode::SceneBurst {
                    group_path: existing,
                    change_ids,
                    active_len,
                    ..
                }) if existing == &group_path && *active_len == change_ids.len()
            );

        if can_merge {
            if let Some(GlobalChangeNode::SceneBurst {
                change_ids,
                active_len,
                time_range_ms,
                ..
            }) = self.blocks.get_mut(self.active_blocks - 1)
            {
                change_ids.push(change_id);
                *active_len += 1;
                time_range_ms[1] = timestamp_ms;
            }
        } else {
            self.blocks.push(GlobalChangeNode::SceneBurst {
                group_path,
                change_ids: vec![change_id],
                active_len: 1,
                time_range_ms: [timestamp_ms, timestamp_ms],
            });
            self.active_blocks = self.blocks.len();
        }

        self.enforce_byte_cap();
        change_id
    }
}

/// Returns a compact, stable variant name for a [`Command`] without dumping heavy payloads.
fn command_label(cmd: &Command) -> String {
    let dbg = format!("{cmd:?}");
    let end = dbg
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(dbg.len());
    dbg[..end].to_string()
}

impl TesselChangeHistory {
    /// Evicts the oldest turns FIFO while `total_bytes > max_bytes` and more than 1 active turn exists (`A7`).
    fn enforce_byte_cap(&mut self) {
        while self.total_bytes > self.max_bytes && self.active_turn_count() > 1 {
            if self.blocks.is_empty() || self.active_blocks == 0 {
                break;
            }
            match self.blocks.first_mut() {
                Some(GlobalChangeNode::StudioGlobal { .. }) => {
                    if let GlobalChangeNode::StudioGlobal { command, delta, .. } =
                        self.blocks.remove(0)
                    {
                        let bytes = estimate_command_bytes(&command)
                            .saturating_add(estimate_undo_delta_bytes(&delta));
                        self.total_bytes = self.total_bytes.saturating_sub(bytes);
                        self.active_blocks = self.active_blocks.saturating_sub(1);
                    }
                }
                Some(GlobalChangeNode::SceneBurst {
                    group_path,
                    change_ids,
                    active_len,
                    time_range_ms,
                }) => {
                    if change_ids.is_empty() || *active_len == 0 {
                        self.blocks.remove(0);
                        self.active_blocks = self.active_blocks.saturating_sub(1);
                        continue;
                    }
                    let gp = group_path.clone();
                    let oldest_id = change_ids.remove(0);
                    *active_len -= 1;
                    let drain_block = *active_len == 0 || change_ids.is_empty();
                    let leftover_ids = if drain_block {
                        std::mem::take(change_ids)
                    } else {
                        Vec::new()
                    };
                    let next_first_id = change_ids.first().copied();
                    let new_start_ts = next_first_id.and_then(|id| {
                        self.scene_changes
                            .get(&gp)
                            .and_then(|log| log.get(id))
                            .map(|rec| rec.timestamp_ms)
                    });
                    if let Some(ts) = new_start_ts {
                        time_range_ms[0] = ts;
                    }
                    self.remove_local_turns(&gp, &[oldest_id]);
                    if !leftover_ids.is_empty() {
                        self.remove_local_turns(&gp, &leftover_ids);
                    }
                    if drain_block {
                        self.blocks.remove(0);
                        self.active_blocks = self.active_blocks.saturating_sub(1);
                    }
                }
                None => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;
    use crate::scene::{AppMode, GroupTypeFile, Transform, ViewRendererHelper};
    use glam::Vec3;

    #[test]
    fn mf1c_two_tier_history_non_contiguous_bursts_undo_redo_and_truncation() {
        let mut scene = SceneState::new();
        let mut tc = TesselChangeHistory::new();
        let mat = PaletteIndex::DEFAULT_ACTIVE;

        let group_a = GroupPath::studio_group("scene_a").unwrap();
        let group_b = GroupPath::studio_group("scene_b").unwrap();

        // Setup 2 nodes anchored to scene_a and scene_b via studio global setup.
        let id_a = {
            tc.execute_studio_global(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "NodeA".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: mat,
                },
                10,
            )
            .unwrap();
            scene.selected_node.unwrap()
        };
        let id_b = {
            tc.execute_studio_global(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "NodeB".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: mat,
                },
                20,
            )
            .unwrap();
            scene.selected_node.unwrap()
        };

        // Start a fresh Two-Tier history on the prepared scene to match §4.2 example cleanly:
        // Scene A (3 turns) -> Scene B (5 turns) -> Scene A (4 turns) = 3 distinct blocks!
        let mut hist = TesselChangeHistory::new();

        for i in 1..=3u64 {
            hist.execute_scene_turn(
                &mut scene,
                group_a.clone(),
                Command::SetNodeTransform {
                    node_id: id_a,
                    transform: Transform {
                        translation: Vec3::new(i as f32, 0.0, 0.0),
                        ..Transform::default()
                    },
                },
                100 + i * 10,
            )
            .unwrap();
        }
        for i in 1..=5u64 {
            hist.execute_scene_turn(
                &mut scene,
                group_b.clone(),
                Command::SetNodeTransform {
                    node_id: id_b,
                    transform: Transform {
                        translation: Vec3::new(0.0, i as f32, 0.0),
                        ..Transform::default()
                    },
                },
                200 + i * 10,
            )
            .unwrap();
        }
        for i in 4..=7u64 {
            hist.execute_scene_turn(
                &mut scene,
                group_a.clone(),
                Command::SetNodeTransform {
                    node_id: id_a,
                    transform: Transform {
                        translation: Vec3::new(i as f32, 0.0, 0.0),
                        ..Transform::default()
                    },
                },
                300 + i * 10,
            )
            .unwrap();
        }

        // Must have exactly 3 SceneBurst blocks: A(3), B(5), A(4).
        assert_eq!(hist.blocks().len(), 3);
        assert_eq!(hist.active_blocks(), 3);
        assert_eq!(hist.active_turn_count(), 12);
        assert_eq!(hist.scene_change(&group_a).unwrap().len(), 7);
        assert_eq!(hist.scene_change(&group_b).unwrap().len(), 5);

        match &hist.blocks()[0] {
            GlobalChangeNode::SceneBurst {
                group_path,
                change_ids,
                active_len,
                time_range_ms,
            } => {
                assert_eq!(group_path, &group_a);
                assert_eq!(change_ids.len(), 3);
                assert_eq!(*active_len, 3);
                assert_eq!(*time_range_ms, [110, 130]);
            }
            _ => panic!("expected SceneBurst"),
        }

        // Undo all 12 turns sequentially, verifying cross-block rollback order.
        for expected_x in [6.0, 5.0, 4.0, 3.0] {
            hist.undo(&mut scene).unwrap();
            assert_eq!(scene.nodes[&id_a].transform.translation.x, expected_x);
        }
        assert_eq!(hist.active_blocks(), 2); // Block #3 exhausted -> cursor at Block #2

        for expected_y in [4.0, 3.0, 2.0, 1.0, 0.0] {
            hist.undo(&mut scene).unwrap();
            assert_eq!(scene.nodes[&id_b].transform.translation.y, expected_y);
        }
        assert_eq!(hist.active_blocks(), 1); // Block #2 exhausted -> cursor at Block #1

        for expected_x in [2.0, 1.0, 0.0] {
            hist.undo(&mut scene).unwrap();
            assert_eq!(scene.nodes[&id_a].transform.translation.x, expected_x);
        }
        assert_eq!(hist.active_blocks(), 0);
        assert!(!hist.can_undo());
        assert_eq!(hist.undo(&mut scene), Err(CoreError::EmptyHistory));

        // Redo all 12 turns back to the final state.
        for _ in 0..12 {
            assert!(hist.can_redo());
            hist.redo(&mut scene).unwrap();
        }
        assert!(!hist.can_redo());
        assert_eq!(scene.nodes[&id_a].transform.translation.x, 7.0);
        assert_eq!(scene.nodes[&id_b].transform.translation.y, 5.0);

        // Mid-Undo truncation (§4.2.3): undo 7 turns (all 4 of Block #3 + 3 of Block #2 -> active_len = 2 in Block #2).
        for _ in 0..7 {
            hist.undo(&mut scene).unwrap();
        }
        assert_eq!(hist.active_blocks(), 2);
        assert_eq!(scene.nodes[&id_a].transform.translation.x, 3.0);
        assert_eq!(scene.nodes[&id_b].transform.translation.y, 2.0);

        // Executing a new turn prunes Block #3 and tail of Block #2, updates Block #2 time_range_ms[1],
        // and records the new turn as the next block.
        hist.execute_scene_turn(
            &mut scene,
            group_b.clone(),
            Command::SetNodeTransform {
                node_id: id_b,
                transform: Transform {
                    translation: Vec3::new(0.0, 99.0, 0.0),
                    ..Transform::default()
                },
            },
            900,
        )
        .unwrap();

        assert!(!hist.can_redo());
        assert_eq!(hist.blocks().len(), 3);
        assert_eq!(hist.scene_change(&group_a).unwrap().len(), 3);
        assert_eq!(hist.scene_change(&group_b).unwrap().len(), 3);
        match &hist.blocks()[1] {
            GlobalChangeNode::SceneBurst {
                change_ids,
                active_len,
                time_range_ms,
                ..
            } => {
                assert_eq!(change_ids.len(), 2);
                assert_eq!(*active_len, 2);
                assert_eq!(*time_range_ms, [210, 220]);
            }
            _ => panic!("expected truncated Block #2"),
        }
        assert_eq!(scene.nodes[&id_b].transform.translation.y, 99.0);
    }

    #[test]
    fn mf1c_tessel_change_paginated_dry_run_atomic_rollback_and_byte_cap() {
        let mut scene = SceneState::new();
        let mut hist = TesselChangeHistory::new();
        let mat = PaletteIndex::DEFAULT_ACTIVE;

        let main_g1 = GroupPath::studio_group("zone_1").unwrap();
        let g1 = main_g1.join("props").unwrap();
        hist.execute_studio_global(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: main_g1.clone(),
                name: "zone_1".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: Transform::default(),
            },
            1,
        )
        .unwrap();
        hist.execute_studio_global(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: g1.clone(),
                name: "props".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: Transform::default(),
            },
            1,
        )
        .unwrap();
        hist.execute_scene_turn(
            &mut scene,
            g1.clone(),
            Command::CreateInStudioChildGroup {
                child_group_path: g1.clone(),
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: "Box".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: mat,
                }),
            },
            2,
        )
        .unwrap();
        let node_id = scene.selected_node.unwrap();

        // Dry run previews affected groups & next_cursor without mutating scene.
        let targets: Vec<TesselChangeTarget> = (1..=5)
            .map(|i| TesselChangeTarget {
                group_path: Some(g1.clone()),
                command: Command::SetNodeTransform {
                    node_id,
                    transform: Transform {
                        translation: Vec3::new(i as f32, 0.0, 0.0),
                        ..Transform::default()
                    },
                },
            })
            .collect();
        let dry_budget = TesselChangeBudget {
            max_targets: 2,
            dry_run: true,
            ..TesselChangeBudget::default()
        };
        let preview = hist
            .execute_paginated(&mut scene, &targets, 0, dry_budget, 100)
            .unwrap();
        assert!(preview.dry_run);
        assert_eq!(preview.applied_count, 2);
        assert_eq!(preview.next_cursor, Some(2));
        assert_eq!(preview.affected_groups, vec![g1.clone()]);
        assert_eq!(scene.nodes[&node_id].transform.translation.x, 0.0);

        // Real paginated execution across 3 pages (2 + 2 + 1).
        let run_budget = TesselChangeBudget {
            max_targets: 2,
            dry_run: false,
            ..TesselChangeBudget::default()
        };
        let p1 = hist
            .execute_paginated(&mut scene, &targets, 0, run_budget, 200)
            .unwrap();
        assert_eq!(p1.applied_count, 2);
        assert_eq!(p1.next_cursor, Some(2));
        assert_eq!(scene.nodes[&node_id].transform.translation.x, 2.0);

        let p2 = hist
            .execute_paginated(
                &mut scene,
                &targets,
                p1.next_cursor.unwrap(),
                run_budget,
                210,
            )
            .unwrap();
        assert_eq!(p2.applied_count, 2);
        assert_eq!(p2.next_cursor, Some(4));

        let p3 = hist
            .execute_paginated(
                &mut scene,
                &targets,
                p2.next_cursor.unwrap(),
                run_budget,
                220,
            )
            .unwrap();
        assert_eq!(p3.applied_count, 1);
        assert_eq!(p3.next_cursor, None);
        assert_eq!(scene.nodes[&node_id].transform.translation.x, 5.0);

        // Mid-page failure rolls back atomically with zero partial mutations.
        let failing_targets = vec![
            TesselChangeTarget {
                group_path: None,
                command: Command::SetMode(AppMode::Pixel),
            },
            TesselChangeTarget {
                group_path: None,
                command: Command::DeleteNode(crate::scene::NodeId(9999)),
            },
        ];
        let blocks_before = hist.blocks().len();
        let err = hist
            .execute_paginated(&mut scene, &failing_targets, 0, run_budget, 300)
            .unwrap_err();
        assert_eq!(err, CoreError::NodeNotFound(crate::scene::NodeId(9999)));
        assert_eq!(scene.active_mode, AppMode::Voxel);
        assert_eq!(hist.blocks().len(), blocks_before);

        // View Renderer lock rejects paginated dry_run and execution.
        hist.execute_studio_global(
            &mut scene,
            Command::SetViewRenderer {
                active: true,
                helper: Some(ViewRendererHelper::SpawnCharacterHelper),
            },
            400,
        )
        .unwrap();
        assert_eq!(
            hist.execute_paginated(&mut scene, &targets, 0, dry_budget, 410),
            Err(CoreError::ViewRendererReadOnly)
        );
        assert_eq!(
            hist.execute_paginated(&mut scene, &targets, 0, run_budget, 410),
            Err(CoreError::ViewRendererReadOnly)
        );
        // Exit View Renderer via undo of SetViewRenderer.
        hist.undo(&mut scene).unwrap();
        assert!(!scene.is_view_renderer_locked());

        // Byte cap FIFO eviction (`A7`) keeps total_bytes bounded while preserving at least 1 active turn.
        let mut bounded = TesselChangeHistory::with_max_bytes(4_096);
        for i in 0..8u64 {
            bounded
                .execute_scene_turn(
                    &mut scene,
                    g1.clone(),
                    Command::SetNodeTransform {
                        node_id,
                        transform: Transform {
                            translation: Vec3::new(i as f32, 0.0, 0.0),
                            ..Transform::default()
                        },
                    },
                    500 + i,
                )
                .unwrap();
        }
        assert!(bounded.active_turn_count() >= 1);
        assert!(bounded.active_turn_count() < 8);
        assert!(bounded.total_bytes() <= bounded.max_bytes() || bounded.active_turn_count() == 1);
    }

    #[test]
    fn ar5_per_group_undo_redo_and_inspect_isolate_groups_cleanly() {
        let mut scene = SceneState::new();
        let mut hist = TesselChangeHistory::new();
        let g_a_main = GroupPath::new("group-scenes/alpha").unwrap();
        let g_a = GroupPath::new("group-scenes/alpha/props").unwrap();
        let g_b_main = GroupPath::new("group-scenes/beta").unwrap();
        let g_b = GroupPath::new("group-scenes/beta/props").unwrap();
        for (gp, name) in [
            (g_a_main, "alpha"),
            (g_a.clone(), "props"),
            (g_b_main, "beta"),
            (g_b.clone(), "props"),
        ] {
            Command::CreateStudioGroup {
                group_path: gp,
                name: name.into(),
                type_file: GroupTypeFile::LowPoly,
                transform: Transform::default(),
            }
            .apply(&mut scene)
            .unwrap();
        }

        let mat = PaletteIndex::DEFAULT_ACTIVE;
        hist.execute_scene_turn(
            &mut scene,
            g_a.clone(),
            Command::CreateInStudioChildGroup {
                child_group_path: g_a.clone(),
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: "AlphaBox".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: mat,
                }),
            },
            100,
        )
        .unwrap();
        let id_a = scene.selected_node.unwrap();
        hist.execute_scene_turn(
            &mut scene,
            g_a.clone(),
            Command::SetNodeTransform {
                node_id: id_a,
                transform: Transform {
                    translation: Vec3::new(4.0, 0.0, 0.0),
                    ..Transform::default()
                },
            },
            110,
        )
        .unwrap();
        hist.execute_scene_turn(
            &mut scene,
            g_b.clone(),
            Command::CreateInStudioChildGroup {
                child_group_path: g_b.clone(),
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: "BetaBox".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: mat,
                }),
            },
            120,
        )
        .unwrap();
        let id_b = scene.selected_node.unwrap();

        // Inspect both groups before any per-group undo
        let summaries = hist.inspect_groups(None, 10);
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].group_path, g_a.as_str());
        assert_eq!(summaries[0].active_turns, 2);
        assert_eq!(summaries[0].undone_turns, 0);
        assert_eq!(summaries[1].group_path, g_b.as_str());
        assert_eq!(summaries[1].active_turns, 1);

        // Undo only group A's transform while leaving group B untouched!
        hist.undo_group(&mut scene, &g_a).unwrap();
        assert_eq!(scene.nodes[&id_a].transform.translation, Vec3::ZERO);
        assert!(scene.nodes.contains_key(&id_b));

        let alpha_only = hist.inspect_groups(Some(&g_a), 10);
        assert_eq!(alpha_only.len(), 1);
        assert_eq!(alpha_only[0].active_turns, 1);
        assert_eq!(alpha_only[0].undone_turns, 1);

        // Redo group A restores its transform without touching group B
        hist.redo_group(&mut scene, &g_a).unwrap();
        assert_eq!(
            scene.nodes[&id_a].transform.translation,
            Vec3::new(4.0, 0.0, 0.0)
        );
        assert!(scene.nodes.contains_key(&id_b));

        // Undo both turns of group A, then global undo cleanly skips empty group A block and undoes group B
        hist.undo_group(&mut scene, &g_a).unwrap();
        hist.undo_group(&mut scene, &g_a).unwrap();
        assert!(!scene.nodes.contains_key(&id_a));
        assert!(scene.nodes.contains_key(&id_b));
        hist.undo(&mut scene).unwrap();
        assert!(!scene.nodes.contains_key(&id_b));
        assert_eq!(hist.undo(&mut scene), Err(CoreError::EmptyHistory));
    }

    #[test]
    fn d04_01_execute_paginated_enforces_gpu_rebuild_budget_in_live_and_dry_run() {
        let mut scene = SceneState::default();
        let mut hist = TesselChangeHistory::new();
        let groups: Vec<GroupPath> = (0..4)
            .map(|i| GroupPath::new(format!("group-scenes/main/g{i}")).unwrap())
            .collect();
        let targets: Vec<TesselChangeTarget> = vec![
            TesselChangeTarget {
                group_path: Some(groups[0].clone()),
                command: Command::SetDraftMode(true),
            },
            TesselChangeTarget {
                group_path: Some(groups[0].clone()),
                command: Command::SetDraftMode(false),
            },
            TesselChangeTarget {
                group_path: Some(groups[1].clone()),
                command: Command::SetDraftMode(true),
            },
            TesselChangeTarget {
                group_path: Some(groups[2].clone()),
                command: Command::SetDraftMode(false),
            },
            TesselChangeTarget {
                group_path: Some(groups[3].clone()),
                command: Command::SetDraftMode(true),
            },
        ];

        // dry_run respects gpu_rebuild_budget = 2 (includes both g0 targets + g1, stops before g2).
        let dry = hist
            .execute_paginated(
                &mut scene,
                &targets,
                0,
                TesselChangeBudget {
                    max_targets: 10,
                    gpu_rebuild_budget: 2,
                    execution_deadline_ms: 5_000,
                    dry_run: true,
                },
                100,
            )
            .unwrap();
        assert_eq!(dry.applied_count, 3);
        assert_eq!(dry.affected_groups.len(), 2);
        assert_eq!(dry.next_cursor, Some(3));

        // Live execution respects the exact same page boundary and resumes cleanly from next_cursor.
        let page1 = hist
            .execute_paginated(
                &mut scene,
                &targets,
                0,
                TesselChangeBudget {
                    max_targets: 10,
                    gpu_rebuild_budget: 2,
                    execution_deadline_ms: 5_000,
                    dry_run: false,
                },
                100,
            )
            .unwrap();
        assert_eq!(page1.applied_count, 3);
        assert_eq!(page1.affected_groups.len(), 2);
        assert_eq!(page1.next_cursor, Some(3));

        let page2 = hist
            .execute_paginated(
                &mut scene,
                &targets,
                page1.next_cursor.unwrap(),
                TesselChangeBudget {
                    max_targets: 10,
                    gpu_rebuild_budget: 2,
                    execution_deadline_ms: 5_000,
                    dry_run: false,
                },
                200,
            )
            .unwrap();
        assert_eq!(page2.applied_count, 2);
        assert_eq!(page2.affected_groups.len(), 2);
        assert_eq!(page2.next_cursor, None);
    }

    #[test]
    fn d04_02_to_05_dry_run_validation_tints_cleanup_journal_rollback_and_strict_cloth_names() {
        use crate::character::{Bone, BoneId, CharacterRig, ClothWindParams};
        use crate::command::bus::UndoDelta;
        use crate::scene::NodeId;

        // D04-02: dry_run rejects invalid commands (NodeNotFound) and rolls back earlier commands in the page.
        let mut scene = SceneState::default();
        let mut hist = TesselChangeHistory::new();
        let bad_targets = vec![
            TesselChangeTarget {
                group_path: None,
                command: Command::SetDraftMode(true),
            },
            TesselChangeTarget {
                group_path: None,
                command: Command::DeleteNode(NodeId(9999)),
            },
        ];
        let dry_err = hist.execute_paginated(
            &mut scene,
            &bad_targets,
            0,
            TesselChangeBudget {
                dry_run: true,
                ..TesselChangeBudget::default()
            },
            10,
        );
        assert_eq!(dry_err, Err(CoreError::NodeNotFound(NodeId(9999))));
        assert!(
            !scene.draft_mode,
            "dry_run must roll back prior commands on error"
        );

        // D04-03: DeleteNode removes mesh_instance_tints and undo restores them cleanly.
        let create_delta = Command::CreatePrimitiveMesh {
            name: "TintedCube".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: PaletteIndex::DEFAULT_ACTIVE,
        }
        .apply(&mut scene)
        .unwrap();
        let node_id = scene.selected_node.unwrap();
        scene
            .mesh_instance_tints
            .insert(node_id, vec![[1.0, 0.5, 0.25, 1.0]]);
        let del_delta = Command::DeleteNode(node_id).apply(&mut scene).unwrap();
        assert!(!scene.mesh_instance_tints.contains_key(&node_id));
        del_delta.revert(&mut scene).unwrap();
        assert_eq!(
            scene.mesh_instance_tints.get(&node_id),
            Some(&vec![[1.0, 0.5, 0.25, 1.0]])
        );
        // Undo create also cleans up mesh_instance_tints via remove_node_data.
        create_delta.revert(&mut scene).unwrap();
        assert!(!scene.mesh_instance_tints.contains_key(&node_id));

        // D04-04: DeltaJournal::rollback continues reverting earlier deltas even if a later delta errors.
        let mut j_scene = SceneState::default();
        let mut journal = DeltaJournal::new();
        // Record RestoreViewRenderer(active=false) first, then RestoreMode second.
        // Under view_renderer.active = true, reverse rollback hits RestoreMode first (Err(ViewRendererReadOnly)),
        // then MUST still revert RestoreViewRenderer(active=false) rather than stopping early.
        journal.record_delta(UndoDelta::RestoreViewRenderer(
            crate::scene::ViewRendererState {
                active: false,
                ..Default::default()
            },
        ));
        journal.record_delta(UndoDelta::RestoreMode(crate::scene::AppMode::Poly));
        j_scene.view_renderer.active = true;
        let rb_err = journal.rollback(&mut j_scene);
        assert_eq!(rb_err, Err(CoreError::ViewRendererReadOnly));
        assert!(
            !j_scene.view_renderer.active,
            "rollback must continue reverting earlier deltas after an error"
        );

        // D04-05: Cloth bone name parser rejects non-canonical "+0" and leading-zero "01".
        let mut rig = CharacterRig::default();
        rig.bones.push(Bone::new(
            BoneId(1),
            "Cloth_c+0_r01",
            None,
            Transform::default(),
        ));
        scene.character_rig = Some(rig);
        let bake_err = Command::BakeClothGridAnimation {
            bone_prefix: "Cloth".into(),
            params: ClothWindParams::default(),
        }
        .apply(&mut scene);
        assert_eq!(bake_err, Err(CoreError::OutOfBounds));
    }
}
