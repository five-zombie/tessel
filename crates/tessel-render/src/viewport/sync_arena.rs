use std::collections::{BTreeMap, HashSet};

use crate::arena::{ArenaSubDraw, GroupArenaKey};
use crate::mesh_pass::{CustomMeshUpload, GroupArenaUpload};
use crate::static_batch::{bake_studio_vertex_world, extend_baked_indices};
use crate::vertex::{
    GpuModelMatrix, InstanceRaw, StructuralVertex, StudioVertex3D, CLAY_TINT_POLY,
    STRUCTURAL_FLAG_POLY,
};

use super::cache::{fnv1a_step, fnv1a_u64, hash_mat4};
use super::sync::{GroupArenaPlan, Sync3DFrameState};
use super::sync_mesh::PreparedPixel3D;
use super::vertex_build::fill_smooth_outline_normals;
use super::ViewportRenderer;

struct PartitionedArenaPlan {
    unbatched_voxels: Vec<usize>,
    batched_voxel_groups: Vec<(bool, Vec<usize>)>,
    unbatched_lp: Vec<usize>,
    batched_lp_groups: Vec<((bool, bool), Vec<usize>)>,
}

fn partition_arena_plan(plan: &GroupArenaPlan) -> PartitionedArenaPlan {
    let mut unbatched_voxels = Vec::new();
    let mut voxel_buckets: BTreeMap<bool, Vec<usize>> = BTreeMap::new();
    for (idx, vnode) in plan.voxel_nodes.iter().enumerate() {
        if vnode.is_static_batchable {
            voxel_buckets
                .entry(vnode.cast_shadow)
                .or_default()
                .push(idx);
        } else {
            unbatched_voxels.push(idx);
        }
    }
    let mut batched_voxel_groups = Vec::new();
    for (cast_shadow, indices) in voxel_buckets {
        if indices.len() >= 2 {
            batched_voxel_groups.push((cast_shadow, indices));
        } else {
            unbatched_voxels.extend(indices);
        }
    }

    let mut unbatched_lp = Vec::new();
    let mut lp_buckets: BTreeMap<(bool, bool), Vec<usize>> = BTreeMap::new();
    for (idx, lp) in plan.palette_meshes.iter().enumerate() {
        if lp.is_static_batchable {
            lp_buckets
                .entry((lp.material_double_sided, lp.cast_shadow))
                .or_default()
                .push(idx);
        } else {
            unbatched_lp.push(idx);
        }
    }
    let mut batched_lp_groups = Vec::new();
    for (state_key, indices) in lp_buckets {
        if indices.len() >= 2 {
            batched_lp_groups.push((state_key, indices));
        } else {
            unbatched_lp.extend(indices);
        }
    }

    PartitionedArenaPlan {
        unbatched_voxels,
        batched_voxel_groups,
        unbatched_lp,
        batched_lp_groups,
    }
}

