#![allow(unused_imports, unused_variables)]
use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{Mat4, Vec3};
use serde_json::{json, Value};
use tessel_core::SceneState;

use super::{
    append_c2b_material_extras, build_material_extensions, build_palette_group_material_json, pad4,
    push_indices_accessor, push_normals_accessor, push_positions_accessor, push_uvs_accessor,
    push_view_strided, GlbExportMetadata, GlbExportOptions, GltfExtensionFlags,
};
use crate::error::IoError;
use crate::gltf::cache::GlbPngCache;
use crate::gltf::collect::CollectedMesh;
use crate::gltf::collect::PaletteMaterialGroup;
use crate::gltf::helpers::*;
use crate::gltf::optimize::format_palette_material_name;
use crate::gltf::optimize::{build_lod_scene_with_options, AtlasMergeSummary};
use crate::gltf::quantize::{
    deduplicate_collected_mesh, dequantization_scale, pack_indices_compact, quantize_normals_i8x4,
    quantize_positions_u16x4, try_quantize_uvs_u16x2, CustomPrimitiveBuffers,
};
use crate::ExportOptions;

pub(super) struct LodPackCtx<'a> {
    pub lod_ratios: &'a [f32],
    pub lod_source_scene: &'a SceneState,
    pub opts: &'a ExportOptions,
    pub glb_opts: &'a GlbExportOptions,
    pub scale: f32,
    pub palette_png: &'a Arc<[u8]>,
    pub palette_tex_index: &'a mut Option<usize>,
    pub palette_mat_index: &'a mut Option<usize>,
    pub palette_group_materials: &'a mut BTreeMap<PaletteMaterialGroup, usize>,
    pub palette_slot_materials: &'a mut BTreeMap<u8, usize>,
    pub png_cache: &'a mut GlbPngCache,
    pub png_bytes_to_tex_index: &'a mut BTreeMap<Vec<u8>, usize>,
    pub bin: Vec<u8>,
    pub buffer_views: Vec<Value>,
    pub accessors: Vec<Value>,
    pub images: Vec<Value>,
    pub textures: Vec<Value>,
    pub materials: Vec<Value>,
    pub meshes: Vec<Value>,
    pub nodes: Vec<Value>,
    pub root_nodes: Vec<usize>,
    pub animations: Vec<Value>,
    pub skins: Vec<Value>,
    pub ext_flags: GltfExtensionFlags,
    pub total_triangles: usize,
    pub instanced_node_count: usize,
    pub atlas_summary: AtlasMergeSummary,
    pub material_cache: BTreeMap<super::dedicated_meshes::MaterialKey, usize>,
    pub push_view: &'a super::PushViewFn<'a>,
    pub ensure_palette_tex: &'a super::EnsurePaletteTexFn<'a>,
}

