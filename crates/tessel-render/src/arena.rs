//! Per-group local-space GPU vertex arenas with unified slab sub-allocation & compaction (`O1`,
//! `AR3.1`), GPU `ModelMatrix` storage buffer (`O2`), hardware GPU instancing buffer pool (`B5`),
//! and indirect multi-draw command buffers (`multi_draw_indexed_indirect`, `AR3.1`).

use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};

use bytemuck::{Pod, Zeroable};
use tessel_core::NodeId;
use wgpu::util::DeviceExt;

use crate::vertex::{GpuModelMatrix, InstanceRaw, StructuralVertex, StudioVertex3D};

/// Returns the optional `wgpu::Features` recommended for `tessel-render` (`AR3.1` indirect
/// multi-draw & first-instance support) masked against `adapter_features` so device creation
/// never fails on restricted adapters.
pub fn recommended_device_features(adapter_features: wgpu::Features) -> wgpu::Features {
    adapter_features
        & (wgpu::Features::MULTI_DRAW_INDIRECT | wgpu::Features::INDIRECT_FIRST_INSTANCE)
}

/// 20-byte WebGPU / wgpu `DrawIndexedIndirectArgs` layout for `multi_draw_indexed_indirect` (`AR3.1`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct DrawIndexedIndirectArgs {
    pub index_count: u32,
    pub instance_count: u32,
    pub first_index: u32,
    pub base_vertex: i32,
    pub first_instance: u32,
}

const _: () = assert!(std::mem::size_of::<DrawIndexedIndirectArgs>() == 20);

/// Deterministic key partitioning static opaque geometry into isolated per-group GPU arenas (`O1`).
///
/// Editing geometry inside one group only re-uploads that group's sub-allocated slice inside the
/// unified slab megabuffer, leaving all untouched sibling groups resident in VRAM.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GroupArenaKey {
    /// Default bucket for standalone/ungrouped scene nodes.
    Root,
    /// Classic Outliner `NodeKind::Group` subtree when no modular `render_refs` entry exists.
    NodeGroup(NodeId),
    /// Canonical `.tessel` / `.tesselstudio` `GroupPath` from `SceneState::render_refs`.
    ModularGroup(String),
}

/// One indexed draw range inside a [`GroupGpuArena`], referencing a contiguous range of
/// [`InstanceRaw`] records in [`GpuTransformPool`] (`O1`, `O2`, `B5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ArenaSubDraw {
    pub index_start: u32,
    pub index_count: u32,
    pub instance_start: u32,
    pub instance_count: u32,
    pub double_sided: bool,
    pub cast_shadow: bool,
}

/// Contiguous free span tracked by [`SlabAllocator`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FreeSpan {
    offset: usize,
    len: usize,
}

/// Allocated slice `[offset .. offset + len)` inside a unified GPU slab buffer (`AR3.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SlabAllocation {
    pub offset: usize,
    pub len: usize,
}

/// Coalescing free-list sub-allocator for unified GPU vertex/index slab buffers (`AR3.1`).
#[derive(Debug, Clone)]
pub(crate) struct SlabAllocator {
    capacity: usize,
    high_water: usize,
    live_elements: usize,
    free_spans: Vec<FreeSpan>,
}

impl SlabAllocator {
    pub(crate) fn new(initial_capacity: usize) -> Self {
        Self {
            capacity: initial_capacity,
            high_water: 0,
            live_elements: 0,
            free_spans: Vec::new(),
        }
    }

    pub(crate) const fn capacity(&self) -> usize {
        self.capacity
    }

    pub(crate) const fn live_elements(&self) -> usize {
        self.live_elements
    }

    pub(crate) const fn high_water(&self) -> usize {
        self.high_water
    }

    /// Fraction of committed high-water slab range that is dead/fragmented (`0.0..=1.0`).
    pub(crate) fn fragmentation_ratio(&self) -> f32 {
        if self.high_water == 0 {
            return 0.0;
        }
        let dead = self.high_water.saturating_sub(self.live_elements);
        dead as f32 / self.high_water as f32
    }

    /// Attempts first-fit sub-allocation from free spans or bump range without growing capacity.
    pub(crate) fn try_alloc(&mut self, len: usize) -> Option<SlabAllocation> {
        if len == 0 {
            return Some(SlabAllocation { offset: 0, len: 0 });
        }
        if let Some((idx, span)) = self
            .free_spans
            .iter()
            .enumerate()
            .find(|(_, s)| s.len >= len)
            .map(|(i, &s)| (i, s))
        {
            let offset = span.offset;
            if span.len == len {
                self.free_spans.remove(idx);
            } else {
                self.free_spans[idx] = FreeSpan {
                    offset: span.offset + len,
                    len: span.len - len,
                };
            }
            self.live_elements = self.live_elements.saturating_add(len);
            return Some(SlabAllocation { offset, len });
        }
        if self.high_water.checked_add(len)? <= self.capacity {
            let offset = self.high_water;
            self.high_water += len;
            self.live_elements = self.live_elements.saturating_add(len);
            return Some(SlabAllocation { offset, len });
        }
        None
    }

