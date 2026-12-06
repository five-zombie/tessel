//! Per-group local-space GPU vertex arenas (`O1`), GPU `ModelMatrix` storage buffer (`O2`),
//! and hardware GPU instancing buffer pool (`B5`).

use std::collections::{BTreeMap, HashSet};

use tessel_core::NodeId;
use wgpu::util::DeviceExt;

use crate::vertex::{GpuModelMatrix, InstanceRaw, StructuralVertex, StudioVertex3D};

/// Deterministic key partitioning static opaque geometry into isolated per-group GPU arenas (`O1`).
///
/// Editing geometry inside one group only re-uploads that group's local vertex/index buffers,
/// leaving all untouched sibling groups resident in VRAM.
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

/// Isolated local-space GPU vertex/index arena owned by a single modular group or root bucket (`O1`).
pub(crate) struct GroupGpuArena {
    geometry_fingerprint: u64,
    studio_vb: Option<wgpu::Buffer>,
    studio_vb_cap: usize,
    structural_vb: Option<wgpu::Buffer>,
    structural_vb_cap: usize,
    index_buffer: Option<wgpu::Buffer>,
    index_cap: usize,
    sub_draws: Vec<ArenaSubDraw>,
    world_aabb: ([f32; 3], [f32; 3]),
}

impl GroupGpuArena {
    pub(crate) fn new() -> Self {
        Self {
            geometry_fingerprint: 0,
            studio_vb: None,
            studio_vb_cap: 0,
            structural_vb: None,
            structural_vb_cap: 0,
            index_buffer: None,
            index_cap: 0,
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

    pub(crate) const fn matches_geometry(&self, fingerprint: u64) -> bool {
        self.studio_vb.is_some()
            && self.structural_vb.is_some()
            && self.index_buffer.is_some()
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

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upload_geometry(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        geometry_fingerprint: u64,
        studio_vertices: &[StudioVertex3D],
        structural_vertices: &[StructuralVertex],
        indices: &[u32],
        sub_draws: Vec<ArenaSubDraw>,
        world_aabb: ([f32; 3], [f32; 3]),
    ) {
        self.geometry_fingerprint = geometry_fingerprint;
        self.sub_draws = sub_draws;
        self.world_aabb = world_aabb;

        if studio_vertices.is_empty() || structural_vertices.is_empty() || indices.is_empty() {
            self.sub_draws.clear();
            return;
        }

        if studio_vertices.len() > self.studio_vb_cap || self.studio_vb.is_none() {
            let new_cap = studio_vertices.len().next_power_of_two().max(256);
            let byte_size =
                (new_cap * std::mem::size_of::<StudioVertex3D>()) as wgpu::BufferAddress;
            self.studio_vb = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tessel-group-arena-studio-vb"),
                size: byte_size,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.studio_vb_cap = new_cap;
        }

        if structural_vertices.len() > self.structural_vb_cap || self.structural_vb.is_none() {
            let new_cap = structural_vertices.len().next_power_of_two().max(256);
            let byte_size =
                (new_cap * std::mem::size_of::<StructuralVertex>()) as wgpu::BufferAddress;
            self.structural_vb = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tessel-group-arena-structural-vb"),
                size: byte_size,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.structural_vb_cap = new_cap;
        }

        if indices.len() > self.index_cap || self.index_buffer.is_none() {
            let new_cap = indices.len().next_power_of_two().max(512);
            let byte_size = (new_cap * std::mem::size_of::<u32>()) as wgpu::BufferAddress;
            self.index_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tessel-group-arena-ib"),
                size: byte_size,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.index_cap = new_cap;
        }

        if let Some(vb) = &self.studio_vb {
            queue.write_buffer(vb, 0, bytemuck::cast_slice(studio_vertices));
        }
        if let Some(svb) = &self.structural_vb {
            queue.write_buffer(svb, 0, bytemuck::cast_slice(structural_vertices));
        }
        if let Some(ib) = &self.index_buffer {
            queue.write_buffer(ib, 0, bytemuck::cast_slice(indices));
        }
    }

    pub(crate) fn studio_buffers(&self) -> Option<(&wgpu::Buffer, &wgpu::Buffer)> {
        Some((self.studio_vb.as_ref()?, self.index_buffer.as_ref()?))
    }

    pub(crate) fn structural_buffers(&self) -> Option<(&wgpu::Buffer, &wgpu::Buffer)> {
        Some((self.structural_vb.as_ref()?, self.index_buffer.as_ref()?))
    }

    pub(crate) fn sub_draws(&self) -> &[ArenaSubDraw] {
        &self.sub_draws
    }

    pub(crate) fn has_draws(&self) -> bool {
        !self.sub_draws.is_empty()
    }
}

/// Manages all per-group GPU arenas (`O1`) in deterministic key order.
pub(crate) struct GroupArenaPool {
    arenas: BTreeMap<GroupArenaKey, GroupGpuArena>,
    upload_count: u64,
}

impl GroupArenaPool {
    pub(crate) fn new() -> Self {
        Self {
            arenas: BTreeMap::new(),
            upload_count: 0,
        }
    }

    pub(crate) const fn upload_count(&self) -> u64 {
        self.upload_count
    }

    pub(crate) fn len(&self) -> usize {
        self.arenas.len()
    }

    pub(crate) fn clear(&mut self) {
        self.arenas.clear();
    }

    pub(crate) fn matches_geometry(&self, key: &GroupArenaKey, fingerprint: u64) -> bool {
        self.arenas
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
        let arena = self.arenas.entry(key).or_insert_with(GroupGpuArena::new);
        arena.upload_geometry(
            device,
            queue,
            geometry_fingerprint,
            studio_vertices,
            structural_vertices,
            indices,
            sub_draws,
            world_aabb,
        );
        self.upload_count = self.upload_count.saturating_add(1);
    }

    /// Evicts arenas whose group is no longer present in the scene. Returns `true` if any arena was removed.
    pub(crate) fn retain_groups(&mut self, live_keys: &HashSet<GroupArenaKey>) -> bool {
        let before = self.arenas.len();
        self.arenas.retain(|k, _| live_keys.contains(k));
        self.arenas.len() != before
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&GroupArenaKey, &GroupGpuArena)> {
        self.arenas.iter()
    }

    pub(crate) fn has_any_draws(&self) -> bool {
        self.arenas.values().any(GroupGpuArena::has_draws)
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
}