pub(super) fn emit_lods_and_pack_glb(
    ctx: LodPackCtx<'_>,
) -> Result<(Vec<u8>, GlbExportMetadata), IoError> {
    let LodPackCtx {
        lod_ratios,
        lod_source_scene,
        opts,
        glb_opts,
        scale,
        palette_png,
        palette_tex_index,
        palette_mat_index,
        palette_group_materials,
        palette_slot_materials,
        png_cache,
        png_bytes_to_tex_index,
        mut bin,
        mut buffer_views,
        mut accessors,
        mut images,
        mut textures,
        mut materials,
        mut meshes,
        mut nodes,
        root_nodes,
        animations,
        skins,
        mut ext_flags,
        total_triangles,
        instanced_node_count,
        atlas_summary,
        material_cache,
        push_view,
        ensure_palette_tex,
    } = ctx;
    let push_view =
        |bin: &mut Vec<u8>, views: &mut Vec<Value>, bytes: &[u8], target: Option<u32>| {
            push_view(bin, views, bytes, target)
        };
    // Embed LOD1..LODn meshes & non-scene nodes via `MSFT_lod` + `extras.tessel_lods` (`D3b`)
    // reusing already-emitted materials and textures so viewers never z-fight LODs on top of LOD0.
    let mut embedded_lod_count = 0usize;
    if lod_ratios.len() > 1 {
        let mut lod_node_ids: Vec<usize> = Vec::new();
        let mut lod_meta_entries: Vec<Value> = Vec::new();
        for (lod_level, &ratio) in lod_ratios.iter().enumerate().skip(1) {
            let lod_scene = build_lod_scene_with_options(
                lod_source_scene,
                ratio,
                glb_opts.rebake_lod_normals,
                glb_opts.lod_normal_resolution,
            )?;
            let mut lod_prims: Vec<Value> = Vec::new();
            let mut lod_tris = 0usize;

            // Palette-driven geometry in this LOD level.
            let lod_untextured = CollectedMesh::from_scene_untextured(&lod_scene, scale, None);
            if !lod_untextured.positions.is_empty() && !lod_untextured.indices.is_empty() {
                let slot_entries: Vec<(Option<u8>, PaletteMaterialGroup, CollectedMesh)> =
                    if glb_opts.split_palette_materials {
                        lod_untextured
                            .split_by_palette_slot(&lod_scene.palette)
                            .into_iter()
                            .map(|(s, g, m)| (Some(s), g, m))
                            .collect()
                    } else {
                        lod_untextured
                            .split_by_palette_material(&lod_scene.palette)
                            .into_iter()
                            .map(|(g, m)| (None, g, m))
                            .collect()
                    };
                for (slot_opt, group, mut sub) in slot_entries {
                    if sub.positions.is_empty() || sub.indices.is_empty() {
                        continue;
                    }
                    if glb_opts.deduplicate_vertices {
                        deduplicate_collected_mesh(&mut sub);
                    }
                    let p_acc = push_positions_accessor(
                        &mut bin,
                        &mut buffer_views,
                        &mut accessors,
                        &sub.positions,
                        None,
                        &mut ext_flags,
                    );
                    let n_acc = push_normals_accessor(
                        &mut bin,
                        &mut buffer_views,
                        &mut accessors,
                        &sub.normals,
                        glb_opts.quantize_mesh,
                        &mut ext_flags,
                    );
                    let u_acc = push_uvs_accessor(
                        &mut bin,
                        &mut buffer_views,
                        &mut accessors,
                        &sub.uvs,
                        glb_opts.quantize_mesh,
                    );
                    let i_acc = push_indices_accessor(
                        &mut bin,
                        &mut buffer_views,
                        &mut accessors,
                        &sub.indices,
                        sub.positions.len(),
                    );
                    let tex_idx = ensure_palette_tex(
                        &mut *palette_tex_index,
                        &mut bin,
                        &mut buffer_views,
                        &mut images,
                        &mut textures,
                    );
                    let mat_idx = if let Some(slot) = slot_opt {
                        if let Some(&existing) = palette_slot_materials.get(&slot) {
                            existing
                        } else {
                            let m_idx = materials.len();
                            let entry = tessel_core::PaletteIndex::new(slot)
                                .ok()
                                .and_then(|idx| lod_scene.palette.get(idx));
                            let mat_name = format_palette_material_name(slot, entry);
                            materials.push(build_palette_group_material_json(
                                mat_name,
                                tex_idx,
                                group,
                                &mut ext_flags,
                            ));
                            palette_slot_materials.insert(slot, m_idx);
                            m_idx
                        }
                    } else if let Some(&existing) = palette_group_materials.get(&group) {
                        existing
                    } else {
                        let m_idx = materials.len();
                        let mat_name = if group.is_default {
                            "TesselPaletteMaterial".to_string()
                        } else {
                            format!("TesselPaletteMaterial_{m_idx}")
                        };
                        materials.push(build_palette_group_material_json(
                            mat_name,
                            tex_idx,
                            group,
                            &mut ext_flags,
                        ));
                        palette_group_materials.insert(group, m_idx);
                        m_idx
                    };
                    lod_prims.push(json!({
                        "attributes": {
                            "POSITION": p_acc,
                            "NORMAL": n_acc,
                            "TEXCOORD_0": u_acc
                        },
                        "indices": i_acc,
                        "material": mat_idx
                    }));
                    lod_tris += sub.indices.len() / 3;
                }
            }

            // Custom-textured / custom-material meshes in this LOD level.
            let lod_vis_anim = collect_visibility_animated_nodes(&lod_scene);
            let lod_trs_anim = collect_node_transform_animated(&lod_scene);
            for (nid, lp_mesh) in &lod_scene.lowpoly_meshes {
                let visible = lod_scene.nodes.get(nid).map(|n| n.visible).unwrap_or(true)
                    && !has_hidden_group_ancestor(&lod_scene, *nid);
                if !visible || lp_mesh.faces.is_empty() {
                    continue;
                }
                let is_custom = crate::gltf::helpers::is_custom_export_mesh(
                    &lod_scene,
                    *nid,
                    lp_mesh,
                    &lod_vis_anim,
                    &lod_trs_anim,
                );
                if !is_custom {
                    continue;
                }
                let (node_mat, normal_mat) = node_world_matrices(&lod_scene, *nid);
                let tri = lp_mesh.to_triangulated_flat();
                if tri.vertices.is_empty() || tri.indices.is_empty() {
                    continue;
                }
                let mut t_pos = Vec::with_capacity(tri.vertices.len());
                let mut t_norm = Vec::with_capacity(tri.vertices.len());
                let mut t_uv = Vec::with_capacity(tri.vertices.len());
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
                    }
                }
                let mut buf = CustomPrimitiveBuffers {
                    positions: t_pos,
                    normals: t_norm,
                    uvs: t_uv,
                    uv1s: None,
                    colors: None,
                    joints: None,
                    weights: None,
                    morphs: Vec::new(),
                    indices: tri.indices,
                };
                if glb_opts.deduplicate_vertices {
                    buf.deduplicate();
                }
                let p_acc = push_positions_accessor(
                    &mut bin,
                    &mut buffer_views,
                    &mut accessors,
                    &buf.positions,
                    None,
                    &mut ext_flags,
                );
                let n_acc = push_normals_accessor(
                    &mut bin,
                    &mut buffer_views,
                    &mut accessors,
                    &buf.normals,
                    glb_opts.quantize_mesh,
                    &mut ext_flags,
                );
                let u_acc = push_uvs_accessor(
                    &mut bin,
                    &mut buffer_views,
                    &mut accessors,
                    &buf.uvs,
                    glb_opts.quantize_mesh,
                );
                let i_acc = push_indices_accessor(
                    &mut bin,
                    &mut buffer_views,
                    &mut accessors,
                    &buf.indices,
                    buf.positions.len(),
                );
                let tex_idx = if let Some(tex) = &lp_mesh.texture {
                    let exported_tex =
                        if lp_mesh.material.alpha_mode == tessel_core::AlphaMode::Opaque {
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
                        let t_img_bv = push_view(&mut bin, &mut buffer_views, &tex_png, None);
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
                        &mut bin,
                        &mut buffer_views,
                        &mut images,
                        &mut textures,
                    )
                };
                let lod_norm_tex_idx = if glb_opts.rebake_lod_normals {
                    if let Some(norm_map) = &lp_mesh.normal_map {
                        let norm_png = png_cache.get_or_encode_rgba(
                            norm_map.width,
                            norm_map.height,
                            &norm_map.rgba,
                        )?;
                        let idx = if let Some(&existing) =
                            png_bytes_to_tex_index.get(norm_png.as_ref())
                        {
                            existing
                        } else {
                            let n_img_bv = push_view(&mut bin, &mut buffer_views, &norm_png, None);
                            let n_img_idx = images.len();
                            images.push(json!({ "bufferView": n_img_bv, "mimeType": "image/png" }));
                            let tidx = textures.len();
                            textures.push(json!({ "sampler": 0, "source": n_img_idx }));
                            png_bytes_to_tex_index.insert(norm_png.to_vec(), tidx);
                            tidx
                        };
                        Some(idx)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let mat_idx = if let Some(n_idx) = lod_norm_tex_idx {
                    let idx = materials.len();
                    materials.push(json!({
                        "name": format!("TesselLodMaterial_{idx}"),
                        "pbrMetallicRoughness": {
                            "baseColorTexture": { "index": tex_idx },
                            "metallicFactor": lp_mesh.material.metallic,
                            "roughnessFactor": lp_mesh.material.roughness
                        },
                        "normalTexture": { "index": n_idx }
                    }));
                    idx
                } else {
                    material_cache
                        .iter()
                        .find_map(|(k, &idx)| (k.tex_idx == tex_idx).then_some(idx))
                        .or(*palette_mat_index)
                        .unwrap_or_else(|| {
                            let idx = materials.len();
                            materials.push(json!({
                                "name": format!("TesselLodMaterial_{idx}"),
                                "pbrMetallicRoughness": {
                                    "baseColorTexture": { "index": tex_idx },
                                    "metallicFactor": lp_mesh.material.metallic,
                                    "roughnessFactor": lp_mesh.material.roughness
                                }
                            }));
                            idx
                        })
                };
                lod_prims.push(json!({
                    "attributes": {
                        "POSITION": p_acc,
                        "NORMAL": n_acc,
                        "TEXCOORD_0": u_acc
                    },
                    "indices": i_acc,
                    "material": mat_idx
                }));
                lod_tris += buf.indices.len() / 3;
            }

            if !lod_prims.is_empty() {
                let lod_mesh_idx = meshes.len();
                meshes.push(json!({
                    "name": format!("TesselMesh_LOD{lod_level}"),
                    "primitives": lod_prims
                }));
                let lod_node_idx = nodes.len();
                nodes.push(json!({
                    "name": format!("TesselAsset_LOD{lod_level}"),
                    "mesh": lod_mesh_idx
                }));
                lod_node_ids.push(lod_node_idx);
                lod_meta_entries.push(json!({
                    "level": lod_level,
                    "ratio": ratio,
                    "node": lod_node_idx,
                    "mesh": lod_mesh_idx,
                    "triangles": lod_tris
                }));
                embedded_lod_count += 1;
            }
        }

        if !lod_node_ids.is_empty() {
            ext_flags.msft_lod = true;
            let host_idx = root_nodes
                .iter()
                .copied()
                .find(|&idx| nodes.get(idx).and_then(|n| n.get("mesh")).is_some())
                .unwrap_or(0);
            if let Some(obj) = nodes[host_idx].as_object_mut() {
                let exts = obj
                    .entry("extensions")
                    .or_insert_with(|| json!({}))
                    .as_object_mut();
                if let Some(ext_map) = exts {
                    ext_map.insert("MSFT_lod".into(), json!({ "ids": lod_node_ids }));
                }
                let extras = obj
                    .entry("extras")
                    .or_insert_with(|| json!({}))
                    .as_object_mut();
                if let Some(ex_map) = extras {
                    ex_map.insert("tessel_lods".into(), Value::Array(lod_meta_entries));
                }
            }
        }
    }

    let final_material_count = materials.len();
    let final_unique_mesh_count = meshes.len();

    let mut gltf_json = json!({
        "asset": {
            "version": "2.0",
            "generator": "Tessel"
        },
        "scene": 0,
        "scenes": [{ "nodes": root_nodes }],
        "nodes": nodes,
        "samplers": [{
            "magFilter": 9728,
            "minFilter": 9728,
            "wrapS": 33071,
            "wrapT": 33071
        }],
        "images": images,
        "textures": textures,
        "materials": materials,
        "meshes": meshes,
        "bufferViews": buffer_views,
        "accessors": accessors
    });

    if !bin.is_empty() {
        gltf_json["buffers"] = json!([{ "byteLength": bin.len() }]);
    }
    if !animations.is_empty() {
        gltf_json["animations"] = Value::Array(animations);
    }
    let extensions_used = ext_flags.to_extensions_used();
    if !extensions_used.is_empty() {
        gltf_json["extensionsUsed"] = json!(extensions_used);
    }
    let extensions_required = ext_flags.to_extensions_required();
    if !extensions_required.is_empty() {
        gltf_json["extensionsRequired"] = json!(extensions_required);
    }
    if !skins.is_empty() {
        gltf_json["skins"] = Value::Array(skins);
    }

    let mut json_bytes = serde_json::to_vec(&gltf_json)?;
    pad4(&mut json_bytes, 0x20);

    let bin_chunk_len = if bin.is_empty() { 0 } else { 8 + bin.len() };
    let total_len = 12 + 8 + json_bytes.len() + bin_chunk_len;
    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());

    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F_534Au32.to_le_bytes()); // JSON
    glb.extend_from_slice(&json_bytes);

    if !bin.is_empty() {
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(&0x004E_4942u32.to_le_bytes()); // BIN
        glb.extend_from_slice(&bin);
    }

    Ok((
        glb,
        GlbExportMetadata {
            triangles: total_triangles,
            material_count: final_material_count,
            unique_mesh_count: final_unique_mesh_count,
            instanced_node_count,
            atlas_merged_textures: atlas_summary.merged_texture_count,
            atlas_dimensions: atlas_summary.atlas_dimensions,
            embedded_lod_count,
        },
    ))
}