    /// Returns a previously allocated slice back to the coalesced free-list.
    pub(crate) fn free(&mut self, alloc: SlabAllocation) {
        if alloc.len == 0 {
            return;
        }
        self.live_elements = self.live_elements.saturating_sub(alloc.len);
        let pos = self.free_spans.partition_point(|s| s.offset < alloc.offset);
        self.free_spans.insert(
            pos,
            FreeSpan {
                offset: alloc.offset,
                len: alloc.len,
            },
        );
        // Coalesce with right neighbor.
        if pos + 1 < self.free_spans.len()
            && self.free_spans[pos].offset + self.free_spans[pos].len
                == self.free_spans[pos + 1].offset
        {
            self.free_spans[pos].len += self.free_spans[pos + 1].len;
            self.free_spans.remove(pos + 1);
        }
        // Coalesce with left neighbor.
        if pos > 0
            && self.free_spans[pos - 1].offset + self.free_spans[pos - 1].len
                == self.free_spans[pos].offset
        {
            self.free_spans[pos - 1].len += self.free_spans[pos].len;
            self.free_spans.remove(pos);
        }
        // Shrink high-water mark if trailing free span reaches the end.
        while let Some(last) = self.free_spans.last() {
            if last.offset + last.len == self.high_water {
                self.high_water = last.offset;
                self.free_spans.pop();
            } else {
                break;
            }
        }
    }

    /// Resets allocator state for a freshly compacted slab with `new_capacity` and `packed_len` live items.
    pub(crate) fn reset_packed(&mut self, new_capacity: usize, packed_len: usize) {
        self.capacity = new_capacity.max(packed_len);
        self.high_water = packed_len;
        self.live_elements = packed_len;
        self.free_spans.clear();
    }
}

/// Isolated local-space GPU arena metadata sub-allocated inside [`GroupArenaPool`]'s unified slabs
/// (`O1`, `AR3.1`).
pub(crate) struct GroupGpuArena {
    geometry_fingerprint: u64,
    vertex_alloc: SlabAllocation,
    index_alloc: SlabAllocation,
    sub_draws: Vec<ArenaSubDraw>,
    world_aabb: ([f32; 3], [f32; 3]),
}

impl GroupGpuArena {
    pub(crate) fn new() -> Self {
        Self {
            geometry_fingerprint: 0,
            vertex_alloc: SlabAllocation::default(),
            index_alloc: SlabAllocation::default(),
            sub_draws: Vec::new(),
            world_aabb: ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]),
        }
    }

    pub(crate) const fn geometry_fingerprint(&self) -> u64 {
        self.geometry_fingerprint
    }

    pub(crate) const fn world_aabb(&self) -> ([f32; 3], [f32; 3]) {
        self.world_aabb
    }

    pub(crate) const fn vertex_offset(&self) -> u32 {
        self.vertex_alloc.offset as u32
    }

    pub(crate) const fn index_offset(&self) -> u32 {
        self.index_alloc.offset as u32
    }

    pub(crate) const fn matches_geometry(&self, fingerprint: u64) -> bool {
        self.vertex_alloc.len > 0
            && self.index_alloc.len > 0
            && self.geometry_fingerprint == fingerprint
    }

    pub(crate) fn update_sub_draws(
        &mut self,
        sub_draws: Vec<ArenaSubDraw>,
        world_aabb: ([f32; 3], [f32; 3]),
    ) {
        self.sub_draws = sub_draws;
        self.world_aabb = world_aabb;
    }

    pub(crate) fn clear_sub_draws(&mut self) {
        self.sub_draws.clear();
    }

    pub(crate) fn sub_draws(&self) -> &[ArenaSubDraw] {
        &self.sub_draws
    }

    pub(crate) fn has_draws(&self) -> bool {
        !self.sub_draws.is_empty() && self.vertex_alloc.len > 0 && self.index_alloc.len > 0
    }
}

/// Manages all per-group GPU arenas (`O1`) sub-allocated inside unified megabuffer slabs with
/// automatic GPU-to-GPU fragmentation compaction (`AR3.1`).
pub(crate) struct GroupArenaPool {
    arenas: BTreeMap<GroupArenaKey, GroupGpuArena>,
    vertex_alloc: SlabAllocator,
    index_alloc: SlabAllocator,
    studio_vb: Option<wgpu::Buffer>,
    structural_vb: Option<wgpu::Buffer>,
    index_buffer: Option<wgpu::Buffer>,
    upload_count: u64,
    compaction_count: u64,
}

