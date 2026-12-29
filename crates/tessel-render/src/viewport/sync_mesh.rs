use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;
use tessel_core::{NodeId, SceneState};

use crate::arena::{transform_aabb, GroupArenaKey};
use crate::mesh_pass::CustomMeshUpload;
use crate::skinning::{compute_skinned_world_aabb, GpuRestSkinVertex};
use crate::static_batch::{
    bake_studio_vertex_world, extend_baked_indices, hash_mesh_material_state,
    hash_mesh_texture_set, hash_node_override_full, make_static_custom_batch_draw_id,
    CustomStaticBatchKey,
};
use crate::vertex::{
    GpuModelMatrix, InstanceRaw, StudioVertex3D, CLAY_TINT_PIXEL, CLAY_TINT_POLY,
    CLAY_TINT_TRANSPARENT, STRUCTURAL_FLAG_PIXEL, STRUCTURAL_FLAG_POLY,
    STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
};

use super::cache::{
    compute_bounds_of, compute_centroid_of, fnv1a_f32, fnv1a_step, fnv1a_u64, has_active_modifiers,
    hash_mat4, hash_mesh_modifiers, hash_morph_weights, hash_node_override_c2b,
    hash_node_skin_binding, hash_palette_rgba, make_lowpoly_draw_id, make_pixel_3d_draw_id,
    merge_bounds, resolve_node_group_meta, CachedLowPolyNode,
};
use super::sync::{ArenaLowPolyEntry, RigSkinEntry, Sync3DFrameState};
use super::vertex_build::{
    build_lowpoly_rest_skin_vertices, build_lowpoly_studio_vertices, LowPolyVertexBuildParams,
    RestSkinBuildParams,
};
use super::ViewportRenderer;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum LowPolyInstanceGroupKey {
    PaletteShared {
        arena_key: GroupArenaKey,
        arc_ptr: usize,
        version: u64,
        morph_fp: u64,
        group_palette_fp: u64,
        clay_tint: [u8; 4],
        structural_flags: u32,
        cast_shadow: bool,
    },
    CustomShared {
        arc_ptr: usize,
        version: u64,
        morph_fp: u64,
        group_palette_fp: u64,
        node_ov_bits: [u32; 16],
        clay_tint: [u8; 4],
        structural_flags: u32,
        cast_shadow: bool,
    },
    Unique(NodeId),
}

struct LowPolyMember<'a> {
    node_id: NodeId,
    mesh: &'a Arc<tessel_core::PolyMesh>,
    node_mat: glam::Mat4,
    rest_node_mat: glam::Mat4,
    is_skinned: bool,
    rig_key: Option<&'a str>,
    bone_offset: u16,
    is_translucent: bool,
    has_anim_override: bool,
    node_rest_skin_fp: u64,
    morph_fp: u64,
    group_palette_fp: u64,
    has_custom: bool,
    node_ov: tessel_core::NodeMaterialOverride,
    arena_key: GroupArenaKey,
    clay_tint: [u8; 4],
    structural_flags: u32,
    cast_shadow: bool,
}

struct PreparedLowPolyGroup<'a> {
    members: Vec<LowPolyMember<'a>>,
    leader_id: NodeId,
    local_geo_fp: u64,
    custom_cache_fp: u64,
    inst_start: u32,
    inst_count: u32,
    any_flipped_winding: bool,
    draw_id: u64,
    cache_hit: bool,
}

struct BuiltLowPolyGroup {
    prep_idx: usize,
    verts: Vec<StudioVertex3D>,
    rest_skin_verts: Vec<GpuRestSkinVertex>,
    used_bones: Vec<u16>,
    indices: Vec<u32>,
    local_bounds: ([f32; 3], [f32; 3]),
    local_centroid: [f32; 3],
}

pub(super) struct PreparedPixel3D {
    pub(super) node_id: NodeId,
    pub(super) draw_id: u64,
    pub(super) cache_fp: u64,
    pub(super) arena_key: GroupArenaKey,
    pub(super) world_aabb: ([f32; 3], [f32; 3]),
    pub(super) world_centroid: [f32; 3],
    pub(super) instance_start: u32,
    pub(super) flipped_winding: bool,
    pub(super) cast_shadow: bool,
    pub(super) clay_tint: [u8; 4],
    pub(super) structural_flags: u32,
    pub(super) half_w: f32,
    pub(super) height: f32,
    pub(super) needs_upload: bool,
}

fn evaluate_morphed_mesh(
    scene: &SceneState,
    leader_id: NodeId,
    mesh: &tessel_core::PolyMesh,
) -> Option<tessel_core::PolyMesh> {
    let has_active_morph = mesh.morphs.iter().any(|m| {
        scene
            .effective_morph_weight(leader_id, &m.name)
            .unwrap_or(m.default_weight)
            .abs()
            > 1e-5
    });
    if !has_active_morph {
        return None;
    }
    let mut deformed = mesh.clone();
    let has_normal_deltas = mesh.morphs.iter().any(|m| !m.normal_deltas.is_empty());
    let computed_base_normals = has_normal_deltas.then(|| {
        let mut acc = vec![glam::Vec3::ZERO; deformed.vertices.len()];
        for face in &deformed.faces {
            if face.vertices.len() < 3 {
                continue;
            }
            let Some(&i0) = face.vertices.first() else {
                continue;
            };
            let Some(&p0) = deformed.vertices.get(i0) else {
                continue;
            };
            for fan in 1..(face.vertices.len() - 1) {
                let (Some(&i1), Some(&i2)) = (face.vertices.get(fan), face.vertices.get(fan + 1))
                else {
                    continue;
                };
                let (Some(&p1), Some(&p2)) = (deformed.vertices.get(i1), deformed.vertices.get(i2))
                else {
                    continue;
                };
                let cross = (p1 - p0).cross(p2 - p0);
                if cross.length_squared() > 1e-10 {
                    acc[i0] += cross;
                    acc[i1] += cross;
                    acc[i2] += cross;
                }
            }
        }
        for n in &mut acc {
            *n = n.normalize_or_zero();
            if n.length_squared() < 1e-6 {
                *n = glam::Vec3::Y;
            }
        }
        acc
    });
    for morph in &mesh.morphs {
        let w = scene
            .effective_morph_weight(leader_id, &morph.name)
            .unwrap_or(morph.default_weight);
        if w.abs() <= 1e-5 {
            continue;
        }
        for (&vi, &delta) in &morph.deltas {
            if let Some(pos) = deformed.vertices.get_mut(vi) {
                *pos += delta * w;
            }
        }
        for (&vi, &nd) in &morph.normal_deltas {
            let base_n = deformed
                .proxy_normals
                .get(&vi)
                .copied()
                .or_else(|| {
                    computed_base_normals
                        .as_ref()
                        .and_then(|bn| bn.get(vi).copied())
                })
                .unwrap_or(glam::Vec3::Y);
            deformed
                .proxy_normals
                .insert(vi, (base_n + nd * w).normalize_or_zero());
        }
    }
    Some(deformed)
}

