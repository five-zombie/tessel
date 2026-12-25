mod dedicated_meshes;
mod lods_pack;
mod rig_anim;

use dedicated_meshes::DedicatedMeshPayload;

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::Mat4;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tessel_core::{AutoSkinSolver, SceneState};

use crate::error::IoError;
use crate::{prepare_scene_for_export, ExportOptions, ExportPreset};

use crate::gltf::cache::{with_global_png_cache, GlbPngCache};
use crate::gltf::collect::{CollectedMesh, PaletteMaterialGroup};
use crate::gltf::optimize::{
    apply_texture_atlas_merging, build_lod_scene_with_options, collect_instanced_lowpoly_nodes,
    format_palette_material_name, AtlasMergeSummary,
};
use crate::gltf::quantize::{
    deduplicate_collected_mesh, dequantization_scale, pack_indices_compact, quantize_normals_i8x4,
    quantize_positions_u16x4, try_quantize_uvs_u16x2,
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
    /// Preserve shared `Arc<PolyMesh>` links and `SceneState::mesh_instances` as glTF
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

pub(super) type PushViewFn<'a> =
    dyn Fn(&mut Vec<u8>, &mut Vec<Value>, &[u8], Option<u32>) -> usize + 'a;
pub(super) type EnsurePaletteTexFn<'a> = dyn Fn(&mut Option<usize>, &mut Vec<u8>, &mut Vec<Value>, &mut Vec<Value>, &mut Vec<Value>) -> usize
    + 'a;

#[derive(Default)]
pub(super) struct GltfExtensionFlags {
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

pub(super) fn build_material_extensions(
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
pub(super) fn append_c2b_material_extras(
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

pub(super) fn build_palette_group_material_json(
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
use crate::gltf::helpers::{
    collect_node_transform_animated, collect_visibility_animated_nodes, has_group_ancestor,
    has_hidden_group_ancestor, is_morphed_export_node, node_world_matrices, pad4,
};

pub(super) fn push_view_strided(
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

pub(super) fn push_positions_accessor(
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

pub(super) fn push_normals_accessor(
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

pub(super) fn push_uvs_accessor(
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

pub(super) fn push_indices_accessor(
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

    // TS5: Prepare isolated per-group `ScopedRig` export buckets so each scoped character rig
    // receives its own glTF `skin`, `joints`, and skinned mesh without cross-group contamination.
    let mut scoped_rig_exports: Vec<(
        String,
        tessel_core::CharacterRig,
        AutoSkinSolver,
        CollectedMesh,
    )> = Vec::new();
    let mut scoped_rig_owned_nodes: std::collections::BTreeSet<tessel_core::NodeId> =
        std::collections::BTreeSet::new();
    for (rig_id, scoped) in &scene.scoped_rigs {
        let weight_rig = orig_scene
            .scoped_rigs
            .get(rig_id)
            .map(|orig| &orig.rig)
            .filter(|orig| orig.bones.len() == scoped.rig.bones.len())
            .unwrap_or(&scoped.rig);
        let Some(solver) = AutoSkinSolver::from_rig_with_export_space(
            weight_rig,
            &scoped.rig,
            scale,
            inv_weight_xform,
        ) else {
            continue;
        };
        let mut owned_for_this_rig = std::collections::BTreeSet::new();
        for &nid in scene
            .voxel_volumes
            .keys()
            .chain(scene.lowpoly_meshes.keys())
        {
            if let Some(gp) = scene.group_path_for_node(nid) {
                if scoped.owns_group(gp)
                    && solver.node_has_skin_influence(nid)
                    && scoped.rig.should_skin_node_in_scene(scene, nid)
                {
                    owned_for_this_rig.insert(nid);
                    scoped_rig_owned_nodes.insert(nid);
                }
            }
        }
        let collected =
            CollectedMesh::from_scene_nodes_skinned(scene, scale, &solver, &owned_for_this_rig);
        if !collected.positions.is_empty() && !collected.indices.is_empty() {
            scoped_rig_exports.push((rig_id.clone(), scoped.rig.clone(), solver, collected));
        }
    }

    let skin_solver = scene.character_rig.as_ref().and_then(|export_rig| {
        let weight_rig = orig_scene
            .character_rig
            .as_ref()
            .filter(|orig| orig.bones.len() == export_rig.bones.len())
            .unwrap_or(export_rig);
        AutoSkinSolver::from_rig_with_export_space(weight_rig, export_rig, scale, inv_weight_xform)
    });
    let node_is_skinned = |node_id: tessel_core::NodeId| -> bool {
        !scoped_rig_owned_nodes.contains(&node_id)
            && skin_solver
                .as_ref()
                .is_some_and(|s| s.node_has_skin_influence(node_id))
            && scene
                .character_rig
                .as_ref()
                .is_some_and(|rig| rig.should_skin_node_in_scene(scene, node_id))
    };
    let instanced_nodes =
        collect_instanced_lowpoly_nodes(scene, glb_opts.preserve_instances, |nid| {
            node_is_skinned(nid) || scoped_rig_owned_nodes.contains(&nid)
        });
    let (mesh, static_mesh) = if skin_solver.is_some() {
        (
            CollectedMesh::from_scene_untextured_filtered(
                scene,
                scale,
                skin_solver.as_ref(),
                &node_is_skinned,
            ),
            CollectedMesh::from_scene_untextured_filtered(scene, scale, None, |nid| {
                !node_is_skinned(nid)
                    && !scoped_rig_owned_nodes.contains(&nid)
                    && !instanced_nodes.contains(&nid)
            }),
        )
    } else {
        (
            CollectedMesh::from_scene_untextured_filtered(scene, scale, None, |nid| {
                !scoped_rig_owned_nodes.contains(&nid) && !instanced_nodes.contains(&nid)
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
            !scoped_rig_owned_nodes.contains(id)
                && is_morphed_export_node(scene, **id, m, &vis_animated_nodes, &node_trs_animated)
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
    rig_anim::emit_rig_and_animations(rig_anim::RigAnimCtx {
        export_rig: &export_rig,
        scene,
        opts: &opts,
        scale,
        up_rot: prepared.up_rot,
        pivot_shift: prepared.pivot_shift,
        node_is_skinned: &node_is_skinned,
        group_to_gltf: &group_to_gltf,
        scene_node_to_gltf: &scene_node_to_gltf,
        morphed_order: &morphed_order,
        morph_base_node,
        nodes: &mut nodes,
        root_nodes: &mut root_nodes,
        bone_to_node: &mut bone_to_node,
        animations: &mut animations,
        bin: &mut bin,
        buffer_views: &mut buffer_views,
        accessors: &mut accessors,
        push_view: &push_view,
    })?;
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

    let dedicated_meshes::DedicatedMeshOutput {
        morphed,
        instanced_exports,
        mut arc_mesh_prims,
        material_cache,
    } = dedicated_meshes::emit_dedicated_meshes(dedicated_meshes::DedicatedMeshCtx {
        scene,
        opts: &opts,
        glb_opts: &glb_opts,
        scale,
        up_rot: prepared.up_rot,
        pivot_shift: prepared.pivot_shift,
        inv_weight_xform,
        skin_solver: &skin_solver,
        node_is_skinned: &node_is_skinned,
        scoped_rig_owned_nodes: &scoped_rig_owned_nodes,
        instanced_nodes: &instanced_nodes,
        vis_animated_nodes: &vis_animated_nodes,
        node_trs_animated: &node_trs_animated,
        root_quant_bounds,
        static_quant_bounds,
        palette_png: &palette_png,
        palette_tex_index: &mut palette_tex_index,
        palette_mat_index: &mut palette_mat_index,
        palette_slot_materials: &mut palette_slot_materials,
        instanced_node_count: &mut instanced_node_count,
        png_cache,
        png_bytes_to_tex_index: &mut png_bytes_to_tex_index,
        bin: &mut bin,
        buffer_views: &mut buffer_views,
        accessors: &mut accessors,
        images: &mut images,
        textures: &mut textures,
        materials: &mut materials,
        primitives: &mut primitives,
        static_primitives: &mut static_primitives,
        ext_flags: &mut ext_flags,
        total_triangles: &mut total_triangles,
        push_view: &push_view,
        ensure_palette_tex: &ensure_palette_tex,
    })?;
    if primitives.is_empty()
        && static_primitives.is_empty()
        && morphed.is_empty()
        && instanced_exports.is_empty()
        && scoped_rig_exports.is_empty()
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

    // TS5: Emit each isolated `ScopedRig` with its own bone hierarchy, glTF `skin`, skinned mesh,
    // and namespaced animation clips so multi-character `.tesselstudio` exports stay strictly isolated.
    let empty_node_map: BTreeMap<tessel_core::NodeId, usize> = BTreeMap::new();
    for (rig_id, mut scoped_rig, scoped_solver, collected_rig_mesh) in scoped_rig_exports {
        for clip in &mut scoped_rig.animations {
            clip.name = format!("{rig_id}::{}", clip.name);
        }
        let mut scoped_bone_to_node: BTreeMap<tessel_core::BoneId, usize> = BTreeMap::new();
        let scoped_export_rig = Some(scoped_rig.clone());
        rig_anim::emit_rig_and_animations(rig_anim::RigAnimCtx {
            export_rig: &scoped_export_rig,
            scene,
            opts: &opts,
            scale,
            up_rot: prepared.up_rot,
            pivot_shift: prepared.pivot_shift,
            node_is_skinned: &|_| false,
            group_to_gltf: &empty_node_map,
            scene_node_to_gltf: &empty_node_map,
            morphed_order: &[],
            morph_base_node: 0,
            nodes: &mut nodes,
            root_nodes: &mut root_nodes,
            bone_to_node: &mut scoped_bone_to_node,
            animations: &mut animations,
            bin: &mut bin,
            buffer_views: &mut buffer_views,
            accessors: &mut accessors,
            push_view: &push_view,
        })?;

        let joint_nodes: Vec<usize> = scoped_rig
            .bones
            .iter()
            .filter_map(|b| scoped_bone_to_node.get(&b.id).copied())
            .collect();
        let ibm = scoped_solver.inverse_bind_matrices();
        if joint_nodes.is_empty() || joint_nodes.len() != ibm.len() {
            continue;
        }
        let ibm_bv = push_view(&mut bin, &mut buffer_views, bytemuck::cast_slice(ibm), None);
        let ibm_acc = accessors.len();
        accessors.push(json!({
            "bufferView": ibm_bv,
            "componentType": 5126,
            "count": ibm.len(),
            "type": "MAT4"
        }));
        let mut skin_json = json!({
            "name": format!("TesselSkin_{rig_id}"),
            "inverseBindMatrices": ibm_acc,
            "joints": joint_nodes
        });
        if let Some(skel) = scoped_rig
            .bones
            .iter()
            .find(|b| b.parent.is_none())
            .and_then(|b| scoped_bone_to_node.get(&b.id).copied())
        {
            skin_json["skeleton"] = json!(skel);
        }
        let skin_idx = skins.len();
        skins.push(skin_json);

        let mut scoped_prims: Vec<Value> = Vec::new();
        let entries: Vec<(Option<u8>, PaletteMaterialGroup, CollectedMesh)> =
            if glb_opts.split_palette_materials {
                collected_rig_mesh
                    .split_by_palette_slot(&scene.palette)
                    .into_iter()
                    .map(|(slot, grp, sub)| (Some(slot), grp, sub))
                    .collect()
            } else {
                collected_rig_mesh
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
                        .and_then(|idx| scene.palette.get(idx));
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
                let mat_name = format!("TesselPaletteMaterial_{m_idx}");
                materials.push(build_palette_group_material_json(
                    mat_name,
                    tex_idx,
                    group,
                    &mut ext_flags,
                ));
                palette_group_materials.insert(group, m_idx);
                m_idx
            };
            let mut prim_attrs = json!({
                "POSITION": p_acc,
                "NORMAL": n_acc,
                "TEXCOORD_0": u_acc
            });
            if sub.joints.len() == sub.positions.len() {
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
            scoped_prims.push(json!({
                "attributes": prim_attrs,
                "indices": i_acc,
                "material": mat_idx
            }));
            total_triangles += sub.indices.len() / 3;
        }
        if !scoped_prims.is_empty() {
            let mesh_idx = meshes.len();
            meshes.push(json!({
                "name": format!("TesselRigMesh_{rig_id}"),
                "primitives": scoped_prims
            }));
            let node_idx = nodes.len();
            nodes.push(json!({
                "name": format!("TesselRigAsset_{rig_id}"),
                "mesh": mesh_idx,
                "skin": skin_idx
            }));
            root_nodes.push(node_idx);
        }
    }

    lods_pack::emit_lods_and_pack_glb(lods_pack::LodPackCtx {
        lod_ratios: &lod_ratios,
        lod_source_scene,
        opts: &opts,
        glb_opts: &glb_opts,
        scale,
        palette_png: &palette_png,
        palette_tex_index: &mut palette_tex_index,
        palette_mat_index: &mut palette_mat_index,
        palette_group_materials: &mut palette_group_materials,
        palette_slot_materials: &mut palette_slot_materials,
        png_cache,
        png_bytes_to_tex_index: &mut png_bytes_to_tex_index,
        bin,
        buffer_views,
        accessors,
        images,
        textures,
        materials,
        meshes,
        nodes,
        root_nodes,
        animations,
        skins,
        ext_flags,
        total_triangles,
        instanced_node_count,
        atlas_summary,
        material_cache,
        push_view: &push_view,
        ensure_palette_tex: &ensure_palette_tex,
    })
}