impl GroupArenaPool {
    const MIN_VERTEX_SLAB_CAP: usize = 512;
    const MIN_INDEX_SLAB_CAP: usize = 1024;
    /// Trigger automatic GPU-to-GPU compaction when fragmentation exceeds 35% and dead elements
    /// exceed a small floor so tiny edits never churn VRAM.
    const COMPACT_MIN_HIGH_WATER: usize = 1024;
    const COMPACT_FRAG_THRESHOLD: f32 = 0.35;

    pub(crate) fn new() -> Self {
        Self {
            arenas: BTreeMap::new(),
            vertex_alloc: SlabAllocator::new(0),
            index_alloc: SlabAllocator::new(0),
            studio_vb: None,
            structural_vb: None,
            index_buffer: None,
            upload_count: 0,
            compaction_count: 0,
        }
    }

    pub(crate) const fn upload_count(&self) -> u64 {
        self.upload_count
    }

    pub(crate) const fn compaction_count(&self) -> u64 {
        self.compaction_count
    }

    pub(crate) fn vertex_fragmentation_ratio(&self) -> f32 {
        self.vertex_alloc.fragmentation_ratio()
    }

    pub(crate) fn index_fragmentation_ratio(&self) -> f32 {
        self.index_alloc.fragmentation_ratio()
    }

    pub(crate) fn len(&self) -> usize {
        self.arenas.len()
    }

    pub(crate) fn total_sub_draws(&self) -> usize {
        self.arenas.values().map(|a| a.sub_draws.len()).sum()
    }

    pub(crate) fn studio_buffers(&self) -> Option<(&wgpu::Buffer, &wgpu::Buffer)> {
        Some((self.studio_vb.as_ref()?, self.index_buffer.as_ref()?))
    }

    pub(crate) fn structural_buffers(&self) -> Option<(&wgpu::Buffer, &wgpu::Buffer)> {
        Some((self.structural_vb.as_ref()?, self.index_buffer.as_ref()?))
    }

    pub(crate) fn clear(&mut self) {
        self.arenas.clear();
        let vcap = self.vertex_alloc.capacity();
        let icap = self.index_alloc.capacity();
        self.vertex_alloc.reset_packed(vcap, 0);
        self.index_alloc.reset_packed(icap, 0);
    }

    pub(crate) fn matches_geometry(&self, key: &GroupArenaKey, fingerprint: u64) -> bool {
        self.studio_vb.is_some()
            && self.structural_vb.is_some()
            && self.index_buffer.is_some()
            && self
                .arenas
                .get(key)
                .is_some_and(|a| a.matches_geometry(fingerprint))
    }

    pub(crate) fn update_sub_draws(
        &mut self,
        key: &GroupArenaKey,
        sub_draws: Vec<ArenaSubDraw>,
        world_aabb: ([f32; 3], [f32; 3]),
    ) {
        if let Some(arena) = self.arenas.get_mut(key) {
            arena.update_sub_draws(sub_draws, world_aabb);
        }
    }

    pub(crate) fn clear_sub_draws(&mut self, key: &GroupArenaKey) {
        if let Some(arena) = self.arenas.get_mut(key) {
            arena.clear_sub_draws();
        }
    }

    fn ensure_vertex_capacity(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        required_verts: usize,
    ) -> SlabAllocation {
        if let Some(alloc) = self.vertex_alloc.try_alloc(required_verts) {
            return alloc;
        }
        // Compact first if freeing dead holes avoids a buffer growth; otherwise grow slab via GPU copy.
        let needed_live = self
            .vertex_alloc
            .live_elements()
            .saturating_add(required_verts);
        let new_cap = needed_live
            .next_power_of_two()
            .max(Self::MIN_VERTEX_SLAB_CAP);
        self.compact_slabs_with_min_capacity(device, queue, new_cap, self.index_alloc.capacity());
        self.vertex_alloc
            .try_alloc(required_verts)
            .unwrap_or_default()
    }

    fn ensure_index_capacity(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        required_indices: usize,
    ) -> SlabAllocation {
        if let Some(alloc) = self.index_alloc.try_alloc(required_indices) {
            return alloc;
        }
        let needed_live = self
            .index_alloc
            .live_elements()
            .saturating_add(required_indices);
        let new_cap = needed_live
            .next_power_of_two()
            .max(Self::MIN_INDEX_SLAB_CAP);
        self.compact_slabs_with_min_capacity(device, queue, self.vertex_alloc.capacity(), new_cap);
        self.index_alloc
            .try_alloc(required_indices)
            .unwrap_or_default()
    }