fn expand_billboard_bounds(
    mode: tessel_core::BillboardMode,
    raw: ([f32; 3], [f32; 3]),
) -> ([f32; 3], [f32; 3]) {
    match mode {
        tessel_core::BillboardMode::None => raw,
        tessel_core::BillboardMode::Cylindrical => {
            let r_xz = raw.0[0]
                .abs()
                .max(raw.1[0].abs())
                .max(raw.0[2].abs())
                .max(raw.1[2].abs());
            ([-r_xz, raw.0[1], -r_xz], [r_xz, raw.1[1], r_xz])
        }
        tessel_core::BillboardMode::Spherical => {
            let r = raw
                .0
                .iter()
                .chain(raw.1.iter())
                .map(|v| v.abs())
                .fold(0.0_f32, f32::max);
            ([-r, -r, -r], [r, r, r])
        }
    }
}

fn build_dirty_poly_group(
    prep_idx: usize,
    prepared: &[PreparedLowPolyGroup<'_>],
    scene: &SceneState,
    rig_skins: &BTreeMap<Option<&str>, RigSkinEntry>,
    need_outline_normals: bool,
) -> BuiltLowPolyGroup {
    let prep = &prepared[prep_idx];
    let leader = &prep.members[0];
    let leader_id = prep.leader_id;
    let mesh = leader.mesh;

    let morphed_mesh = evaluate_morphed_mesh(scene, leader_id, mesh);
    let morphed_or_base = morphed_mesh.as_ref().unwrap_or(mesh);
    let modified_mesh = if has_active_modifiers(mesh) {
        Some(tessel_core::evaluate_modifier_stack(
            morphed_or_base,
            &mesh.modifiers,
        ))
    } else {
        None
    };
    let active_mesh = modified_mesh.as_ref().unwrap_or(morphed_or_base);
    let skin_base_mesh = if modified_mesh.is_some() {
        active_mesh
    } else {
        mesh
    };
    let tri = active_mesh.to_triangulated_flat();

    let group_palette = scene
        .has_group_palette_override(leader_id)
        .then(|| scene.palette_for_node(leader_id));
    let fallback_palette = group_palette.map(|_| &scene.palette);
    let skin_solver = rig_skins.get(&leader.rig_key).map(|e| &e.solver);
    let (verts, rest_skin_verts, used_bones, raw_bounds, local_centroid) = if leader.is_skinned {
        let rest_out = build_lowpoly_rest_skin_vertices(&RestSkinBuildParams {
            tri: &tri,
            active_mesh,
            base_mesh: skin_base_mesh,
            node_id: leader_id,
            rest_node_mat: &leader.rest_node_mat,
            skin_solver,
            bone_offset: leader.bone_offset,
            has_custom: leader.has_custom,
            need_outline_normals,
            group_palette,
            fallback_palette,
        });
        (
            Vec::new(),
            rest_out.verts,
            rest_out.used_bones,
            rest_out.local_bounds,
            rest_out.local_centroid,
        )
    } else {
        let v = build_lowpoly_studio_vertices(&LowPolyVertexBuildParams {
            tri: &tri,
            active_mesh,
            base_mesh: skin_base_mesh,
            node_id: leader_id,
            node_mat: &glam::Mat4::IDENTITY,
            normal_mat: &glam::Mat4::IDENTITY,
            rest_node_mat: &leader.rest_node_mat,
            skin: None,
            has_custom: leader.has_custom,
            need_outline_normals,
            group_palette,
            fallback_palette,
        });
        let rb = compute_bounds_of(&v);
        let rc = compute_centroid_of(&v);
        (v, Vec::new(), Vec::new(), rb, rc)
    };

    BuiltLowPolyGroup {
        prep_idx,
        verts,
        rest_skin_verts,
        used_bones,
        indices: tri.indices,
        local_bounds: expand_billboard_bounds(mesh.material.billboard_mode, raw_bounds),
        local_centroid,
    }
}

fn compute_group_world_bounds(
    members: &[LowPolyMember<'_>],
    local_bounds: ([f32; 3], [f32; 3]),
    used_bones: &[u16],
    skin_mats: &[glam::Mat4],
    scene: &SceneState,
) -> ([f32; 3], [f32; 3]) {
    let mut out = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for member in members {
        let wb = if member.is_skinned {
            compute_skinned_world_aabb(local_bounds, member.node_mat, used_bones, skin_mats)
        } else {
            transform_aabb(member.node_mat, local_bounds)
        };
        merge_bounds(&mut out, wb);
        if !member.is_skinned {
            if let Some(extra_instances) = scene.mesh_instances.get(&member.node_id) {
                for tr in extra_instances {
                    let inst_mat = glam::Mat4::from_scale_rotation_translation(
                        tr.scale,
                        tessel_core::safe_quat_normalize(tr.rotation),
                        tr.translation,
                    );
                    merge_bounds(
                        &mut out,
                        transform_aabb(member.node_mat * inst_mat, local_bounds),
                    );
                }
            }
        }
    }
    out
}

fn make_poly_custom_upload<'a>(
    prep: &PreparedLowPolyGroup<'a>,
    world_aabb: ([f32; 3], [f32; 3]),
    world_centroid: [f32; 3],
    preallocated_buffers: Option<(wgpu::Buffer, wgpu::Buffer)>,
    vertices: Vec<StudioVertex3D>,
    indices: Vec<u32>,
) -> CustomMeshUpload<'a> {
    let leader = &prep.members[0];
    let mesh = leader.mesh;
    let mut upload_mat = mesh.material;
    upload_mat.cast_shadow = leader.cast_shadow;
    CustomMeshUpload {
        cache_id: prep.draw_id,
        cache_fingerprint: prep.custom_cache_fp,
        arena_key: leader.arena_key.clone(),
        world_aabb,
        texture: mesh.texture.as_ref(),
        normal_map: mesh.normal_map.as_ref(),
        ao_map: mesh.ao_map.as_ref(),
        lightmap: mesh.lightmap.as_ref(),
        matcap_map: mesh.matcap_map.as_ref(),
        face_sdf_map: mesh.face_sdf_map.as_ref(),
        hatching_ramp_map: mesh.hatching_ramp_map.as_ref(),
        material: upload_mat,
        node_override: leader.node_ov,
        force_palette_lut: false,
        pixel_art_nearest: false,
        instance_start: prep.inst_start,
        instance_count: prep.inst_count,
        world_centroid,
        flipped_winding: prep.any_flipped_winding,
        structural_tint: leader.clay_tint,
        structural_flags: leader.structural_flags,
        preallocated_buffers,
        vertices,
        indices,
    }
}

