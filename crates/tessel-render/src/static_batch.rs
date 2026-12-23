//! Static Draw-Call Batching helpers (`C2f`).
//!
//! Groups static opaque unskinned meshes sharing identical material, texture, override, and
//! shader pipeline state within the same [`GroupArenaKey`] into unified internal GPU batch
//! buffers during `ViewportRenderer::sync_scene`, without modifying user `SceneNode` hierarchy
//! or glTF export output.

use tessel_core::{AlphaMode, MeshMaterial, MeshTexture, NodeMaterialOverride, PolyMesh};

use crate::arena::GroupArenaKey;
use crate::vertex::{pack_vec3_scalar_snorm8, unpack_snorm8, StudioVertex3D};

/// Deterministic key grouping static opaque custom-material meshes that share identical
/// shader pipeline state, material parameters, node overrides, texture bindings, and arena group.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct CustomStaticBatchKey {
    pub arena_key: GroupArenaKey,
    pub material_fp: u64,
    pub node_override_fp: u64,
    pub texture_set_fp: u64,
    pub double_sided: bool,
    pub cast_shadow: bool,
    pub clay_tint: [u8; 4],
    pub structural_flags: u32,
}

#[inline]
fn fnv1a_byte(mut h: u64, b: u8) -> u64 {
    h ^= u64::from(b);
    h.wrapping_mul(0x1000_0000_01b3)
}

#[inline]
fn fnv1a_u64(mut h: u64, v: u64) -> u64 {
    for b in v.to_le_bytes() {
        h = fnv1a_byte(h, b);
    }
    h
}

#[inline]
fn fnv1a_f32(h: u64, v: f32) -> u64 {
    // Normalize -0.0 and +0.0 so semantically identical zero parameters share one batch key.
    let bits = if v == 0.0 {
        0.0f32.to_bits()
    } else {
        v.to_bits()
    };
    fnv1a_u64(h, u64::from(bits))
}

/// Computes a deterministic fingerprint over every field of [`MeshMaterial`] that influences
/// GPU shader state or `MaterialUniform` values.
pub(crate) fn hash_mesh_material_state(m: &MeshMaterial) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h = fnv1a_f32(h, m.metallic);
    h = fnv1a_f32(h, m.roughness);
    for c in m.emissive {
        h = fnv1a_f32(h, c);
    }
    h = fnv1a_byte(h, u8::from(m.double_sided));
    h = fnv1a_byte(h, u8::from(m.cast_shadow));
    h = fnv1a_byte(h, u8::from(m.receive_shadow));
    match m.alpha_mode {
        AlphaMode::Opaque => h = fnv1a_byte(h, 0),
        AlphaMode::Mask { cutoff } => {
            h = fnv1a_byte(h, 1);
            h = fnv1a_f32(h, cutoff);
        }
        AlphaMode::Blend => h = fnv1a_byte(h, 2),
    }
    h = fnv1a_byte(h, u8::from(m.unlit));
    h = fnv1a_f32(h, m.matcap_strength);
    h = fnv1a_f32(h, m.hatching_scale);
    if let Some(dir) = m.face_sdf_light_override {
        h = fnv1a_byte(h, 1);
        for v in dir {
            h = fnv1a_f32(h, v);
        }
    } else {
        h = fnv1a_byte(h, 0);
    }
    h = fnv1a_f32(h, m.emissive_intensity);
    h = fnv1a_f32(h, m.transmission);
    h = fnv1a_f32(h, m.ior);
    h = fnv1a_byte(h, u8::from(m.thin_walled));
    h = fnv1a_f32(h, m.wrap_sss_strength);
    for c in m.sss_tint {
        h = fnv1a_f32(h, c);
    }
    h = fnv1a_f32(h, m.fresnel_fade_power);
    h = fnv1a_f32(h, m.dissolve_noise_scale);
    h = fnv1a_f32(h, m.dissolve_threshold);
    h = fnv1a_f32(h, m.dissolve_edge_width);
    for c in m.dissolve_edge_color {
        h = fnv1a_f32(h, c);
    }
    h = fnv1a_f32(h, m.dissolve_edge_intensity);
    h = fnv1a_byte(h, u8::from(m.triplanar_mapping));
    h = fnv1a_f32(h, m.triplanar_scale);
    h = fnv1a_f32(h, m.triplanar_sharpness);
    h = fnv1a_byte(h, u8::from(m.triplanar_local_space));
    h = fnv1a_byte(
        h,
        match m.billboard_mode {
            tessel_core::BillboardMode::None => 0,
            tessel_core::BillboardMode::Cylindrical => 1,
            tessel_core::BillboardMode::Spherical => 2,
        },
    );
    h = fnv1a_f32(h, m.lightmap_intensity);
    h = fnv1a_f32(h, m.lightmap_hdr_range);
    h
}

