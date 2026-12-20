//! GPU Compute Linear Blend Skinning (`AR3.1`).
//!
//! Uploads rest-pose vertices and 4-bone weights once per rigged mesh/chunk, then deforms them on
//! the GPU every animation frame into persistent `StudioVertex3D` (44B) and `StructuralVertex`
//! (24B) vertex buffers with zero CPU vertex re-upload.

use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};

use bytemuck::{Pod, Zeroable};
use tessel_core::VertexSkinWeights;
use wgpu::util::DeviceExt;

use crate::vertex::{finite_or, pack_rgba_unorm8, StructuralVertex, StudioVertex3D};

const GPU_SKINNING_WGSL: &str = include_str!("../../../assets/shaders/gpu_skinning.wgsl");

/// Rest-pose GPU skinning input vertex matching `GpuRestSkinVertex` in `gpu_skinning.wgsl` (112 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuRestSkinVertex {
    pub pos_ao: [f32; 4],
    pub norm_pad: [f32; 4],
    pub tangent: [f32; 4],
    pub outline_pad: [f32; 4],
    pub uvs: [f32; 4],
    pub vcol_joints: [u32; 4],
    pub weights: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<GpuRestSkinVertex>() == 112);

impl GpuRestSkinVertex {
    /// Packs rest-pose geometry attributes and 4-bone skin weights into a 16-byte aligned GPU struct.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        position: [f32; 3],
        normal: [f32; 3],
        palette_uv: [f32; 2],
        ao: f32,
        tangent: [f32; 4],
        outline_normal: [f32; 3],
        surface_uv: [f32; 2],
        vertex_color: [f32; 4],
        skin: VertexSkinWeights,
    ) -> Self {
        let vcol_packed = u32::from_le_bytes(pack_rgba_unorm8(vertex_color));
        let j01 = u32::from(skin.joints[0]) | (u32::from(skin.joints[1]) << 16);
        let j23 = u32::from(skin.joints[2]) | (u32::from(skin.joints[3]) << 16);
        let weights = [
            finite_or(skin.weights[0], 0.0).max(0.0),
            finite_or(skin.weights[1], 0.0).max(0.0),
            finite_or(skin.weights[2], 0.0).max(0.0),
            finite_or(skin.weights[3], 0.0).max(0.0),
        ];
        let nx = finite_or(normal[0], 0.0);
        let ny = finite_or(normal[1], 1.0);
        let nz = finite_or(normal[2], 0.0);
        Self {
            pos_ao: [
                finite_or(position[0], 0.0),
                finite_or(position[1], 0.0),
                finite_or(position[2], 0.0),
                finite_or(ao, 1.0).clamp(0.0, 1.0),
            ],
            norm_pad: [nx, ny, nz, 0.0],
            tangent: [
                finite_or(tangent[0], 1.0),
                finite_or(tangent[1], 0.0),
                finite_or(tangent[2], 0.0),
                if finite_or(tangent[3], 1.0) < 0.0 {
                    -1.0
                } else {
                    1.0
                },
            ],
            outline_pad: [
                finite_or(outline_normal[0], nx),
                finite_or(outline_normal[1], ny),
                finite_or(outline_normal[2], nz),
                0.0,
            ],
            uvs: [palette_uv[0], palette_uv[1], surface_uv[0], surface_uv[1]],
            vcol_joints: [vcol_packed, j01, j23, 0],
            weights,
        }
    }
}

/// Per-mesh uniform for `gpu_skinning.wgsl` (144 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuSkinMeshUniform {
    pub node_mat: [[f32; 4]; 4],
    pub normal_mat: [[f32; 4]; 4],
    /// `[vertex_count, bone_count, clay_tint_unorm8x4, structural_flags]`
    pub skin_info: [u32; 4],
}

const _: () = assert!(std::mem::size_of::<GpuSkinMeshUniform>() == 144);