    /// Re-packs all live arenas tightly from offset `0` via GPU-to-GPU `copy_buffer_to_buffer`,
    /// eliminating free-list fragmentation without retaining CPU vertex copies (`AR3.1`).
    pub(crate) fn compact(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let min_v = self
            .vertex_alloc
            .live_elements()
            .next_power_of_two()
            .max(Self::MIN_VERTEX_SLAB_CAP);
        let min_i = self
            .index_alloc
            .live_elements()
            .next_power_of_two()
            .max(Self::MIN_INDEX_SLAB_CAP);
        self.compact_slabs_with_min_capacity(device, queue, min_v, min_i);
    }

    /// Triggers compaction automatically when vertex or index fragmentation crosses the threshold.
    pub(crate) fn compact_if_fragmented(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let v_frag = self.vertex_alloc.high_water() >= Self::COMPACT_MIN_HIGH_WATER
            && self.vertex_alloc.fragmentation_ratio() >= Self::COMPACT_FRAG_THRESHOLD;
        let i_frag = self.index_alloc.high_water() >= Self::COMPACT_MIN_HIGH_WATER
            && self.index_alloc.fragmentation_ratio() >= Self::COMPACT_FRAG_THRESHOLD;
        if v_frag || i_frag {
            self.compact(device, queue);
        }
    }

