#![allow(unused_imports, unused_variables)]
use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{Mat4, Vec3};
use serde_json::{json, Value};
use tessel_core::{AutoSkinSolver, SceneState};

use super::{
    append_c2b_material_extras, build_material_extensions, build_palette_group_material_json,
    push_indices_accessor, push_normals_accessor, push_positions_accessor, push_uvs_accessor,
    push_view_strided, GlbExportOptions, GltfExtensionFlags,
};
use crate::error::IoError;
use crate::gltf::cache::GlbPngCache;
use crate::gltf::collect::{CollectedMesh, PaletteMaterialGroup};
use crate::gltf::helpers::*;
use crate::gltf::optimize::{format_palette_material_name, AtlasMergeSummary};
use crate::gltf::quantize::{
    deduplicate_collected_mesh, dequantization_scale, pack_indices_compact, quantize_normals_i8x4,
    quantize_positions_u16x4, try_quantize_uvs_u16x2, CustomMorphBuffers, CustomPrimitiveBuffers,
};
use crate::ExportOptions;

pub(super) struct DedicatedMeshCtx<'a> {
    pub scene: &'a SceneState,
    pub opts: &'a ExportOptions,
    pub glb_opts: &'a GlbExportOptions,
    pub scale: f32,
    pub up_rot: glam::Quat,
    pub pivot_shift: Vec3,
    pub inv_weight_xform: Mat4,
    pub skin_solver: &'a Option<AutoSkinSolver>,
    pub node_is_skinned: &'a dyn Fn(tessel_core::NodeId) -> bool,
    pub scoped_rig_owned_nodes: &'a std::collections::BTreeSet<tessel_core::NodeId>,
    pub instanced_nodes: &'a std::collections::BTreeSet<tessel_core::NodeId>,
    pub vis_animated_nodes: &'a std::collections::BTreeSet<tessel_core::NodeId>,
    pub node_trs_animated: &'a std::collections::BTreeSet<tessel_core::NodeId>,
    pub root_quant_bounds: Option<([f32; 3], [f32; 3])>,
    pub static_quant_bounds: Option<([f32; 3], [f32; 3])>,
    pub palette_png: &'a Arc<[u8]>,
    pub palette_tex_index: &'a mut Option<usize>,
    pub palette_mat_index: &'a mut Option<usize>,
    pub palette_slot_materials: &'a mut BTreeMap<u8, usize>,
    pub instanced_node_count: &'a mut usize,
    pub png_cache: &'a mut GlbPngCache,
    pub png_bytes_to_tex_index: &'a mut BTreeMap<Vec<u8>, usize>,
    pub bin: &'a mut Vec<u8>,
    pub buffer_views: &'a mut Vec<Value>,
    pub accessors: &'a mut Vec<Value>,
    pub images: &'a mut Vec<Value>,
    pub textures: &'a mut Vec<Value>,
    pub materials: &'a mut Vec<Value>,
    pub primitives: &'a mut Vec<Value>,
    pub static_primitives: &'a mut Vec<Value>,
    pub ext_flags: &'a mut GltfExtensionFlags,
    pub total_triangles: &'a mut usize,
    pub push_view: &'a super::PushViewFn<'a>,
    pub ensure_palette_tex: &'a super::EnsurePaletteTexFn<'a>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct MaterialKey {
    pub(super) tex_idx: usize,
    norm_tex_idx: Option<usize>,
    ao_tex_info: Option<(usize, u32)>,
    mr_tex_info: Option<(usize, u32)>,
    metallic_bits: u32,
    roughness_bits: u32,
    emissive_bits: [u32; 3],
    emissive_intensity_bits: u32,
    transmission_bits: u32,
    ior_bits: u32,
    double_sided: bool,
    alpha_key: (u8, u32),
    unlit: bool,
}

pub(super) enum DedicatedMeshPayload {
    Primitives(Vec<Value>, Vec<f64>, usize),
    SharedArc(usize, usize),
}

pub(super) struct DedicatedMeshOutput {
    pub morphed: Vec<(tessel_core::NodeId, DedicatedMeshPayload)>,
    pub instanced_exports: Vec<(tessel_core::NodeId, DedicatedMeshPayload)>,
    pub arc_mesh_prims: BTreeMap<usize, (Vec<Value>, usize)>,
    pub material_cache: BTreeMap<MaterialKey, usize>,
}

