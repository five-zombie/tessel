use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::Vec3;
use tessel_core::voxel::greedy_mesh_volume;
use tessel_core::{
    decimate_mesh_for_lod, mesh_uvs_in_unit_square, pack_companion_atlas, pack_texture_atlas,
    rebake_lod_tangent_normal_map, remap_mesh_uvs_to_atlas, AlphaMode, AtlasOptions, Face,
    LowPolyMesh, NodeId, PaletteEntry, PaletteIndex, SceneState,
};

use crate::error::IoError;

use super::helpers::has_hidden_group_ancestor;

/// Summary of export-time texture atlas merging (`D3b`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AtlasMergeSummary {
    pub merged_texture_count: usize,
    pub atlas_count: usize,
    pub atlas_dimensions: Option<[u32; 2]>,
}

/// Formats a consistent, human-readable glTF material name for a palette slot (`D3b`).
///
/// Example: slot `1` named `"Stone Wall"` -> `"Palette_001_Stone_Wall"`.
pub(crate) fn format_palette_material_name(slot: u8, entry: Option<&PaletteEntry>) -> String {
    let raw = entry.map(|e| e.name.trim()).unwrap_or("");
    let sanitized: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let collapsed = sanitized
        .split('_')
        .filter(|seg| !seg.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    if collapsed.is_empty() {
        format!("Palette_{slot:03}")
    } else {
        format!("Palette_{slot:03}_{collapsed}")
    }
}

fn is_node_visible_for_export(scene: &SceneState, node_id: NodeId) -> bool {
    scene.nodes.get(&node_id).map(|n| n.visible).unwrap_or(true)
        && !has_hidden_group_ancestor(scene, node_id)
}

/// Identifies visible unskinned `LowPolyMesh` nodes that should be exported as dedicated
/// local-space glTF meshes so shared `Arc<LowPolyMesh>` links and `SceneState::mesh_instances`
/// are preserved via glTF mesh-index instancing (`D3b`).
pub(crate) fn collect_instanced_lowpoly_nodes(
    scene: &SceneState,
    preserve_instances: bool,
    node_is_skinned: impl Fn(NodeId) -> bool,
) -> BTreeSet<NodeId> {
    let mut out = BTreeSet::new();
    let mut ptr_nodes: BTreeMap<usize, Vec<NodeId>> = BTreeMap::new();

    for (&nid, mesh) in &scene.lowpoly_meshes {
        if mesh.faces.is_empty() || !is_node_visible_for_export(scene, nid) || node_is_skinned(nid)
        {
            continue;
        }
        if scene
            .mesh_instances
            .get(&nid)
            .is_some_and(|instances| !instances.is_empty())
        {
            out.insert(nid);
        }
        if preserve_instances {
            let ptr = Arc::as_ptr(mesh) as usize;
            ptr_nodes.entry(ptr).or_default().push(nid);
        }
    }

    if preserve_instances {
        for ids in ptr_nodes.values() {
            if ids.len() >= 2 {
                for &nid in ids {
                    out.insert(nid);
                }
            }
        }
    }

    out
}

/// Compatibility key for grouping textured meshes into a single shared texture atlas (`D3b`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct AtlasCompatKey {
    metallic_bits: u32,
    roughness_bits: u32,
    emissive_bits: [u32; 3],
    emissive_intensity_bits: u32,
    transmission_bits: u32,
    ior_bits: u32,
    double_sided: bool,
    unlit: bool,
    alpha_mode_tag: u8,
    alpha_cutoff_bits: u32,
    wrap_sss_bits: u32,
    sss_tint_bits: [u32; 3],
    fresnel_fade_bits: u32,
    dissolve_scale_bits: u32,
    dissolve_threshold_bits: u32,
    billboard_tag: u8,
    has_lightmap: bool,
    lightmap_intensity_bits: u32,
    has_npr_extras: bool,
}

