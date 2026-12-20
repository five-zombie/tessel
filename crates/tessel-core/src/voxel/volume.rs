use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

use crate::palette::PaletteIndex;

use super::chunk::{VoxelChunk, CHUNK_SIZE};
use super::nano::{ChunkCoord, VoxelCoord};

static NEXT_VOXEL_CHUNK_GEN: AtomicU64 = AtomicU64::new(1);

fn next_voxel_gen() -> u64 {
    NEXT_VOXEL_CHUNK_GEN.fetch_add(1, Ordering::Relaxed)
}

/// Transparent per-chunk version map excluded from serialization and logical equality (`A3`),
/// allowing renderers to rebuild only chunks whose voxels or AO neighbors actually changed.
#[derive(Debug, Clone)]
struct VoxelChunkVersions {
    base_gen: u64,
    per_chunk: BTreeMap<ChunkCoord, u64>,
}

impl Default for VoxelChunkVersions {
    fn default() -> Self {
        Self {
            base_gen: next_voxel_gen(),
            per_chunk: BTreeMap::new(),
        }
    }
}

impl PartialEq for VoxelChunkVersions {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for VoxelChunkVersions {}

impl VoxelChunkVersions {
    fn bump(&mut self, coord: ChunkCoord) {
        self.per_chunk.insert(coord, next_voxel_gen());
    }

    fn version_of(&self, coord: ChunkCoord) -> u64 {
        self.per_chunk.get(&coord).copied().unwrap_or(self.base_gen)
    }
}

/// Transparent cached local voxel bounds excluded from serialization and logical equality (`A4`, `O4`).
#[derive(Debug, Clone, Default)]
struct CachedVoxelBounds(OnceLock<Option<(VoxelCoord, VoxelCoord)>>);

impl CachedVoxelBounds {
    fn with_value(val: Option<(VoxelCoord, VoxelCoord)>) -> Self {
        let lock = OnceLock::new();
        let _ = lock.set(val);
        Self(lock)
    }
}

impl PartialEq for CachedVoxelBounds {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for CachedVoxelBounds {}

/// Unit Anchor: Sparse chunked 3D voxel volume with deterministic ordering, Arc CoW chunks (`A1`),
/// cached local bounds (`A4`, `O4`), & dirty tracking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "VoxelVolumeRaw")]
pub struct VoxelVolume {
    #[serde(with = "chunks_serde")]
    chunks: BTreeMap<ChunkCoord, Arc<VoxelChunk>>,
    #[serde(skip)]
    dirty_chunks: BTreeSet<ChunkCoord>,
    #[serde(skip)]
    chunk_versions: VoxelChunkVersions,
    #[serde(skip)]
    cached_local_bounds: CachedVoxelBounds,
    voxel_count: usize,
}

#[derive(Deserialize)]
struct VoxelVolumeRaw {
    #[serde(with = "chunks_serde")]
    chunks: BTreeMap<ChunkCoord, Arc<VoxelChunk>>,
    #[serde(default)]
    voxel_count: usize,
}

impl From<VoxelVolumeRaw> for VoxelVolume {
    fn from(raw: VoxelVolumeRaw) -> Self {
        let _ = raw.voxel_count;
        let voxel_count = raw
            .chunks
            .values()
            .map(|c| usize::from(c.occupied_count()))
            .sum();
        Self {
            chunks: raw.chunks,
            dirty_chunks: BTreeSet::new(),
            chunk_versions: VoxelChunkVersions::default(),
            cached_local_bounds: CachedVoxelBounds::default(),
            voxel_count,
        }
    }
}

/// Hard safety ceiling on allocated 16³ chunks per [`VoxelVolume`] (`16,384` chunks ≈ 64 MiB).
pub const MAX_VOXEL_VOLUME_CHUNKS: usize = 16_384;
/// Maximum absolute chunk coordinate allowed in storage (`±32`, covering voxel coordinates `±512`).
pub const MAX_VOXEL_CHUNK_COORD_ABS: i32 = 32;
/// Maximum absolute voxel coordinate accepted by [`VoxelVolume::set`] (`±512`, covering both
/// `MAX_VOXEL_COORD_ABS = 256` and `MAX_PIXEL_TO_VOXEL_DIM = 512`).
pub const MAX_VOXEL_STORAGE_COORD_ABS: i32 = 512;

fn is_chunk_coord_in_bounds(c: ChunkCoord) -> bool {
    let lim = MAX_VOXEL_CHUNK_COORD_ABS as u32;
    c.x.unsigned_abs() <= lim && c.y.unsigned_abs() <= lim && c.z.unsigned_abs() <= lim
}

fn is_voxel_coord_in_bounds(c: VoxelCoord) -> bool {
    let lim = MAX_VOXEL_STORAGE_COORD_ABS as u32;
    c.x.unsigned_abs() <= lim && c.y.unsigned_abs() <= lim && c.z.unsigned_abs() <= lim
}

mod chunks_serde {
    use std::collections::BTreeMap;
    use std::fmt;
    use std::sync::Arc;