    fn compact_slabs_with_min_capacity(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        min_vertex_cap: usize,
        min_index_cap: usize,
    ) {
        let live_v: usize = self.arenas.values().map(|a| a.vertex_alloc.len).sum();
        let live_i: usize = self.arenas.values().map(|a| a.index_alloc.len).sum();
        let new_v_cap = live_v
            .max(min_vertex_cap)
            .next_power_of_two()
            .max(Self::MIN_VERTEX_SLAB_CAP);
        let new_i_cap = live_i
            .max(min_index_cap)
            .next_power_of_two()
            .max(Self::MIN_INDEX_SLAB_CAP);

        let studio_stride = std::mem::size_of::<StudioVertex3D>() as u64;
        let struct_stride = std::mem::size_of::<StructuralVertex>() as u64;
        let index_stride = std::mem::size_of::<u32>() as u64;

        let new_studio_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tessel-group-arena-slab-studio-vb"),
            size: (new_v_cap as u64) * studio_stride,
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let new_structural_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tessel-group-arena-slab-structural-vb"),
            size: (new_v_cap as u64) * struct_stride,
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let new_index_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tessel-group-arena-slab-ib"),
            size: (new_i_cap as u64) * index_stride,
            usage: wgpu::BufferUsages::INDEX
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });

        let had_existing =
            self.studio_vb.is_some() && self.structural_vb.is_some() && self.index_buffer.is_some();

        let mut v_cursor = 0usize;
        let mut i_cursor = 0usize;
        if had_existing && (live_v > 0 || live_i > 0) {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("tessel-group-arena-slab-compact-encoder"),
            });
            if let (Some(old_studio), Some(old_struct), Some(old_ib)) = (
                self.studio_vb.as_ref(),
                self.structural_vb.as_ref(),
                self.index_buffer.as_ref(),
            ) {
                for arena in self.arenas.values_mut() {
                    if arena.vertex_alloc.len > 0 {
                        let vlen = arena.vertex_alloc.len as u64;
                        let old_off = arena.vertex_alloc.offset as u64;
                        let new_off = v_cursor as u64;
                        encoder.copy_buffer_to_buffer(
                            old_studio,
                            old_off * studio_stride,
                            &new_studio_vb,
                            new_off * studio_stride,
                            vlen * studio_stride,
                        );
                        encoder.copy_buffer_to_buffer(
                            old_struct,
                            old_off * struct_stride,
                            &new_structural_vb,
                            new_off * struct_stride,
                            vlen * struct_stride,
                        );
                        arena.vertex_alloc.offset = v_cursor;
                        v_cursor += arena.vertex_alloc.len;
                    }
                    if arena.index_alloc.len > 0 {
                        let ilen = arena.index_alloc.len as u64;
                        let old_off = arena.index_alloc.offset as u64;
                        let new_off = i_cursor as u64;
                        encoder.copy_buffer_to_buffer(
                            old_ib,
                            old_off * index_stride,
                            &new_index_buf,
                            new_off * index_stride,
                            ilen * index_stride,
                        );
                        arena.index_alloc.offset = i_cursor;
                        i_cursor += arena.index_alloc.len;
                    }
                }
            }
            queue.submit(Some(encoder.finish()));
            self.compaction_count = self.compaction_count.saturating_add(1);
        }

        self.studio_vb = Some(new_studio_vb);
        self.structural_vb = Some(new_structural_vb);
        self.index_buffer = Some(new_index_buf);
        self.vertex_alloc.reset_packed(new_v_cap, v_cursor);
        self.index_alloc.reset_packed(new_i_cap, i_cursor);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upload_group(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: GroupArenaKey,
        geometry_fingerprint: u64,
        studio_vertices: &[StudioVertex3D],
        structural_vertices: &[StructuralVertex],
        indices: &[u32],
        sub_draws: Vec<ArenaSubDraw>,
        world_aabb: ([f32; 3], [f32; 3]),
    ) {
        // Return any previous sub-allocated slices before re-allocating.
        if let Some(prev) = self.arenas.get_mut(&key) {
            self.vertex_alloc.free(prev.vertex_alloc);
            self.index_alloc.free(prev.index_alloc);
            prev.vertex_alloc = SlabAllocation::default();
            prev.index_alloc = SlabAllocation::default();
        }

        if studio_vertices.is_empty() || structural_vertices.is_empty() || indices.is_empty() {
            let arena = self.arenas.entry(key).or_insert_with(GroupGpuArena::new);
            arena.geometry_fingerprint = geometry_fingerprint;
            arena.sub_draws.clear();
            arena.world_aabb = world_aabb;
            return;
        }

        let vcount = studio_vertices.len().min(structural_vertices.len());
        let icount = indices.len();
        let v_alloc = self.ensure_vertex_capacity(device, queue, vcount);
        let i_alloc = self.ensure_index_capacity(device, queue, icount);

        if let Some(vb) = &self.studio_vb {
            let offset_bytes = (v_alloc.offset * std::mem::size_of::<StudioVertex3D>()) as u64;
            queue.write_buffer(
                vb,
                offset_bytes,
                bytemuck::cast_slice(&studio_vertices[..vcount]),
            );
        }
        if let Some(svb) = &self.structural_vb {
            let offset_bytes = (v_alloc.offset * std::mem::size_of::<StructuralVertex>()) as u64;
            queue.write_buffer(
                svb,
                offset_bytes,
                bytemuck::cast_slice(&structural_vertices[..vcount]),
            );
        }
        if let Some(ib) = &self.index_buffer {
            let offset_bytes = (i_alloc.offset * std::mem::size_of::<u32>()) as u64;
            queue.write_buffer(ib, offset_bytes, bytemuck::cast_slice(indices));
        }

        let arena = self.arenas.entry(key).or_insert_with(GroupGpuArena::new);
        arena.geometry_fingerprint = geometry_fingerprint;
        arena.vertex_alloc = v_alloc;
        arena.index_alloc = i_alloc;
        arena.sub_draws = sub_draws;
        arena.world_aabb = world_aabb;
        self.upload_count = self.upload_count.saturating_add(1);
    }

    /// Evicts arenas whose group is no longer present in the scene, freeing their slab spans and
    /// compacting VRAM if fragmentation crosses the threshold (`AR3.1`).
    pub(crate) fn retain_groups(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        live_keys: &HashSet<GroupArenaKey>,
    ) -> bool {
        let mut removed = false;
        let stale: Vec<GroupArenaKey> = self
            .arenas
            .keys()
            .filter(|k| !live_keys.contains(*k))
            .cloned()
            .collect();
        for key in stale {
            if let Some(arena) = self.arenas.remove(&key) {
                self.vertex_alloc.free(arena.vertex_alloc);
                self.index_alloc.free(arena.index_alloc);
                removed = true;
            }
        }
        if removed {
            self.compact_if_fragmented(device, queue);
        }
        removed
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&GroupArenaKey, &GroupGpuArena)> {
        self.arenas.iter()
    }

    pub(crate) fn has_any_draws(&self) -> bool {
        self.arenas.values().any(GroupGpuArena::has_draws)
    }
}

/// Pre-allocated per-frame indirect command pool supporting hardware `multi_draw_indexed_indirect`
/// when available and seamless `draw_indexed_indirect` / `draw_indexed` fallback (`AR3.1`).
pub(crate) struct IndirectDrawPool {
    buffer: wgpu::Buffer,
    capacity: usize,
    cursor: Cell<usize>,
    supports_multi_draw: bool,
    supports_first_instance: bool,
    multi_draw_batch_count: Cell<u64>,
    indirect_draw_count: Cell<u64>,
}