/// Computes a deterministic fingerprint over all fields of [`NodeMaterialOverride`].
pub(crate) fn hash_node_override_full(ov: &NodeMaterialOverride) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [
        ov.color_tint[0],
        ov.color_tint[1],
        ov.color_tint[2],
        ov.roughness_offset,
        ov.wrap_sss_strength,
        ov.sss_tint[0],
        ov.sss_tint[1],
        ov.sss_tint[2],
        ov.fresnel_fade_power,
        ov.dissolve_noise_scale,
        ov.dissolve_threshold,
        ov.dissolve_edge_width,
        ov.dissolve_edge_color[0],
        ov.dissolve_edge_color[1],
        ov.dissolve_edge_color[2],
        ov.dissolve_edge_intensity,
    ] {
        h = fnv1a_f32(h, v);
    }
    h
}

fn hash_optional_mesh_texture(mut h: u64, slot_tag: u8, tex: Option<&MeshTexture>) -> u64 {
    h = fnv1a_byte(h, slot_tag);
    let Some(t) = tex else {
        return fnv1a_byte(h, 0);
    };
    h = fnv1a_byte(h, 1);
    h = fnv1a_u64(h, u64::from(t.width));
    h = fnv1a_u64(h, u64::from(t.height));
    h = fnv1a_u64(h, t.rgba.len() as u64);
    for chunk in t.rgba.chunks(8) {
        let mut word = 0u64;
        for (i, &b) in chunk.iter().enumerate() {
            word |= u64::from(b) << (i * 8);
        }
        h = fnv1a_u64(h, word);
    }
    h
}

/// Computes a content fingerprint over all 6 optional texture slots of a [`PolyMesh`].
/// Fast O(1) when the mesh has no custom texture maps.
pub(crate) fn hash_mesh_texture_set(mesh: &PolyMesh) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h = hash_optional_mesh_texture(h, 1, mesh.texture.as_ref());
    h = hash_optional_mesh_texture(h, 2, mesh.normal_map.as_ref());
    h = hash_optional_mesh_texture(h, 3, mesh.ao_map.as_ref());
    h = hash_optional_mesh_texture(h, 4, mesh.matcap_map.as_ref());
    h = hash_optional_mesh_texture(h, 5, mesh.face_sdf_map.as_ref());
    h = hash_optional_mesh_texture(h, 6, mesh.hatching_ramp_map.as_ref());
    h = hash_optional_mesh_texture(h, 7, mesh.lightmap.as_ref());
    h
}