    use serde::de::{self, SeqAccess, Visitor};
    use serde::{Deserializer, Serialize, Serializer};

    use super::{
        is_chunk_coord_in_bounds, ChunkCoord, VoxelChunk, MAX_VOXEL_CHUNK_COORD_ABS,
        MAX_VOXEL_VOLUME_CHUNKS,
    };

    pub fn serialize<S>(
        map: &BTreeMap<ChunkCoord, Arc<VoxelChunk>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let entries: Vec<(&ChunkCoord, &VoxelChunk)> =
            map.iter().map(|(k, v)| (k, v.as_ref())).collect();
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<BTreeMap<ChunkCoord, Arc<VoxelChunk>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ChunksVisitor;

        impl<'de> Visitor<'de> for ChunksVisitor {
            type Value = BTreeMap<ChunkCoord, Arc<VoxelChunk>>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a bounded sequence of (ChunkCoord, VoxelChunk) entries")
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut map = BTreeMap::new();
                while let Some((coord, chunk)) = seq.next_element::<(ChunkCoord, VoxelChunk)>()? {
                    if !is_chunk_coord_in_bounds(coord) {
                        return Err(de::Error::custom(format!(
                            "voxel chunk coordinate ({}, {}, {}) exceeds ±{MAX_VOXEL_CHUNK_COORD_ABS}",
                            coord.x, coord.y, coord.z
                        )));
                    }
                    if !map.contains_key(&coord) && map.len() >= MAX_VOXEL_VOLUME_CHUNKS {
                        return Err(de::Error::custom(format!(
                            "voxel volume chunk count exceeds maximum {MAX_VOXEL_VOLUME_CHUNKS}"
                        )));
                    }
                    map.insert(coord, Arc::new(chunk));
                }
                Ok(map)
            }
        }

        deserializer.deserialize_seq(ChunksVisitor)
    }
}

impl VoxelVolume {
    pub fn new() -> Self {
        Self {
            chunks: BTreeMap::new(),
            dirty_chunks: BTreeSet::new(),
            chunk_versions: VoxelChunkVersions::default(),
            cached_local_bounds: CachedVoxelBounds::with_value(None),
            voxel_count: 0,
        }
    }

    pub fn get(&self, coord: VoxelCoord) -> Option<PaletteIndex> {
        let (chunk_coord, (lx, ly, lz)) = coord.chunk_and_local();
        self.chunks
            .get(&chunk_coord)
            .and_then(|c| c.get(lx, ly, lz))
    }

    pub fn set(&mut self, coord: VoxelCoord, color: Option<PaletteIndex>) -> Option<PaletteIndex> {
        if !is_voxel_coord_in_bounds(coord) {
            return None;
        }
        let (chunk_coord, (lx, ly, lz)) = coord.chunk_and_local();
        let prev = match color {
            Some(idx) => {
                if let Some(existing) = self.chunks.get(&chunk_coord) {
                    if existing.get(lx, ly, lz) == Some(idx) {
                        return Some(idx);
                    }
                } else if self.chunks.len() >= MAX_VOXEL_VOLUME_CHUNKS {
                    return None;
                }
                let chunk = self
                    .chunks
                    .entry(chunk_coord)
                    .or_insert_with(|| Arc::new(VoxelChunk::new()));
                Arc::make_mut(chunk).set(lx, ly, lz, Some(idx))
            }
            None => {
                let prev = match self.chunks.get_mut(&chunk_coord) {
                    Some(chunk) if chunk.get(lx, ly, lz).is_some() => {
                        Arc::make_mut(chunk).set(lx, ly, lz, None)
                    }
                    _ => return None,
                };
                if self.chunks.get(&chunk_coord).is_some_and(|c| c.is_empty()) {
                    self.chunks.remove(&chunk_coord);
                    self.chunk_versions.per_chunk.remove(&chunk_coord);
                }
                prev
            }
        };

        if prev != color {
            match (prev, color) {
                (None, Some(_)) => {
                    self.voxel_count = self.voxel_count.saturating_add(1);
                    self.update_bounds_on_insert(coord);
                }
                (Some(_), None) => {
                    self.voxel_count = self.voxel_count.saturating_sub(1);
                    self.update_bounds_on_remove(coord);
                }
                _ => {}
            }
            self.mark_dirty_with_neighbors(chunk_coord, lx, ly, lz);
        }
        prev
    }

