use std::collections::{BTreeMap, HashSet};

use rayon::prelude::*;
use tessel_core::voxel::greedy_mesh_chunk_split;
use tessel_core::{ChunkCoord, NodeId};

use crate::arena::{transform_aabb, GroupArenaKey};
use crate::mesh_pass::CustomMeshUpload;
use crate::skinning::{compute_skinned_world_aabb, GpuRestSkinVertex};
use crate::vertex::{
    srgb_rgb_to_linear, GpuModelMatrix, InstanceRaw, StudioVertex3D, CLAY_TINT_TRANSPARENT,
    CLAY_TINT_VOXEL, STRUCTURAL_FLAG_TRANSPARENT_DIVIDER, STRUCTURAL_FLAG_VOXEL,
};

use super::cache::{
    compute_bounds_of, compute_centroid_of, fnv1a_f32, fnv1a_step, fnv1a_u64, hash_mat4,
    hash_node_override_c2b, hash_node_skin_binding, hash_palette_rgba, make_chunk_draw_id,
    merge_bounds, resolve_node_group_meta, voxel_custom_node_override, CachedVoxelChunk,
};
use super::sync::{ArenaVoxelEntry, RigSkinEntry, Sync3DFrameState};
use super::vertex_build::fill_smooth_outline_normals_rest_skin;
use super::ViewportRenderer;

struct VoxelNodeSyncInfo<'a> {
    node_id: NodeId,
    vol: &'a tessel_core::VoxelVolume,
    node_mat: glam::Mat4,
    normal_mat: glam::Mat4,
    rest_node_mat: glam::Mat4,
    gpu_model_mat: glam::Mat4,
    is_skinned: bool,
    rig_key: Option<&'a str>,
    bone_offset: u16,
    flipped_winding: bool,
    voxel_inst_start: u32,
    needs_opaque_custom: bool,
    node_ov: tessel_core::NodeMaterialOverride,
    arena_key: GroupArenaKey,
    clay_tint: [u8; 4],
    structural_flags: u32,
    group_cast_shadow: bool,
    chunks: Vec<(ChunkCoord, u64, u64, u64, u64)>,
}

struct DirtyVoxelTask {
    node_idx: usize,
    cc: ChunkCoord,
    chunk_fp: u64,
    draw_id: u64,
    opaque_custom_draw_id: u64,
    custom_mat_fp: u64,
}

struct BuiltVoxelChunk {
    node_idx: usize,
    cc: ChunkCoord,
    chunk_fp: u64,
    draw_id: u64,
    opaque_custom_draw_id: u64,
    custom_mat_fp: u64,
    opaque_verts: Vec<StudioVertex3D>,
    opaque_rest_skin: Vec<GpuRestSkinVertex>,
    opaque_indices: Vec<u32>,
    trans_verts: Vec<StudioVertex3D>,
    trans_rest_skin: Vec<GpuRestSkinVertex>,
    trans_indices: Vec<u32>,
    used_bones: Vec<u16>,
    cbounds: ([f32; 3], [f32; 3]),
    local_translucent_centroid: [f32; 3],
}

fn voxel_palette_uv_and_color(
    scene: &tessel_core::SceneState,
    node_id: NodeId,
    palette_index: tessel_core::PaletteIndex,
    use_group_palette: bool,
) -> ([f32; 2], [f32; 4]) {
    if use_group_palette {
        let rgba = scene
            .palette_entry_for_node(node_id, palette_index)
            .map(|e| e.color)
            .unwrap_or(tessel_core::Rgba8::rgb(255, 255, 255));
        let lin = srgb_rgb_to_linear(
            [
                f32::from(rgba.r) / 255.0,
                f32::from(rgba.g) / 255.0,
                f32::from(rgba.b) / 255.0,
            ],
            [1.0, 1.0, 1.0],
        );
        (
            [0.5 / 256.0, 0.5],
            [lin[0], lin[1], lin[2], f32::from(rgba.a) / 255.0],
        )
    } else {
        (
            [(f32::from(palette_index.get()) + 0.5) / 256.0, 0.5],
            [1.0, 1.0, 1.0, 1.0],
        )
    }
}