impl IndirectDrawPool {
    const INITIAL_CAPACITY: usize = 1024;

    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let features = device.features();
        let supports_multi_draw = features.contains(wgpu::Features::MULTI_DRAW_INDIRECT);
        let supports_first_instance = features.contains(wgpu::Features::INDIRECT_FIRST_INSTANCE);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tessel-indirect-draw-args-buf"),
            size: (Self::INITIAL_CAPACITY * std::mem::size_of::<DrawIndexedIndirectArgs>()) as u64,
            usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            capacity: Self::INITIAL_CAPACITY,
            cursor: Cell::new(0),
            supports_multi_draw,
            supports_first_instance,
            multi_draw_batch_count: Cell::new(0),
            indirect_draw_count: Cell::new(0),
        }
    }

    pub(crate) const fn supports_multi_draw(&self) -> bool {
        self.supports_multi_draw && self.supports_first_instance
    }

    pub(crate) fn multi_draw_batch_count(&self) -> u64 {
        self.multi_draw_batch_count.get()
    }

    pub(crate) fn indirect_draw_count(&self) -> u64 {
        self.indirect_draw_count.get()
    }

    /// Grows indirect command capacity during `sync_scene` (`&mut self`) so `render(&self)` never
    /// reallocates mid-encoder.
    pub(crate) fn ensure_capacity(&mut self, device: &wgpu::Device, needed_slots: usize) {
        let target = needed_slots.max(Self::INITIAL_CAPACITY);
        if target <= self.capacity {
            return;
        }
        let new_cap = target.next_power_of_two();
        self.buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tessel-indirect-draw-args-buf"),
            size: (new_cap * std::mem::size_of::<DrawIndexedIndirectArgs>()) as u64,
            usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.capacity = new_cap;
    }

    /// Resets the per-frame bump write cursor at the start of each render frame.
    pub(crate) fn begin_frame(&self) {
        self.cursor.set(0);
    }

    /// Emits `cmds` against currently bound unified slab vertex/index buffers:
    /// - Uses a single `multi_draw_indexed_indirect` call when hardware supports both
    ///   `MULTI_DRAW_INDIRECT` and `INDIRECT_FIRST_INSTANCE` (or all `first_instance == 0`).
    /// - Uses `draw_indexed_indirect` when `INDIRECT_FIRST_INSTANCE` (or `first_instance == 0`).
    /// - Falls back transparently to `draw_indexed` when restricted adapters disallow non-zero
    ///   indirect `first_instance` or when bump capacity is exhausted.
    ///
    /// Returns `(draw_calls_issued, total_instances_drawn)`.
    pub(crate) fn submit_batch<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        cmds: &[DrawIndexedIndirectArgs],
    ) -> (u64, u64) {
        if cmds.is_empty() {
            return (0, 0);
        }
        let total_instances: u64 = cmds.iter().map(|c| u64::from(c.instance_count)).sum();
        let all_zero_first_instance = cmds.iter().all(|c| c.first_instance == 0);
        let can_indirect = self.supports_first_instance || all_zero_first_instance;
        let start_slot = self.cursor.get();
        let end_slot = start_slot.saturating_add(cmds.len());

        if can_indirect && end_slot <= self.capacity {
            let stride = std::mem::size_of::<DrawIndexedIndirectArgs>() as u64;
            let byte_offset = (start_slot as u64) * stride;
            queue.write_buffer(&self.buffer, byte_offset, bytemuck::cast_slice(cmds));
            self.cursor.set(end_slot);

            if self.supports_multi_draw {
                pass.multi_draw_indexed_indirect(&self.buffer, byte_offset, cmds.len() as u32);
                self.multi_draw_batch_count
                    .set(self.multi_draw_batch_count.get().saturating_add(1));
                self.indirect_draw_count.set(
                    self.indirect_draw_count
                        .get()
                        .saturating_add(cmds.len() as u64),
                );
                return (1, total_instances);
            }
            for i in 0..cmds.len() {
                pass.draw_indexed_indirect(&self.buffer, byte_offset + (i as u64) * stride);
            }
            self.indirect_draw_count.set(
                self.indirect_draw_count
                    .get()
                    .saturating_add(cmds.len() as u64),
            );
            return (cmds.len() as u64, total_instances);
        }

        // Fallback when `INDIRECT_FIRST_INSTANCE` is unavailable on a downlevel device.
        for cmd in cmds {
            pass.draw_indexed(
                cmd.first_index..(cmd.first_index + cmd.index_count),
                cmd.base_vertex,
                cmd.first_instance..(cmd.first_instance + cmd.instance_count),
            );
        }
        (cmds.len() as u64, total_instances)
    }
}