    fn update_bounds_on_insert(&mut self, coord: VoxelCoord) {
        if let Some(cached) = self.cached_local_bounds.0.get().copied() {
            let next = match cached {
                Some((min_v, max_v)) => Some((
                    VoxelCoord::new(
                        min_v.x.min(coord.x),
                        min_v.y.min(coord.y),
                        min_v.z.min(coord.z),
                    ),
                    VoxelCoord::new(
                        max_v.x.max(coord.x),
                        max_v.y.max(coord.y),
                        max_v.z.max(coord.z),
                    ),
                )),
                None => Some((coord, coord)),
            };
            self.cached_local_bounds = CachedVoxelBounds::with_value(next);
        }
    }

    fn update_bounds_on_remove(&mut self, coord: VoxelCoord) {
        if self.voxel_count == 0 {
            self.cached_local_bounds = CachedVoxelBounds::with_value(None);
            return;
        }
        if let Some(Some((min_v, max_v))) = self.cached_local_bounds.0.get().copied() {
            let on_boundary = coord.x <= min_v.x
                || coord.x >= max_v.x
                || coord.y <= min_v.y
                || coord.y >= max_v.y
                || coord.z <= min_v.z
                || coord.z >= max_v.z;
            if on_boundary {
                self.cached_local_bounds = CachedVoxelBounds::default();
            }
        }
    }

    fn mark_dirty_with_neighbors(&mut self, c: ChunkCoord, lx: usize, ly: usize, lz: usize) {
        let max_i = CHUNK_SIZE - 1;
        let dx_list: &[i32] = if lx == 0 {
            &[-1, 0]
        } else if lx == max_i {
            &[0, 1]
        } else {
            &[0]
        };
        let dy_list: &[i32] = if ly == 0 {
            &[-1, 0]
        } else if ly == max_i {
            &[0, 1]
        } else {
            &[0]
        };
        let dz_list: &[i32] = if lz == 0 {
            &[-1, 0]
        } else if lz == max_i {
            &[0, 1]
        } else {
            &[0]
        };
        // Includes edge & corner neighbors so cross-chunk vertex AO updates stay exact (`A3`),
        // while keeping `chunk_versions.per_chunk` bounded strictly to occupied chunks.
        for &dx in dx_list {
            for &dy in dy_list {
                for &dz in dz_list {
                    let nc = ChunkCoord::new(
                        c.x.saturating_add(dx),
                        c.y.saturating_add(dy),
                        c.z.saturating_add(dz),
                    );
                    self.dirty_chunks.insert(nc);
                    if self.chunks.contains_key(&nc) {
                        self.chunk_versions.bump(nc);
                    }
                }
            }
        }
    }

    /// Monotonic edit version for `coord` (incremented when `coord` or an AO boundary neighbor changes) (`A3`).
    pub fn chunk_version(&self, coord: ChunkCoord) -> u64 {
        self.chunk_versions.version_of(coord)
    }

    pub fn voxel_count(&self) -> usize {
        self.voxel_count
    }

    pub fn is_empty(&self) -> bool {
        self.voxel_count == 0
    }

    pub fn chunks(&self) -> &BTreeMap<ChunkCoord, Arc<VoxelChunk>> {
        &self.chunks
    }

    /// Returns an `Arc` handle to the chunk at `coord` without cloning voxel cells (`A1`).
    pub fn share_chunk(&self, coord: ChunkCoord) -> Option<Arc<VoxelChunk>> {
        self.chunks.get(&coord).cloned()
    }

    pub fn dirty_chunks(&self) -> &BTreeSet<ChunkCoord> {
        &self.dirty_chunks
    }

    pub fn clear_dirty(&mut self) {
        self.dirty_chunks.clear();
    }

    /// Returns cached inclusive min/max bounds of all occupied voxels (`A4`, `O4`).
    pub fn bounds(&self) -> Option<(VoxelCoord, VoxelCoord)> {
        *self
            .cached_local_bounds
            .0
            .get_or_init(|| self.compute_bounds_uncached())
    }

