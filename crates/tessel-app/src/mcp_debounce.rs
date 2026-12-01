use std::time::{Duration, Instant};

pub const DEFAULT_MCP_DEBOUNCE: Duration = Duration::from_millis(600);
pub const DEFAULT_MCP_MAX_WAIT: Duration = Duration::from_millis(1500);

/// Batches Live HTTP MCP scene mutations before triggering GPU `sync_scene` and
/// window redraws, while supporting a max-wait ceiling and immediate flush on
/// screenshot/preview requests.
#[derive(Debug, Clone)]
pub struct McpRedrawDebouncer {
    enabled: bool,
    debounce_delay: Duration,
    max_wait: Duration,
    first_mutation_at: Option<Instant>,
    last_mutation_at: Option<Instant>,
    pending_sync: bool,
}

impl Default for McpRedrawDebouncer {
    fn default() -> Self {
        Self::new(true, DEFAULT_MCP_DEBOUNCE, DEFAULT_MCP_MAX_WAIT)
    }
}

impl McpRedrawDebouncer {
    pub fn new(enabled: bool, debounce_delay: Duration, max_wait: Duration) -> Self {
        Self {
            enabled,
            debounce_delay,
            max_wait,
            first_mutation_at: None,
            last_mutation_at: None,
            pending_sync: false,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) -> bool {
        self.enabled = enabled;
        if !enabled {
            self.flush()
        } else {
            false
        }
    }

    /// Records a `SceneState` mutation from Live HTTP MCP.
    /// Returns `true` if the caller should redraw immediately (debounce disabled),
    /// or `false` if the redraw is deferred until the debounce/max-wait deadline.
    pub fn record_mutation(&mut self, now: Instant) -> bool {
        if !self.enabled {
            self.first_mutation_at = None;
            self.last_mutation_at = None;
            self.pending_sync = false;
            return true;
        }
        if self.first_mutation_at.is_none() {
            self.first_mutation_at = Some(now);
        }
        self.last_mutation_at = Some(now);
        self.pending_sync = true;
        false
    }

    /// Clears pending debounce state and returns `true` if a deferred sync/redraw was pending.
    pub fn flush(&mut self) -> bool {
        self.first_mutation_at = None;
        self.last_mutation_at = None;
        std::mem::take(&mut self.pending_sync)
    }

    #[cfg(test)]
    pub fn is_pending(&self) -> bool {
        self.pending_sync
    }

    /// Returns the earliest deadline at which a pending debounced redraw must flush.
    pub fn next_flush_at(&self) -> Option<Instant> {
        if !self.pending_sync {
            return None;
        }
        let debounce_at = self.last_mutation_at.map(|t| t + self.debounce_delay);
        let max_wait_at = self.first_mutation_at.map(|t| t + self.max_wait);
        match (debounce_at, max_wait_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    pub fn is_due(&self, now: Instant) -> bool {
        self.next_flush_at().is_some_and(|deadline| now >= deadline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debounces_burst_until_quiet_window_expires() {
        let mut debouncer = McpRedrawDebouncer::new(
            true,
            Duration::from_millis(600),
            Duration::from_millis(1500),
        );
        let t0 = Instant::now();
        assert!(!debouncer.record_mutation(t0));
        assert!(debouncer.is_pending());
        assert!(!debouncer.is_due(t0 + Duration::from_millis(500)));

        // Second mutation at +400ms pushes debounce deadline to +1000ms.
        let t1 = t0 + Duration::from_millis(400);
        assert!(!debouncer.record_mutation(t1));
        assert!(!debouncer.is_due(t0 + Duration::from_millis(650)));
        assert!(debouncer.is_due(t0 + Duration::from_millis(1000)));

        assert!(debouncer.flush());
        assert!(!debouncer.is_pending());
        assert_eq!(debouncer.next_flush_at(), None);
        assert!(!debouncer.flush());
    }

    #[test]
    fn max_wait_forces_flush_under_continuous_mutations() {
        let mut debouncer = McpRedrawDebouncer::new(
            true,
            Duration::from_millis(600),
            Duration::from_millis(1500),
        );
        let t0 = Instant::now();
        assert!(!debouncer.record_mutation(t0));
        // Mutate every 400ms so the 600ms sliding window never expires on its own.
        assert!(!debouncer.record_mutation(t0 + Duration::from_millis(400)));
        assert!(!debouncer.record_mutation(t0 + Duration::from_millis(800)));
        assert!(!debouncer.record_mutation(t0 + Duration::from_millis(1200)));
        assert!(!debouncer.is_due(t0 + Duration::from_millis(1499)));
        assert!(debouncer.is_due(t0 + Duration::from_millis(1500)));
    }

    #[test]
    fn disabled_debouncer_requests_immediate_redraw_and_flushes_on_toggle() {
        let mut debouncer = McpRedrawDebouncer::default();
        let t0 = Instant::now();
        assert!(!debouncer.record_mutation(t0));
        assert!(debouncer.is_pending());

        // Toggling off flushes pending mutation immediately.
        assert!(debouncer.set_enabled(false));
        assert!(!debouncer.is_pending());
        assert!(debouncer.record_mutation(t0 + Duration::from_millis(10)));
        assert!(!debouncer.is_pending());
    }
}
