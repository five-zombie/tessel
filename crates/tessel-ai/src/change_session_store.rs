use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::error::AiError;

/// Maximum number of targets stored in a single server-side paginated `tessel_change` session (`AR5`).
pub const MAX_TESSEL_CHANGE_SESSION_TARGETS: usize = 16_384;
/// Maximum number of active `tessel_change` pagination sessions kept in memory globally.
pub const MAX_CHANGE_SESSIONS: usize = 16;
/// Maximum number of active `tessel_change` pagination sessions per workspace/owner.
pub const MAX_CHANGE_SESSIONS_PER_OWNER: usize = 4;
/// Maximum estimated serialized JSON bytes for a single session (8 MiB).
pub const MAX_SINGLE_CHANGE_SESSION_BYTES: usize = 8 * 1024 * 1024;
/// Maximum aggregate estimated JSON bytes retained across all sessions (32 MiB).
pub const MAX_TOTAL_CHANGE_SESSION_BYTES: usize = 32 * 1024 * 1024;
/// Default session expiration TTL (5 minutes).
pub const CHANGE_SESSION_TTL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone)]
struct ChangeSession {
    owner_workspace_id: Option<String>,
    targets: Arc<Vec<Value>>,
    next_cursor: usize,
    estimated_bytes: usize,
    created_at: Instant,
    seq: u64,
}

fn estimate_value_bytes(v: &Value) -> usize {
    match v {
        Value::Null => 4,
        Value::Bool(_) => 5,
        Value::Number(_) => 16,
        Value::String(s) => s.len().saturating_add(2),
        Value::Array(arr) => arr.iter().fold(2usize, |acc, item| {
            acc.saturating_add(estimate_value_bytes(item))
        }),
        Value::Object(map) => map.iter().fold(2usize, |acc, (k, val)| {
            acc.saturating_add(k.len())
                .saturating_add(4)
                .saturating_add(estimate_value_bytes(val))
        }),
    }
}

/// Bounded, TTL-expiring, workspace-isolated in-memory store for server-side paginated
/// `tessel_change` sessions (`AR5`, `au-013`).
///
/// Clients can submit thousands of targets once, receive a `session_token`, and resume
/// subsequent pages by passing only `session_token` (without re-sending the `targets` array).
#[derive(Debug)]
pub struct TesselChangeSessionStore {
    sessions: BTreeMap<String, ChangeSession>,
    next_seq: u64,
    ttl: Duration,
}

impl Default for TesselChangeSessionStore {
    fn default() -> Self {
        Self::new()
    }
}