/// Computes a tight conservative world-space AABB for a GPU-skinned mesh in O(used_bones) on CPU
/// without touching any vertex buffers (`AR3.1`).
pub(crate) fn compute_skinned_world_aabb(
    local_bounds: ([f32; 3], [f32; 3]),
    node_mat: glam::Mat4,
    used_bones: &[u16],
    skin_mats: &[glam::Mat4],
) -> ([f32; 3], [f32; 3]) {
    let (lmin, lmax) = local_bounds;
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
    let mut include_bounds = |mat: glam::Mat4| {
        let (bmin, bmax) = crate::arena::transform_aabb(mat, local_bounds);
        for axis in 0..3 {
            wmin[axis] = wmin[axis].min(bmin[axis]);
            wmax[axis] = wmax[axis].max(bmax[axis]);
        }
    };
    let mut any_bone = false;
    for &b in used_bones {
        if let Some(&skin_mat) = skin_mats.get(usize::from(b)) {
            include_bounds(skin_mat * node_mat);
            any_bone = true;
        }
    }
    if !any_bone {
        include_bounds(node_mat);
    }
    (wmin, wmax)
}

struct GpuSkinnedMeshEntry {
    rest_fingerprint: u64,
    vertex_count: u32,
    clay_tint_u32: u32,
    structural_flags: u32,
    last_uniform_fp: u64,
    _rest_vb: wgpu::Buffer,
    uniform_buffer: wgpu::Buffer,
    studio_vb: wgpu::Buffer,
    structural_vb: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// Manages GPU compute skinning pipelines, shared bone matrix palette buffer, and persistent
/// per-mesh output vertex buffers (`AR3.1`).
pub(crate) struct GpuSkinningPool {
    pipeline: wgpu::ComputePipeline,
    bone_bgl: wgpu::BindGroupLayout,
    mesh_bgl: wgpu::BindGroupLayout,
    bone_buffer: wgpu::Buffer,
    bone_capacity: usize,
    bone_count: u32,
    bone_bg: wgpu::BindGroup,
    last_bones_fp: Option<u64>,
    entries: BTreeMap<u64, GpuSkinnedMeshEntry>,
    pose_generation: u64,
    dispatched_generation: Cell<u64>,
    dispatch_count: Cell<u64>,
    rest_upload_count: u64,
}

impl GpuSkinningPool {
    const INITIAL_BONE_CAPACITY: usize = 64;

    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-gpu-skinning-shader"),
            source: wgpu::ShaderSource::Wgsl(GPU_SKINNING_WGSL.into()),
        });

        let bone_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-gpu-skinning-bone-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(64),
                },
                count: None,
            }],
        });

        let mesh_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-gpu-skinning-mesh-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<
                            GpuSkinMeshUniform,
                        >() as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<GpuRestSkinVertex>() as u64,
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(4),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(4),
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tessel-gpu-skinning-pipeline-layout"),
            bind_group_layouts: &[&bone_bgl, &mesh_bgl],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("tessel-gpu-skinning-pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("cs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });

        let init_bones = vec![glam::Mat4::IDENTITY.to_cols_array_2d(); Self::INITIAL_BONE_CAPACITY];
        let bone_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-gpu-skinning-bones-ssbo"),
            contents: bytemuck::cast_slice(&init_bones),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let bone_bg = create_bone_bg(device, &bone_bgl, &bone_buffer);

        Self {
            pipeline,
            bone_bgl,
            mesh_bgl,
            bone_buffer,
            bone_capacity: Self::INITIAL_BONE_CAPACITY,
            bone_count: 1,
            bone_bg,
            last_bones_fp: None,
            entries: BTreeMap::new(),
            pose_generation: 0,
            dispatched_generation: Cell::new(0),
            dispatch_count: Cell::new(0),
            rest_upload_count: 0,
        }
    }

    pub(crate) const fn pose_generation(&self) -> u64 {
        self.pose_generation
    }

    pub(crate) fn dispatch_count(&self) -> u64 {
        self.dispatch_count.get()
    }

    pub(crate) const fn rest_upload_count(&self) -> u64 {
        self.rest_upload_count
    }

    pub(crate) fn has_mesh_with_fingerprint(&self, cache_id: u64, rest_fp: u64) -> bool {
        self.entries
            .get(&cache_id)
            .is_some_and(|e| e.rest_fingerprint == rest_fp)
    }

    /// Uploads the active skeleton skin matrices once per pose change (O(bones), ~4 KB for 64 bones).
    pub(crate) fn upload_bone_matrices(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        skin_mats: &[glam::Mat4],
    ) {
        let identity = [glam::Mat4::IDENTITY];
        let mats = if skin_mats.is_empty() {
            &identity[..]
        } else {
            skin_mats
        };
        let raw_mats: Vec<[[f32; 4]; 4]> = mats.iter().map(glam::Mat4::to_cols_array_2d).collect();
        let fp = hash_bytes(bytemuck::cast_slice(&raw_mats));
        if self.last_bones_fp == Some(fp) {
            return;
        }
        self.last_bones_fp = Some(fp);
        self.bone_count = raw_mats.len() as u32;

        if raw_mats.len() > self.bone_capacity {
            let new_cap = raw_mats
                .len()
                .next_power_of_two()
                .max(Self::INITIAL_BONE_CAPACITY);
            self.bone_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tessel-gpu-skinning-bones-ssbo"),
                size: (new_cap * 64) as wgpu::BufferAddress,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.bone_capacity = new_cap;
            self.bone_bg = create_bone_bg(device, &self.bone_bgl, &self.bone_buffer);
        }
        queue.write_buffer(&self.bone_buffer, 0, bytemuck::cast_slice(&raw_mats));
        self.pose_generation = self.pose_generation.saturating_add(1);
    }

    /// Registers or updates a GPU-skinned mesh. When `rest_fingerprint` matches an existing entry,
    /// skips vertex buffer creation/upload completely and updates only the 144-byte mesh uniform.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upsert_mesh(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache_id: u64,
        rest_fingerprint: u64,
        rest_vertices: Option<&[GpuRestSkinVertex]>,
        node_mat: glam::Mat4,
        normal_mat: glam::Mat4,
        clay_tint: [u8; 4],
        structural_flags: u32,
    ) -> Option<(wgpu::Buffer, wgpu::Buffer)> {
        let clay_tint_u32 = u32::from_le_bytes(clay_tint);
        if let Some(entry) = self.entries.get_mut(&cache_id) {
            if entry.rest_fingerprint == rest_fingerprint {
                let uniform = GpuSkinMeshUniform {
                    node_mat: node_mat.to_cols_array_2d(),
                    normal_mat: normal_mat.to_cols_array_2d(),
                    skin_info: [
                        entry.vertex_count,
                        self.bone_count,
                        clay_tint_u32,
                        structural_flags,
                    ],
                };
                let ufp = hash_bytes(bytemuck::bytes_of(&uniform));
                if entry.last_uniform_fp != ufp {
                    entry.last_uniform_fp = ufp;
                    entry.clay_tint_u32 = clay_tint_u32;
                    entry.structural_flags = structural_flags;
                    queue.write_buffer(&entry.uniform_buffer, 0, bytemuck::bytes_of(&uniform));
                    self.pose_generation = self.pose_generation.saturating_add(1);
                }
                return Some((entry.studio_vb.clone(), entry.structural_vb.clone()));
            }
        }

        let verts = rest_vertices?;
        if verts.is_empty() {
            self.entries.remove(&cache_id);
            return None;
        }
        let vertex_count = verts.len() as u32;
        let rest_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-gpu-skinning-rest-vb"),
            contents: bytemuck::cast_slice(verts),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let studio_bytes = (verts.len() * std::mem::size_of::<StudioVertex3D>()) as u64;
        let structural_bytes = (verts.len() * std::mem::size_of::<StructuralVertex>()) as u64;
        let studio_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tessel-gpu-skinning-out-studio-vb"),
            size: studio_bytes.max(44),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let structural_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tessel-gpu-skinning-out-structural-vb"),
            size: structural_bytes.max(24),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let uniform = GpuSkinMeshUniform {
            node_mat: node_mat.to_cols_array_2d(),
            normal_mat: normal_mat.to_cols_array_2d(),
            skin_info: [
                vertex_count,
                self.bone_count,
                clay_tint_u32,
                structural_flags,
            ],
        };
        let uniform_fp = hash_bytes(bytemuck::bytes_of(&uniform));
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-gpu-skinning-mesh-uniform"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-gpu-skinning-mesh-bg"),
            layout: &self.mesh_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: rest_vb.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: studio_vb.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: structural_vb.as_entire_binding(),
                },
            ],
        });
        let result = (studio_vb.clone(), structural_vb.clone());
        self.entries.insert(
            cache_id,
            GpuSkinnedMeshEntry {
                rest_fingerprint,
                vertex_count,
                clay_tint_u32,
                structural_flags,
                last_uniform_fp: uniform_fp,
                _rest_vb: rest_vb,
                uniform_buffer,
                studio_vb,
                structural_vb,
                bind_group,
            },
        );
        self.rest_upload_count = self.rest_upload_count.saturating_add(1);
        self.pose_generation = self.pose_generation.saturating_add(1);
        Some(result)
    }

    /// Evicts stale GPU-skinned mesh entries no longer referenced in the scene.
    pub(crate) fn retain_ids(&mut self, live_ids: &HashSet<u64>) {
        self.entries.retain(|id, _| live_ids.contains(id));
    }

    /// Dispatches GPU compute skinning for all active rigged meshes whenever the pose or mesh set
    /// advanced since the last dispatch.
    pub(crate) fn dispatch_if_needed(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.entries.is_empty() || self.dispatched_generation.get() == self.pose_generation {
            return;
        }
        self.dispatched_generation.set(self.pose_generation);
        let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("tessel-gpu-skinning-compute-pass"),
            timestamp_writes: None,
        });
        cpass.set_pipeline(&self.pipeline);
        cpass.set_bind_group(0, &self.bone_bg, &[]);
        for entry in self.entries.values() {
            if entry.vertex_count == 0 {
                continue;
            }
            cpass.set_bind_group(1, &entry.bind_group, &[]);
            let groups = entry.vertex_count.div_ceil(64);
            cpass.dispatch_workgroups(groups, 1, 1);
            self.dispatch_count
                .set(self.dispatch_count.get().saturating_add(1));
        }
    }
}

