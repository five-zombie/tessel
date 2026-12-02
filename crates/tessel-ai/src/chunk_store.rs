use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};

use crate::error::AiError;

/// Maximum number of active chunked screenshot jobs kept in memory at once.
pub const MAX_CHUNK_JOBS: usize = 16;
/// Maximum raw image payload size allowed in the chunk store (8 MiB).
pub const MAX_CHUNK_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;
/// Maximum aggregate base64 bytes retained across all jobs in memory (32 MiB).
pub const MAX_TOTAL_CHUNK_STORE_BYTES: usize = 32 * 1024 * 1024;
/// Default base64 chunk size in bytes/ASCII chars (64 KiB — proxy & LLM tool-response friendly).
pub const DEFAULT_CHUNK_SIZE_BYTES: usize = 64 * 1024;
/// Minimum allowed base64 chunk size.
pub const MIN_CHUNK_SIZE_BYTES: usize = 4 * 1024;
/// Maximum allowed base64 chunk size.
pub const MAX_CHUNK_SIZE_BYTES: usize = 512 * 1024;
/// Default job expiration TTL (5 minutes).
pub const CHUNK_JOB_TTL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone)]
struct ChunkedImageJob {
    job_id: String,
    mime_type: String,
    format: String,
    width: u32,
    height: u32,
    total_bytes: usize,
    chunk_size: usize,
    base64_data: String,
    created_at: Instant,
    seq: u64,
}

impl ChunkedImageJob {
    fn total_chunks(&self) -> usize {
        if self.base64_data.is_empty() {
            1
        } else {
            self.base64_data.len().div_ceil(self.chunk_size)
        }
    }
}

/// Bounded, TTL-expiring in-memory store for chunked screenshot transfers (`viewport_screenshot_read_chunk`).
#[derive(Debug)]
pub struct ScreenshotChunkStore {
    jobs: BTreeMap<String, ChunkedImageJob>,
    next_seq: u64,
    ttl: Duration,
}

