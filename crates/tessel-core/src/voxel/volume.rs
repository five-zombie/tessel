use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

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
#[derive(Debug)]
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

impl Clone for VoxelChunkVersions {
    fn clone(&self) -> Self {
        Self::default()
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

/// Unit Anchor: Sparse chunked 3D voxel volume with deterministic ordering & dirty tracking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "VoxelVolumeRaw")]
pub struct VoxelVolume {
    #[serde(with = "chunks_serde")]
    chunks: BTreeMap<ChunkCoord, VoxelChunk>,
    #[serde(skip)]
    dirty_chunks: BTreeSet<ChunkCoord>,
    #[serde(skip)]
    chunk_versions: VoxelChunkVersions,
    voxel_count: usize,
}

#[derive(Deserialize)]
struct VoxelVolumeRaw {
    #[serde(with = "chunks_serde")]
    chunks: BTreeMap<ChunkCoord, VoxelChunk>,
    #[serde(default)]
    #[allow(dead_code)]
    voxel_count: usize,
}

impl From<VoxelVolumeRaw> for VoxelVolume {
    fn from(raw: VoxelVolumeRaw) -> Self {
        let voxel_count = raw
            .chunks
            .values()
            .map(|c| usize::from(c.occupied_count()))
            .sum();
        Self {
            chunks: raw.chunks,
            dirty_chunks: BTreeSet::new(),
            chunk_versions: VoxelChunkVersions::default(),
            voxel_count,
        }
    }
}

mod chunks_serde {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{ChunkCoord, VoxelChunk};

    pub fn serialize<S>(
        map: &BTreeMap<ChunkCoord, VoxelChunk>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let entries: Vec<(&ChunkCoord, &VoxelChunk)> = map.iter().collect();
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<BTreeMap<ChunkCoord, VoxelChunk>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let entries: Vec<(ChunkCoord, VoxelChunk)> = Vec::deserialize(deserializer)?;
        Ok(entries.into_iter().collect())
    }
}

impl VoxelVolume {
    pub fn new() -> Self {
        Self {
            chunks: BTreeMap::new(),
            dirty_chunks: BTreeSet::new(),
            chunk_versions: VoxelChunkVersions::default(),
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
        let (chunk_coord, (lx, ly, lz)) = coord.chunk_and_local();
        let prev = match color {
            Some(idx) => {
                let chunk = self.chunks.entry(chunk_coord).or_default();
                chunk.set(lx, ly, lz, Some(idx))
            }
            None => {
                let prev = self
                    .chunks
                    .get_mut(&chunk_coord)
                    .and_then(|c| c.set(lx, ly, lz, None));
                if self
                    .chunks
                    .get(&chunk_coord)
                    .is_some_and(VoxelChunk::is_empty)
                {
                    self.chunks.remove(&chunk_coord);
                    self.chunk_versions.per_chunk.remove(&chunk_coord);
                }
                prev
            }
        };

        if prev != color {
            match (prev, color) {
                (None, Some(_)) => self.voxel_count = self.voxel_count.saturating_add(1),
                (Some(_), None) => self.voxel_count = self.voxel_count.saturating_sub(1),
                _ => {}
            }
            self.mark_dirty_with_neighbors(chunk_coord, lx, ly, lz);
        }
        prev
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

    pub fn chunks(&self) -> &BTreeMap<ChunkCoord, VoxelChunk> {
        &self.chunks
    }

    pub fn dirty_chunks(&self) -> &BTreeSet<ChunkCoord> {
        &self.dirty_chunks
    }

    pub fn clear_dirty(&mut self) {
        self.dirty_chunks.clear();
    }

    /// Computes inclusive min/max bounds of all occupied voxels.
    pub fn bounds(&self) -> Option<(VoxelCoord, VoxelCoord)> {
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
}