impl AtlasCompatKey {
    fn from_mesh(mesh: &LowPolyMesh) -> Self {
        let (alpha_mode_tag, alpha_cutoff_bits) = match mesh.material.alpha_mode {
            AlphaMode::Opaque => (0u8, 0u32),
            AlphaMode::Mask { cutoff } => (1u8, cutoff.to_bits()),
            AlphaMode::Blend => (2u8, 0u32),
        };
        let billboard_tag = match mesh.material.billboard_mode {
            tessel_core::BillboardMode::None => 0u8,
            tessel_core::BillboardMode::Cylindrical => 1u8,
            tessel_core::BillboardMode::Spherical => 2u8,
        };
        let has_npr_extras = mesh.matcap_map.is_some()
            || mesh.face_sdf_map.is_some()
            || mesh.hatching_ramp_map.is_some()
            || mesh.material.matcap_strength > 0.0
            || mesh.material.face_sdf_light_override.is_some()
            || (mesh.material.hatching_scale - 1.0).abs() > 1e-4;
        Self {
            metallic_bits: mesh.material.metallic.to_bits(),
            roughness_bits: mesh.material.roughness.to_bits(),
            emissive_bits: [
                mesh.material.emissive[0].to_bits(),
                mesh.material.emissive[1].to_bits(),
                mesh.material.emissive[2].to_bits(),
            ],
            emissive_intensity_bits: mesh.material.emissive_intensity.to_bits(),
            transmission_bits: mesh.material.transmission.to_bits(),
            ior_bits: mesh.material.ior.to_bits(),
            double_sided: mesh.material.double_sided,
            unlit: mesh.material.unlit,
            alpha_mode_tag,
            alpha_cutoff_bits,
            wrap_sss_bits: mesh.material.wrap_sss_strength.to_bits(),
            sss_tint_bits: [
                mesh.material.sss_tint[0].to_bits(),
                mesh.material.sss_tint[1].to_bits(),
                mesh.material.sss_tint[2].to_bits(),
            ],
            fresnel_fade_bits: mesh.material.fresnel_fade_power.to_bits(),
            dissolve_scale_bits: mesh.material.dissolve_noise_scale.to_bits(),
            dissolve_threshold_bits: mesh.material.dissolve_threshold.to_bits(),
            billboard_tag,
            has_lightmap: mesh.lightmap.is_some(),
            lightmap_intensity_bits: mesh.material.lightmap_intensity.to_bits(),
            has_npr_extras,
        }
    }
}

