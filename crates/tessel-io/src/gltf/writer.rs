use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tessel_core::{AutoSkinSolver, SceneState};

use crate::error::IoError;
use crate::{prepare_scene_for_export, ExportOptions, ExportPreset};

use super::cache::{with_global_png_cache, GlbPngCache};
use super::collect::{CollectedMesh, PaletteMaterialGroup};
use super::optimize::{
    apply_texture_atlas_merging, build_lod_scene_with_options, collect_instanced_lowpoly_nodes,
    format_palette_material_name, AtlasMergeSummary,
};
use super::quantize::{
    deduplicate_collected_mesh, dequantization_scale, pack_indices_compact, quantize_normals_i8x4,
    quantize_positions_u16x4, try_quantize_uvs_u16x2, CustomMorphBuffers, CustomPrimitiveBuffers,
};

use tessel_core::math::default_true;

fn default_lod_normal_resolution() -> u32 {
    256
}

/// Extended glTF 2.0 Binary (`.glb`) export options controlling vertex welding,
/// `KHR_mesh_quantization` (`MF3`, `B7`), Auto-LOD generation, texture atlas merging,
/// shared-mesh instancing, and per-slot palette material naming (`D3b`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlbExportOptions {
    #[serde(default)]
    pub base: ExportOptions,
    /// Weld identical vertices (position + normal + UV + color + skin + morphs) into compact
    /// indexed buffers (`B7`, default `true`).
    #[serde(default = "default_true")]
    pub deduplicate_vertices: bool,
    /// Emit `KHR_mesh_quantization` (`BYTE` normalized normals, `UNSIGNED_SHORT` normalized UVs
    /// and static positions with node dequantization transforms) for smaller Godot 4 assets (`B7`).
    #[serde(default)]
    pub quantize_mesh: bool,
    /// Optional Auto-LOD triangle ratios (e.g. `[1.0, 0.5, 0.25]`, `D3b`).
    /// LOD0 is exported as the active scene; LOD1..LODn are embedded via `MSFT_lod` + `extras`.
    #[serde(default)]
    pub generate_lods: Vec<f32>,
    /// Merge compatible textured meshes into shared RGBA8 texture atlases on export (`D3b`).
    #[serde(default)]
    pub merge_texture_atlas: bool,
    /// Texture atlas packing configuration when `merge_texture_atlas` is enabled (`D3b`).
    #[serde(default)]
    pub atlas_options: tessel_core::AtlasOptions,
    /// Preserve shared `Arc<LowPolyMesh>` links and `SceneState::mesh_instances` as glTF
    /// shared-mesh nodes (`D3b`, default `true`).
    #[serde(default = "default_true")]
    pub preserve_instances: bool,
    /// Export each used palette slot with its own consistent material name (`Palette_NNN_Name`,
    /// `D3b`, default `true`).
    #[serde(default = "default_true")]
    pub split_palette_materials: bool,
    /// Re-bake tangent-space normal maps transferring LOD0 surface detail onto decimated lower LOD
    /// meshes during export (`AR4.1`, `au-028`, default `false`).
    #[serde(default)]
    pub rebake_lod_normals: bool,
    /// Resolution (`32..=1024`, default `256`) of re-baked LOD tangent-space normal maps (`AR4.1`).
    #[serde(default = "default_lod_normal_resolution")]
    pub lod_normal_resolution: u32,
}

impl Default for GlbExportOptions {
    fn default() -> Self {
        Self {
            base: ExportOptions::default(),
            deduplicate_vertices: true,
            quantize_mesh: false,
            generate_lods: Vec::new(),
            merge_texture_atlas: false,
            atlas_options: tessel_core::AtlasOptions::default(),
            preserve_instances: true,
            split_palette_materials: true,
            rebake_lod_normals: false,
            lod_normal_resolution: default_lod_normal_resolution(),
        }
    }
}

impl GlbExportOptions {
    pub fn from_export_options(base: ExportOptions) -> Self {
        Self {
            base,
            ..Self::default()
        }
    }

    pub fn quantized(base: ExportOptions) -> Self {
        Self {
            base,
            quantize_mesh: true,
            ..Self::default()
        }
    }
}

/// Telemetry returned alongside exported `.glb` bytes (`D3b`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GlbExportMetadata {
    pub triangles: usize,
    pub material_count: usize,
    pub unique_mesh_count: usize,
    pub instanced_node_count: usize,
    pub atlas_merged_textures: usize,
    pub atlas_dimensions: Option<[u32; 2]>,
    pub embedded_lod_count: usize,
}

#[derive(Default)]
struct GltfExtensionFlags {
    unlit: bool,
    emissive_strength: bool,
    transmission: bool,
    ior: bool,
    mesh_quantization: bool,
    msft_lod: bool,
}

impl GltfExtensionFlags {
    fn to_extensions_used(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.unlit {
            out.push("KHR_materials_unlit");
        }
        if self.emissive_strength {
            out.push("KHR_materials_emissive_strength");
        }
        if self.transmission {
            out.push("KHR_materials_transmission");
        }
        if self.ior {
            out.push("KHR_materials_ior");
        }
        if self.mesh_quantization {
            out.push("KHR_mesh_quantization");
        }
        if self.msft_lod {
            out.push("MSFT_lod");
        }
        out
    }

    fn to_extensions_required(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.mesh_quantization {
            out.push("KHR_mesh_quantization");
        }
        out
    }
}

fn build_material_extensions(
    unlit: bool,
    has_emissive: bool,
    emissive_intensity: f32,
    transmission: f32,
    ior: f32,
    flags: &mut GltfExtensionFlags,
) -> serde_json::Map<String, Value> {
    let mut exts = serde_json::Map::new();
    if unlit {
        flags.unlit = true;
        exts.insert("KHR_materials_unlit".into(), json!({}));
    }
    if has_emissive && (emissive_intensity - 1.0).abs() > 1e-4 {
        flags.emissive_strength = true;
        exts.insert(
            "KHR_materials_emissive_strength".into(),
            json!({ "emissiveStrength": emissive_intensity }),
        );
    }
    if transmission > 0.0 {
        flags.transmission = true;
        exts.insert(
            "KHR_materials_transmission".into(),
            json!({ "transmissionFactor": transmission }),
        );
    }
    if transmission > 0.0 || (ior - 1.5).abs() > 1e-4 {
        flags.ior = true;
        exts.insert("KHR_materials_ior".into(), json!({ "ior": ior }));
    }
    exts
}

/// Populates standard glTF 2.0 `extras` for C2b Wrap/SSS & Fresnel Dissolve metadata (`C2b`).
fn append_c2b_material_extras(
    extras: &mut serde_json::Map<String, Value>,
    wrap_sss_strength: f32,
    sss_tint: [f32; 3],
    fresnel_fade_power: f32,
    dissolve_noise_scale: f32,
    dissolve_threshold: f32,
) {
    if wrap_sss_strength > 1e-4 {
        extras.insert("tessel_wrap_sss_strength".into(), json!(wrap_sss_strength));
        extras.insert("tessel_sss_tint".into(), json!(sss_tint));
    }
    if fresnel_fade_power > 1e-4 {
        extras.insert(
            "tessel_fresnel_fade_power".into(),
            json!(fresnel_fade_power),
        );
    }
    if dissolve_threshold > 1e-4 {
        extras.insert(
            "tessel_dissolve_noise_scale".into(),
            json!(dissolve_noise_scale),
        );
        extras.insert(
            "tessel_dissolve_threshold".into(),
            json!(dissolve_threshold),
        );
    }
}

fn build_palette_group_material_json(
    name: String,
    tex_idx: usize,
    group: PaletteMaterialGroup,
    flags: &mut GltfExtensionFlags,
) -> Value {
    let mut mat_json = json!({
        "name": name,
        "pbrMetallicRoughness": {
            "baseColorTexture": { "index": tex_idx },
            "metallicFactor": group.metallic(),
            "roughnessFactor": group.roughness()
        }
    });
    let emissive_strength = group.emissive();
    let has_emissive = emissive_strength > 0.0;
    let ext_emissive_strength = if has_emissive {
        let base_rgb = group.emissive_rgb();
        if emissive_strength <= 1.0 {
            mat_json["emissiveFactor"] = json!([
                base_rgb[0] * emissive_strength,
                base_rgb[1] * emissive_strength,
                base_rgb[2] * emissive_strength
            ]);
            1.0
        } else {
            mat_json["emissiveFactor"] = json!(base_rgb);
            emissive_strength
        }
    } else {
        1.0
    };
    let exts = build_material_extensions(
        false,
        has_emissive,
        ext_emissive_strength,
        group.transmission(),
        group.ior(),
        flags,
    );
    if !exts.is_empty() {
        mat_json["extensions"] = Value::Object(exts);
    }
    // Safe standard glTF 2.0 alpha fallback for Fresnel fade / noise dissolve (`C2b`).
    if group.fresnel_fade_power() > 1e-4 {
        mat_json["alphaMode"] = json!("BLEND");
    } else if group.dissolve_threshold() > 1e-4 {
        mat_json["alphaMode"] = json!("MASK");
        mat_json["alphaCutoff"] = json!(0.5);
    }
    if group.has_c2b_shading() {
        let mut extras = serde_json::Map::new();
        append_c2b_material_extras(
            &mut extras,
            group.wrap_sss_strength(),
            group.sss_tint(),
            group.fresnel_fade_power(),
            group.dissolve_noise_scale(),
            group.dissolve_threshold(),
        );
        if !extras.is_empty() {
            mat_json["extras"] = Value::Object(extras);
        }
    }
    mat_json
}
use super::helpers::{
    align_quat_hemispheres, collect_node_transform_animated, collect_visibility_animated_nodes,
    expand_mixed_step_keyframes, has_group_ancestor, has_hidden_group_ancestor,
    is_cubic_interpolation, is_morphed_export_node, node_world_matrices, pack_cubicspline, pad4,
    sample_morph_keys,
};