fn pack_skinned_voxel_vertices(
    verts: Vec<tessel_core::VoxelVertex>,
    info: &VoxelNodeSyncInfo<'_>,
    scene: &tessel_core::SceneState,
    skin_solver: Option<&tessel_core::AutoSkinSolver>,
    need_outline_normals: bool,
    bones: &mut Vec<u16>,
    bounds: &mut ([f32; 3], [f32; 3]),
) -> (Vec<GpuRestSkinVertex>, [f32; 3]) {
    let use_group_palette = scene.has_group_palette_override(info.node_id);
    let mut out = Vec::with_capacity(verts.len());
    let mut sum = glam::Vec3::ZERO;
    for v in &verts {
        for axis in 0..3 {
            bounds.0[axis] = bounds.0[axis].min(v.position[axis]);
            bounds.1[axis] = bounds.1[axis].max(v.position[axis]);
        }
        sum += glam::Vec3::from_array(v.position);
        let (uv, vcol) =
            voxel_palette_uv_and_color(scene, info.node_id, v.palette_index, use_group_palette);
        let mut skin_w = if let Some(solver) = skin_solver {
            let rest_wp = info
                .rest_node_mat
                .transform_point3(glam::Vec3::from_array(v.position));
            solver.weights_for_vertex(Some(info.node_id), rest_wp)
        } else {
            tessel_core::VertexSkinWeights {
                joints: [0; 4],
                weights: [0.0; 4],
            }
        };
        for (j, w) in skin_w.joints.iter_mut().zip(skin_w.weights.iter()) {
            if *w > 1e-6 {
                *j = j.saturating_add(info.bone_offset);
                if !bones.contains(j) {
                    bones.push(*j);
                }
            }
        }
        out.push(GpuRestSkinVertex::new(
            v.position,
            v.normal,
            uv,
            v.ao,
            [1.0, 0.0, 0.0, 1.0],
            v.normal,
            [0.0, 0.0],
            vcol,
            skin_w,
        ));
    }
    if need_outline_normals {
        fill_smooth_outline_normals_rest_skin(&mut out);
    }
    let centroid = if verts.is_empty() {
        [0.0, 0.0, 0.0]
    } else {
        (sum / verts.len() as f32).to_array()
    };
    (out, centroid)
}

fn build_dirty_voxel_chunk(
    task: &DirtyVoxelTask,
    voxel_nodes_info: &[VoxelNodeSyncInfo<'_>],
    scene: &tessel_core::SceneState,
    rig_skins: &BTreeMap<Option<&str>, RigSkinEntry>,
    need_outline_normals: bool,
) -> BuiltVoxelChunk {
    let info = &voxel_nodes_info[task.node_idx];
    let skin_solver = rig_skins.get(&info.rig_key).map(|e| &e.solver);
    let use_group_palette = scene.has_group_palette_override(info.node_id);
    let effective_palette = scene.palette_for_node(info.node_id);
    let split = greedy_mesh_chunk_split(info.vol, task.cc, effective_palette, scene.unit_scale);
    let mut cbounds = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    let mut used_bones: Vec<u16> = Vec::new();
    let (opaque_verts, opaque_rest_skin, trans_verts, trans_rest_skin, local_translucent_centroid) =
        if info.is_skinned {
            let (op_rest, _) = pack_skinned_voxel_vertices(
                split.opaque.vertices,
                info,
                scene,
                skin_solver,
                need_outline_normals,
                &mut used_bones,
                &mut cbounds,
            );
            let (tr_rest, tr_cent) = pack_skinned_voxel_vertices(
                split.translucent.vertices,
                info,
                scene,
                skin_solver,
                need_outline_normals,
                &mut used_bones,
                &mut cbounds,
            );
            used_bones.sort_unstable();
            (Vec::new(), op_rest, Vec::new(), tr_rest, tr_cent)
        } else {
            let pack_vert = |v: tessel_core::VoxelVertex| -> StudioVertex3D {
                let (uv, vcol) = voxel_palette_uv_and_color(
                    scene,
                    info.node_id,
                    v.palette_index,
                    use_group_palette,
                );
                StudioVertex3D::new(
                    v.position,
                    v.normal,
                    uv,
                    v.ao,
                    [1.0, 0.0, 0.0, 1.0],
                    v.normal,
                    [0.0, 0.0],
                    vcol,
                )
            };
            let op_v: Vec<StudioVertex3D> =
                split.opaque.vertices.into_iter().map(pack_vert).collect();
            let tr_v: Vec<StudioVertex3D> = split
                .translucent
                .vertices
                .into_iter()
                .map(pack_vert)
                .collect();
            cbounds = compute_bounds_of(&op_v);
            merge_bounds(&mut cbounds, compute_bounds_of(&tr_v));
            let tr_cent = compute_centroid_of(&tr_v);
            (op_v, Vec::new(), tr_v, Vec::new(), tr_cent)
        };

    BuiltVoxelChunk {
        node_idx: task.node_idx,
        cc: task.cc,
        chunk_fp: task.chunk_fp,
        draw_id: task.draw_id,
        opaque_custom_draw_id: task.opaque_custom_draw_id,
        custom_mat_fp: task.custom_mat_fp,
        opaque_verts,
        opaque_rest_skin,
        opaque_indices: split.opaque.indices,
        trans_verts,
        trans_rest_skin,
        trans_indices: split.translucent.indices,
        used_bones,
        cbounds,
        local_translucent_centroid,
    }
}

fn bounds_center(b: ([f32; 3], [f32; 3])) -> [f32; 3] {
    [
        (b.0[0] + b.1[0]) * 0.5,
        (b.0[1] + b.1[1]) * 0.5,
        (b.0[2] + b.1[2]) * 0.5,
    ]
}

struct VoxelCustomUploadArgs<'a> {
    cache_id: u64,
    cache_fingerprint: u64,
    info: &'a VoxelNodeSyncInfo<'a>,
    world_aabb: ([f32; 3], [f32; 3]),
    world_centroid: [f32; 3],
    is_translucent: bool,
    preallocated_buffers: Option<(wgpu::Buffer, wgpu::Buffer)>,
    vertices: Vec<StudioVertex3D>,
    indices: Vec<u32>,
}