/// Merges compatible textured `LowPolyMesh` assets in `scene` into shared RGBA8 texture atlases
/// (albedo + aligned normal/AO/lightmap companion atlases) and remaps their UVs (`D3b`).
///
/// Shared `Arc<LowPolyMesh>` pointers stay linked across nodes after atlas remapping.
pub(crate) fn apply_texture_atlas_merging(
    scene: &mut SceneState,
    opts: AtlasOptions,
) -> Result<AtlasMergeSummary, IoError> {
    let opts = opts.validated();
    // Deduplicate unique Arc<LowPolyMesh> entries so instanced nodes share one atlas tile.
    // Keyed by (AtlasCompatKey, Arc ptr) in deterministic NodeId order.
    let mut ptr_to_nodes: BTreeMap<usize, Vec<NodeId>> = BTreeMap::new();
    let mut group_ptrs: BTreeMap<AtlasCompatKey, Vec<usize>> = BTreeMap::new();
    let mut ptr_to_mesh: BTreeMap<usize, Arc<LowPolyMesh>> = BTreeMap::new();

    for (&nid, mesh) in &scene.lowpoly_meshes {
        if mesh.faces.is_empty() || !is_node_visible_for_export(scene, nid) {
            continue;
        }
        if mesh.texture.is_none()
            || mesh.material.triplanar_mapping
            || !mesh_uvs_in_unit_square(mesh)
        {
            continue;
        }
        let ptr = Arc::as_ptr(mesh) as usize;
        let nodes = ptr_to_nodes.entry(ptr).or_default();
        if nodes.is_empty() {
            let key = AtlasCompatKey::from_mesh(mesh);
            group_ptrs.entry(key).or_default().push(ptr);
            ptr_to_mesh.insert(ptr, Arc::clone(mesh));
        }
        nodes.push(nid);
    }

    let mut summary = AtlasMergeSummary::default();

    for ptrs in group_ptrs.values() {
        if ptrs.len() < 2 {
            continue;
        }
        let meshes: Vec<&LowPolyMesh> = ptrs
            .iter()
            .filter_map(|p| ptr_to_mesh.get(p).map(Arc::as_ref))
            .collect();
        if meshes.len() < 2 {
            continue;
        }
        let albedo_refs: Vec<&tessel_core::MeshTexture> =
            meshes.iter().filter_map(|m| m.texture.as_ref()).collect();
        if albedo_refs.len() != meshes.len() {
            continue;
        }

        let packed = pack_texture_atlas(&albedo_refs, opts)
            .map_err(|e| IoError::InvalidFormat(format!("texture atlas packing failed: {e}")))?;

        let any_normal = meshes.iter().any(|m| m.normal_map.is_some());
        let normal_atlas = if any_normal {
            let norm_refs: Vec<Option<&tessel_core::MeshTexture>> =
                meshes.iter().map(|m| m.normal_map.as_ref()).collect();
            Some(
                pack_companion_atlas(
                    &norm_refs,
                    &packed.placements,
                    packed.texture.width,
                    packed.texture.height,
                    opts.padding_px,
                    [128, 128, 255, 255],
                )
                .map_err(|e| IoError::InvalidFormat(format!("normal atlas packing failed: {e}")))?,
            )
        } else {
            None
        };

        let any_ao = meshes.iter().any(|m| m.ao_map.is_some());
        let ao_atlas = if any_ao {
            let ao_refs: Vec<Option<&tessel_core::MeshTexture>> =
                meshes.iter().map(|m| m.ao_map.as_ref()).collect();
            Some(
                pack_companion_atlas(
                    &ao_refs,
                    &packed.placements,
                    packed.texture.width,
                    packed.texture.height,
                    opts.padding_px,
                    [255, 255, 255, 255],
                )
                .map_err(|e| IoError::InvalidFormat(format!("ao atlas packing failed: {e}")))?,
            )
        } else {
            None
        };

        let any_roughness = meshes.iter().any(|m| m.roughness_map.is_some());
        let roughness_atlas = if any_roughness {
            let r_refs: Vec<Option<&tessel_core::MeshTexture>> =
                meshes.iter().map(|m| m.roughness_map.as_ref()).collect();
            let def_r = (meshes
                .first()
                .map_or(0.85, |m| m.material.roughness)
                .clamp(0.05, 1.0)
                * 255.0)
                .round() as u8;
            Some(
                pack_companion_atlas(
                    &r_refs,
                    &packed.placements,
                    packed.texture.width,
                    packed.texture.height,
                    opts.padding_px,
                    [def_r, def_r, def_r, 255],
                )
                .map_err(|e| {
                    IoError::InvalidFormat(format!("roughness atlas packing failed: {e}"))
                })?,
            )
        } else {
            None
        };

        let any_lightmap = meshes.iter().any(|m| m.lightmap.is_some());
        let lightmap_atlas = if any_lightmap {
            let lm_refs: Vec<Option<&tessel_core::MeshTexture>> =
                meshes.iter().map(|m| m.lightmap.as_ref()).collect();
            Some(
                pack_companion_atlas(
                    &lm_refs,
                    &packed.placements,
                    packed.texture.width,
                    packed.texture.height,
                    opts.padding_px,
                    [255, 255, 255, 255],
                )
                .map_err(|e| {
                    IoError::InvalidFormat(format!("lightmap atlas packing failed: {e}"))
                })?,
            )
        } else {
            None
        };

        for (i, &ptr) in ptrs.iter().enumerate() {
            let Some(orig_arc) = ptr_to_mesh.get(&ptr) else {
                continue;
            };
            let mut updated = (**orig_arc).clone();
            remap_mesh_uvs_to_atlas(&mut updated, &packed.placements[i]);
            updated.texture = Some(packed.texture.clone());
            if let Some(ref na) = normal_atlas {
                updated.normal_map = Some(na.clone());
            }
            if let Some(ref aa) = ao_atlas {
                updated.ao_map = Some(aa.clone());
            }
            if let Some(ref ra) = roughness_atlas {
                updated.roughness_map = Some(ra.clone());
            }
            if let Some(ref la) = lightmap_atlas {
                updated.lightmap = Some(la.clone());
            }
            let new_arc = Arc::new(updated);
            if let Some(node_ids) = ptr_to_nodes.get(&ptr) {
                for &nid in node_ids {
                    scene.lowpoly_meshes.insert(nid, Arc::clone(&new_arc));
                }
            }
        }

        summary.merged_texture_count += ptrs.len();
        summary.atlas_count += 1;
        let dims = [packed.texture.width, packed.texture.height];
        summary.atlas_dimensions = Some(match summary.atlas_dimensions {
            Some([pw, ph]) => [pw.max(dims[0]), ph.max(dims[1])],
            None => dims,
        });
    }

    Ok(summary)
}