fn push_view_strided(
    bin: &mut Vec<u8>,
    views: &mut Vec<Value>,
    bytes: &[u8],
    target: Option<u32>,
    byte_stride: Option<usize>,
) -> usize {
    let offset = bin.len();
    bin.extend_from_slice(bytes);
    let len = bytes.len();
    pad4(bin, 0);
    let idx = views.len();
    let mut entry = json!({
        "buffer": 0,
        "byteOffset": offset,
        "byteLength": len,
    });
    if let Some(t) = target {
        entry["target"] = json!(t);
    }
    if let Some(stride) = byte_stride {
        entry["byteStride"] = json!(stride);
    }
    views.push(entry);
    idx
}

fn push_positions_accessor(
    bin: &mut Vec<u8>,
    views: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
    positions: &[[f32; 3]],
    quantize_bounds: Option<([f32; 3], [f32; 3])>,
    ext_flags: &mut GltfExtensionFlags,
) -> usize {
    if let Some((mesh_min, mesh_max)) = quantize_bounds {
        let (bytes, q_min, q_max) = quantize_positions_u16x4(positions, mesh_min, mesh_max);
        let bv = push_view_strided(bin, views, &bytes, Some(34962), Some(8));
        ext_flags.mesh_quantization = true;
        let acc = accessors.len();
        accessors.push(json!({
            "bufferView": bv,
            "componentType": 5123,
            "normalized": true,
            "count": positions.len(),
            "type": "VEC3",
            "min": q_min,
            "max": q_max
        }));
        return acc;
    }
    let mut bmin = [f32::INFINITY; 3];
    let mut bmax = [f32::NEG_INFINITY; 3];
    for p in positions {
        for axis in 0..3 {
            bmin[axis] = bmin[axis].min(p[axis]);
            bmax[axis] = bmax[axis].max(p[axis]);
        }
    }
    let bv = push_view_strided(
        bin,
        views,
        bytemuck::cast_slice(positions),
        Some(34962),
        None,
    );
    let acc = accessors.len();
    accessors.push(json!({
        "bufferView": bv,
        "componentType": 5126,
        "count": positions.len(),
        "type": "VEC3",
        "min": bmin,
        "max": bmax
    }));
    acc
}

fn push_normals_accessor(
    bin: &mut Vec<u8>,
    views: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
    normals: &[[f32; 3]],
    quantize: bool,
    ext_flags: &mut GltfExtensionFlags,
) -> usize {
    if quantize {
        let bytes = quantize_normals_i8x4(normals);
        let bv = push_view_strided(bin, views, &bytes, Some(34962), Some(4));
        ext_flags.mesh_quantization = true;
        let acc = accessors.len();
        accessors.push(json!({
            "bufferView": bv,
            "componentType": 5120,
            "normalized": true,
            "count": normals.len(),
            "type": "VEC3"
        }));
        return acc;
    }
    let bv = push_view_strided(bin, views, bytemuck::cast_slice(normals), Some(34962), None);
    let acc = accessors.len();
    accessors.push(json!({
        "bufferView": bv,
        "componentType": 5126,
        "count": normals.len(),
        "type": "VEC3"
    }));
    acc
}

fn push_uvs_accessor(
    bin: &mut Vec<u8>,
    views: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
    uvs: &[[f32; 2]],
    quantize: bool,
) -> usize {
    if quantize {
        if let Some(bytes) = try_quantize_uvs_u16x2(uvs) {
            let bv = push_view_strided(bin, views, &bytes, Some(34962), Some(4));
            let acc = accessors.len();
            accessors.push(json!({
                "bufferView": bv,
                "componentType": 5123,
                "normalized": true,
                "count": uvs.len(),
                "type": "VEC2"
            }));
            return acc;
        }
    }
    let bv = push_view_strided(bin, views, bytemuck::cast_slice(uvs), Some(34962), None);
    let acc = accessors.len();
    accessors.push(json!({
        "bufferView": bv,
        "componentType": 5126,
        "count": uvs.len(),
        "type": "VEC2"
    }));
    acc
}

fn push_indices_accessor(
    bin: &mut Vec<u8>,
    views: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
    indices: &[u32],
    vertex_count: usize,
) -> usize {
    let (bytes, comp_type) = pack_indices_compact(indices, vertex_count);
    let bv = push_view_strided(bin, views, &bytes, Some(34963), None);
    let acc = accessors.len();
    accessors.push(json!({
        "bufferView": bv,
        "componentType": comp_type,
        "count": indices.len(),
        "type": "SCALAR"
    }));
    acc
}

/// Builds a valid glTF 2.0 Binary (`.glb`) with an embedded 256x1 nearest-neighbor palette PNG,
/// plus optional `CharacterRig` bone hierarchy nodes and `AnimationClip` channels.
pub fn export_glb_bytes(
    scene: &SceneState,
    preset: ExportPreset,
) -> Result<(Vec<u8>, usize), IoError> {
    export_glb_bytes_with_options(scene, ExportOptions::from_preset(preset))
}

/// Builds a valid glTF 2.0 Binary (`.glb`) honoring custom scale, up-axis, pivot, and selection filters (`S4`).
pub fn export_glb_bytes_with_options(
    orig_scene: &SceneState,
    opts: ExportOptions,
) -> Result<(Vec<u8>, usize), IoError> {
    export_glb_bytes_with_glb_options(
        orig_scene,
        GlbExportOptions::from_export_options(opts),
        None,
    )
}

/// Builds a valid glTF 2.0 Binary (`.glb`) with full control over vertex deduplication,
/// `KHR_mesh_quantization`, Auto-LODs, texture atlas merging, instancing, and an explicit
/// reusable [`GlbPngCache`] (`MF3`, `B7`, `D3b`).
pub fn export_glb_bytes_with_glb_options(
    orig_scene: &SceneState,
    glb_opts: GlbExportOptions,
    png_cache: Option<&mut GlbPngCache>,
) -> Result<(Vec<u8>, usize), IoError> {
    let (bytes, meta) = export_glb_with_metadata(orig_scene, glb_opts, png_cache)?;
    Ok((bytes, meta.triangles))
}

/// Builds a valid glTF 2.0 Binary (`.glb`) and returns detailed export telemetry (`D3b`).
pub fn export_glb_with_metadata(
    orig_scene: &SceneState,
    glb_opts: GlbExportOptions,
    png_cache: Option<&mut GlbPngCache>,
) -> Result<(Vec<u8>, GlbExportMetadata), IoError> {
    match png_cache {
        Some(cache) => export_glb_bytes_inner(orig_scene, glb_opts, cache),
        None => with_global_png_cache(|cache| export_glb_bytes_inner(orig_scene, glb_opts, cache)),
    }
}