fn make_voxel_custom_upload<'a>(args: VoxelCustomUploadArgs<'_>) -> CustomMeshUpload<'a> {
    let info = args.info;
    CustomMeshUpload {
        cache_id: args.cache_id,
        cache_fingerprint: args.cache_fingerprint,
        arena_key: info.arena_key.clone(),
        world_aabb: args.world_aabb,
        texture: None,
        normal_map: None,
        ao_map: None,
        lightmap: None,
        matcap_map: None,
        face_sdf_map: None,
        hatching_ramp_map: None,
        material: tessel_core::MeshMaterial {
            cast_shadow: info.group_cast_shadow,
            ..tessel_core::MeshMaterial::default()
        },
        node_override: voxel_custom_node_override(info.node_ov),
        force_palette_lut: args.is_translucent,
        pixel_art_nearest: false,
        instance_start: info.voxel_inst_start,
        instance_count: 1,
        world_centroid: args.world_centroid,
        flipped_winding: info.flipped_winding,
        structural_tint: if args.is_translucent {
            CLAY_TINT_TRANSPARENT
        } else {
            info.clay_tint
        },
        structural_flags: if args.is_translucent {
            info.structural_flags | STRUCTURAL_FLAG_TRANSPARENT_DIVIDER
        } else {
            info.structural_flags
        },
        preallocated_buffers: args.preallocated_buffers,
        vertices: args.vertices,
        indices: args.indices,
    }
}