impl ViewportRenderer {
    pub(super) fn sync_poly_meshes<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut Sync3DFrameState<'a>,
    ) -> usize {
        let lp_groups = self.group_poly_nodes(frame);
        let mut live_lowpoly_nodes: HashSet<NodeId> = HashSet::new();
        let (prepared_lp_groups, dirty_lp_indices) =
            self.prepare_poly_groups(frame, lp_groups, &mut live_lowpoly_nodes);

        let parallel_triangulated_meshes = if dirty_lp_indices.len() >= 2 {
            dirty_lp_indices.len()
        } else {
            0
        };
        let scene = frame.scene;
        let rig_skins = &frame.rig_skins;
        let need_outline_normals = frame.need_outline_normals;
        let built_lp_groups: Vec<BuiltLowPolyGroup> = if dirty_lp_indices.len() >= 2 {
            dirty_lp_indices
                .par_iter()
                .map(|&idx| {
                    build_dirty_poly_group(
                        idx,
                        &prepared_lp_groups,
                        scene,
                        rig_skins,
                        need_outline_normals,
                    )
                })
                .collect()
        } else {
            dirty_lp_indices
                .iter()
                .map(|&idx| {
                    build_dirty_poly_group(
                        idx,
                        &prepared_lp_groups,
                        scene,
                        rig_skins,
                        need_outline_normals,
                    )
                })
                .collect()
        };

        let mut built_lp_map: HashMap<usize, BuiltLowPolyGroup> =
            HashMap::with_capacity(built_lp_groups.len());
        for built in built_lp_groups {
            self.lowpoly_node_rebuild_count = self.lowpoly_node_rebuild_count.saturating_add(1);
            built_lp_map.insert(built.prep_idx, built);
        }

        let custom_static_buckets = self.commit_and_stage_poly_groups(
            device,
            queue,
            &prepared_lp_groups,
            &mut built_lp_map,
            frame,
        );
        self.emit_custom_static_batches(&prepared_lp_groups, custom_static_buckets, frame);
        self.cached_lowpoly_nodes
            .retain(|k, _| live_lowpoly_nodes.contains(k));
        parallel_triangulated_meshes
    }

    fn group_poly_nodes<'a>(&self, frame: &Sync3DFrameState<'a>) -> Vec<Vec<LowPolyMember<'a>>> {
        let scene = frame.scene;
        let mut lp_group_map: HashMap<LowPolyInstanceGroupKey, usize> = HashMap::new();
        let mut lp_groups: Vec<Vec<LowPolyMember<'a>>> = Vec::new();

        for (node_id, mesh) in &scene.lowpoly_meshes {
            if !frame.is_visible(*node_id) || mesh.faces.is_empty() {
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
            let rest_node_mat = if is_skinned {
                scene.node_rest_world_matrix(*node_id)
            } else {
                glam::Mat4::IDENTITY
            };
            let morph_fp = hash_morph_weights(scene, *node_id, mesh);
            let group_palette_fp = if scene.has_group_palette_override(*node_id) {
                hash_palette_rgba(scene.palette_for_node(*node_id))
            } else {
                0
            };
            let node_ov = scene.effective_node_material_override(*node_id);
            let has_custom = mesh.texture.is_some()
                || mesh.normal_map.is_some()
                || mesh.ao_map.is_some()
                || mesh.lightmap.is_some()
                || mesh.matcap_map.is_some()
                || mesh.face_sdf_map.is_some()
                || mesh.hatching_ramp_map.is_some()
                || mesh.material != tessel_core::MeshMaterial::default()
                || !node_ov.is_identity();
            let is_glass = mesh.material.transmission > 0.0;
            let is_translucent = is_glass
                || mesh.material.alpha_mode == tessel_core::AlphaMode::Blend
                || mesh.material.fresnel_fade_power > 1e-4
                || node_ov.fresnel_fade_power > 1e-4;

            let (arena_key, base_tint, base_flags, group_cast_shadow) =
                resolve_node_group_meta(scene, *node_id, CLAY_TINT_POLY, STRUCTURAL_FLAG_POLY);
            let (clay_tint, structural_flags) = if is_glass {
                (
                    CLAY_TINT_TRANSPARENT,
                    base_flags | STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
                )
            } else {
                (base_tint, base_flags)
            };
            let cast_shadow = group_cast_shadow && mesh.material.cast_shadow;

            let group_key = if is_skinned || is_translucent {
                LowPolyInstanceGroupKey::Unique(*node_id)
            } else if has_custom {
                LowPolyInstanceGroupKey::CustomShared {
                    arc_ptr: Arc::as_ptr(mesh) as usize,
                    version: mesh.version(),
                    morph_fp,
                    group_palette_fp,
                    node_ov_bits: [
                        node_ov.color_tint[0].to_bits(),
                        node_ov.color_tint[1].to_bits(),
                        node_ov.color_tint[2].to_bits(),
                        node_ov.roughness_offset.to_bits(),
                        node_ov.wrap_sss_strength.to_bits(),
                        node_ov.sss_tint[0].to_bits(),
                        node_ov.sss_tint[1].to_bits(),
                        node_ov.sss_tint[2].to_bits(),
                        node_ov.fresnel_fade_power.to_bits(),
                        node_ov.dissolve_noise_scale.to_bits(),
                        node_ov.dissolve_threshold.to_bits(),
                        node_ov.dissolve_edge_width.to_bits(),
                        node_ov.dissolve_edge_color[0].to_bits(),
                        node_ov.dissolve_edge_color[1].to_bits(),
                        node_ov.dissolve_edge_color[2].to_bits(),
                        node_ov.dissolve_edge_intensity.to_bits(),
                    ],
                    clay_tint,
                    structural_flags,
                    cast_shadow,
                }
            } else {
                LowPolyInstanceGroupKey::PaletteShared {
                    arena_key: arena_key.clone(),
                    arc_ptr: Arc::as_ptr(mesh) as usize,
                    version: mesh.version(),
                    morph_fp,
                    group_palette_fp,
                    clay_tint,
                    structural_flags,
                    cast_shadow,
                }
            };

            let has_anim_override = has_parent_override
                || scene.rig_for_node(*node_id).is_some_and(|(_, r)| {
                    r.node_transform_overrides.contains_key(node_id)
                        || r.node_parent_overrides.contains_key(node_id)
                });
            let member = LowPolyMember {
                node_id: *node_id,
                mesh,
                node_mat,
                rest_node_mat,
                is_skinned,
                rig_key,
                bone_offset,
                is_translucent,
                has_anim_override,
                node_rest_skin_fp,
                morph_fp,
                group_palette_fp,
                has_custom,
                node_ov,
                arena_key,
                clay_tint,
                structural_flags,
                cast_shadow,
            };
            if let Some(&idx) = lp_group_map.get(&group_key) {
                lp_groups[idx].push(member);
            } else {
                let idx = lp_groups.len();
                lp_group_map.insert(group_key, idx);
                lp_groups.push(vec![member]);
            }
        }
        lp_groups
    }

    fn prepare_poly_groups<'a>(
        &mut self,
        frame: &Sync3DFrameState<'a>,
        lp_groups: Vec<Vec<LowPolyMember<'a>>>,
        live_lowpoly_nodes: &mut HashSet<NodeId>,
    ) -> (Vec<PreparedLowPolyGroup<'a>>, Vec<usize>) {
        let scene = frame.scene;
        let mut prepared = Vec::with_capacity(lp_groups.len());
        let mut dirty_indices = Vec::new();

        for group_members in lp_groups {
            let Some(leader) = group_members.first() else {
                continue;
            };
            let leader_id = leader.node_id;
            let mesh = leader.mesh;
            live_lowpoly_nodes.insert(leader_id);

            let mut local_geo_fp = 0xcbf2_9ce4_8422_2325u64;
            local_geo_fp = fnv1a_u64(local_geo_fp, mesh.version());
            local_geo_fp = fnv1a_step(local_geo_fp, u8::from(mesh.smooth_shading));
            local_geo_fp = match mesh.auto_smooth_angle_deg {
                Some(deg) => fnv1a_f32(fnv1a_step(local_geo_fp, 1), deg),
                None => fnv1a_step(local_geo_fp, 0),
            };
            local_geo_fp = fnv1a_u64(local_geo_fp, leader.morph_fp);
            local_geo_fp = fnv1a_u64(local_geo_fp, leader.group_palette_fp);
            local_geo_fp = hash_mesh_modifiers(local_geo_fp, &mesh.modifiers);
            local_geo_fp = fnv1a_step(local_geo_fp, u8::from(leader.has_custom));
            local_geo_fp = fnv1a_step(local_geo_fp, u8::from(frame.need_outline_normals));
            local_geo_fp = fnv1a_step(local_geo_fp, u8::from(leader.is_skinned));
            local_geo_fp = fnv1a_step(
                local_geo_fp,
                match mesh.material.billboard_mode {
                    tessel_core::BillboardMode::None => 0,
                    tessel_core::BillboardMode::Cylindrical => 1,
                    tessel_core::BillboardMode::Spherical => 2,
                },
            );
            if leader.is_skinned {
                local_geo_fp = fnv1a_u64(local_geo_fp, leader.node_rest_skin_fp);
                local_geo_fp = hash_mat4(local_geo_fp, &leader.rest_node_mat);
            }

            let mut custom_cache_fp = local_geo_fp;
            custom_cache_fp = fnv1a_u64(custom_cache_fp, hash_mesh_material_state(&mesh.material));
            for v in leader.node_ov.color_tint {
                custom_cache_fp = fnv1a_f32(custom_cache_fp, v);
            }
            custom_cache_fp = hash_node_override_c2b(custom_cache_fp, leader.node_ov);
            custom_cache_fp = fnv1a_step(custom_cache_fp, u8::from(leader.cast_shadow));
            custom_cache_fp = fnv1a_step(
                custom_cache_fp,
                match mesh.material.billboard_mode {
                    tessel_core::BillboardMode::None => 0,
                    tessel_core::BillboardMode::Cylindrical => 1,
                    tessel_core::BillboardMode::Spherical => 2,
                },
            );
            custom_cache_fp = fnv1a_f32(custom_cache_fp, mesh.material.lightmap_intensity);
            custom_cache_fp = fnv1a_step(custom_cache_fp, u8::from(mesh.lightmap.is_some()));
            custom_cache_fp = fnv1a_u64(
                custom_cache_fp,
                u64::from(u32::from_le_bytes(leader.clay_tint))
                    ^ (u64::from(leader.structural_flags) << 32),
            );

            let inst_start = self.scratch_instances.len() as u32;
            let mut any_flipped_winding = false;
            for member in &group_members {
                let gpu_base_mat = if member.is_skinned {
                    glam::Mat4::IDENTITY
                } else {
                    member.node_mat
                };
                if gpu_base_mat.determinant() < 0.0 {
                    any_flipped_winding = true;
                }
                let model_index = self.scratch_model_matrices.len() as u32;
                self.scratch_model_matrices
                    .push(GpuModelMatrix::from_mat4(gpu_base_mat));
                self.scratch_instances
                    .push(InstanceRaw::identity_with_model(
                        model_index,
                        [1.0, 1.0, 1.0, 1.0],
                    ));
                if !member.is_skinned {
                    if let Some(extra_instances) = scene.mesh_instances.get(&member.node_id) {
                        let extra_tints = scene.mesh_instance_tints.get(&member.node_id);
                        for (inst_idx, tr) in extra_instances.iter().enumerate() {
                            let inst_mat = glam::Mat4::from_scale_rotation_translation(
                                tr.scale,
                                tessel_core::safe_quat_normalize(tr.rotation),
                                tr.translation,
                            );
                            if (gpu_base_mat * inst_mat).determinant() < 0.0 {
                                any_flipped_winding = true;
                            }
                            let tint = extra_tints
                                .and_then(|t| t.get(inst_idx))
                                .copied()
                                .unwrap_or([1.0, 1.0, 1.0, 1.0]);
                            self.scratch_instances.push(InstanceRaw::from_matrix(
                                inst_mat,
                                model_index,
                                tint,
                            ));
                        }
                    }
                }
            }
            let inst_count = self.scratch_instances.len() as u32 - inst_start;
            let draw_id = make_lowpoly_draw_id(leader_id);
            let is_static_opaque_custom =
                leader.has_custom && !leader.is_translucent && !leader.is_skinned;
            let cache_hit = self.cached_lowpoly_nodes.get(&leader_id).is_some_and(|c| {
                c.fingerprint == local_geo_fp
                    && if leader.is_skinned {
                        !c.has_geometry
                            || (c.is_gpu_skinned
                                && self
                                    .skinning_pool
                                    .has_mesh_with_fingerprint(draw_id, local_geo_fp)
                                && self.mesh_pass.has_custom_mesh(draw_id, custom_cache_fp))
                    } else if is_static_opaque_custom {
                        !c.has_geometry || !c.palette_vertices.is_empty()
                    } else {
                        !c.is_custom
                            || !c.has_geometry
                            || self.mesh_pass.has_custom_mesh(draw_id, custom_cache_fp)
                    }
            });
            let prep_idx = prepared.len();
            if !cache_hit {
                dirty_indices.push(prep_idx);
            }
            prepared.push(PreparedLowPolyGroup {
                members: group_members,
                leader_id,
                local_geo_fp,
                custom_cache_fp,
                inst_start,
                inst_count,
                any_flipped_winding,
                draw_id,
                cache_hit,
            });
        }
        (prepared, dirty_indices)
    }

    fn commit_and_stage_poly_groups<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        prepared: &[PreparedLowPolyGroup<'a>],
        built_lp_map: &mut HashMap<usize, BuiltLowPolyGroup>,
        frame: &mut Sync3DFrameState<'a>,
    ) -> BTreeMap<CustomStaticBatchKey, Vec<usize>> {
        let mut custom_static_buckets: BTreeMap<CustomStaticBatchKey, Vec<usize>> = BTreeMap::new();
        let skin_mats_slice = frame.skin_mats_slice().to_vec();

        for (prep_idx, prep) in prepared.iter().enumerate() {
            let leader = &prep.members[0];
            let leader_id = prep.leader_id;
            let mesh = leader.mesh;
            let is_billboard = mesh.material.billboard_mode != tessel_core::BillboardMode::None;
            let is_local_triplanar =
                mesh.material.triplanar_mapping && mesh.material.triplanar_local_space;
            let is_static_opaque_custom =
                leader.has_custom && !leader.is_translucent && !leader.is_skinned;
            let can_custom_static_batch = is_static_opaque_custom
                && !is_billboard
                && !is_local_triplanar
                && !leader.has_anim_override
                && prep.inst_count == 1
                && prep.members.len() == 1;

            let local_bounds = if let Some(built) = built_lp_map.remove(&prep_idx) {
                self.commit_built_poly_group(device, queue, prep, built, frame)
            } else if let Some(cached) = self.cached_lowpoly_nodes.get(&leader_id) {
                let lb = cached.local_bounds;
                let lc = cached.local_centroid;
                let ub = cached.used_bones.clone();
                let is_custom = cached.is_custom;
                let has_geo = cached.has_geometry;
                if !is_static_opaque_custom && prep.cache_hit && is_custom && has_geo {
                    let prealloc = if leader.is_skinned {
                        frame.live_skin_ids.insert(prep.draw_id);
                        let normal_mat = if leader.node_mat.determinant().abs() > 1e-8 {
                            leader.node_mat.inverse().transpose()
                        } else {
                            glam::Mat4::IDENTITY
                        };
                        self.skinning_pool.upsert_mesh(
                            device,
                            queue,
                            prep.draw_id,
                            prep.local_geo_fp,
                            None,
                            leader.node_mat,
                            normal_mat,
                            leader.clay_tint,
                            leader.structural_flags,
                        )
                    } else {
                        None
                    };
                    let wb = compute_group_world_bounds(
                        &prep.members,
                        lb,
                        &ub,
                        &skin_mats_slice,
                        frame.scene,
                    );
                    let world_centroid = if leader.is_skinned {
                        [
                            (wb.0[0] + wb.1[0]) * 0.5,
                            (wb.0[1] + wb.1[1]) * 0.5,
                            (wb.0[2] + wb.1[2]) * 0.5,
                        ]
                    } else {
                        leader
                            .node_mat
                            .transform_point3(glam::Vec3::from_array(lc))
                            .to_array()
                    };
                    frame.custom_items.push(make_poly_custom_upload(
                        prep,
                        wb,
                        world_centroid,
                        prealloc,
                        Vec::new(),
                        Vec::new(),
                    ));
                }
                lb
            } else {
                continue;
            };

            let Some(cached) = self.cached_lowpoly_nodes.get(&leader_id) else {
                continue;
            };
            if is_static_opaque_custom && cached.has_geometry {
                if can_custom_static_batch {
                    let mut mat_for_key = mesh.material;
                    mat_for_key.cast_shadow = leader.cast_shadow;
                    let batch_key = CustomStaticBatchKey {
                        arena_key: leader.arena_key.clone(),
                        material_fp: hash_mesh_material_state(&mat_for_key),
                        node_override_fp: hash_node_override_full(&leader.node_ov),
                        texture_set_fp: cached.texture_set_fp,
                        double_sided: mesh.material.double_sided,
                        cast_shadow: leader.cast_shadow,
                        clay_tint: leader.clay_tint,
                        structural_flags: leader.structural_flags,
                    };
                    custom_static_buckets
                        .entry(batch_key)
                        .or_default()
                        .push(prep_idx);
                } else {
                    let wb = compute_group_world_bounds(
                        &prep.members,
                        cached.local_bounds,
                        &[],
                        &[],
                        frame.scene,
                    );
                    let world_centroid = leader
                        .node_mat
                        .transform_point3(glam::Vec3::from_array(cached.local_centroid))
                        .to_array();
                    let gpu_hit = self
                        .mesh_pass
                        .has_custom_mesh(prep.draw_id, prep.custom_cache_fp);
                    frame.custom_items.push(make_poly_custom_upload(
                        prep,
                        wb,
                        world_centroid,
                        None,
                        if gpu_hit {
                            Vec::new()
                        } else {
                            cached.palette_vertices.clone()
                        },
                        if gpu_hit {
                            Vec::new()
                        } else {
                            cached.palette_indices.clone()
                        },
                    ));
                }
            } else if !cached.is_custom && cached.has_geometry {
                let is_static_batchable = !leader.is_skinned
                    && !leader.has_anim_override
                    && prep.inst_count == 1
                    && prep.members.len() == 1;
                frame
                    .arena_plans
                    .entry(leader.arena_key.clone())
                    .or_default()
                    .palette_meshes
                    .push(ArenaLowPolyEntry {
                        leader_node_id: leader_id,
                        node_mat: leader.node_mat,
                        is_static_batchable,
                        instance_start: prep.inst_start,
                        instance_count: prep.inst_count,
                        double_sided: mesh.material.double_sided || prep.any_flipped_winding,
                        material_double_sided: mesh.material.double_sided,
                        cast_shadow: leader.cast_shadow,
                        clay_tint: leader.clay_tint,
                        structural_flags: leader.structural_flags,
                    });
            }

            for member in &prep.members {
                let wb = if member.is_skinned {
                    compute_skinned_world_aabb(
                        local_bounds,
                        member.node_mat,
                        &cached.used_bones,
                        &skin_mats_slice,
                    )
                } else {
                    transform_aabb(member.node_mat, local_bounds)
                };
                merge_bounds(&mut frame.scene_bounds, wb);
                let gbounds = frame
                    .group_world_bounds
                    .entry(member.arena_key.clone())
                    .or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
                merge_bounds(gbounds, wb);
                if !member.is_skinned {
                    if let Some(extra_instances) = frame.scene.mesh_instances.get(&member.node_id) {
                        for tr in extra_instances {
                            let inst_mat = glam::Mat4::from_scale_rotation_translation(
                                tr.scale,
                                tessel_core::safe_quat_normalize(tr.rotation),
                                tr.translation,
                            );
                            let inst_wb = transform_aabb(member.node_mat * inst_mat, local_bounds);
                            merge_bounds(&mut frame.scene_bounds, inst_wb);
                            merge_bounds(gbounds, inst_wb);
                        }
                    }
                }
            }
        }
        custom_static_buckets
    }

    fn commit_built_poly_group<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        prep: &PreparedLowPolyGroup<'a>,
        built: BuiltLowPolyGroup,
        frame: &mut Sync3DFrameState<'a>,
    ) -> ([f32; 3], [f32; 3]) {
        let leader = &prep.members[0];
        let leader_id = prep.leader_id;
        let is_static_opaque_custom =
            leader.has_custom && !leader.is_translucent && !leader.is_skinned;
        let has_geo = if leader.is_skinned {
            !built.rest_skin_verts.is_empty() && !built.indices.is_empty()
        } else {
            !built.verts.is_empty() && !built.indices.is_empty()
        };
        let tex_set_fp = if leader.has_custom {
            hash_mesh_texture_set(leader.mesh)
        } else {
            0
        };
        let local_bounds = built.local_bounds;
        if leader.has_custom || leader.is_skinned {
            if is_static_opaque_custom {
                self.cached_lowpoly_nodes.insert(
                    leader_id,
                    CachedLowPolyNode {
                        fingerprint: prep.local_geo_fp,
                        texture_set_fp: tex_set_fp,
                        is_custom: true,
                        is_gpu_skinned: false,
                        has_geometry: has_geo,
                        used_bones: Vec::new(),
                        palette_vertices: built.verts,
                        palette_indices: built.indices,
                        local_bounds,
                        local_centroid: built.local_centroid,
                    },
                );
            } else {
                if has_geo {
                    let prealloc = if leader.is_skinned {
                        frame.live_skin_ids.insert(prep.draw_id);
                        let normal_mat = if leader.node_mat.determinant().abs() > 1e-8 {
                            leader.node_mat.inverse().transpose()
                        } else {
                            glam::Mat4::IDENTITY
                        };
                        self.skinning_pool.upsert_mesh(
                            device,
                            queue,
                            prep.draw_id,
                            prep.local_geo_fp,
                            Some(&built.rest_skin_verts),
                            leader.node_mat,
                            normal_mat,
                            leader.clay_tint,
                            leader.structural_flags,
                        )
                    } else {
                        None
                    };
                    let wb = compute_group_world_bounds(
                        &prep.members,
                        local_bounds,
                        &built.used_bones,
                        frame.skin_mats_slice(),
                        frame.scene,
                    );
                    let world_centroid = if leader.is_skinned {
                        [
                            (wb.0[0] + wb.1[0]) * 0.5,
                            (wb.0[1] + wb.1[1]) * 0.5,
                            (wb.0[2] + wb.1[2]) * 0.5,
                        ]
                    } else {
                        leader
                            .node_mat
                            .transform_point3(glam::Vec3::from_array(built.local_centroid))
                            .to_array()
                    };
                    frame.custom_items.push(make_poly_custom_upload(
                        prep,
                        wb,
                        world_centroid,
                        prealloc,
                        built.verts,
                        built.indices,
                    ));
                }
                self.cached_lowpoly_nodes.insert(
                    leader_id,
                    CachedLowPolyNode {
                        fingerprint: prep.local_geo_fp,
                        texture_set_fp: tex_set_fp,
                        is_custom: true,
                        is_gpu_skinned: leader.is_skinned,
                        has_geometry: has_geo,
                        used_bones: built.used_bones,
                        palette_vertices: Vec::new(),
                        palette_indices: Vec::new(),
                        local_bounds,
                        local_centroid: built.local_centroid,
                    },
                );
            }
        } else {
            self.cached_lowpoly_nodes.insert(
                leader_id,
                CachedLowPolyNode {
                    fingerprint: prep.local_geo_fp,
                    texture_set_fp: 0,
                    is_custom: false,
                    is_gpu_skinned: false,
                    has_geometry: has_geo,
                    used_bones: Vec::new(),
                    palette_vertices: built.verts,
                    palette_indices: built.indices,
                    local_bounds,
                    local_centroid: built.local_centroid,
                },
            );
        }
        local_bounds
    }

    fn emit_custom_static_batches<'a>(
        &self,
        prepared: &[PreparedLowPolyGroup<'a>],
        custom_static_buckets: BTreeMap<CustomStaticBatchKey, Vec<usize>>,
        frame: &mut Sync3DFrameState<'a>,
    ) {
        for (batch_key, prep_indices) in custom_static_buckets {
            if prep_indices.len() == 1 {
                let prep = &prepared[prep_indices[0]];
                let leader = &prep.members[0];
                let Some(cached) = self.cached_lowpoly_nodes.get(&prep.leader_id) else {
                    continue;
                };
                let wb = transform_aabb(leader.node_mat, cached.local_bounds);
                let world_centroid = leader
                    .node_mat
                    .transform_point3(glam::Vec3::from_array(cached.local_centroid))
                    .to_array();
                let gpu_hit = self
                    .mesh_pass
                    .has_custom_mesh(prep.draw_id, prep.custom_cache_fp);
                frame.custom_items.push(make_poly_custom_upload(
                    prep,
                    wb,
                    world_centroid,
                    None,
                    if gpu_hit {
                        Vec::new()
                    } else {
                        cached.palette_vertices.clone()
                    },
                    if gpu_hit {
                        Vec::new()
                    } else {
                        cached.palette_indices.clone()
                    },
                ));
                continue;
            }

            let first_leader = &prepared[prep_indices[0]].members[0];
            let batch_draw_id = make_static_custom_batch_draw_id(&batch_key);
            let mut batch_fp =
                fnv1a_step(0xcbf2_9ce4_8422_2325, u8::from(frame.need_outline_normals));
            batch_fp = fnv1a_u64(batch_fp, batch_key.material_fp);
            batch_fp = fnv1a_u64(batch_fp, batch_key.node_override_fp);
            batch_fp = fnv1a_u64(batch_fp, batch_key.texture_set_fp);
            batch_fp = fnv1a_step(batch_fp, u8::from(batch_key.double_sided));
            batch_fp = fnv1a_step(batch_fp, u8::from(batch_key.cast_shadow));
            batch_fp = fnv1a_u64(
                batch_fp,
                u64::from(u32::from_le_bytes(batch_key.clay_tint))
                    ^ (u64::from(batch_key.structural_flags) << 32),
            );
            let mut batch_world_bounds = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            let mut centroid_acc = glam::Vec3::ZERO;
            let mut total_verts = 0usize;
            let mut total_indices = 0usize;
            for &p_idx in &prep_indices {
                let prep = &prepared[p_idx];
                let member = &prep.members[0];
                if let Some(cached) = self.cached_lowpoly_nodes.get(&prep.leader_id) {
                    batch_fp = fnv1a_u64(batch_fp, prep.leader_id.0);
                    batch_fp = fnv1a_u64(batch_fp, cached.fingerprint);
                    batch_fp = hash_mat4(batch_fp, &member.node_mat);
                    merge_bounds(
                        &mut batch_world_bounds,
                        transform_aabb(member.node_mat, cached.local_bounds),
                    );
                    centroid_acc += member
                        .node_mat
                        .transform_point3(glam::Vec3::from_array(cached.local_centroid));
                    total_verts = total_verts.saturating_add(cached.palette_vertices.len());
                    total_indices = total_indices.saturating_add(cached.palette_indices.len());
                }
            }
            if total_verts == 0 || total_indices == 0 {
                continue;
            }
            frame.static_batch_count = frame.static_batch_count.saturating_add(1);
            frame.static_batched_mesh_count = frame
                .static_batched_mesh_count
                .saturating_add(prep_indices.len());
            let world_centroid = (centroid_acc / (prep_indices.len() as f32)).to_array();
            let batch_gpu_hit = self.mesh_pass.has_custom_mesh(batch_draw_id, batch_fp);
            let (batched_verts, batched_indices) = if batch_gpu_hit {
                (Vec::new(), Vec::new())
            } else {
                let mut verts = Vec::with_capacity(total_verts);
                let mut indices = Vec::with_capacity(total_indices);
                for &p_idx in &prep_indices {
                    let prep = &prepared[p_idx];
                    let member = &prep.members[0];
                    if let Some(cached) = self.cached_lowpoly_nodes.get(&prep.leader_id) {
                        let base = verts.len() as u32;
                        let flipped = member.node_mat.determinant() < 0.0;
                        verts.extend(
                            cached
                                .palette_vertices
                                .iter()
                                .copied()
                                .map(|v| bake_studio_vertex_world(v, &member.node_mat)),
                        );
                        extend_baked_indices(&mut indices, &cached.palette_indices, base, flipped);
                    }
                }
                (verts, indices)
            };
            let mut upload_mat = first_leader.mesh.material;
            upload_mat.cast_shadow = batch_key.cast_shadow;
            upload_mat.double_sided = batch_key.double_sided;
            frame.custom_items.push(CustomMeshUpload {
                cache_id: batch_draw_id,
                cache_fingerprint: batch_fp,
                arena_key: batch_key.arena_key,
                world_aabb: batch_world_bounds,
                texture: first_leader.mesh.texture.as_ref(),
                normal_map: first_leader.mesh.normal_map.as_ref(),
                ao_map: first_leader.mesh.ao_map.as_ref(),
                lightmap: first_leader.mesh.lightmap.as_ref(),
                matcap_map: first_leader.mesh.matcap_map.as_ref(),
                face_sdf_map: first_leader.mesh.face_sdf_map.as_ref(),
                hatching_ramp_map: first_leader.mesh.hatching_ramp_map.as_ref(),
                material: upload_mat,
                node_override: first_leader.node_ov,
                force_palette_lut: false,
                pixel_art_nearest: false,
                instance_start: frame.identity_instance_start,
                instance_count: 1,
                world_centroid,
                flipped_winding: false,
                structural_tint: batch_key.clay_tint,
                structural_flags: batch_key.structural_flags,
                preallocated_buffers: None,
                vertices: batched_verts,
                indices: batched_indices,
            });
        }
    }

    pub(super) fn prepare_pixel_3d_quads(
        &mut self,
        frame: &mut Sync3DFrameState<'_>,
    ) -> Vec<PreparedPixel3D> {
        let scene = frame.scene;
        let render_pixel_in_3d = !scene.pixel_canvases.is_empty()
            && (scene.view_renderer.active || !scene.render_refs.is_empty());
        let mut live_pixel_3d_nodes: HashSet<NodeId> = HashSet::new();
        let mut prepared = Vec::new();
        if render_pixel_in_3d {
            let palette_rgba_hash = hash_palette_rgba(&scene.palette);
            for (&node_id, canvas) in &scene.pixel_canvases {
                if !frame.is_visible(node_id) || canvas.width == 0 || canvas.height == 0 {
                    continue;
                }
                live_pixel_3d_nodes.insert(node_id);
                let (node_mat, _) = frame.effective_node_world(node_id);
                let flipped_winding = node_mat.determinant() < 0.0;
                let (arena_key, clay_tint, structural_flags, cast_shadow) =
                    resolve_node_group_meta(scene, node_id, CLAY_TINT_PIXEL, STRUCTURAL_FLAG_PIXEL);
                let mut tex_fp = 0xcbf2_9ce4_8422_2325u64;
                tex_fp = fnv1a_u64(tex_fp, canvas.dirty_tracker_uid());
                tex_fp = fnv1a_u64(tex_fp, canvas.dirty_seq());
                tex_fp = fnv1a_u64(tex_fp, u64::from(canvas.width));
                tex_fp = fnv1a_u64(tex_fp, u64::from(canvas.height));
                tex_fp = fnv1a_u64(tex_fp, canvas.active_frame as u64);
                tex_fp = fnv1a_u64(tex_fp, palette_rgba_hash);
                if self
                    .cached_pixel_3d_textures
                    .get(&node_id)
                    .is_none_or(|(prev_fp, _)| *prev_fp != tex_fp)
                {
                    let rgba = canvas.composite_frame_rgba(canvas.active_frame, &scene.palette);
                    let tex = tessel_core::MeshTexture {
                        width: canvas.width,
                        height: canvas.height,
                        rgba,
                    };
                    self.cached_pixel_3d_textures.insert(node_id, (tex_fp, tex));
                }

                let scale = scene.unit_scale.max(0.01);
                let half_w = (canvas.width as f32 * scale * 0.5).clamp(0.05, 100.0);
                let height = (canvas.height as f32 * scale).clamp(0.05, 100.0);
                let local_bounds = ([-half_w, 0.0, -0.01], [half_w, height, 0.01]);
                let world_aabb = transform_aabb(node_mat, local_bounds);
                let world_centroid = node_mat
                    .transform_point3(glam::Vec3::new(0.0, height * 0.5, 0.0))
                    .to_array();
                merge_bounds(&mut frame.scene_bounds, world_aabb);
                let gbounds = frame
                    .group_world_bounds
                    .entry(arena_key.clone())
                    .or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
                merge_bounds(gbounds, world_aabb);

                let model_index = self.scratch_model_matrices.len() as u32;
                self.scratch_model_matrices
                    .push(GpuModelMatrix::from_mat4(node_mat));
                let instance_start = self.scratch_instances.len() as u32;
                self.scratch_instances
                    .push(InstanceRaw::identity_with_model(
                        model_index,
                        [1.0, 1.0, 1.0, 1.0],
                    ));

                let draw_id = make_pixel_3d_draw_id(node_id);
                let mut cache_fp = fnv1a_f32(fnv1a_f32(tex_fp, half_w), height);
                cache_fp = fnv1a_step(cache_fp, u8::from(cast_shadow));
                cache_fp = fnv1a_u64(
                    cache_fp,
                    u64::from(u32::from_le_bytes(clay_tint)) ^ (u64::from(structural_flags) << 32),
                );
                let needs_upload = !self.mesh_pass.has_custom_mesh(draw_id, cache_fp);
                prepared.push(PreparedPixel3D {
                    node_id,
                    draw_id,
                    cache_fp,
                    arena_key,
                    world_aabb,
                    world_centroid,
                    instance_start,
                    flipped_winding,
                    cast_shadow,
                    clay_tint,
                    structural_flags,
                    half_w,
                    height,
                    needs_upload,
                });
            }
        }
        self.cached_pixel_3d_textures
            .retain(|k, _| live_pixel_3d_nodes.contains(k));
        prepared
    }
}