/// Computes a stable non-colliding `CustomMeshUpload::cache_id` for a static custom batch
/// (bit 63 = 0, bit 62 = 1, bit 61 = 0 — disjoint from chunk, low-poly, and 3D pixel IDs).
pub(crate) fn make_static_custom_batch_draw_id(key: &CustomStaticBatchKey) -> u64 {
    let mut h: u64 = 0x517c_c1b7_2722_0a95;
    match &key.arena_key {
        GroupArenaKey::Root => h = fnv1a_byte(h, 0),
        GroupArenaKey::NodeGroup(nid) => {
            h = fnv1a_byte(h, 1);
            h = fnv1a_u64(h, nid.0);
        }
        GroupArenaKey::ModularGroup(gp) => {
            h = fnv1a_byte(h, 2);
            for &b in gp.as_bytes() {
                h = fnv1a_byte(h, b);
            }
        }
    }
    h = fnv1a_u64(h, key.material_fp);
    h = fnv1a_u64(h, key.node_override_fp);
    h = fnv1a_u64(h, key.texture_set_fp);
    h = fnv1a_byte(h, u8::from(key.double_sided));
    h = fnv1a_byte(h, u8::from(key.cast_shadow));
    h = fnv1a_u64(
        h,
        u64::from(u32::from_le_bytes(key.clay_tint)) ^ (u64::from(key.structural_flags) << 32),
    );
    let masked = (h & !(7u64 << 61)) | (1u64 << 62);
    masked.max(1)
}

/// Transforms a local-space normal to world space using the exact 3x3 cofactor formula from
/// `assets/shaders/common/model_transform.wgsl::transform_world_normal`.
#[inline]
fn transform_world_normal(world_mat: &glam::Mat4, local_n: glam::Vec3) -> glam::Vec3 {
    let c0 = world_mat.x_axis.truncate();
    let c1 = world_mat.y_axis.truncate();
    let c2 = world_mat.z_axis.truncate();
    let cof0 = c1.cross(c2);
    let cof1 = c2.cross(c0);
    let cof2 = c0.cross(c1);
    let det = c0.dot(cof0);
    if det.abs() <= 1e-8 {
        return local_n;
    }
    let sgn = if det >= 0.0 { 1.0 } else { -1.0 };
    let wn = (cof0 * local_n.x + cof1 * local_n.y + cof2 * local_n.z) * sgn;
    let len = wn.length();
    if len > 1e-5 {
        wn / len
    } else {
        local_n
    }
}

/// Bakes one local-space [`StudioVertex3D`] into world space for static batch merging,
/// preserving AO, tangent handedness, UVs, vertex color, and smooth outline normals.
#[inline]
pub(crate) fn bake_studio_vertex_world(
    v: StudioVertex3D,
    world_mat: &glam::Mat4,
) -> StudioVertex3D {
    let world_pos = world_mat
        .transform_point3(glam::Vec3::from_array(v.position))
        .to_array();

    let local_n = glam::Vec3::from_array(v.unpack_normal());
    let world_n = transform_world_normal(world_mat, local_n);
    let mut normal_ao = pack_vec3_scalar_snorm8(world_n.to_array(), 0.0);
    normal_ao[3] = v.normal_ao[3];

    let local_t = glam::Vec3::new(
        unpack_snorm8(v.tangent[0]),
        unpack_snorm8(v.tangent[1]),
        unpack_snorm8(v.tangent[2]),
    );
    let wt_raw = world_mat.transform_vector3(local_t);
    let wt = if wt_raw.length_squared() > 1e-10 {
        wt_raw.normalize()
    } else {
        glam::Vec3::X
    };
    let mut tangent = pack_vec3_scalar_snorm8(wt.to_array(), 0.0);
    tangent[3] = v.tangent[3];

    let local_on = glam::Vec3::new(
        unpack_snorm8(v.outline_normal[0]),
        unpack_snorm8(v.outline_normal[1]),
        unpack_snorm8(v.outline_normal[2]),
    );
    let world_on = transform_world_normal(world_mat, local_on);
    let outline_normal = pack_vec3_scalar_snorm8(world_on.to_array(), 0.0);

    StudioVertex3D {
        position: world_pos,
        normal_ao,
        tangent,
        outline_normal,
        palette_uv: v.palette_uv,
        surface_uv: v.surface_uv,
        vertex_color: v.vertex_color,
    }
}