    fn compute_bounds_uncached(&self) -> Option<(VoxelCoord, VoxelCoord)> {
        let mut min_v = [i32::MAX; 3];
        let mut max_v = [i32::MIN; 3];
        let mut found = false;

        for (&cc, chunk) in &self.chunks {
            let ox = cc.x.saturating_mul(CHUNK_SIZE as i32);
            let oy = cc.y.saturating_mul(CHUNK_SIZE as i32);
            let oz = cc.z.saturating_mul(CHUNK_SIZE as i32);
            for y in 0..CHUNK_SIZE {
                for z in 0..CHUNK_SIZE {
                    for x in 0..CHUNK_SIZE {
                        if chunk.get(x, y, z).is_some() {
                            let gx = ox.saturating_add(x as i32);
                            let gy = oy.saturating_add(y as i32);
                            let gz = oz.saturating_add(z as i32);
                            min_v[0] = min_v[0].min(gx);
                            min_v[1] = min_v[1].min(gy);
                            min_v[2] = min_v[2].min(gz);
                            max_v[0] = max_v[0].max(gx);
                            max_v[1] = max_v[1].max(gy);
                            max_v[2] = max_v[2].max(gz);
                            found = true;
                        }
                    }
                }
            }
        }

        found.then_some((
            VoxelCoord::new(min_v[0], min_v[1], min_v[2]),
            VoxelCoord::new(max_v[0], max_v[1], max_v[2]),
        ))
    }

    /// Iterates all occupied `(VoxelCoord, PaletteIndex)` in deterministic order.
    pub fn iter_voxels(&self) -> Vec<(VoxelCoord, PaletteIndex)> {
        let mut out = Vec::with_capacity(self.voxel_count);
        for (&cc, chunk) in &self.chunks {
            let ox = cc.x.saturating_mul(CHUNK_SIZE as i32);
            let oy = cc.y.saturating_mul(CHUNK_SIZE as i32);
            let oz = cc.z.saturating_mul(CHUNK_SIZE as i32);
            for y in 0..CHUNK_SIZE {
                for z in 0..CHUNK_SIZE {
                    for x in 0..CHUNK_SIZE {
                        if let Some(color) = chunk.get(x, y, z) {
                            out.push((
                                VoxelCoord::new(
                                    ox.saturating_add(x as i32),
                                    oy.saturating_add(y as i32),
                                    oz.saturating_add(z as i32),
                                ),
                                color,
                            ));
                        }
                    }
                }
            }
        }
        out
    }
}

impl Default for VoxelVolume {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserialize_recomputes_stale_voxel_count() {
        let mut vol = VoxelVolume::new();
        let c = PaletteIndex::new(3).unwrap();
        vol.set(VoxelCoord::new(0, 0, 0), Some(c));
        vol.set(VoxelCoord::new(1, 0, 0), Some(c));
        let loaded = VoxelVolume::from(VoxelVolumeRaw {
            chunks: vol.chunks,
            voxel_count: 999_999,
        });
        assert_eq!(loaded.voxel_count(), 2);
    }

    #[test]
    fn d02_01_set_and_deserialize_enforce_coordinate_and_chunk_bounds() {
        let mut vol = VoxelVolume::new();
        let c = PaletteIndex::new(2).unwrap();

        // Extreme coordinates (including i32::MIN / i32::MAX) are rejected without mutating volume.
        assert_eq!(vol.set(VoxelCoord::new(i32::MAX, 0, 0), Some(c)), None);
        assert_eq!(vol.set(VoxelCoord::new(i32::MIN, 0, 0), Some(c)), None);
        assert_eq!(
            vol.set(
                VoxelCoord::new(MAX_VOXEL_STORAGE_COORD_ABS + 1, 0, 0),
                Some(c)
            ),
            None
        );
        assert_eq!(vol.voxel_count(), 0);
        assert!(vol.chunks().is_empty());

        // Valid coordinates up to ±512 remain accepted.
        vol.set(VoxelCoord::new(MAX_VOXEL_STORAGE_COORD_ABS, 0, 0), Some(c));
        assert_eq!(vol.voxel_count(), 1);
        assert!(is_chunk_coord_in_bounds(ChunkCoord::new(
            MAX_VOXEL_CHUNK_COORD_ABS,
            -MAX_VOXEL_CHUNK_COORD_ABS,
            0
        )));
        assert!(!is_chunk_coord_in_bounds(ChunkCoord::new(
            MAX_VOXEL_CHUNK_COORD_ABS + 1,
            0,
            0
        )));
    }
}
