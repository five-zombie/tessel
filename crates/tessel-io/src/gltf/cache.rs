use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use tessel_core::{Palette, PaletteIndex};

use crate::error::IoError;

use super::helpers::encode_rgba_png;

const DEFAULT_MAX_PNG_CACHE_ENTRIES: usize = 256;
const DEFAULT_MAX_PNG_CACHE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PngCacheKey {
    width: u32,
    height: u32,
    byte_len: usize,
    hash_a: u64,
    hash_b: u64,
}

impl PngCacheKey {
    fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Self {
        // Dual independent 64-bit hashes (FNV-1a + salted FNV-1a) for fast, deterministic
        // content addressing without retaining uncompressed RGBA payloads in the cache.
        let mut h_a: u64 = 0xcbf2_9ce4_8422_2325;
        let mut h_b: u64 = 0x8422_2325_cbf2_9ce4;
        for (i, &b) in rgba.iter().enumerate() {
            h_a ^= u64::from(b);
            h_a = h_a.wrapping_mul(0x0100_0000_01b3);

            h_b ^= u64::from(b).wrapping_add((i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
            h_b = h_b.rotate_left(7).wrapping_mul(0x0100_0000_01b3);
        }
        Self {
            width,
            height,
            byte_len: rgba.len(),
            hash_a: h_a,
            hash_b: h_b,
        }
    }
}

/// Content-addressed encoded PNG cache eliminating repeated synchronous PNG compression across
/// shared mesh textures, palette lookups, and multi-group modular `.glb` exports (`B7`).
#[derive(Debug)]
pub struct GlbPngCache {
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    entries: HashMap<PngCacheKey, Arc<[u8]>>,
    order: VecDeque<PngCacheKey>,
    hits: usize,
    misses: usize,
}

impl Default for GlbPngCache {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_PNG_CACHE_ENTRIES, DEFAULT_MAX_PNG_CACHE_BYTES)
    }
}

impl GlbPngCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1024),
            total_bytes: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
            hits: 0,
            misses: 0,
        }
    }

    pub const fn hits(&self) -> usize {
        self.hits
    }

    pub const fn misses(&self) -> usize {
        self.misses
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub const fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.total_bytes = 0;
        self.hits = 0;
        self.misses = 0;
    }

    /// Encodes `(width, height, rgba)` as PNG, returning a cached `Arc<[u8]>` on content hit.
    pub fn get_or_encode_rgba(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<Arc<[u8]>, IoError> {
        let key = PngCacheKey::from_rgba(width, height, rgba);
        if let Some(cached) = self.entries.get(&key) {
            self.hits = self.hits.saturating_add(1);
            return Ok(Arc::clone(cached));
        }

        self.misses = self.misses.saturating_add(1);
        let encoded: Arc<[u8]> = encode_rgba_png(width, height, rgba)?.into();
        let entry_len = encoded.len();

        if entry_len <= self.max_bytes {
            while self.entries.len() >= self.max_entries
                || self.total_bytes.saturating_add(entry_len) > self.max_bytes
            {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                if let Some(removed) = self.entries.remove(&oldest) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.len());
                }
            }
            self.entries.insert(key, Arc::clone(&encoded));
            self.order.push_back(key);
            self.total_bytes = self.total_bytes.saturating_add(entry_len);
        }

        Ok(encoded)
    }

    /// Builds or fetches the cached 256×1 nearest-neighbor RGBA PNG for `palette`.
    pub fn get_or_encode_palette(&mut self, palette: &Palette) -> Result<Arc<[u8]>, IoError> {
        let mut rgba = vec![255u8; 256 * 4];
        for raw in 1u8..=255 {
            if let Ok(idx) = PaletteIndex::new(raw) {
                if let Some(entry) = palette.get(idx) {
                    let base = usize::from(raw) * 4;
                    rgba[base] = entry.color.r;
                    rgba[base + 1] = entry.color.g;
                    rgba[base + 2] = entry.color.b;
                    rgba[base + 3] = entry.color.a;
                }
            }
        }
        self.get_or_encode_rgba(256, 1, &rgba)
    }
}

static GLOBAL_PNG_CACHE: OnceLock<Mutex<GlbPngCache>> = OnceLock::new();

/// Runs `f` against the process-wide bounded [`GlbPngCache`].
pub(crate) fn with_global_png_cache<R>(f: impl FnOnce(&mut GlbPngCache) -> R) -> R {
    let lock = GLOBAL_PNG_CACHE.get_or_init(|| Mutex::new(GlbPngCache::default()));
    let mut guard = match lock.lock() {
        Ok(g) => g,
        Err(poisoned) => {
            let mut g = poisoned.into_inner();
            g.clear();
            g
        }
    };
    f(&mut guard)
}