impl Default for ScreenshotChunkStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ScreenshotChunkStore {
    pub fn new() -> Self {
        Self::with_ttl(CHUNK_JOB_TTL)
    }

    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            jobs: BTreeMap::new(),
            next_seq: 1,
            ttl,
        }
    }

    fn purge_expired(&mut self, now: Instant) {
        let ttl = self.ttl;
        self.jobs
            .retain(|_, job| now.saturating_duration_since(job.created_at) <= ttl);
    }

    fn total_stored_bytes(&self) -> usize {
        self.jobs.values().map(|j| j.base64_data.len()).sum()
    }

    /// Evicts all active chunked screenshot jobs (e.g. on project reset or scene replace).
    pub fn clear(&mut self) {
        self.jobs.clear();
    }

    fn generate_job_id(seq: u64) -> String {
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
        format!("shot_{seq:06}_{suffix}")
    }

    /// Stores encoded image bytes for chunked retrieval and returns the MCP job descriptor JSON.
    pub fn insert_image(
        &mut self,
        bytes: &[u8],
        mime_type: &str,
        format: &str,
        width: u32,
        height: u32,
        chunk_size: usize,
    ) -> Result<Value, AiError> {
        if bytes.len() > MAX_CHUNK_PAYLOAD_BYTES {
            return Err(AiError::InvalidArguments(format!(
                "encoded screenshot ({} bytes) exceeds chunk store limit ({MAX_CHUNK_PAYLOAD_BYTES} bytes); use format='jpeg' or lower resolution",
                bytes.len()
            )));
        }
        let now = Instant::now();
        self.purge_expired(now);
        let base64_data = base64::engine::general_purpose::STANDARD.encode(bytes);
        let total_base64_len = base64_data.len();
        while !self.jobs.is_empty()
            && (self.jobs.len() >= MAX_CHUNK_JOBS
                || self.total_stored_bytes().saturating_add(total_base64_len)
                    > MAX_TOTAL_CHUNK_STORE_BYTES)
        {
            if let Some(oldest_id) = self
                .jobs
                .iter()
                .min_by_key(|(_, j)| j.seq)
                .map(|(k, _)| k.clone())
            {
                self.jobs.remove(&oldest_id);
            } else {
                break;
            }
        }
        let safe_chunk = chunk_size.clamp(MIN_CHUNK_SIZE_BYTES, MAX_CHUNK_SIZE_BYTES);
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        let job_id = Self::generate_job_id(seq);
        let job = ChunkedImageJob {
            job_id: job_id.clone(),
            mime_type: mime_type.to_string(),
            format: format.to_string(),
            width,
            height,
            total_bytes: bytes.len(),
            chunk_size: safe_chunk,
            base64_data,
            created_at: now,
            seq,
        };
        let total_chunks = job.total_chunks();
        self.jobs.insert(job_id.clone(), job);
        Ok(json!({
            "ok": true,
            "chunked": true,
            "job_id": job_id,
            "mime_type": mime_type,
            "format": format,
            "width": width,
            "height": height,
            "total_bytes": bytes.len(),
            "total_base64_len": total_base64_len,
            "chunk_size": safe_chunk,
            "total_chunks": total_chunks,
            "expires_in_secs": self.ttl.as_secs()
        }))
    }

    /// Reads chunk `chunk_index` for `job_id`.
    pub fn read_chunk(&mut self, job_id: &str, chunk_index: usize) -> Result<Value, AiError> {
        let now = Instant::now();
        self.purge_expired(now);
        let trimmed = job_id.trim();
        let safe_id: String = trimmed
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        let job = self.jobs.get(trimmed).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "screenshot chunk job '{safe_id}' not found or expired; re-run viewport_screenshot with chunked=true"
            ))
        })?;
        let total_chunks = job.total_chunks();
        if chunk_index >= total_chunks {
            return Err(AiError::InvalidArguments(format!(
                "'chunk_index' {chunk_index} out of range (0..{total_chunks}) for job '{safe_id}'"
            )));
        }
        let start = chunk_index.saturating_mul(job.chunk_size);
        let end = start
            .saturating_add(job.chunk_size)
            .min(job.base64_data.len());
        let slice = if start <= end && end <= job.base64_data.len() {
            &job.base64_data[start..end]
        } else {
            ""
        };
        Ok(json!({
            "ok": true,
            "job_id": job.job_id,
            "chunk_index": chunk_index,
            "total_chunks": total_chunks,
            "mime_type": job.mime_type,
            "format": job.format,
            "width": job.width,
            "height": job.height,
            "total_bytes": job.total_bytes,
            "data_base64_chunk": slice,
            "chunk_len": slice.len(),
            "is_last": chunk_index + 1 >= total_chunks
        }))
    }

    /// Parses and executes `viewport_screenshot_read_chunk` arguments against this store.
    pub fn execute_read_chunk(&mut self, args: &Value) -> Result<Value, AiError> {
        let job_id = args
            .get("job_id")
            .and_then(Value::as_str)
            .ok_or_else(|| AiError::InvalidArguments("missing string 'job_id'".into()))?;
        let raw_idx = args
            .get("chunk_index")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                AiError::InvalidArguments("missing non-negative integer 'chunk_index'".into())
            })?;
        let chunk_index = usize::try_from(raw_idx)
            .map_err(|_| AiError::InvalidArguments("'chunk_index' out of range".into()))?;
        self.read_chunk(job_id, chunk_index)
    }

    pub fn active_jobs(&self) -> usize {
        self.jobs.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_store_splits_and_reassembles_exact_payload() {
        let mut store = ScreenshotChunkStore::new();
        let payload: Vec<u8> = (0..10_000).map(|i| (i % 251) as u8).collect();
        let desc = store
            .insert_image(&payload, "image/jpeg", "jpeg", 320, 240, 4096)
            .unwrap();
        let job_id = desc["job_id"].as_str().unwrap().to_string();
        let total = desc["total_chunks"].as_u64().unwrap() as usize;
        assert!(total >= 3);

        let mut reassembled = String::new();
        for idx in 0..total {
            let chunk = store.read_chunk(&job_id, idx).unwrap();
            assert_eq!(chunk["chunk_index"], idx);
            assert_eq!(chunk["is_last"], idx + 1 == total);
            reassembled.push_str(chunk["data_base64_chunk"].as_str().unwrap());
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&reassembled)
            .unwrap();
        assert_eq!(decoded, payload);

        // Out-of-range chunk fails cleanly
        assert!(store.read_chunk(&job_id, total).is_err());
    }

    #[test]
    fn chunk_store_evicts_oldest_at_capacity_and_expires_ttl() {
        let mut store = ScreenshotChunkStore::new();
        let mut first_id = String::new();
        for i in 0..=MAX_CHUNK_JOBS {
            let d = store
                .insert_image(&[i as u8; 16], "image/png", "png", 16, 16, 4096)
                .unwrap();
            if i == 0 {
                first_id = d["job_id"].as_str().unwrap().to_string();
            }
        }
        assert_eq!(store.active_jobs(), MAX_CHUNK_JOBS);
        assert!(store.read_chunk(&first_id, 0).is_err());

        // Zero TTL expires immediately on next read
        let mut short = ScreenshotChunkStore::with_ttl(Duration::ZERO);
        let d = short
            .insert_image(&[1u8; 8], "image/png", "png", 16, 16, 4096)
            .unwrap();
        std::thread::sleep(Duration::from_millis(2));
        assert!(short.read_chunk(d["job_id"].as_str().unwrap(), 0).is_err());

        // Aggregate 32 MiB byte cap evicts older large jobs before hitting MAX_CHUNK_JOBS
        let mut big_store = ScreenshotChunkStore::new();
        let payload = vec![0xABu8; 6 * 1024 * 1024]; // ~8 MiB base64 each -> max 4 fit under 32 MiB
        let mut ids = Vec::new();
        for _ in 0..5 {
            let desc = big_store
                .insert_image(&payload, "image/png", "png", 512, 512, 65536)
                .unwrap();
            let id = desc["job_id"].as_str().unwrap().to_string();
            assert!(
                id.len() > "shot_000001_".len(),
                "job_id must include random hex suffix"
            );
            ids.push(id);
        }
        assert!(big_store.active_jobs() <= 4);
        assert!(big_store.read_chunk(&ids[0], 0).is_err());
        big_store.clear();
        assert_eq!(big_store.active_jobs(), 0);
    }
}