fn create_bone_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-gpu-skinning-bone-bg"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    })
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ar3_1_gpu_skinning_struct_layouts_and_bounds_computation() {
        assert_eq!(std::mem::size_of::<GpuRestSkinVertex>(), 112);
        assert_eq!(std::mem::size_of::<GpuRestSkinVertex>() % 16, 0);
        assert_eq!(std::mem::size_of::<GpuSkinMeshUniform>(), 144);
        assert_eq!(std::mem::size_of::<GpuSkinMeshUniform>() % 16, 0);

        let local = ([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5]);
        let mats = vec![
            glam::Mat4::from_translation(glam::Vec3::new(3.0, 0.0, 0.0)),
            glam::Mat4::from_translation(glam::Vec3::new(-2.0, 4.0, 1.0)),
        ];
        let (wmin, wmax) = compute_skinned_world_aabb(local, glam::Mat4::IDENTITY, &[0, 1], &mats);
        assert!((wmin[0] - (-2.5)).abs() < 1e-4);
        assert!((wmax[0] - 3.5).abs() < 1e-4);
        assert!((wmax[1] - 5.0).abs() < 1e-4);
        assert!((wmax[2] - 1.5).abs() < 1e-4);
    }

    #[test]
    fn d14_02_rest_skin_vertex_sanitizes_outline_normal_when_both_normals_are_nan() {
        let v = GpuRestSkinVertex::new(
            [0.0, 0.0, 0.0],
            [f32::NAN, f32::NAN, f32::NAN],
            [0.0, 0.0],
            1.0,
            [1.0, 0.0, 0.0, 1.0],
            [f32::NAN, f32::INFINITY, f32::NEG_INFINITY],
            [0.0, 0.0],
            [1.0, 1.0, 1.0, 1.0],
            VertexSkinWeights {
                joints: [0; 4],
                weights: [1.0, 0.0, 0.0, 0.0],
            },
        );
        assert_eq!(v.norm_pad, [0.0, 1.0, 0.0, 0.0]);
        assert_eq!(v.outline_pad, [0.0, 1.0, 0.0, 0.0]);
        assert!(v.outline_pad.iter().all(|c| c.is_finite()));
    }
}