impl ViewportRenderer {
    pub(super) fn finalize_arenas_and_uploads<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut frame: Sync3DFrameState<'a>,
        prepared_pixel_3d: Vec<PreparedPixel3D>,
        effective_budget: usize,
    ) -> (usize, usize) {
        self.refresh_live_group_world_bounds(&frame.group_world_bounds);

        let mut uploaded_refs: HashSet<GroupArenaKey> = HashSet::new();
        let mut deferred_refs: HashSet<GroupArenaKey> = HashSet::new();
        let mut live_arena_keys: HashSet<GroupArenaKey> =
            HashSet::with_capacity(frame.arena_plans.len());

        let arena_plans = std::mem::take(&mut frame.arena_plans);
        for (group_key, plan) in arena_plans {
            let part = partition_arena_plan(&plan);
            let (group_geo_fp, sub_draws) = self.build_arena_sub_draws(
                &plan,
                &part,
                frame.need_outline_normals,
                frame.identity_instance_start,
                &mut frame.static_batch_count,
                &mut frame.static_batched_mesh_count,
            );
            if sub_draws.is_empty() {
                continue;
            }
            live_arena_keys.insert(group_key.clone());
            let gbounds = frame
                .group_world_bounds
                .get(&group_key)
                .copied()
                .unwrap_or(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));

            if self.mesh_pass.group_arena_matches(&group_key, group_geo_fp) {
                self.mesh_pass
                    .update_group_arena_sub_draws(&group_key, sub_draws, gbounds);
            } else if uploaded_refs.contains(&group_key) || uploaded_refs.len() < effective_budget {
                self.assemble_arena_buffers(&plan, &part, frame.need_outline_normals);
                self.mesh_pass.upload_group_arena(
                    device,
                    queue,
                    GroupArenaUpload {
                        key: group_key.clone(),
                        geometry_fingerprint: group_geo_fp,
                        studio_vertices: &self.scratch_vertices,
                        structural_vertices: &self.scratch_structural_vertices,
                        indices: &self.scratch_indices,
                        sub_draws,
                        world_aabb: gbounds,
                    },
                );
                uploaded_refs.insert(group_key);
            } else {
                self.mesh_pass.clear_group_arena_sub_draws(&group_key);
                deferred_refs.insert(group_key);
            }
        }

        self.static_batch_count = frame.static_batch_count;
        self.static_batched_mesh_count = frame.static_batched_mesh_count;
        self.skinning_pool.retain_ids(&frame.live_skin_ids);
        self.mesh_pass
            .retain_group_arenas(device, queue, &live_arena_keys);

        let mut custom_items = frame.custom_items;
        let mut scene_bounds = frame.scene_bounds;
        self.append_dynamic_preview_uploads(&mut custom_items, &mut scene_bounds);
        self.last_uploaded_dynamic_preview_gen = self.dynamic_preview_generation;

        self.mesh_pass.ensure_indirect_capacity(device);
        self.mesh_pass.upload_transforms(
            device,
            queue,
            &self.scratch_model_matrices,
            &self.scratch_instances,
        );

        let mut all_uploads: Vec<CustomMeshUpload<'_>> = custom_items;
        for p in prepared_pixel_3d {
            let Some((_, tex)) = self.cached_pixel_3d_textures.get(&p.node_id) else {
                continue;
            };
            let (vertices, indices) = if p.needs_upload {
                let n = [0.0, 0.0, 1.0];
                let t = [1.0, 0.0, 0.0, 1.0];
                let white = [1.0, 1.0, 1.0, 1.0];
                let verts = vec![
                    StudioVertex3D::new(
                        [-p.half_w, 0.0, 0.0],
                        n,
                        [0.0, 1.0],
                        1.0,
                        t,
                        n,
                        [0.0, 1.0],
                        white,
                    ),
                    StudioVertex3D::new(
                        [p.half_w, 0.0, 0.0],
                        n,
                        [1.0, 1.0],
                        1.0,
                        t,
                        n,
                        [1.0, 1.0],
                        white,
                    ),
                    StudioVertex3D::new(
                        [p.half_w, p.height, 0.0],
                        n,
                        [1.0, 0.0],
                        1.0,
                        t,
                        n,
                        [1.0, 0.0],
                        white,
                    ),
                    StudioVertex3D::new(
                        [-p.half_w, p.height, 0.0],
                        n,
                        [0.0, 0.0],
                        1.0,
                        t,
                        n,
                        [0.0, 0.0],
                        white,
                    ),
                ];
                (verts, vec![0, 1, 2, 0, 2, 3])
            } else {
                (Vec::new(), Vec::new())
            };
            all_uploads.push(CustomMeshUpload {
                cache_id: p.draw_id,
                cache_fingerprint: p.cache_fp,
                arena_key: p.arena_key,
                world_aabb: p.world_aabb,
                texture: Some(tex),
                normal_map: None,
                ao_map: None,
                lightmap: None,
                matcap_map: None,
                face_sdf_map: None,
                hatching_ramp_map: None,
                material: tessel_core::MeshMaterial {
                    double_sided: true,
                    cast_shadow: p.cast_shadow,
                    alpha_mode: tessel_core::AlphaMode::Mask { cutoff: 0.1 },
                    ..tessel_core::MeshMaterial::default()
                },
                node_override: tessel_core::NodeMaterialOverride::default(),
                force_palette_lut: false,
                pixel_art_nearest: true,
                instance_start: p.instance_start,
                instance_count: 1,
                world_centroid: p.world_centroid,
                flipped_winding: p.flipped_winding,
                structural_tint: p.clay_tint,
                structural_flags: p.structural_flags,
                preallocated_buffers: None,
                vertices,
                indices,
            });
        }

        let mut budgeted_custom_items = Vec::with_capacity(all_uploads.len());
        for item in all_uploads {
            if self
                .mesh_pass
                .has_custom_mesh(item.cache_id, item.cache_fingerprint)
            {
                budgeted_custom_items.push(item);
            } else if !deferred_refs.contains(&item.arena_key)
                && (uploaded_refs.contains(&item.arena_key)
                    || uploaded_refs.len() < effective_budget)
            {
                uploaded_refs.insert(item.arena_key.clone());
                budgeted_custom_items.push(item);
            } else {
                deferred_refs.insert(item.arena_key.clone());
            }
        }
        self.mesh_pass
            .upload_custom_meshes(device, queue, &budgeted_custom_items);
        self.scene_bounds = scene_bounds;

        (uploaded_refs.len(), deferred_refs.len())
    }

    fn refresh_live_group_world_bounds(
        &mut self,
        group_world_bounds: &BTreeMap<GroupArenaKey, ([f32; 3], [f32; 3])>,
    ) {
        self.live_group_world_bounds.clear();
        for (key, &(bmin, bmax)) in group_world_bounds {
            if let GroupArenaKey::ModularGroup(gp) = key {
                let mn = glam::Vec3::from_array(bmin);
                let mx = glam::Vec3::from_array(bmax);
                if mn.is_finite() && mx.is_finite() && mn.x <= mx.x && mn.y <= mx.y && mn.z <= mx.z
                {
                    self.live_group_world_bounds.insert(gp.clone(), (mn, mx));
                }
            }
        }
    }

    fn build_arena_sub_draws(
        &self,
        plan: &GroupArenaPlan,
        part: &PartitionedArenaPlan,
        need_outline_normals: bool,
        identity_instance_start: u32,
        static_batch_count: &mut usize,
        static_batched_mesh_count: &mut usize,
    ) -> (u64, Vec<ArenaSubDraw>) {
        let mut group_geo_fp = fnv1a_step(0xcbf2_9ce4_8422_2325, u8::from(need_outline_normals));
        let mut sub_draws = Vec::with_capacity(plan.voxel_nodes.len() + plan.palette_meshes.len());
        let mut running_index_start = 0u32;

        for &v_idx in &part.unbatched_voxels {
            let vnode = &plan.voxel_nodes[v_idx];
            group_geo_fp = fnv1a_step(group_geo_fp, 1);
            group_geo_fp = fnv1a_u64(group_geo_fp, vnode.node_id.0);
            group_geo_fp = fnv1a_u64(
                group_geo_fp,
                u64::from(u32::from_le_bytes(vnode.clay_tint))
                    ^ (u64::from(vnode.structural_flags) << 32),
            );
            let mut node_index_count = 0u32;
            for &cc in &vnode.chunks {
                if let Some(cached) = self.cached_voxel_chunks.get(&(vnode.node_id, cc)) {
                    group_geo_fp = fnv1a_u64(group_geo_fp, cached.fingerprint);
                    node_index_count =
                        node_index_count.saturating_add(cached.opaque_indices.len() as u32);
                }
            }
            if node_index_count > 0 {
                sub_draws.push(ArenaSubDraw {
                    index_start: running_index_start,
                    index_count: node_index_count,
                    instance_start: vnode.instance_start,
                    instance_count: vnode.instance_count,
                    double_sided: vnode.double_sided,
                    cast_shadow: vnode.cast_shadow,
                });
                running_index_start = running_index_start.saturating_add(node_index_count);
            }
        }

        for (cast_shadow, indices) in &part.batched_voxel_groups {
            group_geo_fp = fnv1a_step(group_geo_fp, 2);
            group_geo_fp = fnv1a_step(group_geo_fp, u8::from(*cast_shadow));
            let mut batch_index_count = 0u32;
            for &v_idx in indices {
                let vnode = &plan.voxel_nodes[v_idx];
                group_geo_fp = fnv1a_u64(group_geo_fp, vnode.node_id.0);
                group_geo_fp = hash_mat4(group_geo_fp, &vnode.node_mat);
                group_geo_fp = fnv1a_u64(
                    group_geo_fp,
                    u64::from(u32::from_le_bytes(vnode.clay_tint))
                        ^ (u64::from(vnode.structural_flags) << 32),
                );
                for &cc in &vnode.chunks {
                    if let Some(cached) = self.cached_voxel_chunks.get(&(vnode.node_id, cc)) {
                        group_geo_fp = fnv1a_u64(group_geo_fp, cached.fingerprint);
                        batch_index_count =
                            batch_index_count.saturating_add(cached.opaque_indices.len() as u32);
                    }
                }
            }
            if batch_index_count > 0 {
                *static_batch_count = static_batch_count.saturating_add(1);
                *static_batched_mesh_count =
                    static_batched_mesh_count.saturating_add(indices.len());
                sub_draws.push(ArenaSubDraw {
                    index_start: running_index_start,
                    index_count: batch_index_count,
                    instance_start: identity_instance_start,
                    instance_count: 1,
                    double_sided: false,
                    cast_shadow: *cast_shadow,
                });
                running_index_start = running_index_start.saturating_add(batch_index_count);
            }
        }

        for &lp_idx in &part.unbatched_lp {
            let lp = &plan.palette_meshes[lp_idx];
            if let Some(cached) = self.cached_lowpoly_nodes.get(&lp.leader_node_id) {
                group_geo_fp = fnv1a_step(group_geo_fp, 3);
                group_geo_fp = fnv1a_u64(group_geo_fp, lp.leader_node_id.0);
                group_geo_fp = fnv1a_u64(group_geo_fp, cached.fingerprint);
                group_geo_fp = fnv1a_u64(
                    group_geo_fp,
                    u64::from(u32::from_le_bytes(lp.clay_tint))
                        ^ (u64::from(lp.structural_flags) << 32),
                );
                let idx_count = cached.palette_indices.len() as u32;
                if idx_count > 0 {
                    sub_draws.push(ArenaSubDraw {
                        index_start: running_index_start,
                        index_count: idx_count,
                        instance_start: lp.instance_start,
                        instance_count: lp.instance_count,
                        double_sided: lp.double_sided,
                        cast_shadow: lp.cast_shadow,
                    });
                    running_index_start = running_index_start.saturating_add(idx_count);
                }
            }
        }

        for &((double_sided, cast_shadow), ref indices) in &part.batched_lp_groups {
            group_geo_fp = fnv1a_step(group_geo_fp, 4);
            group_geo_fp = fnv1a_step(group_geo_fp, u8::from(double_sided));
            group_geo_fp = fnv1a_step(group_geo_fp, u8::from(cast_shadow));
            let mut batch_index_count = 0u32;
            for &lp_idx in indices {
                let lp = &plan.palette_meshes[lp_idx];
                if let Some(cached) = self.cached_lowpoly_nodes.get(&lp.leader_node_id) {
                    group_geo_fp = fnv1a_u64(group_geo_fp, lp.leader_node_id.0);
                    group_geo_fp = fnv1a_u64(group_geo_fp, cached.fingerprint);
                    group_geo_fp = hash_mat4(group_geo_fp, &lp.node_mat);
                    group_geo_fp = fnv1a_u64(
                        group_geo_fp,
                        u64::from(u32::from_le_bytes(lp.clay_tint))
                            ^ (u64::from(lp.structural_flags) << 32),
                    );
                    batch_index_count =
                        batch_index_count.saturating_add(cached.palette_indices.len() as u32);
                }
            }
            if batch_index_count > 0 {
                *static_batch_count = static_batch_count.saturating_add(1);
                *static_batched_mesh_count =
                    static_batched_mesh_count.saturating_add(indices.len());
                sub_draws.push(ArenaSubDraw {
                    index_start: running_index_start,
                    index_count: batch_index_count,
                    instance_start: identity_instance_start,
                    instance_count: 1,
                    double_sided,
                    cast_shadow,
                });
                running_index_start = running_index_start.saturating_add(batch_index_count);
            }
        }

        (group_geo_fp, sub_draws)
    }

    fn assemble_arena_buffers(
        &mut self,
        plan: &GroupArenaPlan,
        part: &PartitionedArenaPlan,
        need_outline_normals: bool,
    ) {
        self.scratch_vertices.clear();
        self.scratch_structural_vertices.clear();
        self.scratch_indices.clear();

        for &v_idx in &part.unbatched_voxels {
            let vnode = &plan.voxel_nodes[v_idx];
            let vert_start = self.scratch_vertices.len();
            for &cc in &vnode.chunks {
                if let Some(cached) = self.cached_voxel_chunks.get(&(vnode.node_id, cc)) {
                    let base = self.scratch_vertices.len() as u32;
                    self.scratch_vertices
                        .extend_from_slice(&cached.opaque_vertices);
                    self.scratch_indices
                        .extend(cached.opaque_indices.iter().map(|&idx| idx + base));
                }
            }
            let vert_end = self.scratch_vertices.len();
            if need_outline_normals && vert_end > vert_start {
                fill_smooth_outline_normals(&mut self.scratch_vertices[vert_start..vert_end]);
            }
            self.scratch_structural_vertices.extend(
                self.scratch_vertices[vert_start..vert_end]
                    .iter()
                    .copied()
                    .map(|v| {
                        StructuralVertex::from_studio(v, vnode.clay_tint, vnode.structural_flags)
                    }),
            );
        }

        for (_, indices) in &part.batched_voxel_groups {
            for &v_idx in indices {
                let vnode = &plan.voxel_nodes[v_idx];
                let vert_start = self.scratch_vertices.len();
                let flipped = vnode.node_mat.determinant() < 0.0;
                for &cc in &vnode.chunks {
                    if let Some(cached) = self.cached_voxel_chunks.get(&(vnode.node_id, cc)) {
                        let base = self.scratch_vertices.len() as u32;
                        self.scratch_vertices
                            .extend_from_slice(&cached.opaque_vertices);
                        extend_baked_indices(
                            &mut self.scratch_indices,
                            &cached.opaque_indices,
                            base,
                            flipped,
                        );
                    }
                }
                let vert_end = self.scratch_vertices.len();
                if need_outline_normals && vert_end > vert_start {
                    fill_smooth_outline_normals(&mut self.scratch_vertices[vert_start..vert_end]);
                }
                for v in &mut self.scratch_vertices[vert_start..vert_end] {
                    *v = bake_studio_vertex_world(*v, &vnode.node_mat);
                }
                self.scratch_structural_vertices.extend(
                    self.scratch_vertices[vert_start..vert_end]
                        .iter()
                        .copied()
                        .map(|v| {
                            StructuralVertex::from_studio(
                                v,
                                vnode.clay_tint,
                                vnode.structural_flags,
                            )
                        }),
                );
            }
        }

        for &lp_idx in &part.unbatched_lp {
            let lp = &plan.palette_meshes[lp_idx];
            if let Some(cached) = self.cached_lowpoly_nodes.get(&lp.leader_node_id) {
                let base = self.scratch_vertices.len() as u32;
                self.scratch_vertices
                    .extend_from_slice(&cached.palette_vertices);
                self.scratch_structural_vertices.extend(
                    cached.palette_vertices.iter().copied().map(|v| {
                        StructuralVertex::from_studio(v, lp.clay_tint, lp.structural_flags)
                    }),
                );
                self.scratch_indices
                    .extend(cached.palette_indices.iter().map(|&idx| idx + base));
            }
        }

        for (_, indices) in &part.batched_lp_groups {
            for &lp_idx in indices {
                let lp = &plan.palette_meshes[lp_idx];
                if let Some(cached) = self.cached_lowpoly_nodes.get(&lp.leader_node_id) {
                    let base = self.scratch_vertices.len() as u32;
                    let flipped = lp.node_mat.determinant() < 0.0;
                    for &v in &cached.palette_vertices {
                        let baked = bake_studio_vertex_world(v, &lp.node_mat);
                        self.scratch_vertices.push(baked);
                        self.scratch_structural_vertices
                            .push(StructuralVertex::from_studio(
                                baked,
                                lp.clay_tint,
                                lp.structural_flags,
                            ));
                    }
                    extend_baked_indices(
                        &mut self.scratch_indices,
                        &cached.palette_indices,
                        base,
                        flipped,
                    );
                }
            }
        }
    }

    fn append_dynamic_preview_uploads<'a>(
        &mut self,
        custom_items: &mut Vec<CustomMeshUpload<'a>>,
        scene_bounds: &mut ([f32; 3], [f32; 3]),
    ) {
        for (slot_id, buf, mat) in &self.dynamic_previews {
            if buf.vertices.is_empty() || buf.indices.is_empty() {
                continue;
            }
            let mut bmin = [f32::INFINITY; 3];
            let mut bmax = [f32::NEG_INFINITY; 3];
            for v in &buf.vertices {
                for axis in 0..3 {
                    bmin[axis] = bmin[axis].min(v.position[axis]);
                    bmax[axis] = bmax[axis].max(v.position[axis]);
                }
            }
            for axis in 0..3 {
                scene_bounds.0[axis] = scene_bounds.0[axis].min(bmin[axis]);
                scene_bounds.1[axis] = scene_bounds.1[axis].max(bmax[axis]);
            }
            let centroid = [
                (bmin[0] + bmax[0]) * 0.5,
                (bmin[1] + bmax[1]) * 0.5,
                (bmin[2] + bmax[2]) * 0.5,
            ];
            let model_idx = self.scratch_model_matrices.len() as u32;
            self.scratch_model_matrices
                .push(GpuModelMatrix::from_mat4(glam::Mat4::IDENTITY));
            let inst_start = self.scratch_instances.len() as u32;
            self.scratch_instances.push(InstanceRaw::from_matrix(
                glam::Mat4::IDENTITY,
                model_idx,
                [1.0, 1.0, 1.0, 1.0],
            ));
            let cache_id = 0xD1A0_0000_0000_0000u64 ^ (*slot_id & 0x0000_FFFF_FFFF_FFFF);
            let cache_fp = self
                .dynamic_preview_generation
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ *slot_id;
            custom_items.push(CustomMeshUpload {
                cache_id,
                cache_fingerprint: cache_fp,
                arena_key: GroupArenaKey::Root,
                world_aabb: (bmin, bmax),
                texture: None,
                normal_map: None,
                ao_map: None,
                lightmap: None,
                matcap_map: None,
                face_sdf_map: None,
                hatching_ramp_map: None,
                material: *mat,
                node_override: tessel_core::NodeMaterialOverride::default(),
                force_palette_lut: false,
                pixel_art_nearest: false,
                instance_start: inst_start,
                instance_count: 1,
                world_centroid: centroid,
                flipped_winding: false,
                structural_tint: CLAY_TINT_POLY,
                structural_flags: STRUCTURAL_FLAG_POLY,
                preallocated_buffers: None,
                vertices: buf.vertices.clone(),
                indices: buf.indices.clone(),
            });
        }
    }
}