/// Shared GPU `ModelMatrix` storage buffer (`O2`) and `InstanceRaw` hardware instancing buffer (`B5`).
pub(crate) struct GpuTransformPool {
    model_bgl: wgpu::BindGroupLayout,
    model_buffer: wgpu::Buffer,
    model_capacity: usize,
    model_bg: wgpu::BindGroup,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    last_transforms_fp: Option<u64>,
    upload_count: u64,
}

impl GpuTransformPool {
    const INITIAL_CAPACITY: usize = 64;

    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let model_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-model-matrix-storage-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(
                        std::mem::size_of::<GpuModelMatrix>() as u64
                    ),
                },
                count: None,
            }],
        });

        let init_models = vec![GpuModelMatrix::default(); Self::INITIAL_CAPACITY];
        let model_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-model-matrix-storage-buf"),
            contents: bytemuck::cast_slice(&init_models),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let model_bg = create_model_bind_group(device, &model_bgl, &model_buffer);

        let init_instances = vec![InstanceRaw::default(); Self::INITIAL_CAPACITY];
        let instance_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-instance-raw-vb"),
            contents: bytemuck::cast_slice(&init_instances),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });

        Self {
            model_bgl,
            model_buffer,
            model_capacity: Self::INITIAL_CAPACITY,
            model_bg,
            instance_buffer,
            instance_capacity: Self::INITIAL_CAPACITY,
            last_transforms_fp: None,
            upload_count: 0,
        }
    }

    pub(crate) fn model_bgl(&self) -> &wgpu::BindGroupLayout {
        &self.model_bgl
    }

    pub(crate) fn model_bind_group(&self) -> &wgpu::BindGroup {
        &self.model_bg
    }

    pub(crate) fn instance_buffer(&self) -> &wgpu::Buffer {
        &self.instance_buffer
    }

    pub(crate) const fn upload_count(&self) -> u64 {
        self.upload_count
    }

    /// Uploads `model_matrices` and `instances` only when their byte fingerprint changes.
    /// Returns `true` if a GPU upload occurred (caller should bump `geometry_generation` for shadows).
    pub(crate) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        model_matrices: &[GpuModelMatrix],
        instances: &[InstanceRaw],
    ) -> bool {
        let identity_model = [GpuModelMatrix::default()];
        let identity_inst = [InstanceRaw::default()];
        let models_slice = if model_matrices.is_empty() {
            &identity_model[..]
        } else {
            model_matrices
        };
        let inst_slice = if instances.is_empty() {
            &identity_inst[..]
        } else {
            instances
        };

        let fp = hash_transform_slices(models_slice, inst_slice);
        if self.last_transforms_fp == Some(fp) {
            return false;
        }
        self.last_transforms_fp = Some(fp);

        if models_slice.len() > self.model_capacity {
            let new_cap = models_slice
                .len()
                .next_power_of_two()
                .max(Self::INITIAL_CAPACITY);
            let byte_size =
                (new_cap * std::mem::size_of::<GpuModelMatrix>()) as wgpu::BufferAddress;
            self.model_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tessel-model-matrix-storage-buf"),
                size: byte_size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.model_capacity = new_cap;
            self.model_bg = create_model_bind_group(device, &self.model_bgl, &self.model_buffer);
        }

        if inst_slice.len() > self.instance_capacity {
            let new_cap = inst_slice
                .len()
                .next_power_of_two()
                .max(Self::INITIAL_CAPACITY);
            let byte_size = (new_cap * std::mem::size_of::<InstanceRaw>()) as wgpu::BufferAddress;
            self.instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tessel-instance-raw-vb"),
                size: byte_size,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instance_capacity = new_cap;
        }

        queue.write_buffer(&self.model_buffer, 0, bytemuck::cast_slice(models_slice));
        queue.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(inst_slice));
        self.upload_count = self.upload_count.saturating_add(1);
        true
    }
}

fn create_model_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-model-matrix-storage-bg"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    })
}