pub(super) fn emit_dedicated_meshes(
    ctx: DedicatedMeshCtx<'_>,
) -> Result<DedicatedMeshOutput, IoError> {
    let DedicatedMeshCtx {
        scene,
        opts,
        glb_opts,
        scale,
        up_rot,
        pivot_shift,
        inv_weight_xform,
        skin_solver,
        node_is_skinned,
        scoped_rig_owned_nodes,
        instanced_nodes,
        vis_animated_nodes,
        node_trs_animated,
        root_quant_bounds,
        static_quant_bounds,
        palette_png,
        palette_tex_index,
        palette_mat_index,
        palette_slot_materials,
        instanced_node_count,
        png_cache,
        png_bytes_to_tex_index,
        bin,
        buffer_views,
        accessors,
        images,
        textures,
        materials,
        primitives,
        static_primitives,
        ext_flags,
        total_triangles,
        push_view,
        ensure_palette_tex,
    } = ctx;
    let push_view =
        |bin: &mut Vec<u8>, views: &mut Vec<Value>, bytes: &[u8], target: Option<u32>| {
            push_view(bin, views, bytes, target)
        };
    // Export any Low-Poly meshes with custom RGBA texture, PBR material, or
    // morph targets as dedicated primitives (morphs need per-mesh targets,
    // which the merged palette mesh cannot carry).
    // Deduplicate identical PBR materials across nodes so multi-part assets avoid redundant draw calls.

    let mut material_cache: BTreeMap<MaterialKey, usize> = BTreeMap::new();
    if let (Some(ptex), Some(pmat)) = (*palette_tex_index, *palette_mat_index) {
        material_cache.insert(
            MaterialKey {
                tex_idx: ptex,
                norm_tex_idx: None,
                ao_tex_info: None,
                mr_tex_info: None,
                metallic_bits: 0.0_f32.to_bits(),
                roughness_bits: 0.85_f32.to_bits(),
                emissive_bits: [0.0_f32.to_bits(); 3],
                emissive_intensity_bits: 1.0_f32.to_bits(),
                transmission_bits: 0.0_f32.to_bits(),
                ior_bits: 1.5_f32.to_bits(),
                double_sided: false,
                alpha_key: (0, 0),
                unlit: false,
            },
            pmat,
        );
    }

    let mut arc_mesh_prims: BTreeMap<usize, (Vec<Value>, usize)> = BTreeMap::new();
    let mut morphed: Vec<(tessel_core::NodeId, DedicatedMeshPayload)> = Vec::new();
    let mut instanced_exports: Vec<(tessel_core::NodeId, DedicatedMeshPayload)> = Vec::new();
    for (node_id, lp_mesh) in &scene.lowpoly_meshes {
        if scoped_rig_owned_nodes.contains(node_id) {
            continue;
        }
        let is_instanced = instanced_nodes.contains(node_id);
        let is_local_trs_node = node_trs_animated.contains(node_id)
            || has_group_ancestor(scene, *node_id)
            || is_instanced;
        let is_morphed = is_morphed_export_node(
            scene,
            *node_id,
            lp_mesh,
            vis_animated_nodes,
            node_trs_animated,
        );
        let has_custom_material = lp_mesh.texture.is_some()
            || lp_mesh.normal_map.is_some()
            || lp_mesh.ao_map.is_some()
            || lp_mesh.roughness_map.is_some()
            || lp_mesh.lightmap.is_some()
            || !lp_mesh.vertex_colors.is_empty()
            || lp_mesh.material != tessel_core::MeshMaterial::default();
        // Same gate as `morphed_order` above: hidden nodes still export when a
        // visibility track animates them, via `is_morphed`.
        if !(scene.nodes.get(node_id).map(|n| n.visible).unwrap_or(true)
            || vis_animated_nodes.contains(node_id))
            || lp_mesh.faces.is_empty()
            || (!has_custom_material && !is_morphed && !is_instanced)
        {
            continue;
        }
        let is_skinned_node = node_is_skinned(*node_id) && !is_local_trs_node;
        let can_share_arc = is_instanced && lp_mesh.morphs.is_empty() && !is_skinned_node;
        let arc_ptr = Arc::as_ptr(lp_mesh) as usize;
        if can_share_arc {
            if let Some(&(_, base_tris)) = arc_mesh_prims.get(&arc_ptr) {
                if is_morphed {
                    morphed.push((
                        *node_id,
                        DedicatedMeshPayload::SharedArc(arc_ptr, base_tris),
                    ));
                } else {
                    instanced_exports.push((
                        *node_id,
                        DedicatedMeshPayload::SharedArc(arc_ptr, base_tris),
                    ));
                }
                *total_triangles += base_tris;
                *instanced_node_count += 1;
                continue;
            }
        }

        // Dedicated/instanced untextured default-material meshes split by palette slot so
        // consistent `Palette_NNN_Name` materials are preserved across groups and instances (`D3b`).
        if !has_custom_material
            && lp_mesh.morphs.is_empty()
            && !is_skinned_node
            && glb_opts.split_palette_materials
            && (is_local_trs_node || is_instanced)
        {
            let local_col = CollectedMesh::from_lowpoly_local(lp_mesh, scale);
            let slot_groups = local_col.split_by_palette_slot(&scene.palette);
            let mut slot_prims = Vec::with_capacity(slot_groups.len());
            let mut base_tris = 0usize;
            for (slot, group, mut sub) in slot_groups {
                if sub.positions.is_empty() || sub.indices.is_empty() {
                    continue;
                }
                if glb_opts.deduplicate_vertices {
                    deduplicate_collected_mesh(&mut sub);
                }
                let p_acc = push_positions_accessor(
                    &mut *bin,
                    &mut *buffer_views,
                    &mut *accessors,
                    &sub.positions,
                    None,
                    &mut *ext_flags,
                );
                let n_acc = push_normals_accessor(
                    &mut *bin,
                    &mut *buffer_views,
                    &mut *accessors,
                    &sub.normals,
                    glb_opts.quantize_mesh,
                    &mut *ext_flags,
                );
                let u_acc = push_uvs_accessor(
                    &mut *bin,
                    &mut *buffer_views,
                    &mut *accessors,
                    &sub.uvs,
                    glb_opts.quantize_mesh,
                );
                let i_acc = push_indices_accessor(
                    &mut *bin,
                    &mut *buffer_views,
                    &mut *accessors,
                    &sub.indices,
                    sub.positions.len(),
                );
                let tex_idx = ensure_palette_tex(
                    &mut *palette_tex_index,
                    &mut *bin,
                    &mut *buffer_views,
                    &mut *images,
                    &mut *textures,
                );
                let mat_idx = if let Some(&existing) = palette_slot_materials.get(&slot) {
                    existing
                } else {
                    let m_idx = materials.len();
                    let entry = tessel_core::PaletteIndex::new(slot)
                        .ok()
                        .and_then(|idx| scene.palette.get(idx));
                    let mat_name = format_palette_material_name(slot, entry);
                    materials.push(build_palette_group_material_json(
                        mat_name,
                        tex_idx,
                        group,
                        &mut *ext_flags,
                    ));
                    palette_slot_materials.insert(slot, m_idx);
                    if group.is_default && palette_mat_index.is_none() {
                        *palette_mat_index = Some(m_idx);
                    }
                    m_idx
                };
                slot_prims.push(json!({
                    "attributes": {
                        "POSITION": p_acc,
                        "NORMAL": n_acc,
                        "TEXCOORD_0": u_acc
                    },
                    "indices": i_acc,
                    "material": mat_idx
                }));
                base_tris += sub.indices.len() / 3;
            }
            if slot_prims.is_empty() {
                continue;
            }
            if can_share_arc {
                arc_mesh_prims.insert(arc_ptr, (slot_prims, base_tris));
                if is_morphed {
                    morphed.push((
                        *node_id,
                        DedicatedMeshPayload::SharedArc(arc_ptr, base_tris),
                    ));
                } else {
                    instanced_exports.push((
                        *node_id,
                        DedicatedMeshPayload::SharedArc(arc_ptr, base_tris),
                    ));
                }
            } else if is_morphed {
                morphed.push((
                    *node_id,
                    DedicatedMeshPayload::Primitives(slot_prims, Vec::new(), base_tris),
                ));
            } else {
                instanced_exports.push((
                    *node_id,
                    DedicatedMeshPayload::Primitives(slot_prims, Vec::new(), base_tris),
                ));
            }
            *total_triangles += base_tris;
            continue;
        }

        let (node_mat, normal_mat) = if is_local_trs_node {
            (Mat4::IDENTITY, Mat4::IDENTITY)
        } else {
            node_world_matrices(scene, *node_id)
        };
        let tri = lp_mesh.to_triangulated_flat();
        if tri.vertices.is_empty() || tri.indices.is_empty() {
            continue;
        }
        let mut t_pos = Vec::with_capacity(tri.vertices.len());
        let mut t_norm = Vec::with_capacity(tri.vertices.len());
        let mut t_uv = Vec::with_capacity(tri.vertices.len());
        let need_uv1 = (lp_mesh.ao_map.is_some()
            || lp_mesh.roughness_map.is_some()
            || lp_mesh.normal_map.is_some()
            || lp_mesh.lightmap.is_some())
            && lp_mesh.texture.is_none();
        let mut t_uv1 = if need_uv1 {
            Vec::with_capacity(tri.vertices.len())
        } else {
            Vec::new()
        };
        for v in &tri.vertices {
            let wp = node_mat.transform_point3(Vec3::from_array(v.position)) * scale;
            let wn = normal_mat
                .transform_vector3(Vec3::from_array(v.normal))
                .normalize_or_zero();
            t_pos.push(wp.to_array());
            t_norm.push(wn.to_array());
            if lp_mesh.texture.is_some() {
                t_uv.push(v.uv);
            } else {
                t_uv.push([(f32::from(v.palette_index.get()) + 0.5) / 256.0, 0.5]);
                if need_uv1 {
                    t_uv1.push(v.uv);
                }
            }
        }
        let t_colors = if !lp_mesh.vertex_colors.is_empty() {
            let mut cols = Vec::with_capacity(t_pos.len());
            for corner in 0..t_pos.len() {
                let c = tri
                    .source_indices
                    .get(corner)
                    .and_then(|src| lp_mesh.vertex_colors.get(src))
                    .copied()
                    .unwrap_or([1.0, 1.0, 1.0, 1.0]);
                cols.push(c);
            }
            Some(cols)
        } else {
            None
        };
        let (t_joints, t_weights) = if is_skinned_node {
            if let Some(solver) = &skin_solver {
                let mut j_vec = Vec::with_capacity(t_pos.len());
                let mut w_vec = Vec::with_capacity(t_pos.len());
                for (corner, &p) in t_pos.iter().enumerate() {
                    // Manual weight-paint overrides win over the auto solver.
                    let sw = tri
                        .source_indices
                        .get(corner)
                        .and_then(|src| lp_mesh.skin_weights.get(src))
                        .copied()
                        .unwrap_or_else(|| {
                            solver.weights_for_vertex(Some(*node_id), Vec3::from_array(p))
                        });
                    j_vec.push(sw.joints);
                    w_vec.push(sw.weights);
                }
                (Some(j_vec), Some(w_vec))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
        let mut custom_morphs = Vec::with_capacity(lp_mesh.morphs.len());
        let mut morph_weights = Vec::with_capacity(lp_mesh.morphs.len());
        for morph in &lp_mesh.morphs {
            let mut deltas = vec![[0.0f32; 3]; tri.vertices.len()];
            for (corner, src) in tri.source_indices.iter().enumerate() {
                if let Some(d) = morph.deltas.get(src) {
                    deltas[corner] = (node_mat.transform_vector3(*d) * scale).to_array();
                }
            }
            let norm_deltas = if !morph.normal_deltas.is_empty() {
                let mut n_deltas = vec![[0.0f32; 3]; tri.vertices.len()];
                for (corner, src) in tri.source_indices.iter().enumerate() {
                    if let Some(nd) = morph.normal_deltas.get(src) {
                        let base_n = Vec3::from_array(tri.vertices[corner].normal);
                        let base_world = normal_mat.transform_vector3(base_n).normalize_or_zero();
                        let morphed_world = normal_mat
                            .transform_vector3(base_n + *nd)
                            .normalize_or_zero();
                        n_deltas[corner] = (morphed_world - base_world).to_array();
                    }
                }
                Some(n_deltas)
            } else {
                None
            };
            custom_morphs.push(CustomMorphBuffers {
                pos_deltas: deltas,
                norm_deltas,
            });
            let w = if morph.default_weight.is_finite() {
                morph.default_weight.clamp(0.0, 1.0) as f64
            } else {
                0.0
            };
            morph_weights.push(w);
        }

        let mut custom_bufs = CustomPrimitiveBuffers {
            positions: t_pos,
            normals: t_norm,
            uvs: t_uv,
            uv1s: need_uv1.then_some(t_uv1),
            colors: t_colors,
            joints: t_joints,
            weights: t_weights,
            morphs: custom_morphs,
            indices: tri.indices.clone(),
        };
        if glb_opts.deduplicate_vertices {
            custom_bufs.deduplicate();
        }

        let lands_in_dedicated =
            !lp_mesh.morphs.is_empty() || vis_animated_nodes.contains(node_id) || is_local_trs_node;
        let prim_quant_bounds = if lands_in_dedicated {
            None
        } else if is_skinned_node || skin_solver.is_none() {
            root_quant_bounds
        } else {
            static_quant_bounds
        };

        let p_acc = push_positions_accessor(
            &mut *bin,
            &mut *buffer_views,
            &mut *accessors,
            &custom_bufs.positions,
            prim_quant_bounds,
            &mut *ext_flags,
        );
        let n_acc = push_normals_accessor(
            &mut *bin,
            &mut *buffer_views,
            &mut *accessors,
            &custom_bufs.normals,
            glb_opts.quantize_mesh,
            &mut *ext_flags,
        );
        let u_acc = push_uvs_accessor(
            &mut *bin,
            &mut *buffer_views,
            &mut *accessors,
            &custom_bufs.uvs,
            glb_opts.quantize_mesh,
        );
        let i_acc = push_indices_accessor(
            &mut *bin,
            &mut *buffer_views,
            &mut *accessors,
            &custom_bufs.indices,
            custom_bufs.positions.len(),
        );

        let tex_idx = if let Some(tex) = &lp_mesh.texture {
            let exported_tex = if lp_mesh.material.alpha_mode == tessel_core::AlphaMode::Opaque {
                tessel_core::dilate_rgba_texture(tex, 2)
            } else {
                tex.clone()
            };
            let tex_png = png_cache.get_or_encode_rgba(
                exported_tex.width,
                exported_tex.height,
                &exported_tex.rgba,
            )?;
            if let Some(&existing) = png_bytes_to_tex_index.get(tex_png.as_ref()) {
                existing
            } else {
                let t_img_bv = push_view(&mut *bin, &mut *buffer_views, &tex_png, None);
                let img_idx = images.len();
                images.push(json!({ "bufferView": t_img_bv, "mimeType": "image/png" }));
                let idx = textures.len();
                textures.push(json!({ "sampler": 0, "source": img_idx }));
                png_bytes_to_tex_index.insert(tex_png.to_vec(), idx);
                idx
            }
        } else {
            ensure_palette_tex(
                &mut *palette_tex_index,
                &mut *bin,
                &mut *buffer_views,
                &mut *images,
                &mut *textures,
            )
        };

        let norm_tex_idx = if let Some(nmap) = &lp_mesh.normal_map {
            let norm_png = png_cache.get_or_encode_rgba(nmap.width, nmap.height, &nmap.rgba)?;
            if let Some(&existing) = png_bytes_to_tex_index.get(norm_png.as_ref()) {
                Some(existing)
            } else {
                let n_img_bv = push_view(&mut *bin, &mut *buffer_views, &norm_png, None);
                let n_img_idx = images.len();
                images.push(json!({ "bufferView": n_img_bv, "mimeType": "image/png" }));
                let n_tex_idx = textures.len();
                textures.push(json!({ "sampler": 0, "source": n_img_idx }));
                png_bytes_to_tex_index.insert(norm_png.to_vec(), n_tex_idx);
                Some(n_tex_idx)
            }
        } else {
            None
        };
        let u1_acc = custom_bufs.uv1s.as_ref().map(|uv1s| {
            push_uvs_accessor(
                &mut *bin,
                &mut *buffer_views,
                &mut *accessors,
                uv1s,
                glb_opts.quantize_mesh,
            )
        });
        // Pack ORM (R=Occlusion, G=Roughness, B=Metallic) glTF 2.0 texture when per-texel
        // roughness_map is present (`AR4.1`, `au-021`). Reuses the same texture for `occlusionTexture`
        // whenever `ao_map` matches dimensions so zero redundant PNGs are embedded.
        let orm_packed = if let Some(r_map) = &lp_mesh.roughness_map {
            let matching_ao = lp_mesh
                .ao_map
                .as_ref()
                .filter(|a| a.width == r_map.width && a.height == r_map.height);
            tessel_core::pack_orm_texture(
                matching_ao,
                Some(r_map),
                None,
                lp_mesh.material.roughness,
                lp_mesh.material.metallic,
            )
            .map(|tex| (tex, matching_ao.is_some()))
        } else {
            None
        };
        let orm_tex_info = if let Some((ref orm_tex, ao_embedded)) = orm_packed {
            let orm_png =
                png_cache.get_or_encode_rgba(orm_tex.width, orm_tex.height, &orm_tex.rgba)?;
            let o_tex_idx = if let Some(&existing) = png_bytes_to_tex_index.get(orm_png.as_ref()) {
                existing
            } else {
                let o_img_bv = push_view(&mut *bin, &mut *buffer_views, &orm_png, None);
                let o_img_idx = images.len();
                images.push(json!({ "bufferView": o_img_bv, "mimeType": "image/png" }));
                let idx = textures.len();
                textures.push(json!({ "sampler": 0, "source": o_img_idx }));
                png_bytes_to_tex_index.insert(orm_png.to_vec(), idx);
                idx
            };
            let tex_coord = if need_uv1 { 1u32 } else { 0u32 };
            Some((o_tex_idx, tex_coord, ao_embedded))
        } else {
            None
        };
        let mr_tex_info = orm_tex_info.map(|(idx, tc, _)| (idx, tc));
        let ao_tex_info = if let Some((o_idx, tc, true)) = orm_tex_info {
            Some((o_idx, tc))
        } else if let Some(ao_map) = &lp_mesh.ao_map {
            let ao_png = png_cache.get_or_encode_rgba(ao_map.width, ao_map.height, &ao_map.rgba)?;
            let a_tex_idx = if let Some(&existing) = png_bytes_to_tex_index.get(ao_png.as_ref()) {
                existing
            } else {
                let a_img_bv = push_view(&mut *bin, &mut *buffer_views, &ao_png, None);
                let a_img_idx = images.len();
                images.push(json!({ "bufferView": a_img_bv, "mimeType": "image/png" }));
                let idx = textures.len();
                textures.push(json!({ "sampler": 0, "source": a_img_idx }));
                png_bytes_to_tex_index.insert(ao_png.to_vec(), idx);
                idx
            };
            let tex_coord = if need_uv1 { 1u32 } else { 0u32 };
            Some((a_tex_idx, tex_coord))
        } else {
            None
        };
        let lightmap_tex_info = if let Some(lm) = &lp_mesh.lightmap {
            let lm_png = png_cache.get_or_encode_rgba(lm.width, lm.height, &lm.rgba)?;
            let lm_tex_idx = if let Some(&existing) = png_bytes_to_tex_index.get(lm_png.as_ref()) {
                existing
            } else {
                let lm_img_bv = push_view(&mut *bin, &mut *buffer_views, &lm_png, None);
                let lm_img_idx = images.len();
                images.push(json!({ "bufferView": lm_img_bv, "mimeType": "image/png" }));
                let idx = textures.len();
                textures.push(json!({ "sampler": 0, "source": lm_img_idx }));
                png_bytes_to_tex_index.insert(lm_png.to_vec(), idx);
                idx
            };
            let tex_coord = if need_uv1 { 1u32 } else { 0u32 };
            Some((lm_tex_idx, tex_coord))
        } else {
            None
        };
        let alpha_key = match lp_mesh.material.alpha_mode {
            tessel_core::AlphaMode::Opaque => (0u8, 0u32),
            tessel_core::AlphaMode::Mask { cutoff } => (1u8, cutoff.to_bits()),
            tessel_core::AlphaMode::Blend => (2u8, 0u32),
        };
        let mat_key = MaterialKey {
            tex_idx,
            norm_tex_idx,
            ao_tex_info,
            mr_tex_info,
            metallic_bits: lp_mesh.material.metallic.to_bits(),
            roughness_bits: lp_mesh.material.roughness.to_bits(),
            emissive_bits: [
                lp_mesh.material.emissive[0].to_bits(),
                lp_mesh.material.emissive[1].to_bits(),
                lp_mesh.material.emissive[2].to_bits(),
            ],
            emissive_intensity_bits: lp_mesh.material.emissive_intensity.to_bits(),
            transmission_bits: lp_mesh.material.transmission.to_bits(),
            ior_bits: lp_mesh.material.ior.to_bits(),
            double_sided: lp_mesh.material.double_sided,
            alpha_key,
            unlit: lp_mesh.material.unlit,
        };
        let has_npr_extras = lp_mesh.matcap_map.is_some()
            || lp_mesh.face_sdf_map.is_some()
            || lp_mesh.hatching_ramp_map.is_some()
            || lp_mesh.material.matcap_strength > 0.0
            || lp_mesh.material.face_sdf_light_override.is_some()
            || (lp_mesh.material.hatching_scale - 1.0).abs() > 1e-4;
        let has_c2b_extras = lp_mesh.material.has_c2b_shading();
        let has_billboard_extras =
            lp_mesh.material.billboard_mode != tessel_core::BillboardMode::None;
        let has_lightmap_extras =
            lightmap_tex_info.is_some() || (lp_mesh.material.lightmap_intensity - 1.0).abs() > 1e-4;
        let has_any_extras =
            has_npr_extras || has_c2b_extras || has_billboard_extras || has_lightmap_extras;
        let cached_idx = if !has_any_extras {
            material_cache.get(&mat_key).copied()
        } else {
            None
        };
        let mat_idx = if let Some(existing) = cached_idx {
            existing
        } else {
            let idx = materials.len();
            let mut pbr_mr = json!({
                "baseColorTexture": { "index": tex_idx },
                "metallicFactor": if mr_tex_info.is_some() && lp_mesh.material.metallic > 0.0 {
                    1.0
                } else {
                    lp_mesh.material.metallic
                },
                "roughnessFactor": if mr_tex_info.is_some() {
                    1.0
                } else {
                    lp_mesh.material.roughness
                }
            });
            if let Some((mr_idx, mr_tc)) = mr_tex_info {
                pbr_mr["metallicRoughnessTexture"] = if mr_tc > 0 {
                    json!({ "index": mr_idx, "texCoord": mr_tc })
                } else {
                    json!({ "index": mr_idx })
                };
            }
            let mut mat_json = json!({
                "name": format!("TesselMeshMaterial_{}", idx),
                "pbrMetallicRoughness": pbr_mr
            });
            let has_emissive = lp_mesh.material.emissive.iter().any(|&c| c > 0.0);
            if has_emissive {
                mat_json["emissiveFactor"] = json!(lp_mesh.material.emissive);
            }
            if lp_mesh.material.double_sided {
                mat_json["doubleSided"] = json!(true);
            }
            match lp_mesh.material.alpha_mode {
                tessel_core::AlphaMode::Opaque => {
                    // Safe glTF 2.0 fallback when Fresnel soft-edge fade or dissolve is active (`C2b`).
                    if lp_mesh.material.fresnel_fade_power > 1e-4 {
                        mat_json["alphaMode"] = json!("BLEND");
                    } else if lp_mesh.material.dissolve_threshold > 1e-4 {
                        mat_json["alphaMode"] = json!("MASK");
                        mat_json["alphaCutoff"] = json!(0.5);
                    }
                }
                tessel_core::AlphaMode::Mask { cutoff } => {
                    mat_json["alphaMode"] = json!("MASK");
                    mat_json["alphaCutoff"] = json!(cutoff);
                }
                tessel_core::AlphaMode::Blend => {
                    mat_json["alphaMode"] = json!("BLEND");
                }
            }
            let exts = build_material_extensions(
                lp_mesh.material.unlit,
                has_emissive,
                lp_mesh.material.emissive_intensity,
                lp_mesh.material.transmission,
                lp_mesh.material.ior,
                &mut *ext_flags,
            );
            if !exts.is_empty() {
                mat_json["extensions"] = Value::Object(exts);
            }
            if let Some(n_tex_idx) = norm_tex_idx {
                mat_json["normalTexture"] = if need_uv1 {
                    json!({ "index": n_tex_idx, "texCoord": 1 })
                } else {
                    json!({ "index": n_tex_idx })
                };
            }
            if let Some((a_tex_idx, tex_coord)) = ao_tex_info {
                mat_json["occlusionTexture"] = if tex_coord > 0 {
                    json!({ "index": a_tex_idx, "texCoord": tex_coord })
                } else {
                    json!({ "index": a_tex_idx })
                };
            }
            if has_any_extras {
                let mut extras = serde_json::Map::new();
                if has_npr_extras {
                    extras.insert(
                        "tessel_has_matcap".into(),
                        json!(lp_mesh.matcap_map.is_some()),
                    );
                    extras.insert(
                        "tessel_has_face_sdf".into(),
                        json!(lp_mesh.face_sdf_map.is_some()),
                    );
                    extras.insert(
                        "tessel_has_hatching_ramp".into(),
                        json!(lp_mesh.hatching_ramp_map.is_some()),
                    );
                    extras.insert(
                        "tessel_matcap_strength".into(),
                        json!(lp_mesh.material.matcap_strength),
                    );
                    extras.insert(
                        "tessel_hatching_scale".into(),
                        json!(lp_mesh.material.hatching_scale),
                    );
                    if let Some(dir) = lp_mesh.material.face_sdf_light_override {
                        extras.insert("tessel_face_sdf_light_override".into(), json!(dir));
                    }
                }
                if has_c2b_extras {
                    append_c2b_material_extras(
                        &mut extras,
                        lp_mesh.material.wrap_sss_strength,
                        lp_mesh.material.sss_tint,
                        lp_mesh.material.fresnel_fade_power,
                        lp_mesh.material.dissolve_noise_scale,
                        lp_mesh.material.dissolve_threshold,
                    );
                }
                if has_billboard_extras {
                    extras.insert(
                        "tessel_billboard_mode".into(),
                        json!(lp_mesh.material.billboard_mode.as_str()),
                    );
                }
                if let Some((lm_tex_idx, tex_coord)) = lightmap_tex_info {
                    extras.insert(
                        "tessel_lightmap_texture".into(),
                        if tex_coord > 0 {
                            json!({ "index": lm_tex_idx, "texCoord": tex_coord })
                        } else {
                            json!({ "index": lm_tex_idx })
                        },
                    );
                }
                if has_lightmap_extras {
                    extras.insert(
                        "tessel_lightmap_intensity".into(),
                        json!(lp_mesh.material.lightmap_intensity),
                    );
                }
                mat_json["extras"] = serde_json::Value::Object(extras);
            } else {
                material_cache.insert(mat_key, idx);
            }
            materials.push(mat_json);
            idx
        };
        let mut custom_attrs = json!({
            "POSITION": p_acc,
            "NORMAL": n_acc,
            "TEXCOORD_0": u_acc
        });
        if let Some(u1_idx) = u1_acc {
            custom_attrs["TEXCOORD_1"] = json!(u1_idx);
        }
        if let Some(t_colors) = &custom_bufs.colors {
            let c_bv = push_view(
                &mut *bin,
                &mut *buffer_views,
                bytemuck::cast_slice(t_colors),
                Some(34962),
            );
            let c_acc = accessors.len();
            accessors.push(json!({
                "bufferView": c_bv, "componentType": 5126, "count": t_colors.len(), "type": "VEC4"
            }));
            custom_attrs["COLOR_0"] = json!(c_acc);
        }
        if let (Some(t_joints), Some(t_weights)) = (&custom_bufs.joints, &custom_bufs.weights) {
            let j_bv = push_view(
                &mut *bin,
                &mut *buffer_views,
                bytemuck::cast_slice(t_joints),
                Some(34962),
            );
            let w_bv = push_view(
                &mut *bin,
                &mut *buffer_views,
                bytemuck::cast_slice(t_weights),
                Some(34962),
            );
            let j_acc = accessors.len();
            accessors.push(json!({
                "bufferView": j_bv,
                "componentType": 5123,
                "count": t_joints.len(),
                "type": "VEC4"
            }));
            let w_acc = accessors.len();
            accessors.push(json!({
                "bufferView": w_bv,
                "componentType": 5126,
                "count": t_weights.len(),
                "type": "VEC4"
            }));
            custom_attrs["JOINTS_0"] = json!(j_acc);
            custom_attrs["WEIGHTS_0"] = json!(w_acc);
        }
        let base_tris = custom_bufs.indices.len() / 3;
        if !custom_bufs.morphs.is_empty() {
            let mut targets = Vec::with_capacity(custom_bufs.morphs.len());
            for morph_buf in &custom_bufs.morphs {
                let d_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&morph_buf.pos_deltas),
                    Some(34962),
                );
                let d_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": d_bv, "componentType": 5126, "count": morph_buf.pos_deltas.len(),
                    "type": "VEC3"
                }));
                let mut target_obj = json!({ "POSITION": d_acc });
                if let Some(n_deltas) = &morph_buf.norm_deltas {
                    let nd_bv = push_view(
                        &mut *bin,
                        &mut *buffer_views,
                        bytemuck::cast_slice(n_deltas),
                        Some(34962),
                    );
                    let nd_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": nd_bv, "componentType": 5126, "count": n_deltas.len(),
                        "type": "VEC3"
                    }));
                    target_obj["NORMAL"] = json!(nd_acc);
                }
                targets.push(target_obj);
            }
            // Targets are siblings of "attributes", not entries: morph
            // target dictionaries map attribute -> accessor index.
            let mut prim_json = json!({
                "attributes": custom_attrs,
                "indices": i_acc,
                "material": mat_idx
            });
            prim_json["targets"] = Value::Array(targets);
            morphed.push((
                *node_id,
                DedicatedMeshPayload::Primitives(vec![prim_json], morph_weights, base_tris),
            ));
        } else if vis_animated_nodes.contains(node_id) || is_morphed {
            let prim_json = json!({
                "attributes": custom_attrs,
                "indices": i_acc,
                "material": mat_idx
            });
            if can_share_arc {
                arc_mesh_prims.insert(arc_ptr, (vec![prim_json], base_tris));
                morphed.push((
                    *node_id,
                    DedicatedMeshPayload::SharedArc(arc_ptr, base_tris),
                ));
            } else {
                morphed.push((
                    *node_id,
                    DedicatedMeshPayload::Primitives(vec![prim_json], Vec::new(), base_tris),
                ));
            }
        } else if is_instanced {
            let prim_json = json!({
                "attributes": custom_attrs,
                "indices": i_acc,
                "material": mat_idx
            });
            if can_share_arc {
                arc_mesh_prims.insert(arc_ptr, (vec![prim_json], base_tris));
                instanced_exports.push((
                    *node_id,
                    DedicatedMeshPayload::SharedArc(arc_ptr, base_tris),
                ));
            } else {
                instanced_exports.push((
                    *node_id,
                    DedicatedMeshPayload::Primitives(vec![prim_json], Vec::new(), base_tris),
                ));
            }
        } else {
            let prim_val = json!({
                "attributes": custom_attrs,
                "indices": i_acc,
                "material": mat_idx
            });
            if is_skinned_node || skin_solver.is_none() {
                primitives.push(prim_val);
            } else {
                static_primitives.push(prim_val);
            }
        }
        *total_triangles += base_tris;
    }

    Ok(DedicatedMeshOutput {
        morphed,
        instanced_exports,
        arc_mesh_prims,
        material_cache,
    })
}