/// Appends `indices` shifted by `base_vertex` into `dst`, flipping triangle winding when
/// `world_mat` has negative determinant so world-baked geometry stays CCW outward-facing.
pub(crate) fn extend_baked_indices(
    dst: &mut Vec<u32>,
    indices: &[u32],
    base_vertex: u32,
    flipped_winding: bool,
) {
    if !flipped_winding {
        dst.extend(indices.iter().map(|&idx| idx + base_vertex));
        return;
    }
    let (chunks, remainder) = indices.as_chunks::<3>();
    for tri in chunks {
        dst.push(tri[0] + base_vertex);
        dst.push(tri[2] + base_vertex);
        dst.push(tri[1] + base_vertex);
    }
    for &rem in remainder {
        dst.push(rem + base_vertex);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bake_studio_vertex_world_preserves_normals_under_non_uniform_scale_and_reflection() {
        let v = StudioVertex3D::new(
            [1.0, 2.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.25, 0.5],
            0.75,
            [1.0, 0.0, 0.0, -1.0],
            [0.0, 1.0, 0.0],
            [0.5, 0.5],
            [1.0, 0.5, 0.25, 1.0],
        );
        let mat = glam::Mat4::from_scale_rotation_translation(
            glam::Vec3::new(-2.0, 3.0, 1.0),
            glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            glam::Vec3::new(10.0, 0.0, -5.0),
        );
        let baked = bake_studio_vertex_world(v, &mat);
        let expected_pos = mat.transform_point3(glam::Vec3::new(1.0, 2.0, 0.0));
        assert!((glam::Vec3::from_array(baked.position) - expected_pos).length() < 1e-4);
        // +Y normal remains +Y under Y-rotation and non-uniform X reflection.
        let bn = glam::Vec3::from_array(baked.unpack_normal());
        assert!((bn - glam::Vec3::Y).length() < 0.02, "got {bn:?}");
        assert_eq!(baked.normal_ao[3], v.normal_ao[3]);
        assert_eq!(baked.tangent[3], v.tangent[3]);
        assert_eq!(baked.palette_uv, v.palette_uv);
        assert_eq!(baked.surface_uv, v.surface_uv);
        assert_eq!(baked.vertex_color, v.vertex_color);
    }

    #[test]
    fn extend_baked_indices_flips_triangles_only_on_negative_determinant() {
        let src = [0u32, 1, 2, 3, 4, 5];
        let mut normal_dst = Vec::new();
        extend_baked_indices(&mut normal_dst, &src, 10, false);
        assert_eq!(normal_dst, vec![10, 11, 12, 13, 14, 15]);

        let mut flipped_dst = Vec::new();
        extend_baked_indices(&mut flipped_dst, &src, 10, true);
        assert_eq!(flipped_dst, vec![10, 12, 11, 13, 15, 14]);
    }

    #[test]
    fn custom_static_batch_keys_separate_distinct_materials_and_draw_ids_never_collide() {
        let m1 = MeshMaterial {
            roughness: 0.4,
            ..MeshMaterial::default()
        };
        let m2 = MeshMaterial {
            roughness: 0.9,
            ..MeshMaterial::default()
        };
        assert_ne!(hash_mesh_material_state(&m1), hash_mesh_material_state(&m2));
        let k1 = CustomStaticBatchKey {
            arena_key: GroupArenaKey::Root,
            material_fp: hash_mesh_material_state(&m1),
            node_override_fp: hash_node_override_full(&NodeMaterialOverride::default()),
            texture_set_fp: 1,
            double_sided: false,
            cast_shadow: true,
            clay_tint: [216, 212, 206, 255],
            structural_flags: 0,
        };
        let id1 = make_static_custom_batch_draw_id(&k1);
        assert_eq!(id1 & (1u64 << 63), 0);
        assert_ne!(id1 & (1u64 << 62), 0);
        assert_eq!(id1 & (1u64 << 61), 0);
    }
}