/// Converts a `VoxelVolume` into a temporary triangulated `LowPolyMesh` so voxel assets can
/// participate cleanly in Auto-LOD decimation during `.glb` export (`D3b`).
fn voxel_volume_to_temp_lowpoly(
    vol: &tessel_core::VoxelVolume,
    unit_scale: f32,
) -> Option<LowPolyMesh> {
    let greedy = greedy_mesh_volume(vol, unit_scale);
    if greedy.vertices.is_empty() || greedy.indices.len() < 3 {
        return None;
    }
    // Weld identical vertex positions so QEM edge collapse can simplify across greedy quads.
    let mut pos_to_idx: BTreeMap<[i64; 3], usize> = BTreeMap::new();
    let mut vertices: Vec<Vec3> = Vec::new();
    let mut remapped: Vec<usize> = Vec::with_capacity(greedy.vertices.len());
    for v in &greedy.vertices {
        let p = Vec3::from_array(v.position);
        let key = [
            (f64::from(p.x) * 10_000.0).round() as i64,
            (f64::from(p.y) * 10_000.0).round() as i64,
            (f64::from(p.z) * 10_000.0).round() as i64,
        ];
        let idx = *pos_to_idx.entry(key).or_insert_with(|| {
            let next = vertices.len();
            vertices.push(p);
            next
        });
        remapped.push(idx);
    }

    let mut faces: Vec<Face> = Vec::with_capacity(greedy.indices.len() / 3);
    for tri in greedy.indices.as_chunks::<3>().0 {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if i0 >= remapped.len() || i1 >= remapped.len() || i2 >= remapped.len() {
            continue;
        }
        let (a, b, c) = (remapped[i0], remapped[i1], remapped[i2]);
        if a == b || b == c || a == c {
            continue;
        }
        let mat = greedy
            .vertices
            .get(i0)
            .map(|v| v.palette_index)
            .unwrap_or(PaletteIndex::DEFAULT_ACTIVE);
        faces.push(Face::new(vec![a, b, c], mat));
    }
    if faces.is_empty() {
        return None;
    }

    Some(LowPolyMesh::from_geometry(vertices, faces))
}

/// Builds a decimated clone of `scene` at triangle `ratio` (`0.05..=1.0`), preserving shared
/// `Arc<LowPolyMesh>` links and converting visible `VoxelVolume`s for LOD simplification (`D3b`).
#[allow(dead_code)]
pub(crate) fn build_lod_scene(scene: &SceneState, ratio: f32) -> Result<SceneState, IoError> {
    build_lod_scene_with_options(scene, ratio, false, 256)
}

/// Builds a decimated clone of `scene` at triangle `ratio` (`0.05..=1.0`) with optional tangent-space
/// normal-map re-baking from the LOD0 high-poly surface onto the decimated LOD mesh (`AR4.1`, `au-028`).
pub(crate) fn build_lod_scene_with_options(
    scene: &SceneState,
    ratio: f32,
    rebake_normals: bool,
    normal_resolution: u32,
) -> Result<SceneState, IoError> {
    if ratio >= 0.999 {
        return Ok(scene.clone());
    }
    let mut lod = scene.clone();
    let norm_res = normal_resolution.clamp(32, 1024);

    // Decimate each unique visible Arc<LowPolyMesh> once so shared instances remain linked.
    let mut decimated_cache: BTreeMap<usize, Arc<LowPolyMesh>> = BTreeMap::new();
    let mesh_ids: Vec<NodeId> = lod.lowpoly_meshes.keys().copied().collect();
    for nid in mesh_ids {
        let Some(orig_arc) = lod.lowpoly_meshes.get(&nid).cloned() else {
            continue;
        };
        if orig_arc.faces.is_empty() || !is_node_visible_for_export(&lod, nid) {
            continue;
        }
        let ptr = Arc::as_ptr(&orig_arc) as usize;
        let dec_arc = if let Some(cached) = decimated_cache.get(&ptr) {
            Arc::clone(cached)
        } else {
            let mut dec = decimate_mesh_for_lod(&orig_arc, ratio)
                .map_err(|e| IoError::InvalidFormat(format!("LOD decimation failed: {e}")))?;
            if rebake_normals {
                if let Ok(baked_norm) = rebake_lod_tangent_normal_map(&orig_arc, &dec, norm_res, 4)
                {
                    dec.normal_map = Some(baked_norm);
                }
            }
            let arc = Arc::new(dec);
            decimated_cache.insert(ptr, Arc::clone(&arc));
            arc
        };
        lod.lowpoly_meshes.insert(nid, dec_arc);
    }

    // Convert visible VoxelVolumes to decimated LowPolyMesh so voxel scenes also get LODs.
    let vox_ids: Vec<NodeId> = lod.voxel_volumes.keys().copied().collect();
    for nid in vox_ids {
        let Some(vol) = lod.voxel_volumes.get(&nid) else {
            continue;
        };
        if vol.is_empty() || !is_node_visible_for_export(&lod, nid) {
            continue;
        }
        if let Some(temp_lp) = voxel_volume_to_temp_lowpoly(vol, lod.unit_scale) {
            let mut dec = decimate_mesh_for_lod(&temp_lp, ratio)
                .map_err(|e| IoError::InvalidFormat(format!("voxel LOD decimation failed: {e}")))?;
            if rebake_normals {
                if let Ok(baked_norm) = rebake_lod_tangent_normal_map(&temp_lp, &dec, norm_res, 4) {
                    dec.normal_map = Some(baked_norm);
                }
            }
            lod.voxel_volumes.remove(&nid);
            lod.lowpoly_meshes.insert(nid, Arc::new(dec));
        }
    }

    Ok(lod)
}
