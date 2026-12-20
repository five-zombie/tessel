use crate::error::CoreError;
use crate::scene::SceneState;

use super::bus::{Command, UndoDelta};
use super::memory::estimate_undo_delta_bytes;

/// Lightweight Delta-Journal for atomic multi-command batch execution and rollback (`B1`).
///
/// Records only the [`UndoDelta`]s produced during a batch so aborting mid-batch reverts
/// every mutation in exact reverse order with **zero** cloning of `SceneState` or `HistoryStack`.
#[derive(Debug, Default)]
pub struct DeltaJournal {
    deltas: Vec<UndoDelta>,
    estimated_bytes: usize,
}

impl DeltaJournal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            deltas: Vec::with_capacity(capacity),
            estimated_bytes: 0,
        }
    }

    /// Applies `command` directly to `scene` and appends its inverse delta to the journal.
    pub fn apply(&mut self, scene: &mut SceneState, command: &Command) -> Result<(), CoreError> {
        let delta = command.apply(scene)?;
        self.record_delta(delta);
        Ok(())
    }

    /// Appends an already-produced [`UndoDelta`] to the journal.
    pub fn record_delta(&mut self, delta: UndoDelta) {
        self.estimated_bytes = self
            .estimated_bytes
            .saturating_add(estimate_undo_delta_bytes(&delta));
        self.deltas.push(delta);
    }

    pub fn len(&self) -> usize {
        self.deltas.len()
    }

    pub fn is_empty(&self) -> bool {
        self.deltas.is_empty()
    }

    pub const fn estimated_bytes(&self) -> usize {
        self.estimated_bytes
    }

    /// Reverts every recorded delta in exact reverse order, returning the number of reverted deltas.
    /// Even if an individual revert fails, all remaining earlier deltas are still reverted so the
    /// scene is never left half-rolled-back (`D04-04`), and the first error is returned.
    pub fn rollback(self, scene: &mut SceneState) -> Result<usize, CoreError> {
        let count = self.deltas.len();
        let mut first_err: Option<CoreError> = None;
        for delta in self.deltas.into_iter().rev() {
            if let Err(err) = delta.revert(scene) {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(count)
    }

    /// Consumes the journal and returns all recorded deltas in forward execution order.
    pub fn into_deltas(self) -> Vec<UndoDelta> {
        self.deltas
    }

    /// Collapses recorded deltas into a single [`UndoDelta`] (`None` when empty).
    pub fn into_transaction_delta(mut self) -> Option<UndoDelta> {
        match self.deltas.len() {
            0 => None,
            1 => self.deltas.pop(),
            _ => Some(UndoDelta::Transaction(self.deltas)),
        }
    }
}