impl TesselChangeSessionStore {
    pub fn new() -> Self {
        Self::with_ttl(CHANGE_SESSION_TTL)
    }

    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            sessions: BTreeMap::new(),
            next_seq: 1,
            ttl,
        }
    }

    pub fn ttl_secs(&self) -> u64 {
        self.ttl.as_secs()
    }

    pub fn active_sessions(&self) -> usize {
        self.sessions.len()
    }

    /// Evicts all active pagination sessions (e.g. on project reset or scene replace).
    pub fn clear(&mut self) {
        self.sessions.clear();
    }

    /// Evicts all active pagination sessions belonging to `workspace_id` (e.g. on revocation).
    pub fn purge_owner(&mut self, workspace_id: &str) {
        self.sessions
            .retain(|_, s| s.owner_workspace_id.as_deref() != Some(workspace_id));
    }

    fn purge_expired(&mut self, now: Instant) {
        let ttl = self.ttl;
        self.sessions
            .retain(|_, s| now.saturating_duration_since(s.created_at) <= ttl);
    }

    fn total_stored_bytes(&self) -> usize {
        self.sessions.values().map(|s| s.estimated_bytes).sum()
    }

    fn owner_matches(session_owner: Option<&str>, caller_owner: Option<&str>) -> bool {
        match (session_owner, caller_owner) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                crate::mcp::workspace::constant_time_eq(a.as_bytes(), b.as_bytes())
            }
            _ => false,
        }
    }

    fn generate_session_token(seq: u64) -> String {
        let mut rand_bytes = [0u8; 8];
        if getrandom::fill(&mut rand_bytes).is_err() {
            use std::collections::hash_map::RandomState;
            use std::hash::{BuildHasher, Hasher};
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let mut h = RandomState::new().build_hasher();
            h.write_u64(seq);
            h.write_u128(nanos);
            rand_bytes = h.finish().to_le_bytes();
        }
        let mut suffix = String::with_capacity(16);
        for b in rand_bytes {
            let _ = std::fmt::Write::write_fmt(&mut suffix, format_args!("{b:02x}"));
        }
        format!("tchg_{seq:06}_{suffix}")
    }

    /// Stores `targets` under a new opaque `session_token` scoped to `owner_workspace_id`,
    /// enforcing per-owner quotas, global caps, and memory bounds (`SEC-01`).
    pub fn create_session_for_owner(
        &mut self,
        targets: Vec<Value>,
        initial_next_cursor: usize,
        owner_workspace_id: Option<&str>,
    ) -> Result<String, AiError> {
        if targets.is_empty() {
            return Err(AiError::InvalidArguments(
                "'targets' must contain at least 1 entry".into(),
            ));
        }
        if targets.len() > MAX_TESSEL_CHANGE_SESSION_TARGETS {
            return Err(AiError::InvalidArguments(format!(
                "'targets' exceeds maximum session length of {MAX_TESSEL_CHANGE_SESSION_TARGETS}"
            )));
        }
        let estimated_bytes = targets
            .iter()
            .fold(0usize, |acc, v| acc.saturating_add(estimate_value_bytes(v)));
        if estimated_bytes > MAX_SINGLE_CHANGE_SESSION_BYTES {
            return Err(AiError::InvalidArguments(format!(
                "'targets' payload ({estimated_bytes} bytes) exceeds session limit ({MAX_SINGLE_CHANGE_SESSION_BYTES} bytes)"
            )));
        }

        let now = Instant::now();
        self.purge_expired(now);

        while self
            .sessions
            .values()
            .filter(|s| Self::owner_matches(s.owner_workspace_id.as_deref(), owner_workspace_id))
            .count()
            >= MAX_CHANGE_SESSIONS_PER_OWNER
        {
            if let Some(oldest_key) = self
                .sessions
                .iter()
                .filter(|(_, s)| {
                    Self::owner_matches(s.owner_workspace_id.as_deref(), owner_workspace_id)
                })
                .min_by_key(|(_, s)| s.seq)
                .map(|(k, _)| k.clone())
            {
                self.sessions.remove(&oldest_key);
            } else {
                break;
            }
        }

        while !self.sessions.is_empty()
            && (self.sessions.len() >= MAX_CHANGE_SESSIONS
                || self.total_stored_bytes().saturating_add(estimated_bytes)
                    > MAX_TOTAL_CHANGE_SESSION_BYTES)
        {
            if let Some(oldest_key) = self
                .sessions
                .iter()
                .min_by_key(|(_, s)| s.seq)
                .map(|(k, _)| k.clone())
            {
                self.sessions.remove(&oldest_key);
            } else {
                break;
            }
        }

        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        let token = Self::generate_session_token(seq);
        self.sessions.insert(
            token.clone(),
            ChangeSession {
                owner_workspace_id: owner_workspace_id.map(str::to_string),
                targets: Arc::new(targets),
                next_cursor: initial_next_cursor,
                estimated_bytes,
                created_at: now,
                seq,
            },
        );
        Ok(token)
    }

    /// Resolves `session_token` for `caller_workspace_id`, returning `(targets, stored_next_cursor)`.
    /// Cross-workspace lookups return the exact same not-found error to avoid leaking token existence.
    pub fn get_session_for_owner(
        &mut self,
        session_token: &str,
        caller_workspace_id: Option<&str>,
    ) -> Result<(Arc<Vec<Value>>, usize), AiError> {
        let now = Instant::now();
        self.purge_expired(now);
        let trimmed = session_token.trim();
        let safe_id: String = trimmed
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        let session = self
            .sessions
            .get(trimmed)
            .filter(|s| Self::owner_matches(s.owner_workspace_id.as_deref(), caller_workspace_id))
            .ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "tessel_change session '{safe_id}' not found or expired; re-submit 'targets'"
                ))
            })?;
        Ok((Arc::clone(&session.targets), session.next_cursor))
    }

    /// Updates a session's stored `next_cursor` after a page succeeds, or retires the session
    /// immediately when `next_cursor` is `None` (all pages finished).
    pub fn advance_or_retire_for_owner(
        &mut self,
        session_token: &str,
        caller_workspace_id: Option<&str>,
        next_cursor: Option<usize>,
    ) {
        let trimmed = session_token.trim();
        let owns = self.sessions.get(trimmed).is_some_and(|s| {
            Self::owner_matches(s.owner_workspace_id.as_deref(), caller_workspace_id)
        });
        if !owns {
            return;
        }
        match next_cursor {
            Some(cursor) => {
                if let Some(session) = self.sessions.get_mut(trimmed) {
                    session.next_cursor = cursor;
                }
            }
            None => {
                self.sessions.remove(trimmed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ar5_change_session_store_creates_resumes_advances_retires_and_isolates_owners() {
        let mut store = TesselChangeSessionStore::new();
        let targets: Vec<Value> = (0..12)
            .map(|i| json!({ "name": "scene_rename_node", "arguments": { "name": format!("N{i}") } }))
            .collect();
        let token = store
            .create_session_for_owner(targets, 4, Some("ws_alpha"))
            .unwrap();
        assert!(token.starts_with("tchg_000001_"));
        assert_eq!(store.active_sessions(), 1);

        // Cross-workspace and unscoped lookups must fail with identical not-found error
        assert!(store
            .get_session_for_owner(&token, Some("ws_beta"))
            .is_err());
        assert!(store.get_session_for_owner(&token, None).is_err());

        // Owner resumes at cursor 4
        let (loaded, cursor) = store
            .get_session_for_owner(&token, Some("ws_alpha"))
            .unwrap();
        assert_eq!(loaded.len(), 12);
        assert_eq!(cursor, 4);

        // Advance cursor to 8
        store.advance_or_retire_for_owner(&token, Some("ws_alpha"), Some(8));
        let (_, cursor2) = store
            .get_session_for_owner(&token, Some("ws_alpha"))
            .unwrap();
        assert_eq!(cursor2, 8);

        // Completing (next_cursor = None) retires the session automatically
        store.advance_or_retire_for_owner(&token, Some("ws_alpha"), None);
        assert_eq!(store.active_sessions(), 0);
        assert!(store
            .get_session_for_owner(&token, Some("ws_alpha"))
            .is_err());

        // Per-owner quota caps ws_beta without evicting ws_alpha
        let keep_tok = store
            .create_session_for_owner(vec![json!({"name":"scene_inspect"})], 0, Some("ws_alpha"))
            .unwrap();
        for _ in 0..(MAX_CHANGE_SESSIONS_PER_OWNER + 2) {
            store
                .create_session_for_owner(vec![json!({"name":"scene_inspect"})], 0, Some("ws_beta"))
                .unwrap();
        }
        assert!(store
            .get_session_for_owner(&keep_tok, Some("ws_alpha"))
            .is_ok());

        // Zero TTL expires immediately
        let mut short = TesselChangeSessionStore::with_ttl(Duration::ZERO);
        let t = short
            .create_session_for_owner(vec![json!({"name":"scene_inspect"})], 0, None)
            .unwrap();
        std::thread::sleep(Duration::from_millis(2));
        assert!(short.get_session_for_owner(&t, None).is_err());
    }
}