fn fnv1a_bytes(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

fn hash_transform_slices(models: &[GpuModelMatrix], instances: &[InstanceRaw]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    h = fnv1a_bytes(h, &(models.len() as u64).to_le_bytes());
    h = fnv1a_bytes(h, bytemuck::cast_slice(models));
    h = fnv1a_bytes(h, &(instances.len() as u64).to_le_bytes());
    h = fnv1a_bytes(h, bytemuck::cast_slice(instances));
    h
}

/// Transforms a local-space AABB `(min, max)` into world space in O(1) without touching vertices.
pub(crate) fn transform_aabb(
    mat: glam::Mat4,
    bounds: ([f32; 3], [f32; 3]),
) -> ([f32; 3], [f32; 3]) {
    let (lmin, lmax) = bounds;
    if !lmin.iter().all(|v| v.is_finite())
        || !lmax.iter().all(|v| v.is_finite())
        || lmin[0] > lmax[0]
        || lmin[1] > lmax[1]
        || lmin[2] > lmax[2]
    {
        return ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    }
    let mut wmin = [f32::INFINITY; 3];
    let mut wmax = [f32::NEG_INFINITY; 3];
    for ix in 0..2 {
        let x = if ix == 0 { lmin[0] } else { lmax[0] };
        for iy in 0..2 {
            let y = if iy == 0 { lmin[1] } else { lmax[1] };
            for iz in 0..2 {
                let z = if iz == 0 { lmin[2] } else { lmax[2] };
                let p = mat.transform_point3(glam::Vec3::new(x, y, z));
                if p.is_finite() {
                    wmin[0] = wmin[0].min(p.x);
                    wmin[1] = wmin[1].min(p.y);
                    wmin[2] = wmin[2].min(p.z);
                    wmax[0] = wmax[0].max(p.x);
                    wmax[1] = wmax[1].max(p.y);
                    wmax[2] = wmax[2].max(p.z);
                }
            }
        }
    }
    (wmin, wmax)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mf4b_transform_aabb_handles_translation_rotation_scale_and_empty_bounds() {
        let empty = transform_aabb(
            glam::Mat4::from_translation(glam::Vec3::new(5.0, 0.0, 0.0)),
            ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]),
        );
        assert!(empty.0[0].is_infinite() && empty.1[0].is_infinite());

        let m = glam::Mat4::from_scale_rotation_translation(
            glam::Vec3::new(2.0, 3.0, 4.0),
            glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            glam::Vec3::new(10.0, 5.0, -2.0),
        );
        let (wmin, wmax) = transform_aabb(m, ([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]));
        // X scaled by 2 -> rotated to -Z; Z scaled by 4 -> rotated to +X.
        assert!((wmin[0] - 10.0).abs() < 1e-4);
        assert!((wmax[0] - 14.0).abs() < 1e-4);
        assert!((wmin[1] - 5.0).abs() < 1e-4);
        assert!((wmax[1] - 8.0).abs() < 1e-4);
        assert!((wmin[2] - (-4.0)).abs() < 1e-4);
        assert!((wmax[2] - (-2.0)).abs() < 1e-4);
    }

    #[test]
    fn mf4b_hash_transform_slices_changes_on_model_or_instance_edit() {
        let m0 = [GpuModelMatrix::default()];
        let i0 = [InstanceRaw::identity_with_model(0, [1.0, 1.0, 1.0, 1.0])];
        let h0 = hash_transform_slices(&m0, &i0);

        let m1 = [GpuModelMatrix::from_mat4(glam::Mat4::from_translation(
            glam::Vec3::new(1.0, 0.0, 0.0),
        ))];
        assert_ne!(hash_transform_slices(&m1, &i0), h0);

        let i1 = [InstanceRaw::identity_with_model(0, [1.2, 1.0, 1.0, 1.0])];
        assert_ne!(hash_transform_slices(&m0, &i1), h0);
    }

    #[test]
    fn ar3_1_slab_allocator_suballocates_coalesces_free_blocks_and_tracks_fragmentation() {
        let mut alloc = SlabAllocator::new(256);
        let a = alloc.try_alloc(64).unwrap();
        let b = alloc.try_alloc(64).unwrap();
        let c = alloc.try_alloc(64).unwrap();
        assert_eq!((a.offset, b.offset, c.offset), (0, 64, 128));
        assert_eq!(alloc.fragmentation_ratio(), 0.0);

        // Free A and B -> adjacent spans coalesce into [0..128) while C pins high_water at 192.
        alloc.free(a);
        alloc.free(b);
        assert_eq!(alloc.live_elements(), 64);
        assert_eq!(alloc.high_water(), 192);
        assert!((alloc.fragmentation_ratio() - (128.0 / 192.0)).abs() < 1e-4);

        // A 100-element allocation reuses the coalesced [0..128) hole cleanly without growing high_water.
        let d = alloc.try_alloc(100).unwrap();
        assert_eq!(d.offset, 0);
        assert_eq!(alloc.high_water(), 192);

        // Freeing C trims high_water back down to 100 (trailing free space reclaimed!).
        alloc.free(c);
        assert_eq!(alloc.high_water(), 100);
        assert_eq!(alloc.fragmentation_ratio(), 0.0);
    }

    #[test]
    fn ar3_1_draw_indexed_indirect_args_matches_wgpu_20_byte_layout() {
        assert_eq!(std::mem::size_of::<DrawIndexedIndirectArgs>(), 20);
    }
}