fn export_glb_bytes_inner(
    orig_scene: &SceneState,
    glb_opts: GlbExportOptions,
    png_cache: &mut GlbPngCache,
) -> Result<(Vec<u8>, GlbExportMetadata), IoError> {
    let opts = glb_opts.base;
    let scale = opts.effective_scale()?;
    let lod_ratios = if glb_opts.generate_lods.is_empty() {
        Vec::new()
    } else {
        tessel_core::normalize_lod_ratios(&glb_opts.generate_lods).map_err(|_| {
            IoError::InvalidFormat(
                "generate_lods must contain 1..=6 finite ratios in 0.05..=1.0".into(),
            )
        })?
    };

    let prepared = prepare_scene_for_export(orig_scene, &opts)?;
    let inv_weight_xform = Mat4::from_translation(-prepared.pivot_shift * scale)
        * Mat4::from_quat(prepared.up_rot.inverse());

    let mut atlas_summary = AtlasMergeSummary::default();
    let owned_atlas_scene: Option<SceneState> = if glb_opts.merge_texture_atlas {
        let mut cloned = prepared.scene.as_ref().clone();
        atlas_summary = apply_texture_atlas_merging(&mut cloned, glb_opts.atlas_options)?;
        Some(cloned)
    } else {
        None
    };
    let lod_source_scene: &SceneState = owned_atlas_scene
        .as_ref()
        .unwrap_or_else(|| prepared.scene.as_ref());
    let owned_lod0_scene: Option<SceneState> = if lod_ratios.first().is_some_and(|&r| r < 0.999) {
        Some(build_lod_scene_with_options(
            lod_source_scene,
            lod_ratios[0],
            glb_opts.rebake_lod_normals,
            glb_opts.lod_normal_resolution,
        )?)
    } else {
        None
    };
    let scene: &SceneState = owned_lod0_scene.as_ref().unwrap_or(lod_source_scene);

    let skin_solver = scene.character_rig.as_ref().and_then(|export_rig| {
        let weight_rig = orig_scene
            .character_rig
            .as_ref()
            .filter(|orig| orig.bones.len() == export_rig.bones.len())
            .unwrap_or(export_rig);
        AutoSkinSolver::from_rig_with_export_space(weight_rig, export_rig, scale, inv_weight_xform)
    });
    let node_is_skinned = |node_id: tessel_core::NodeId| -> bool {
        skin_solver
            .as_ref()
            .is_some_and(|s| s.node_has_skin_influence(node_id))
            && scene
                .character_rig
                .as_ref()
                .is_some_and(|rig| rig.should_skin_node_in_scene(scene, node_id))
    };
    let instanced_nodes =
        collect_instanced_lowpoly_nodes(scene, glb_opts.preserve_instances, node_is_skinned);
    let (mesh, static_mesh) = if skin_solver.is_some() {
        (
            CollectedMesh::from_scene_untextured_filtered(
                scene,
                scale,
                skin_solver.as_ref(),
                &node_is_skinned,
            ),
            CollectedMesh::from_scene_untextured_filtered(scene, scale, None, |nid| {
                !node_is_skinned(nid) && !instanced_nodes.contains(&nid)
            }),
        )
    } else {
        (
            CollectedMesh::from_scene_untextured_filtered(scene, scale, None, |nid| {
                !instanced_nodes.contains(&nid)
            }),
            CollectedMesh::empty(),
        )
    };
    let has_palette_prim = !mesh.positions.is_empty() && !mesh.indices.is_empty();
    let has_static_palette_prim =
        !static_mesh.positions.is_empty() && !static_mesh.indices.is_empty();
    let palette_png: Arc<[u8]> = png_cache.get_or_encode_palette(&scene.palette)?;

    // Precompute shared dequantization AABBs for root static mesh (`nodes[0]` when unskinned)
    // and `TesselStaticAsset` (when a rig exists) so all primitives on each mesh share one exact
    // node `translation` + `scale` when `KHR_mesh_quantization` is active (`B7`).
    let vis_animated_pre = collect_visibility_animated_nodes(scene);
    let node_trs_animated_pre = collect_node_transform_animated(scene);
    let compute_merged_bounds =
        |base_positions: &[[f32; 3]], want_static_bucket: bool| -> Option<([f32; 3], [f32; 3])> {
            if !glb_opts.quantize_mesh {
                return None;
            }
            let mut bmin = [f32::INFINITY; 3];
            let mut bmax = [f32::NEG_INFINITY; 3];
            let mut any = false;
            let mut extend = |p: [f32; 3]| {
                for axis in 0..3 {
                    bmin[axis] = bmin[axis].min(p[axis]);
                    bmax[axis] = bmax[axis].max(p[axis]);
                }
                any = true;
            };
            for &p in base_positions {
                extend(p);
            }
            for (node_id, lp_mesh) in &scene.lowpoly_meshes {
                let is_local_trs_node =
                    node_trs_animated_pre.contains(node_id) || has_group_ancestor(scene, *node_id);
                let is_morphed = is_morphed_export_node(
                    scene,
                    *node_id,
                    lp_mesh,
                    &vis_animated_pre,
                    &node_trs_animated_pre,
                );
                let has_custom_material = lp_mesh.texture.is_some()
                    || lp_mesh.normal_map.is_some()
                    || lp_mesh.ao_map.is_some()
                    || lp_mesh.roughness_map.is_some()
                    || lp_mesh.lightmap.is_some()
                    || !lp_mesh.vertex_colors.is_empty()
                    || lp_mesh.material != tessel_core::MeshMaterial::default();
                if !(scene.nodes.get(node_id).map(|n| n.visible).unwrap_or(true)
                    || vis_animated_pre.contains(node_id))
                    || lp_mesh.faces.is_empty()
                    || (!has_custom_material && !is_morphed)
                {
                    continue;
                }
                if !lp_mesh.morphs.is_empty()
                    || vis_animated_pre.contains(node_id)
                    || is_local_trs_node
                    || instanced_nodes.contains(node_id)
                {
                    continue;
                }
                let is_skinned_node = node_is_skinned(*node_id);
                let lands_in_static = !is_skinned_node && skin_solver.is_some();
                if lands_in_static != want_static_bucket {
                    continue;
                }
                let (node_mat, _) = node_world_matrices(scene, *node_id);
                for &v in &lp_mesh.vertices {
                    let wp = (node_mat.transform_point3(v) * scale).to_array();
                    extend(wp);
                }
            }
            (any && bmin.iter().all(|v| v.is_finite()) && bmax.iter().all(|v| v.is_finite()))
                .then_some((bmin, bmax))
        };
    let root_quant_bounds = if skin_solver.is_none() {
        compute_merged_bounds(&mesh.positions, false)
    } else {
        None
    };
    let static_quant_bounds = if skin_solver.is_some() {
        compute_merged_bounds(&static_mesh.positions, true)
    } else {
        None
    };

    let mut bin = Vec::new();
    let mut buffer_views: Vec<Value> = Vec::new();
    let mut accessors: Vec<Value> = Vec::new();

    let push_view =
        |bin: &mut Vec<u8>, views: &mut Vec<Value>, bytes: &[u8], target: Option<u32>| -> usize {
            push_view_strided(bin, views, bytes, target, None)
        };

    let mut images: Vec<Value> = Vec::new();
    let mut textures: Vec<Value> = Vec::new();
    let mut materials: Vec<Value> = Vec::new();
    let mut primitives: Vec<Value> = Vec::new();
    let mut static_primitives: Vec<Value> = Vec::new();
    let mut palette_tex_index: Option<usize> = None;
    let mut palette_mat_index: Option<usize> = None;
    let mut palette_group_materials: BTreeMap<PaletteMaterialGroup, usize> = BTreeMap::new();
    let mut palette_slot_materials: BTreeMap<u8, usize> = BTreeMap::new();
    let mut png_bytes_to_tex_index: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
    let mut ext_flags = GltfExtensionFlags::default();
    let mut total_triangles = 0usize;
    let mut instanced_node_count = 0usize;

    let ensure_palette_tex = |palette_tex_index: &mut Option<usize>,
                              bin: &mut Vec<u8>,
                              buffer_views: &mut Vec<Value>,
                              images: &mut Vec<Value>,
                              textures: &mut Vec<Value>|
     -> usize {
        if let Some(existing) = *palette_tex_index {
            return existing;
        }
        let img_bv = push_view(bin, buffer_views, &palette_png, None);
        let img_idx = images.len();
        images.push(json!({
            "bufferView": img_bv,
            "mimeType": "image/png"
        }));
        let tex_idx = textures.len();
        textures.push(json!({
            "sampler": 0,
            "source": img_idx
        }));
        *palette_tex_index = Some(tex_idx);
        tex_idx
    };

    if has_palette_prim {
        let entries: Vec<(Option<u8>, PaletteMaterialGroup, CollectedMesh)> =
            if glb_opts.split_palette_materials {
                mesh.split_by_palette_slot(&scene.palette)
                    .into_iter()
                    .map(|(slot, grp, sub)| (Some(slot), grp, sub))
                    .collect()
            } else {
                mesh.split_by_palette_material(&scene.palette)
                    .into_iter()
                    .map(|(grp, sub)| (None, grp, sub))
                    .collect()
            };
        for (slot_opt, group, mut sub) in entries {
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
                root_quant_bounds,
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
                &mut palette_tex_index,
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
                        .and_then(|idx| scene.palette.get(idx));
                    let mat_name = format_palette_material_name(slot, entry);
                    materials.push(build_palette_group_material_json(
                        mat_name,
                        tex_idx,
                        group,
                        &mut ext_flags,
                    ));
                    palette_slot_materials.insert(slot, m_idx);
                    if group.is_default && palette_mat_index.is_none() {
                        palette_mat_index = Some(m_idx);
                    }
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
                if group.is_default {
                    palette_mat_index = Some(m_idx);
                }
                m_idx
            };

            let mut prim_attrs = json!({
                "POSITION": p_acc,
                "NORMAL": n_acc,
                "TEXCOORD_0": u_acc
            });
            if skin_solver.is_some() && sub.joints.len() == sub.positions.len() {
                let j_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&sub.joints),
                    Some(34962),
                );
                let w_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&sub.weights),
                    Some(34962),
                );
                let j_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": j_bv,
                    "componentType": 5123,
                    "count": sub.joints.len(),
                    "type": "VEC4"
                }));
                let w_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": w_bv,
                    "componentType": 5126,
                    "count": sub.weights.len(),
                    "type": "VEC4"
                }));
                prim_attrs["JOINTS_0"] = json!(j_acc);
                prim_attrs["WEIGHTS_0"] = json!(w_acc);
            }
            primitives.push(json!({
                "attributes": prim_attrs,
                "indices": i_acc,
                "material": mat_idx
            }));
            total_triangles += sub.indices.len() / 3;
        }
    }

    if has_static_palette_prim {
        let entries: Vec<(Option<u8>, PaletteMaterialGroup, CollectedMesh)> =
            if glb_opts.split_palette_materials {
                static_mesh
                    .split_by_palette_slot(&scene.palette)
                    .into_iter()
                    .map(|(slot, grp, sub)| (Some(slot), grp, sub))
                    .collect()
            } else {
                static_mesh
                    .split_by_palette_material(&scene.palette)
                    .into_iter()
                    .map(|(grp, sub)| (None, grp, sub))
                    .collect()
            };
        for (slot_opt, group, mut sub) in entries {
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
                static_quant_bounds,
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
                &mut palette_tex_index,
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
                        .and_then(|idx| scene.palette.get(idx));
                    let mat_name = format_palette_material_name(slot, entry);
                    materials.push(build_palette_group_material_json(
                        mat_name,
                        tex_idx,
                        group,
                        &mut ext_flags,
                    ));
                    palette_slot_materials.insert(slot, m_idx);
                    if group.is_default && palette_mat_index.is_none() {
                        palette_mat_index = Some(m_idx);
                    }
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
                if group.is_default {
                    palette_mat_index = Some(m_idx);
                }
                m_idx
            };
            static_primitives.push(json!({
                "attributes": {
                    "POSITION": p_acc,
                    "NORMAL": n_acc,
                    "TEXCOORD_0": u_acc
                },
                "indices": i_acc,
                "material": mat_idx
            }));
            total_triangles += sub.indices.len() / 3;
        }
    }

    let mut nodes: Vec<Value> = vec![json!({ "name": "TesselAsset" })];
    let mut root_nodes: Vec<usize> = vec![0];
    let mut animations: Vec<Value> = Vec::new();
    let mut skins: Vec<Value> = Vec::new();

    // Morphed and visibility-animated meshes get dedicated export nodes appended
    // after the bone nodes by the custom-primitive pass below. Precompute their
    // order here (same BTreeMap order and same skip filters) so animation channels
    // and node indices agree.
    let vis_animated_nodes = collect_visibility_animated_nodes(scene);
    let node_trs_animated = collect_node_transform_animated(scene);
    let group_order: Vec<tessel_core::NodeId> = scene
        .nodes
        .iter()
        .filter(|(id, n)| {
            n.visible
                && n.kind == tessel_core::NodeKind::Group
                && !has_hidden_group_ancestor(scene, **id)
        })
        .map(|(id, _)| *id)
        .collect();
    let morphed_order: Vec<tessel_core::NodeId> = scene
        .lowpoly_meshes
        .iter()
        .filter(|(id, m)| {
            is_morphed_export_node(scene, **id, m, &vis_animated_nodes, &node_trs_animated)
        })
        .map(|(id, _)| *id)
        .collect();
    let group_base_node = 1 + scene
        .character_rig
        .as_ref()
        .map(|r| r.bones.len())
        .unwrap_or(0);
    let morph_base_node = group_base_node + group_order.len();
    let mut group_to_gltf: BTreeMap<tessel_core::NodeId, usize> = BTreeMap::new();
    let mut scene_node_to_gltf: BTreeMap<tessel_core::NodeId, usize> = BTreeMap::new();
    for (gi, &gid) in group_order.iter().enumerate() {
        let gidx = group_base_node + gi;
        group_to_gltf.insert(gid, gidx);
        scene_node_to_gltf.insert(gid, gidx);
    }
    for (mi, &mid) in morphed_order.iter().enumerate() {
        scene_node_to_gltf.insert(mid, morph_base_node + mi);
    }

    let mut bone_to_node: BTreeMap<tessel_core::BoneId, usize> = BTreeMap::new();
    let export_rig: Option<tessel_core::CharacterRig> = match (
        scene.character_rig.as_ref(),
        scene.scene_animation.clips.is_empty(),
    ) {
        (Some(r), true) => Some(r.clone()),
        (Some(r), false) => {
            let mut merged = r.clone();
            for sc in &scene.scene_animation.clips {
                merged.animations.push(sc.to_animation_clip());
            }
            Some(merged)
        }
        (None, false) => {
            let mut synth = tessel_core::CharacterRig::default();
            for sc in &scene.scene_animation.clips {
                synth.animations.push(sc.to_animation_clip());
            }
            Some(synth)
        }
        (None, true) => None,
    };
    if let Some(rig) = &export_rig {
        for bone in &rig.bones {
            let node_idx = nodes.len();
            bone_to_node.insert(bone.id, node_idx);
            let t = bone.rest_local.translation * scale;
            let r = tessel_core::safe_quat_normalize(bone.rest_local.rotation).to_array();
            let s = bone.rest_local.scale.to_array();
            let mut bnode = json!({
                "name": bone.name,
                "translation": [t.x, t.y, t.z],
                "rotation": r,
                "scale": s
            });
            let mut extras = serde_json::Map::new();
            if let Some(col) = &bone.physics_collider {
                let col_json = match col {
                    tessel_core::BoneColliderMeta::Capsule { radius, height } => json!({
                        "shape": "capsule",
                        "radius": radius * scale,
                        "height": height * scale
                    }),
                    tessel_core::BoneColliderMeta::Box { half_extents } => json!({
                        "shape": "box",
                        "half_extents": [
                            half_extents[0] * scale,
                            half_extents[1] * scale,
                            half_extents[2] * scale
                        ]
                    }),
                };
                extras.insert("physics_collider".to_string(), col_json);
            }
            let bone_sockets: Vec<Value> = rig
                .sockets
                .iter()
                .filter(|sock| sock.bone_id == bone.id)
                .map(|sock| {
                    json!({
                        "name": sock.name,
                        "translation": (sock.local_offset.translation * scale).to_array(),
                        "rotation": tessel_core::safe_quat_normalize(sock.local_offset.rotation).to_array(),
                        "scale": sock.local_offset.scale.to_array()
                    })
                })
                .collect();
            if !bone_sockets.is_empty() {
                extras.insert("sockets".to_string(), Value::Array(bone_sockets));
            }
            if !extras.is_empty() {
                bnode["extras"] = Value::Object(extras);
            }
            nodes.push(bnode);
        }

        for bone in &rig.bones {
            let child_idx = bone_to_node[&bone.id];
            match bone.parent.and_then(|pid| bone_to_node.get(&pid).copied()) {
                Some(parent_idx) => {
                    let children = nodes[parent_idx].as_object_mut().and_then(|obj| {
                        obj.entry("children")
                            .or_insert_with(|| json!([]))
                            .as_array_mut()
                    });
                    if let Some(arr) = children {
                        arr.push(json!(child_idx));
                    }
                }
                None => root_nodes.push(child_idx),
            }
        }

        for (clip_idx, raw_clip) in rig.animations.iter().enumerate() {
            let baked_clip;
            let clip = if let Some(fps) = raw_clip.stepped_fps {
                baked_clip = raw_clip.bake_stepped(fps);
                &baked_clip
            } else {
                raw_clip
            };
            let mut samplers: Vec<Value> = Vec::new();
            let mut channels: Vec<Value> = Vec::new();

            let non_inheriting_bones: std::collections::BTreeSet<tessel_core::BoneId> = rig
                .bones
                .iter()
                .filter(|b| b.parent.is_some() && (!b.inherit_rotation || !b.inherit_scale))
                .map(|b| b.id)
                .collect();

            for ch in &clip.channels {
                if non_inheriting_bones.contains(&ch.bone_id) {
                    continue;
                }
                let Some(&target_node) = bone_to_node.get(&ch.bone_id) else {
                    continue;
                };
                if ch.keyframes.is_empty() {
                    continue;
                }
                let raw_times: Vec<f32> = ch.keyframes.iter().map(|k| k.time_secs).collect();
                let raw_interps: Vec<tessel_core::KeyframeInterpolation> =
                    ch.keyframes.iter().map(|k| k.interpolation).collect();
                let is_cubic = ch.keyframes.len() >= 2
                    && raw_interps.iter().copied().any(is_cubic_interpolation);
                let has_mixed_step =
                    is_cubic && raw_interps.contains(&tessel_core::KeyframeInterpolation::Step);
                let (times, interps, kf_indices): (
                    Vec<f32>,
                    Vec<tessel_core::KeyframeInterpolation>,
                    Vec<usize>,
                ) = if has_mixed_step {
                    let idx_list: Vec<usize> = (0..ch.keyframes.len()).collect();
                    expand_mixed_step_keyframes(&raw_times, &raw_interps, &idx_list)
                } else {
                    (raw_times, raw_interps, (0..ch.keyframes.len()).collect())
                };
                let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);

                let time_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&times),
                    None,
                );
                let time_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": time_bv,
                    "componentType": 5126,
                    "count": times.len(),
                    "type": "SCALAR",
                    "min": [min_t],
                    "max": [max_t]
                }));

                let interp_mode = if is_cubic {
                    "CUBICSPLINE"
                } else if interps
                    .iter()
                    .all(|&i| i == tessel_core::KeyframeInterpolation::Step)
                {
                    "STEP"
                } else {
                    "LINEAR"
                };

                let rest = rig.bones.iter().find(|b| b.id == ch.bone_id);
                let rest_r = rest
                    .map(|b| b.rest_local.rotation)
                    .unwrap_or(glam::Quat::IDENTITY);
                let raw_rots: Vec<[f32; 4]> = kf_indices
                    .iter()
                    .map(|&idx| {
                        tessel_core::safe_quat_normalize(rest_r * ch.keyframes[idx].rotation)
                            .to_array()
                    })
                    .collect();
                let rots: Vec<[f32; 4]> = if is_cubic {
                    let aligned = align_quat_hemispheres(raw_rots);
                    pack_cubicspline(&times, &interps, &aligned)
                } else {
                    raw_rots
                };
                let rot_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&rots),
                    None,
                );
                let rot_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": rot_bv,
                    "componentType": 5126,
                    "count": rots.len(),
                    "type": "VEC4"
                }));

                let sampler_idx = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": interp_mode,
                    "output": rot_acc
                }));
                channels.push(json!({
                    "sampler": sampler_idx,
                    "target": { "node": target_node, "path": "rotation" }
                }));

                // Keyframe translation is an offset added to the rest pose
                // (rig.rs pose composition); export absolute local values so
                // external players match the viewport. Skipped when all zero
                // to keep rotation-only clips byte-identical.
                let rest = rig.bones.iter().find(|b| b.id == ch.bone_id);
                let rest_t = rest.map(|b| b.rest_local.translation).unwrap_or(Vec3::ZERO);
                if ch.keyframes.iter().any(|k| k.translation != Vec3::ZERO) {
                    let raw_trans: Vec<[f32; 3]> = kf_indices
                        .iter()
                        .map(|&idx| ((rest_t + ch.keyframes[idx].translation) * scale).to_array())
                        .collect();
                    let trans: Vec<[f32; 3]> = if is_cubic {
                        pack_cubicspline(&times, &interps, &raw_trans)
                    } else {
                        raw_trans
                    };
                    let trans_bv = push_view(
                        &mut bin,
                        &mut buffer_views,
                        bytemuck::cast_slice(&trans),
                        None,
                    );
                    let trans_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": trans_bv,
                        "componentType": 5126,
                        "count": trans.len(),
                        "type": "VEC3"
                    }));
                    let sampler_idx = samplers.len();
                    samplers.push(json!({
                        "input": time_acc,
                        "interpolation": interp_mode,
                        "output": trans_acc
                    }));
                    channels.push(json!({
                        "sampler": sampler_idx,
                        "target": { "node": target_node, "path": "translation" }
                    }));
                }

                // Keyframe scale multiplies the rest scale; same skip rule.
                let rest_s = rest.map(|b| b.rest_local.scale).unwrap_or(Vec3::ONE);
                if ch.keyframes.iter().any(|k| k.scale != Vec3::ONE) {
                    let raw_scales: Vec<[f32; 3]> = kf_indices
                        .iter()
                        .map(|&idx| (rest_s * ch.keyframes[idx].scale).to_array())
                        .collect();
                    let scales: Vec<[f32; 3]> = if is_cubic {
                        pack_cubicspline(&times, &interps, &raw_scales)
                    } else {
                        raw_scales
                    };
                    let scale_bv = push_view(
                        &mut bin,
                        &mut buffer_views,
                        bytemuck::cast_slice(&scales),
                        None,
                    );
                    let scale_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": scale_bv,
                        "componentType": 5126,
                        "count": scales.len(),
                        "type": "VEC3"
                    }));
                    let sampler_idx = samplers.len();
                    samplers.push(json!({
                        "input": time_acc,
                        "interpolation": interp_mode,
                        "output": scale_acc
                    }));
                    channels.push(json!({
                        "sampler": sampler_idx,
                        "target": { "node": target_node, "path": "scale" }
                    }));
                }
            }

            // Compensate glTF always-inherit hierarchy for bones with `!inherit_rotation` or
            // `!inherit_scale` by sampling `world_pose_matrices` and backing out parent world TRS.
            if !non_inheriting_bones.is_empty() && !clip.channels.is_empty() {
                let duration = if clip.duration_secs.is_finite() {
                    clip.duration_secs.clamp(0.05, 600.0)
                } else {
                    1.0
                };
                let steps = ((duration * 24.0).round() as usize).clamp(1, 2048);
                let mut sim = rig.clone();
                sim.clip_layers.clear();
                sim.active_animation = clip_idx;
                let mut times = Vec::with_capacity(steps + 1);
                let mut per_bone_t: BTreeMap<tessel_core::BoneId, Vec<[f32; 3]>> = BTreeMap::new();
                let mut per_bone_r: BTreeMap<tessel_core::BoneId, Vec<[f32; 4]>> = BTreeMap::new();
                let mut per_bone_s: BTreeMap<tessel_core::BoneId, Vec<[f32; 3]>> = BTreeMap::new();
                for step in 0..=steps {
                    let t = if step == steps {
                        duration
                    } else {
                        (step as f32 / steps as f32) * duration
                    };
                    times.push(t);
                    sim.playback_time = t;
                    sim.apply_active_animation();
                    let world_mats = sim.world_pose_matrices();
                    for &bid in &non_inheriting_bones {
                        let Some(bone) = sim.bone(bid) else {
                            continue;
                        };
                        let Some(&wmat) = world_mats.get(&bid) else {
                            continue;
                        };
                        let parent_inv = bone
                            .parent
                            .and_then(|pid| world_mats.get(&pid))
                            .filter(|pm| pm.determinant().abs() > 1e-8)
                            .map(|pm| pm.inverse())
                            .unwrap_or(glam::Mat4::IDENTITY);
                        let local_mat = parent_inv * wmat;
                        let (ls, lr, lt) = tessel_core::safe_decompose_trs(local_mat);
                        per_bone_t
                            .entry(bid)
                            .or_default()
                            .push((lt * scale).to_array());
                        per_bone_r
                            .entry(bid)
                            .or_default()
                            .push(tessel_core::safe_quat_normalize(lr).to_array());
                        per_bone_s.entry(bid).or_default().push(ls.to_array());
                    }
                }
                let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let time_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&times),
                    None,
                );
                let time_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": time_bv,
                    "componentType": 5126,
                    "count": times.len(),
                    "type": "SCALAR",
                    "min": [min_t],
                    "max": [max_t]
                }));
                for &bid in &non_inheriting_bones {
                    let Some(&target_node) = bone_to_node.get(&bid) else {
                        continue;
                    };
                    if let Some(rots) = per_bone_r.get(&bid) {
                        let bv = push_view(
                            &mut bin,
                            &mut buffer_views,
                            bytemuck::cast_slice(rots),
                            None,
                        );
                        let acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": bv, "componentType": 5126,
                            "count": rots.len(), "type": "VEC4"
                        }));
                        let s_idx = samplers.len();
                        samplers.push(json!({
                            "input": time_acc, "interpolation": "LINEAR", "output": acc
                        }));
                        channels.push(json!({
                            "sampler": s_idx,
                            "target": { "node": target_node, "path": "rotation" }
                        }));
                    }
                    if let Some(trans) = per_bone_t.get(&bid) {
                        let bv = push_view(
                            &mut bin,
                            &mut buffer_views,
                            bytemuck::cast_slice(trans),
                            None,
                        );
                        let acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": bv, "componentType": 5126,
                            "count": trans.len(), "type": "VEC3"
                        }));
                        let s_idx = samplers.len();
                        samplers.push(json!({
                            "input": time_acc, "interpolation": "LINEAR", "output": acc
                        }));
                        channels.push(json!({
                            "sampler": s_idx,
                            "target": { "node": target_node, "path": "translation" }
                        }));
                    }
                    if let Some(scales) = per_bone_s.get(&bid) {
                        let bv = push_view(
                            &mut bin,
                            &mut buffer_views,
                            bytemuck::cast_slice(scales),
                            None,
                        );
                        let acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": bv, "componentType": 5126,
                            "count": scales.len(), "type": "VEC3"
                        }));
                        let s_idx = samplers.len();
                        samplers.push(json!({
                            "input": time_acc, "interpolation": "LINEAR", "output": acc
                        }));
                        channels.push(json!({
                            "sampler": s_idx,
                            "target": { "node": target_node, "path": "scale" }
                        }));
                    }
                }
            }

            // Morph weight tracks: one channel per animated mesh node. The
            // output holds the FULL weight array per keyframe (all targets,
            // missing tracks read as their sampled value or 0.0), matching
            // the glTF "weights" path layout.
            let mut tracks_by_node: BTreeMap<
                tessel_core::NodeId,
                Vec<&tessel_core::MorphWeightTrack>,
            > = BTreeMap::new();
            for track in &clip.morph_tracks {
                if !track.keys.is_empty() {
                    tracks_by_node.entry(track.node).or_default().push(track);
                }
            }
            for (mnode, tracks) in &tracks_by_node {
                let Some(pos) = morphed_order.iter().position(|id| id == mnode) else {
                    continue;
                };
                let Some(mesh) = scene.lowpoly_meshes.get(mnode) else {
                    continue;
                };
                if mesh.morphs.is_empty() {
                    continue;
                }
                let mut times: Vec<f32> = tracks
                    .iter()
                    .flat_map(|t| t.keys.iter().map(|k| k.time_secs))
                    .collect();
                times.sort_by(f32::total_cmp);
                times.dedup_by(|a, b| (*a - *b).abs() <= 1e-3);
                let mut out: Vec<f32> = Vec::with_capacity(times.len() * mesh.morphs.len());
                for t in &times {
                    for morph in &mesh.morphs {
                        let w = tracks
                            .iter()
                            .find(|tr| tr.target == morph.name)
                            .map(|tr| sample_morph_keys(&tr.keys, *t))
                            .unwrap_or(0.0);
                        out.push(if w.is_finite() { w } else { 0.0 });
                    }
                }
                let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let time_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&times),
                    None,
                );
                let time_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": time_bv,
                    "componentType": 5126,
                    "count": times.len(),
                    "type": "SCALAR",
                    "min": [min_t],
                    "max": [max_t]
                }));
                let out_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&out),
                    None,
                );
                let out_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": out_bv,
                    "componentType": 5126,
                    "count": out.len(),
                    "type": "SCALAR"
                }));
                let sampler_idx = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": "LINEAR",
                    "output": out_acc
                }));
                channels.push(json!({
                    "sampler": sampler_idx,
                    "target": { "node": morph_base_node + pos, "path": "weights" }
                }));
            }

            // Determine nodes that combine multiple TRS/visibility track types so we emit at most
            // one glTF 2.0 channel per `(node, path)` (glTF 2.0 §3.7.3.1 forbids duplicates).
            let vis_nodes: std::collections::BTreeSet<tessel_core::NodeId> = clip
                .visibility_tracks
                .iter()
                .filter(|t| !t.keys.is_empty())
                .map(|t| t.node)
                .collect();
            let ps_nodes: std::collections::BTreeSet<tessel_core::NodeId> = clip
                .parent_switch_tracks
                .iter()
                .filter(|t| !t.keys.is_empty())
                .map(|t| t.node)
                .collect();
            let nt_nodes: std::collections::BTreeSet<tessel_core::NodeId> = clip
                .node_transform_tracks
                .iter()
                .filter(|t| !t.keyframes.is_empty())
                .map(|t| t.node)
                .collect();
            let combined_nodes: std::collections::BTreeSet<tessel_core::NodeId> = vis_nodes
                .iter()
                .chain(ps_nodes.iter())
                .chain(nt_nodes.iter())
                .copied()
                .filter(|nid| {
                    let count = usize::from(vis_nodes.contains(nid))
                        + usize::from(ps_nodes.contains(nid))
                        + usize::from(nt_nodes.contains(nid));
                    count >= 2
                })
                .collect();

            // Export standalone per-node visibility tracks as STEP-interpolated scale [0,0,0] / base_scale.
            for vis_track in &clip.visibility_tracks {
                if vis_track.keys.is_empty() || combined_nodes.contains(&vis_track.node) {
                    continue;
                }
                let Some(&target_gltf_node) = scene_node_to_gltf.get(&vis_track.node) else {
                    continue;
                };
                let base_scale = if group_to_gltf.contains_key(&vis_track.node) {
                    scene
                        .nodes
                        .get(&vis_track.node)
                        .map(|n| n.transform.scale)
                        .unwrap_or(Vec3::ONE)
                } else {
                    Vec3::ONE
                };
                let times: Vec<f32> = vis_track.keys.iter().map(|k| k.time_secs).collect();
                let scales: Vec<[f32; 3]> = vis_track
                    .keys
                    .iter()
                    .map(|k| {
                        if k.visible {
                            base_scale.to_array()
                        } else {
                            [0.0, 0.0, 0.0]
                        }
                    })
                    .collect();
                let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let time_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&times),
                    None,
                );
                let time_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": time_bv,
                    "componentType": 5126,
                    "count": times.len(),
                    "type": "SCALAR",
                    "min": [min_t],
                    "max": [max_t]
                }));
                let scale_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&scales),
                    None,
                );
                let scale_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": scale_bv,
                    "componentType": 5126,
                    "count": scales.len(),
                    "type": "VEC3"
                }));
                let sampler_idx = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": "STEP",
                    "output": scale_acc
                }));
                channels.push(json!({
                    "sampler": sampler_idx,
                    "target": { "node": target_gltf_node, "path": "scale" }
                }));
            }

            // Export standalone per-node dynamic parent-switch tracks as standard glTF 2.0 TRS channels.
            if clip
                .parent_switch_tracks
                .iter()
                .any(|t| !t.keys.is_empty() && !combined_nodes.contains(&t.node))
            {
                let rest_mats = rig.world_rest_matrices();
                let duration = if clip.duration_secs.is_finite() {
                    clip.duration_secs.clamp(0.05, 600.0)
                } else {
                    1.0
                };
                let steps = ((duration * 24.0).round() as usize).clamp(1, 2048);
                let mut sim = rig.clone();
                sim.clip_layers.clear();
                sim.active_animation = clip_idx;
                for ps_track in &clip.parent_switch_tracks {
                    if ps_track.keys.is_empty() || combined_nodes.contains(&ps_track.node) {
                        continue;
                    }
                    let Some(&target_gltf_node) = scene_node_to_gltf.get(&ps_track.node) else {
                        continue;
                    };
                    let base_mat = scene.node_rest_world_matrix(ps_track.node);
                    let base_inv = if base_mat.determinant().abs() > 1e-8 {
                        base_mat.inverse()
                    } else {
                        glam::Mat4::IDENTITY
                    };
                    let mut times = Vec::with_capacity(steps + 1);
                    let mut trans_out: Vec<[f32; 3]> = Vec::with_capacity(steps + 1);
                    let mut rot_out: Vec<[f32; 4]> = Vec::with_capacity(steps + 1);
                    for step in 0..=steps {
                        let t = if step == steps {
                            duration
                        } else {
                            (step as f32 / steps as f32) * duration
                        };
                        sim.playback_time = t;
                        sim.apply_active_animation();
                        let world_mats = sim.world_pose_matrices();
                        let sampled = sim
                            .node_parent_overrides
                            .get(&ps_track.node)
                            .copied()
                            .unwrap_or(ps_track.keys[0]);
                        let world_override =
                            tessel_core::CharacterRig::compute_node_override_matrix(
                                sampled,
                                base_mat,
                                &world_mats,
                                &rest_mats,
                            );
                        let delta_mat = world_override * base_inv;
                        let (_, r, tr) = tessel_core::safe_decompose_trs(delta_mat);
                        times.push(t);
                        trans_out.push((tr * scale).to_array());
                        rot_out.push(tessel_core::safe_quat_normalize(r).to_array());
                    }
                    let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                    let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    let time_bv = push_view(
                        &mut bin,
                        &mut buffer_views,
                        bytemuck::cast_slice(&times),
                        None,
                    );
                    let time_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": time_bv,
                        "componentType": 5126,
                        "count": times.len(),
                        "type": "SCALAR",
                        "min": [min_t],
                        "max": [max_t]
                    }));
                    let t_bv = push_view(
                        &mut bin,
                        &mut buffer_views,
                        bytemuck::cast_slice(&trans_out),
                        None,
                    );
                    let t_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": t_bv,
                        "componentType": 5126,
                        "count": trans_out.len(),
                        "type": "VEC3"
                    }));
                    let t_sampler = samplers.len();
                    samplers.push(json!({
                        "input": time_acc,
                        "interpolation": "LINEAR",
                        "output": t_acc
                    }));
                    channels.push(json!({
                        "sampler": t_sampler,
                        "target": { "node": target_gltf_node, "path": "translation" }
                    }));
                    let r_bv = push_view(
                        &mut bin,
                        &mut buffer_views,
                        bytemuck::cast_slice(&rot_out),
                        None,
                    );
                    let r_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": r_bv,
                        "componentType": 5126,
                        "count": rot_out.len(),
                        "type": "VEC4"
                    }));
                    let r_sampler = samplers.len();
                    samplers.push(json!({
                        "input": time_acc,
                        "interpolation": "LINEAR",
                        "output": r_acc
                    }));
                    channels.push(json!({
                        "sampler": r_sampler,
                        "target": { "node": target_gltf_node, "path": "rotation" }
                    }));
                }
            }

            // Export standalone per-node local TRS tracks (`node_transform_tracks`).
            for nt_track in &clip.node_transform_tracks {
                if nt_track.keyframes.is_empty() || combined_nodes.contains(&nt_track.node) {
                    continue;
                }
                let Some(&target_gltf_node) = scene_node_to_gltf.get(&nt_track.node) else {
                    continue;
                };
                let base_tr = scene
                    .nodes
                    .get(&nt_track.node)
                    .map(|n| n.transform)
                    .unwrap_or_default();
                let raw_nt_times: Vec<f32> =
                    nt_track.keyframes.iter().map(|k| k.time_secs).collect();
                let raw_nt_interps: Vec<tessel_core::KeyframeInterpolation> =
                    nt_track.keyframes.iter().map(|k| k.interpolation).collect();
                let is_nt_cubic = nt_track.keyframes.len() >= 2
                    && raw_nt_interps.iter().copied().any(is_cubic_interpolation);
                let has_nt_mixed_step = is_nt_cubic
                    && raw_nt_interps.contains(&tessel_core::KeyframeInterpolation::Step);
                let (times, nt_interps, nt_indices): (
                    Vec<f32>,
                    Vec<tessel_core::KeyframeInterpolation>,
                    Vec<usize>,
                ) = if has_nt_mixed_step {
                    let idx_list: Vec<usize> = (0..nt_track.keyframes.len()).collect();
                    expand_mixed_step_keyframes(&raw_nt_times, &raw_nt_interps, &idx_list)
                } else {
                    (
                        raw_nt_times,
                        raw_nt_interps,
                        (0..nt_track.keyframes.len()).collect(),
                    )
                };
                let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let time_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&times),
                    None,
                );
                let time_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": time_bv,
                    "componentType": 5126,
                    "count": times.len(),
                    "type": "SCALAR",
                    "min": [min_t],
                    "max": [max_t]
                }));
                let interp_mode = if is_nt_cubic {
                    "CUBICSPLINE"
                } else if nt_interps
                    .iter()
                    .all(|&i| i == tessel_core::KeyframeInterpolation::Step)
                {
                    "STEP"
                } else {
                    "LINEAR"
                };

                let raw_trans: Vec<[f32; 3]> = nt_indices
                    .iter()
                    .map(|&idx| {
                        ((base_tr.translation + nt_track.keyframes[idx].translation) * scale)
                            .to_array()
                    })
                    .collect();
                let trans_out: Vec<[f32; 3]> = if is_nt_cubic {
                    pack_cubicspline(&times, &nt_interps, &raw_trans)
                } else {
                    raw_trans
                };
                let t_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&trans_out),
                    None,
                );
                let t_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": t_bv,
                    "componentType": 5126,
                    "count": trans_out.len(),
                    "type": "VEC3"
                }));
                let t_sampler = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": interp_mode,
                    "output": t_acc
                }));
                channels.push(json!({
                    "sampler": t_sampler,
                    "target": { "node": target_gltf_node, "path": "translation" }
                }));

                let raw_rots: Vec<[f32; 4]> = nt_indices
                    .iter()
                    .map(|&idx| {
                        tessel_core::safe_quat_normalize(
                            base_tr.rotation * nt_track.keyframes[idx].rotation,
                        )
                        .to_array()
                    })
                    .collect();
                let rot_out: Vec<[f32; 4]> = if is_nt_cubic {
                    let aligned = align_quat_hemispheres(raw_rots);
                    pack_cubicspline(&times, &nt_interps, &aligned)
                } else {
                    raw_rots
                };
                let r_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&rot_out),
                    None,
                );
                let r_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": r_bv,
                    "componentType": 5126,
                    "count": rot_out.len(),
                    "type": "VEC4"
                }));
                let r_sampler = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": interp_mode,
                    "output": r_acc
                }));
                channels.push(json!({
                    "sampler": r_sampler,
                    "target": { "node": target_gltf_node, "path": "rotation" }
                }));

                let raw_scales: Vec<[f32; 3]> = nt_indices
                    .iter()
                    .map(|&idx| (base_tr.scale * nt_track.keyframes[idx].scale).to_array())
                    .collect();
                let scale_out: Vec<[f32; 3]> = if is_nt_cubic {
                    pack_cubicspline(&times, &nt_interps, &raw_scales)
                } else {
                    raw_scales
                };
                let s_bv = push_view(
                    &mut bin,
                    &mut buffer_views,
                    bytemuck::cast_slice(&scale_out),
                    None,
                );
                let s_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": s_bv,
                    "componentType": 5126,
                    "count": scale_out.len(),
                    "type": "VEC3"
                }));
                let s_sampler = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": interp_mode,
                    "output": s_acc
                }));
                channels.push(json!({
                    "sampler": s_sampler,
                    "target": { "node": target_gltf_node, "path": "scale" }
                }));
            }

            // Unified composite channel export for nodes combining >=2 of visibility / parent-switch /
            // node-transform tracks so every `(node, path)` target is strictly unique per animation.
            if !combined_nodes.is_empty() {
                let rest_mats = rig.world_rest_matrices();
                let duration = if clip.duration_secs.is_finite() {
                    clip.duration_secs.clamp(0.05, 600.0)
                } else {
                    1.0
                };
                let steps = ((duration * 24.0).round() as usize).clamp(1, 2048);
                let mut sim = rig.clone();
                sim.clip_layers.clear();
                sim.active_animation = clip_idx;

                for &nid in &combined_nodes {
                    let Some(&target_gltf_node) = scene_node_to_gltf.get(&nid) else {
                        continue;
                    };
                    let has_vis = vis_nodes.contains(&nid);
                    let has_ps = ps_nodes.contains(&nid);
                    let has_nt = nt_nodes.contains(&nid);
                    let base_tr = scene
                        .nodes
                        .get(&nid)
                        .map(|n| n.transform)
                        .unwrap_or_default();
                    let base_mat = scene.node_rest_world_matrix(nid);
                    let base_inv = if base_mat.determinant().abs() > 1e-8 {
                        base_mat.inverse()
                    } else {
                        glam::Mat4::IDENTITY
                    };
                    let mut times: Vec<f32> = (0..=steps)
                        .map(|s| {
                            if s == steps {
                                duration
                            } else {
                                (s as f32 / steps as f32) * duration
                            }
                        })
                        .collect();
                    if let Some(vt) = clip.visibility_tracks.iter().find(|t| t.node == nid) {
                        for k in &vt.keys {
                            if k.time_secs.is_finite() {
                                times.push(k.time_secs.clamp(0.0, duration));
                            }
                        }
                    }
                    if let Some(nt) = clip.node_transform_tracks.iter().find(|t| t.node == nid) {
                        for k in &nt.keyframes {
                            if k.time_secs.is_finite() {
                                times.push(k.time_secs.clamp(0.0, duration));
                            }
                        }
                    }
                    times.sort_by(f32::total_cmp);
                    times.dedup_by(|a, b| (*a - *b).abs() <= 1e-4);

                    let mut trans_out: Vec<[f32; 3]> = Vec::with_capacity(times.len());
                    let mut rot_out: Vec<[f32; 4]> = Vec::with_capacity(times.len());
                    let mut scale_out: Vec<[f32; 3]> = Vec::with_capacity(times.len());

                    for &t in &times {
                        sim.playback_time = t;
                        sim.apply_active_animation();
                        let nt_kf = sim.node_transform_overrides.get(&nid).copied();
                        let (tr_vec, rot_q, mut scl_vec) = if has_ps {
                            let world_mats = sim.world_pose_matrices();
                            let sampled = sim.node_parent_overrides.get(&nid).copied();
                            if let Some(ps_key) = sampled {
                                let world_override =
                                    tessel_core::CharacterRig::compute_node_override_matrix(
                                        ps_key,
                                        base_mat,
                                        &world_mats,
                                        &rest_mats,
                                    );
                                let delta_mat = world_override * base_inv;
                                let (_, r, tr) = tessel_core::safe_decompose_trs(delta_mat);
                                let s = nt_kf
                                    .map(|kf| base_tr.scale * kf.scale)
                                    .unwrap_or(Vec3::ONE);
                                (tr * scale, tessel_core::safe_quat_normalize(r), s)
                            } else {
                                (Vec3::ZERO, glam::Quat::IDENTITY, Vec3::ONE)
                            }
                        } else if let Some(kf) = nt_kf {
                            (
                                (base_tr.translation + kf.translation) * scale,
                                tessel_core::safe_quat_normalize(base_tr.rotation * kf.rotation),
                                base_tr.scale * kf.scale,
                            )
                        } else {
                            (
                                base_tr.translation * scale,
                                tessel_core::safe_quat_normalize(base_tr.rotation),
                                base_tr.scale,
                            )
                        };
                        if has_vis && sim.node_visibility.get(&nid).copied() == Some(false) {
                            scl_vec = Vec3::ZERO;
                        }
                        trans_out.push(tr_vec.to_array());
                        rot_out.push(rot_q.to_array());
                        scale_out.push(scl_vec.to_array());
                    }

                    let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                    let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    let time_bv = push_view(
                        &mut bin,
                        &mut buffer_views,
                        bytemuck::cast_slice(&times),
                        None,
                    );
                    let time_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": time_bv,
                        "componentType": 5126,
                        "count": times.len(),
                        "type": "SCALAR",
                        "min": [min_t],
                        "max": [max_t]
                    }));
                    if has_ps || has_nt {
                        let t_bv = push_view(
                            &mut bin,
                            &mut buffer_views,
                            bytemuck::cast_slice(&trans_out),
                            None,
                        );
                        let t_acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": t_bv, "componentType": 5126,
                            "count": trans_out.len(), "type": "VEC3"
                        }));
                        let t_sampler = samplers.len();
                        samplers.push(json!({
                            "input": time_acc, "interpolation": "LINEAR", "output": t_acc
                        }));
                        channels.push(json!({
                            "sampler": t_sampler,
                            "target": { "node": target_gltf_node, "path": "translation" }
                        }));

                        let r_bv = push_view(
                            &mut bin,
                            &mut buffer_views,
                            bytemuck::cast_slice(&rot_out),
                            None,
                        );
                        let r_acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": r_bv, "componentType": 5126,
                            "count": rot_out.len(), "type": "VEC4"
                        }));
                        let r_sampler = samplers.len();
                        samplers.push(json!({
                            "input": time_acc, "interpolation": "LINEAR", "output": r_acc
                        }));
                        channels.push(json!({
                            "sampler": r_sampler,
                            "target": { "node": target_gltf_node, "path": "rotation" }
                        }));
                    }
                    if has_vis || has_nt {
                        let s_bv = push_view(
                            &mut bin,
                            &mut buffer_views,
                            bytemuck::cast_slice(&scale_out),
                            None,
                        );
                        let s_acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": s_bv, "componentType": 5126,
                            "count": scale_out.len(), "type": "VEC3"
                        }));
                        let s_sampler = samplers.len();
                        samplers.push(json!({
                            "input": time_acc,
                            "interpolation": if has_vis && !has_nt { "STEP" } else { "LINEAR" },
                            "output": s_acc
                        }));
                        channels.push(json!({
                            "sampler": s_sampler,
                            "target": { "node": target_gltf_node, "path": "scale" }
                        }));
                    }
                }
            }

            if !channels.is_empty() {
                let mut anim_json = json!({
                    "name": clip.name,
                    "samplers": samplers,
                    "channels": channels
                });
                if !clip.events.is_empty() {
                    let events_json: Vec<Value> = clip
                        .events
                        .iter()
                        .map(|ev| {
                            json!({
                                "time_secs": ev.time_secs,
                                "name": ev.name,
                                "payload": ev.payload
                            })
                        })
                        .collect();
                    anim_json["extras"] = json!({ "events": events_json });
                }
                animations.push(anim_json);
            }
        }
    }

    // Emit dedicated glTF empty nodes for `NodeKind::Group` folders right after bone nodes.
    for &gid in &group_order {
        let Some(gnode) = scene.nodes.get(&gid) else {
            continue;
        };
        let mut children: Vec<usize> = Vec::new();
        for &child_gid in &group_order {
            if scene.nodes.get(&child_gid).and_then(|n| n.parent) == Some(gid) {
                if let Some(&cidx) = group_to_gltf.get(&child_gid) {
                    children.push(cidx);
                }
            }
        }
        for &child_mid in &morphed_order {
            if scene.nodes.get(&child_mid).and_then(|n| n.parent) == Some(gid) {
                if let Some(&cidx) = scene_node_to_gltf.get(&child_mid) {
                    children.push(cidx);
                }
            }
        }
        let mut gjson = json!({
            "name": gnode.name,
            "translation": (gnode.transform.translation * scale).to_array(),
            "rotation": gnode.transform.rotation.normalize().to_array(),
            "scale": gnode.transform.scale.to_array()
        });
        if !children.is_empty() {
            gjson["children"] = json!(children);
        }
        let gidx = nodes.len();
        nodes.push(gjson);
        let parent_is_group = gnode
            .parent
            .is_some_and(|pid| group_to_gltf.contains_key(&pid));
        if !parent_is_group {
            root_nodes.push(gidx);
        }
    }

    // Export any Low-Poly meshes with custom RGBA texture, PBR material, or
    // morph targets as dedicated primitives (morphs need per-mesh targets,
    // which the merged palette mesh cannot carry).
    // Deduplicate identical PBR materials across nodes so multi-part assets avoid redundant draw calls.
    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    struct MaterialKey {
        tex_idx: usize,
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
    let mut material_cache: BTreeMap<MaterialKey, usize> = BTreeMap::new();
    if let (Some(ptex), Some(pmat)) = (palette_tex_index, palette_mat_index) {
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
    enum DedicatedMeshPayload {
        Primitives(Vec<Value>, Vec<f64>, usize),
        SharedArc(usize, usize),
    }
    let mut arc_mesh_prims: BTreeMap<usize, (Vec<Value>, usize)> = BTreeMap::new();
    let mut morphed: Vec<(tessel_core::NodeId, DedicatedMeshPayload)> = Vec::new();
    let mut instanced_exports: Vec<(tessel_core::NodeId, DedicatedMeshPayload)> = Vec::new();
    for (node_id, lp_mesh) in &scene.lowpoly_meshes {
        let is_instanced = instanced_nodes.contains(node_id);
        let is_local_trs_node = node_trs_animated.contains(node_id)
            || has_group_ancestor(scene, *node_id)
            || is_instanced;
        let is_morphed = is_morphed_export_node(
            scene,
            *node_id,
            lp_mesh,
            &vis_animated_nodes,
            &node_trs_animated,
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
                total_triangles += base_tris;
                instanced_node_count += 1;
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
                    &mut palette_tex_index,
                    &mut bin,
                    &mut buffer_views,
                    &mut images,
                    &mut textures,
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
                        &mut ext_flags,
                    ));
                    palette_slot_materials.insert(slot, m_idx);
                    if group.is_default && palette_mat_index.is_none() {
                        palette_mat_index = Some(m_idx);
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
            total_triangles += base_tris;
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
            &mut bin,
            &mut buffer_views,
            &mut accessors,
            &custom_bufs.positions,
            prim_quant_bounds,
            &mut ext_flags,
        );
        let n_acc = push_normals_accessor(
            &mut bin,
            &mut buffer_views,
            &mut accessors,
            &custom_bufs.normals,
            glb_opts.quantize_mesh,
            &mut ext_flags,
        );
        let u_acc = push_uvs_accessor(
            &mut bin,
            &mut buffer_views,
            &mut accessors,
            &custom_bufs.uvs,
            glb_opts.quantize_mesh,
        );
        let i_acc = push_indices_accessor(
            &mut bin,
            &mut buffer_views,
            &mut accessors,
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
                &mut palette_tex_index,
                &mut bin,
                &mut buffer_views,
                &mut images,
                &mut textures,
            )
        };

        let norm_tex_idx = if let Some(nmap) = &lp_mesh.normal_map {
            let norm_png = png_cache.get_or_encode_rgba(nmap.width, nmap.height, &nmap.rgba)?;
            if let Some(&existing) = png_bytes_to_tex_index.get(norm_png.as_ref()) {
                Some(existing)
            } else {
                let n_img_bv = push_view(&mut bin, &mut buffer_views, &norm_png, None);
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
                &mut bin,
                &mut buffer_views,
                &mut accessors,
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
                let o_img_bv = push_view(&mut bin, &mut buffer_views, &orm_png, None);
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
                let a_img_bv = push_view(&mut bin, &mut buffer_views, &ao_png, None);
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
                let lm_img_bv = push_view(&mut bin, &mut buffer_views, &lm_png, None);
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
                &mut ext_flags,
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
                &mut bin,
                &mut buffer_views,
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
                &mut bin,
                &mut buffer_views,
                bytemuck::cast_slice(t_joints),
                Some(34962),
            );
            let w_bv = push_view(
                &mut bin,
                &mut buffer_views,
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
                    &mut bin,
                    &mut buffer_views,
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
                        &mut bin,
                        &mut buffer_views,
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
        total_triangles += base_tris;
    }

    if primitives.is_empty()
        && static_primitives.is_empty()
        && morphed.is_empty()
        && instanced_exports.is_empty()
    {
        return Err(IoError::EmptyCanvas);
    }

    // Only emit glTF `skins` and its IBM accessor/bufferView when at least one exported
    // node actually references skinning, avoiding orphaned `UNUSED_OBJECT` skins on
    // all-unrigged exports.
    let any_skinned_export = (!primitives.is_empty() && skin_solver.is_some())
        || morphed.iter().any(|(mnode, _)| {
            let is_local_trs_node = node_trs_animated.contains(mnode)
                || has_group_ancestor(scene, *mnode)
                || instanced_nodes.contains(mnode);
            node_is_skinned(*mnode) && !is_local_trs_node
        });
    if any_skinned_export {
        if let (Some(rig), Some(solver)) = (&scene.character_rig, &skin_solver) {
            let joint_nodes: Vec<usize> = rig
                .bones
                .iter()
                .filter_map(|b| bone_to_node.get(&b.id).copied())
                .collect();
            let ibm = solver.inverse_bind_matrices();
            if !joint_nodes.is_empty() && joint_nodes.len() == ibm.len() {
                let ibm_bv =
                    push_view(&mut bin, &mut buffer_views, bytemuck::cast_slice(ibm), None);
                let ibm_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": ibm_bv,
                    "componentType": 5126,
                    "count": ibm.len(),
                    "type": "MAT4"
                }));
                let mut skin_json = json!({
                    "name": "TesselCharacterSkin",
                    "inverseBindMatrices": ibm_acc,
                    "joints": joint_nodes
                });
                if let Some(skel) = rig
                    .bones
                    .iter()
                    .find(|b| b.parent.is_none())
                    .and_then(|b| bone_to_node.get(&b.id).copied())
                {
                    skin_json["skeleton"] = json!(skel);
                }
                skins.push(skin_json);
            }
        }
    }

    // Morphed meshes get dedicated mesh objects (with exact default
    // weights) plus dedicated identity nodes, since morph targets cannot
    // ride the merged palette mesh. Vertex data is already baked, so the
    // nodes carry no transform.
    let has_skin = !skins.is_empty();
    let mut static_mesh_assigned_to_root = false;
    let mut meshes: Vec<Value> = if !primitives.is_empty() {
        nodes[0]["mesh"] = json!(0);
        if has_skin {
            nodes[0]["skin"] = json!(0);
        } else if let Some((qmin, qmax)) = root_quant_bounds {
            nodes[0]["translation"] = json!(qmin);
            nodes[0]["scale"] = json!(dequantization_scale(qmin, qmax));
        }
        vec![json!({
            "name": "TesselMesh",
            "primitives": primitives
        })]
    } else if !static_primitives.is_empty() {
        nodes[0]["mesh"] = json!(0);
        if let Some((qmin, qmax)) = static_quant_bounds {
            nodes[0]["translation"] = json!(qmin);
            nodes[0]["scale"] = json!(dequantization_scale(qmin, qmax));
        }
        static_mesh_assigned_to_root = true;
        vec![json!({
            "name": "TesselMesh",
            "primitives": static_primitives
        })]
    } else {
        Vec::new()
    };
    // Node indices must match the precomputed `morphed_order` used by the
    // morph weight channels above (same BTreeMap order, same filters).
    debug_assert!(morphed
        .iter()
        .map(|(id, _)| *id)
        .eq(morphed_order.iter().copied()));
    let mut arc_to_mesh_idx: BTreeMap<usize, usize> = BTreeMap::new();
    let mut pending_mesh_instances: Vec<(tessel_core::NodeId, usize, usize, usize)> = Vec::new();
    for (mnode, payload) in morphed {
        let (mesh_idx, base_tris) = match payload {
            DedicatedMeshPayload::Primitives(prims, weights, base_tris) => {
                let idx = meshes.len();
                let mut mesh_json = json!({
                    "name": format!("TesselMesh_{}", mnode.0),
                    "primitives": prims
                });
                if !weights.is_empty() {
                    mesh_json["weights"] = json!(weights);
                }
                meshes.push(mesh_json);
                (idx, base_tris)
            }
            DedicatedMeshPayload::SharedArc(arc_ptr, base_tris) => {
                let idx = if let Some(&existing) = arc_to_mesh_idx.get(&arc_ptr) {
                    existing
                } else {
                    let prims = arc_mesh_prims
                        .remove(&arc_ptr)
                        .map(|(p, _)| p)
                        .unwrap_or_default();
                    let next = meshes.len();
                    meshes.push(json!({
                        "name": format!("TesselSharedMesh_{}", mnode.0),
                        "primitives": prims
                    }));
                    arc_to_mesh_idx.insert(arc_ptr, next);
                    next
                };
                (idx, base_tris)
            }
        };
        let node_idx = nodes.len();
        let node_name = scene
            .nodes
            .get(&mnode)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| format!("TesselAsset_{}", mnode.0));
        let mut mnode_json = json!({
            "name": node_name,
            "mesh": mesh_idx
        });
        let is_local_trs_node = node_trs_animated.contains(&mnode)
            || has_group_ancestor(scene, mnode)
            || instanced_nodes.contains(&mnode);
        if is_local_trs_node {
            if let Some(snode) = scene.nodes.get(&mnode) {
                mnode_json["translation"] = json!((snode.transform.translation * scale).to_array());
                mnode_json["rotation"] =
                    json!(tessel_core::safe_quat_normalize(snode.transform.rotation).to_array());
                mnode_json["scale"] = json!(snode.transform.scale.to_array());
            }
        }
        if has_skin && node_is_skinned(mnode) && !is_local_trs_node {
            mnode_json["skin"] = json!(0);
        }
        nodes.push(mnode_json);
        if scene
            .mesh_instances
            .get(&mnode)
            .is_some_and(|v| !v.is_empty())
        {
            pending_mesh_instances.push((mnode, node_idx, mesh_idx, base_tris));
        }
        let parent_is_group = scene
            .nodes
            .get(&mnode)
            .and_then(|n| n.parent)
            .is_some_and(|pid| group_to_gltf.contains_key(&pid));
        if !parent_is_group {
            root_nodes.push(node_idx);
        }
    }

    // Emit shared-mesh / instanced Low-Poly root nodes (`D3b`) after `morphed_order` so
    // animation channel node indices remain unchanged.
    for (inode, payload) in instanced_exports {
        let (mesh_idx, base_tris) = match payload {
            DedicatedMeshPayload::Primitives(prims, _, base_tris) => {
                let idx = meshes.len();
                meshes.push(json!({
                    "name": format!("TesselMesh_{}", inode.0),
                    "primitives": prims
                }));
                (idx, base_tris)
            }
            DedicatedMeshPayload::SharedArc(arc_ptr, base_tris) => {
                let idx = if let Some(&existing) = arc_to_mesh_idx.get(&arc_ptr) {
                    existing
                } else {
                    let prims = arc_mesh_prims
                        .remove(&arc_ptr)
                        .map(|(p, _)| p)
                        .unwrap_or_default();
                    let next = meshes.len();
                    meshes.push(json!({
                        "name": format!("TesselSharedMesh_{}", inode.0),
                        "primitives": prims
                    }));
                    arc_to_mesh_idx.insert(arc_ptr, next);
                    next
                };
                (idx, base_tris)
            }
        };
        let node_idx = nodes.len();
        let node_name = scene
            .nodes
            .get(&inode)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| format!("TesselAsset_{}", inode.0));
        let (w_scale, w_rot, w_trans) =
            tessel_core::safe_decompose_trs(scene.node_rest_world_matrix(inode));
        nodes.push(json!({
            "name": node_name,
            "mesh": mesh_idx,
            "translation": (w_trans * scale).to_array(),
            "rotation": tessel_core::safe_quat_normalize(w_rot).to_array(),
            "scale": w_scale.to_array()
        }));
        root_nodes.push(node_idx);
        if scene
            .mesh_instances
            .get(&inode)
            .is_some_and(|v| !v.is_empty())
        {
            pending_mesh_instances.push((inode, node_idx, mesh_idx, base_tris));
        }
    }

    // Emit child glTF nodes for every `SceneState::mesh_instances` transform referencing the
    // master node's exact shared glTF `mesh` index (`D3b`).
    for (master_id, master_gltf_node, shared_mesh_idx, base_tris) in pending_mesh_instances {
        let Some(extra_instances) = scene.mesh_instances.get(&master_id) else {
            continue;
        };
        let master_name = scene
            .nodes
            .get(&master_id)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| format!("TesselAsset_{}", master_id.0));
        let mut child_indices = Vec::with_capacity(extra_instances.len());
        for (i, inst_tr) in extra_instances.iter().enumerate() {
            let child_idx = nodes.len();
            nodes.push(json!({
                "name": format!("{master_name}_Instance_{}", i + 1),
                "mesh": shared_mesh_idx,
                "translation": (inst_tr.translation * scale).to_array(),
                "rotation": tessel_core::safe_quat_normalize(inst_tr.rotation).to_array(),
                "scale": inst_tr.scale.to_array()
            }));
            child_indices.push(child_idx);
            total_triangles += base_tris;
            instanced_node_count += 1;
        }
        if !child_indices.is_empty() {
            if let Some(obj) = nodes[master_gltf_node].as_object_mut() {
                let children = obj
                    .entry("children")
                    .or_insert_with(|| json!([]))
                    .as_array_mut();
                if let Some(arr) = children {
                    for cidx in child_indices {
                        arr.push(json!(cidx));
                    }
                }
            }
        }
    }

    if !static_primitives.is_empty() && !static_mesh_assigned_to_root {
        let static_mesh_idx = meshes.len();
        meshes.push(json!({
            "name": "TesselStaticMesh",
            "primitives": static_primitives
        }));
        let static_node_idx = nodes.len();
        let mut static_node = json!({
            "name": "TesselStaticAsset",
            "mesh": static_mesh_idx
        });
        if let Some((qmin, qmax)) = static_quant_bounds {
            static_node["translation"] = json!(qmin);
            static_node["scale"] = json!(dequantization_scale(qmin, qmax));
        }
        nodes.push(static_node);
        root_nodes.push(static_node_idx);
    }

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
                        &mut palette_tex_index,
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
                let is_custom = super::helpers::is_custom_export_mesh(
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
                        &mut palette_tex_index,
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
                        .or(palette_mat_index)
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