impl ViewportRenderer {
    pub(super) fn sync_voxel_volumes<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut Sync3DFrameState<'a>,
    ) -> usize {
        let mut live_voxel_chunks: HashSet<(NodeId, ChunkCoord)> = HashSet::new();
        let (voxel_nodes_info, dirty_voxel_tasks) =
            self.collect_voxel_sync_tasks(frame, &mut live_voxel_chunks);

        let parallel_meshed_chunks = if dirty_voxel_tasks.len() >= 2 {
            dirty_voxel_tasks.len()
        } else {
            0
        };
        let scene = frame.scene;
        let rig_skins = &frame.rig_skins;
        let need_outline_normals = frame.need_outline_normals;
        let built_voxel_chunks: Vec<BuiltVoxelChunk> = if dirty_voxel_tasks.len() >= 2 {
            dirty_voxel_tasks
                .par_iter()
                .map(|task| {
                    build_dirty_voxel_chunk(
                        task,
                        &voxel_nodes_info,
                        scene,
                        rig_skins,
                        need_outline_normals,
                    )
                })
                .collect()
        } else {
            dirty_voxel_tasks
                .iter()
                .map(|task| {
                    build_dirty_voxel_chunk(
                        task,
                        &voxel_nodes_info,
                        scene,
                        rig_skins,
                        need_outline_normals,
                    )
                })
                .collect()
        };

        let newly_built = self.commit_built_voxel_chunks(
            device,
            queue,
            &voxel_nodes_info,
            built_voxel_chunks,
            frame,
        );
        self.stage_cached_voxel_chunks(device, queue, &voxel_nodes_info, &newly_built, frame);
        self.cached_voxel_chunks
            .retain(|k, _| live_voxel_chunks.contains(k));
        parallel_meshed_chunks
    }

    fn collect_voxel_sync_tasks<'a>(
        &mut self,
        frame: &Sync3DFrameState<'a>,
        live_voxel_chunks: &mut HashSet<(NodeId, ChunkCoord)>,
    ) -> (Vec<VoxelNodeSyncInfo<'a>>, Vec<DirtyVoxelTask>) {
        let scene = frame.scene;
        let mut voxel_nodes_info = Vec::new();
        let mut dirty_voxel_tasks = Vec::new();

        for (node_id, vol) in &scene.voxel_volumes {
            if !frame.is_visible(*node_id) || vol.is_empty() {
                continue;
            }
            let (node_mat, has_parent_override) = frame.effective_node_world(*node_id);
            let node_skin = if has_parent_override {
                None
            } else {
                frame.node_rig_skin(*node_id)
            };
            let is_skinned = node_skin.is_some();
            let (rig_key, bone_offset, node_rest_skin_fp) = match node_skin {
                Some((rk, rig, entry)) => (
                    rk,
                    entry.bone_offset,
                    fnv1a_u64(
                        fnv1a_u64(entry.config_hash, u64::from(entry.bone_offset)),
                        hash_node_skin_binding(Some(rig), *node_id),
                    ),
                ),
                None => (None, 0, 0),
            };
            let normal_mat = if is_skinned && node_mat.determinant().abs() > 1e-8 {
                node_mat.inverse().transpose()
            } else {
                glam::Mat4::IDENTITY
            };
            let rest_node_mat = if is_skinned {
                scene.node_rest_world_matrix(*node_id)
            } else {
                glam::Mat4::IDENTITY
            };
            let node_ov = scene.effective_node_material_override(*node_id);
            let needs_opaque_custom =
                is_skinned || node_ov.roughness_offset.abs() > 1e-5 || node_ov.has_c2b_shading();
            let (arena_key, clay_tint, structural_flags, group_cast_shadow) =
                resolve_node_group_meta(scene, *node_id, CLAY_TINT_VOXEL, STRUCTURAL_FLAG_VOXEL);

            let group_palette_fp = if scene.has_group_palette_override(*node_id) {
                hash_palette_rgba(scene.palette_for_node(*node_id))
            } else {
                0
            };
            let mut base_fp = 0xcbf2_9ce4_8422_2325u64;
            base_fp = fnv1a_u64(base_fp, frame.palette_trans_hash);
            base_fp = fnv1a_u64(base_fp, group_palette_fp);
            base_fp = fnv1a_f32(base_fp, scene.unit_scale);
            base_fp = fnv1a_step(base_fp, u8::from(needs_opaque_custom));
            base_fp = fnv1a_step(base_fp, u8::from(frame.need_outline_normals));
            base_fp = fnv1a_step(base_fp, u8::from(is_skinned));
            if is_skinned {
                base_fp = fnv1a_u64(base_fp, node_rest_skin_fp);
                base_fp = hash_mat4(base_fp, &rest_node_mat);
            }

            let gpu_model_mat = if is_skinned {
                glam::Mat4::IDENTITY
            } else {
                node_mat
            };
            let flipped_winding = gpu_model_mat.determinant() < 0.0;
            let model_index = self.scratch_model_matrices.len() as u32;
            self.scratch_model_matrices
                .push(GpuModelMatrix::from_mat4(gpu_model_mat));
            let voxel_inst_start = self.scratch_instances.len() as u32;
            let voxel_tint = [
                node_ov.color_tint[0],
                node_ov.color_tint[1],
                node_ov.color_tint[2],
                1.0,
            ];
            self.scratch_instances
                .push(InstanceRaw::identity_with_model(model_index, voxel_tint));

            let node_idx = voxel_nodes_info.len();
            let mut chunk_meta = Vec::with_capacity(vol.chunks().len());
            for &cc in vol.chunks().keys() {
                let chunk_key = (*node_id, cc);
                live_voxel_chunks.insert(chunk_key);
                let chunk_fp = fnv1a_u64(base_fp, vol.chunk_version(cc));
                let draw_id = make_chunk_draw_id(*node_id, cc);
                let opaque_custom_draw_id = draw_id ^ (1u64 << 62);
                let custom_mat_fp = hash_node_override_c2b(
                    fnv1a_u64(
                        fnv1a_step(chunk_fp, u8::from(group_cast_shadow)),
                        u64::from(u32::from_le_bytes(clay_tint))
                            ^ (u64::from(structural_flags) << 32),
                    ),
                    node_ov,
                );
                let cache_hit = self.cached_voxel_chunks.get(&chunk_key).is_some_and(|c| {
                    c.fingerprint == chunk_fp
                        && (!c.has_translucent
                            || (self.mesh_pass.has_custom_mesh(draw_id, custom_mat_fp)
                                && (!is_skinned
                                    || self
                                        .skinning_pool
                                        .has_mesh_with_fingerprint(draw_id, chunk_fp))))
                        && if is_skinned {
                            !c.has_opaque_custom
                                || (self
                                    .mesh_pass
                                    .has_custom_mesh(opaque_custom_draw_id, custom_mat_fp)
                                    && self
                                        .skinning_pool
                                        .has_mesh_with_fingerprint(opaque_custom_draw_id, chunk_fp))
                        } else {
                            !needs_opaque_custom
                                || !c.opaque_vertices.is_empty()
                                || self
                                    .mesh_pass
                                    .has_custom_mesh(opaque_custom_draw_id, custom_mat_fp)
                        }
                });
                if !cache_hit {
                    dirty_voxel_tasks.push(DirtyVoxelTask {
                        node_idx,
                        cc,
                        chunk_fp,
                        draw_id,
                        opaque_custom_draw_id,
                        custom_mat_fp,
                    });
                }
                chunk_meta.push((cc, chunk_fp, draw_id, opaque_custom_draw_id, custom_mat_fp));
            }
            voxel_nodes_info.push(VoxelNodeSyncInfo {
                node_id: *node_id,
                vol,
                node_mat,
                normal_mat,
                rest_node_mat,
                gpu_model_mat,
                is_skinned,
                rig_key,
                bone_offset,
                flipped_winding,
                voxel_inst_start,
                needs_opaque_custom,
                node_ov,
                arena_key,
                clay_tint,
                structural_flags,
                group_cast_shadow,
                chunks: chunk_meta,
            });
        }
        (voxel_nodes_info, dirty_voxel_tasks)
    }

    fn commit_built_voxel_chunks<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        voxel_nodes_info: &[VoxelNodeSyncInfo<'_>],
        built_voxel_chunks: Vec<BuiltVoxelChunk>,
        frame: &mut Sync3DFrameState<'a>,
    ) -> HashSet<(NodeId, ChunkCoord)> {
        let mut newly_built = HashSet::with_capacity(built_voxel_chunks.len());
        let skin_mats_slice = frame.skin_mats_slice().to_vec();
        for built in built_voxel_chunks {
            self.voxel_chunk_rebuild_count = self.voxel_chunk_rebuild_count.saturating_add(1);
            let info = &voxel_nodes_info[built.node_idx];
            let chunk_key = (info.node_id, built.cc);
            newly_built.insert(chunk_key);
            let world_cbounds = if info.is_skinned {
                compute_skinned_world_aabb(
                    built.cbounds,
                    info.node_mat,
                    &built.used_bones,
                    &skin_mats_slice,
                )
            } else {
                transform_aabb(info.gpu_model_mat, built.cbounds)
            };
            let has_translucent = if info.is_skinned {
                !built.trans_rest_skin.is_empty() && !built.trans_indices.is_empty()
            } else {
                !built.trans_verts.is_empty() && !built.trans_indices.is_empty()
            };
            if has_translucent {
                let prealloc = if info.is_skinned {
                    frame.live_skin_ids.insert(built.draw_id);
                    self.skinning_pool.upsert_mesh(
                        device,
                        queue,
                        built.draw_id,
                        built.chunk_fp,
                        Some(&built.trans_rest_skin),
                        info.node_mat,
                        info.normal_mat,
                        CLAY_TINT_TRANSPARENT,
                        info.structural_flags | STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
                    )
                } else {
                    None
                };
                let world_centroid = if info.is_skinned {
                    bounds_center(world_cbounds)
                } else {
                    info.gpu_model_mat
                        .transform_point3(glam::Vec3::from_array(built.local_translucent_centroid))
                        .to_array()
                };
                frame
                    .custom_items
                    .push(make_voxel_custom_upload(VoxelCustomUploadArgs {
                        cache_id: built.draw_id,
                        cache_fingerprint: built.custom_mat_fp,
                        info,
                        world_aabb: world_cbounds,
                        world_centroid,
                        is_translucent: true,
                        preallocated_buffers: prealloc,
                        vertices: built.trans_verts,
                        indices: built.trans_indices,
                    }));
            }
            let has_opaque = if info.is_skinned {
                !built.opaque_rest_skin.is_empty() && !built.opaque_indices.is_empty()
            } else {
                !built.opaque_verts.is_empty() && !built.opaque_indices.is_empty()
            };
            let has_opaque_custom = info.needs_opaque_custom && has_opaque;
            let (stored_opaque_verts, stored_opaque_indices) = if has_opaque_custom {
                let prealloc = if info.is_skinned {
                    frame.live_skin_ids.insert(built.opaque_custom_draw_id);
                    self.skinning_pool.upsert_mesh(
                        device,
                        queue,
                        built.opaque_custom_draw_id,
                        built.chunk_fp,
                        Some(&built.opaque_rest_skin),
                        info.node_mat,
                        info.normal_mat,
                        info.clay_tint,
                        info.structural_flags,
                    )
                } else {
                    None
                };
                let opaque_centroid = if info.is_skinned {
                    bounds_center(world_cbounds)
                } else {
                    info.gpu_model_mat
                        .transform_point3(glam::Vec3::from_array(compute_centroid_of(
                            &built.opaque_verts,
                        )))
                        .to_array()
                };
                frame
                    .custom_items
                    .push(make_voxel_custom_upload(VoxelCustomUploadArgs {
                        cache_id: built.opaque_custom_draw_id,
                        cache_fingerprint: built.custom_mat_fp,
                        info,
                        world_aabb: world_cbounds,
                        world_centroid: opaque_centroid,
                        is_translucent: false,
                        preallocated_buffers: prealloc,
                        vertices: built.opaque_verts,
                        indices: built.opaque_indices,
                    }));
                (Vec::new(), Vec::new())
            } else {
                (built.opaque_verts, built.opaque_indices)
            };
            self.cached_voxel_chunks.insert(
                chunk_key,
                CachedVoxelChunk {
                    fingerprint: built.chunk_fp,
                    opaque_vertices: stored_opaque_verts,
                    opaque_indices: stored_opaque_indices,
                    has_translucent,
                    has_opaque_custom,
                    used_bones: built.used_bones,
                    local_bounds: built.cbounds,
                    local_translucent_centroid: built.local_translucent_centroid,
                },
            );
        }
        newly_built
    }

    fn stage_cached_voxel_chunks<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        voxel_nodes_info: &[VoxelNodeSyncInfo<'_>],
        newly_built: &HashSet<(NodeId, ChunkCoord)>,
        frame: &mut Sync3DFrameState<'a>,
    ) {
        let skin_mats_slice = frame.skin_mats_slice().to_vec();
        for info in voxel_nodes_info {
            let mut node_arena_chunks: Vec<ChunkCoord> = Vec::new();
            for &(cc, chunk_fp, draw_id, opaque_custom_draw_id, custom_mat_fp) in &info.chunks {
                let chunk_key = (info.node_id, cc);
                let Some(cached) = self.cached_voxel_chunks.get(&chunk_key) else {
                    continue;
                };
                let world_cbounds = if info.is_skinned {
                    compute_skinned_world_aabb(
                        cached.local_bounds,
                        info.node_mat,
                        &cached.used_bones,
                        &skin_mats_slice,
                    )
                } else {
                    transform_aabb(info.gpu_model_mat, cached.local_bounds)
                };
                if !newly_built.contains(&chunk_key) {
                    if cached.has_translucent {
                        let prealloc = if info.is_skinned {
                            frame.live_skin_ids.insert(draw_id);
                            self.skinning_pool.upsert_mesh(
                                device,
                                queue,
                                draw_id,
                                chunk_fp,
                                None,
                                info.node_mat,
                                info.normal_mat,
                                CLAY_TINT_TRANSPARENT,
                                info.structural_flags | STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
                            )
                        } else {
                            None
                        };
                        let world_centroid = if info.is_skinned {
                            bounds_center(world_cbounds)
                        } else {
                            info.gpu_model_mat
                                .transform_point3(glam::Vec3::from_array(
                                    cached.local_translucent_centroid,
                                ))
                                .to_array()
                        };
                        frame
                            .custom_items
                            .push(make_voxel_custom_upload(VoxelCustomUploadArgs {
                                cache_id: draw_id,
                                cache_fingerprint: custom_mat_fp,
                                info,
                                world_aabb: world_cbounds,
                                world_centroid,
                                is_translucent: true,
                                preallocated_buffers: prealloc,
                                vertices: Vec::new(),
                                indices: Vec::new(),
                            }));
                    }
                    if cached.has_opaque_custom {
                        let prealloc = if info.is_skinned {
                            frame.live_skin_ids.insert(opaque_custom_draw_id);
                            self.skinning_pool.upsert_mesh(
                                device,
                                queue,
                                opaque_custom_draw_id,
                                chunk_fp,
                                None,
                                info.node_mat,
                                info.normal_mat,
                                info.clay_tint,
                                info.structural_flags,
                            )
                        } else {
                            None
                        };
                        let world_centroid = if info.is_skinned {
                            bounds_center(world_cbounds)
                        } else {
                            info.gpu_model_mat
                                .transform_point3(glam::Vec3::from_array(bounds_center(
                                    cached.local_bounds,
                                )))
                                .to_array()
                        };
                        frame
                            .custom_items
                            .push(make_voxel_custom_upload(VoxelCustomUploadArgs {
                                cache_id: opaque_custom_draw_id,
                                cache_fingerprint: custom_mat_fp,
                                info,
                                world_aabb: world_cbounds,
                                world_centroid,
                                is_translucent: false,
                                preallocated_buffers: prealloc,
                                vertices: Vec::new(),
                                indices: Vec::new(),
                            }));
                    }
                }
                if !cached.opaque_vertices.is_empty() && !cached.opaque_indices.is_empty() {
                    node_arena_chunks.push(cc);
                }
                merge_bounds(&mut frame.scene_bounds, world_cbounds);
                let gbounds = frame
                    .group_world_bounds
                    .entry(info.arena_key.clone())
                    .or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
                merge_bounds(gbounds, world_cbounds);
            }
            if !node_arena_chunks.is_empty() {
                let has_anim_override = frame.scene.character_rig.as_ref().is_some_and(|r| {
                    r.node_transform_overrides.contains_key(&info.node_id)
                        || r.node_parent_overrides.contains_key(&info.node_id)
                });
                let voxel_static_batchable =
                    !info.is_skinned && !has_anim_override && info.node_ov.is_identity();
                frame
                    .arena_plans
                    .entry(info.arena_key.clone())
                    .or_default()
                    .voxel_nodes
                    .push(ArenaVoxelEntry {
                        node_id: info.node_id,
                        chunks: node_arena_chunks,
                        node_mat: info.gpu_model_mat,
                        is_static_batchable: voxel_static_batchable,
                        instance_start: info.voxel_inst_start,
                        instance_count: 1,
                        double_sided: info.flipped_winding,
                        cast_shadow: info.group_cast_shadow,
                        clay_tint: info.clay_tint,
                        structural_flags: info.structural_flags,
                    });
            }
        }
    }
}
