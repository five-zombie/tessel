use std::collections::{HashMap, HashSet};

use tessel_core::{AlphaMode, MeshTexture, Palette, PaletteIndex};
use wgpu::util::DeviceExt;

use crate::arena::{ArenaSubDraw, GroupArenaKey};
use crate::mipmap::{compute_mip_level_count, generate_rgba_mip_chain, MipmapFilter};
use crate::vertex::{
    f32_to_f16_bits, finite_or, srgb_rgb_to_linear, GpuModelMatrix, InstanceRaw, MaterialUniform,
    StructuralVertex, StudioVertex3D,
};

use super::{shadow_hash_u64, CustomMeshUpload, MeshPass, TexturedMeshDraw};

pub(crate) struct GroupArenaUpload<'a> {
    pub(crate) key: GroupArenaKey,
    pub(crate) geometry_fingerprint: u64,
    pub(crate) studio_vertices: &'a [StudioVertex3D],
    pub(crate) structural_vertices: &'a [StructuralVertex],
    pub(crate) indices: &'a [u32],
    pub(crate) sub_draws: Vec<ArenaSubDraw>,
    pub(crate) world_aabb: ([f32; 3], [f32; 3]),
}

struct C2bShadingParams {
    has_override: bool,
    wrap_sss: f32,
    sss_tint: [f32; 3],
    fresnel_fade: f32,
    dissolve_scale: f32,
    dissolve_thresh: f32,
    dissolve_edge_w: f32,
    dissolve_edge_col: [f32; 3],
    dissolve_edge_int: f32,
}

fn resolve_c2b_shading(item: &CustomMeshUpload<'_>) -> C2bShadingParams {
    let mat = item.material;
    let has_ov = item.node_override.has_c2b_shading();
    let has_mat = mat.has_c2b_shading();
    if has_ov {
        C2bShadingParams {
            has_override: true,
            wrap_sss: finite_or(item.node_override.wrap_sss_strength, 0.0).clamp(0.0, 1.0),
            sss_tint: [
                finite_or(item.node_override.sss_tint[0], 1.0).clamp(0.0, 1.0),
                finite_or(item.node_override.sss_tint[1], 0.35).clamp(0.0, 1.0),
                finite_or(item.node_override.sss_tint[2], 0.2).clamp(0.0, 1.0),
            ],
            fresnel_fade: finite_or(item.node_override.fresnel_fade_power, 0.0).clamp(0.0, 8.0),
            dissolve_scale: finite_or(item.node_override.dissolve_noise_scale, 6.0)
                .clamp(0.5, 64.0),
            dissolve_thresh: finite_or(item.node_override.dissolve_threshold, 0.0).clamp(0.0, 1.0),
            dissolve_edge_w: finite_or(item.node_override.dissolve_edge_width, 0.0).clamp(0.0, 0.5),
            dissolve_edge_col: srgb_rgb_to_linear(
                item.node_override.dissolve_edge_color,
                [1.0, 0.35, 0.05],
            ),
            dissolve_edge_int: finite_or(item.node_override.dissolve_edge_intensity, 0.0)
                .clamp(0.0, 20.0),
        }
    } else {
        C2bShadingParams {
            has_override: has_mat,
            wrap_sss: finite_or(mat.wrap_sss_strength, 0.0).clamp(0.0, 1.0),
            sss_tint: [
                finite_or(mat.sss_tint[0], 1.0).clamp(0.0, 1.0),
                finite_or(mat.sss_tint[1], 0.35).clamp(0.0, 1.0),
                finite_or(mat.sss_tint[2], 0.2).clamp(0.0, 1.0),
            ],
            fresnel_fade: finite_or(mat.fresnel_fade_power, 0.0).clamp(0.0, 8.0),
            dissolve_scale: finite_or(mat.dissolve_noise_scale, 6.0).clamp(0.5, 64.0),
            dissolve_thresh: finite_or(mat.dissolve_threshold, 0.0).clamp(0.0, 1.0),
            dissolve_edge_w: finite_or(mat.dissolve_edge_width, 0.0).clamp(0.0, 0.5),
            dissolve_edge_col: srgb_rgb_to_linear(mat.dissolve_edge_color, [1.0, 0.35, 0.05]),
            dissolve_edge_int: finite_or(mat.dissolve_edge_intensity, 0.0).clamp(0.0, 20.0),
        }
    }
}

struct UploadedTexturePresence {
    has_albedo: bool,
    has_normal: bool,
    has_lightmap: bool,
    has_matcap: bool,
    has_sdf: bool,
    has_hatch: bool,
    hdr_lm_range: f32,
}

fn build_material_uniform(
    item: &CustomMeshUpload<'_>,
    alpha_cutoff: f32,
    c2b: &C2bShadingParams,
    presence: &UploadedTexturePresence,
) -> MaterialUniform {
    let mat = item.material;
    let (sdf_lx, sdf_ly, sdf_lz, has_sdf_override) = match mat.face_sdf_light_override {
        Some([x, y, z]) => (x, y, z, 1.0),
        None => (0.0, 0.0, 1.0, 0.0),
    };
    let tri_scale = if mat.triplanar_mapping {
        finite_or(mat.triplanar_scale, 1.0).clamp(0.05, 64.0)
    } else {
        0.0
    };
    let tri_sharpness = finite_or(mat.triplanar_sharpness, 4.0).clamp(1.0, 16.0);
    let use_palette_mat_lut = item.force_palette_lut
        || (!presence.has_albedo
            && mat.metallic == 0.0
            && (mat.roughness - 0.85).abs() < 1e-4
            && mat.emissive == [0.0, 0.0, 0.0]
            && mat.transmission == 0.0
            && (mat.ior - 1.5).abs() < 1e-4
            && !mat.thin_walled
            && !mat.has_c2b_shading());

    MaterialUniform {
        pbr: [
            mat.metallic,
            mat.roughness,
            if mat.receive_shadow { 1.0 } else { 0.0 },
            alpha_cutoff,
        ],
        emissive: [
            mat.emissive[0],
            mat.emissive[1],
            mat.emissive[2],
            if mat.unlit { 1.0 } else { 0.0 },
        ],
        npr_slots: [
            if presence.has_matcap {
                mat.matcap_strength.clamp(0.0, 1.0)
            } else {
                0.0
            },
            if presence.has_sdf { 1.0 } else { 0.0 },
            if presence.has_hatch { 1.0 } else { 0.0 },
            mat.hatching_scale.clamp(0.1, 64.0),
        ],
        face_sdf_light: [sdf_lx, sdf_ly, sdf_lz, has_sdf_override],
        hdr_flags: [
            mat.emissive_intensity.clamp(0.0, 20.0),
            if use_palette_mat_lut { 1.0 } else { 0.0 },
            mat.transmission.clamp(0.0, 1.0),
            mat.ior.clamp(1.0, 2.5),
        ],
        node_override: [
            finite_or(item.node_override.color_tint[0], 1.0).clamp(0.0, 2.0),
            finite_or(item.node_override.color_tint[1], 1.0).clamp(0.0, 2.0),
            finite_or(item.node_override.color_tint[2], 1.0).clamp(0.0, 2.0),
            finite_or(item.node_override.roughness_offset, 0.0).clamp(-1.0, 1.0),
        ],
        sss_params: [
            c2b.sss_tint[0],
            c2b.sss_tint[1],
            c2b.sss_tint[2],
            c2b.wrap_sss,
        ],
        dissolve_params: [
            c2b.fresnel_fade,
            c2b.dissolve_scale,
            c2b.dissolve_thresh,
            if c2b.has_override { 1.0 } else { 0.0 },
        ],
        triplanar_params: [
            tri_scale,
            tri_sharpness,
            if presence.has_albedo { 1.0 } else { 0.0 },
            if presence.has_normal { 1.0 } else { 0.0 },
        ],
        billboard_params: [
            mat.billboard_mode.shader_code(),
            if mat.triplanar_mapping && mat.triplanar_local_space {
                1.0
            } else {
                0.0
            },
            if mat.thin_walled { 1.0 } else { 0.0 },
            0.0,
        ],
        lightmap_params: [
            if presence.has_lightmap { 1.0 } else { 0.0 },
            finite_or(mat.lightmap_intensity, 1.0).clamp(0.0, 4.0),
            if presence.has_lightmap && presence.hdr_lm_range > 0.0 {
                1.0
            } else {
                0.0
            },
            presence.hdr_lm_range,
        ],
        dissolve_edge_params: [
            c2b.dissolve_edge_col[0] * c2b.dissolve_edge_int,
            c2b.dissolve_edge_col[1] * c2b.dissolve_edge_int,
            c2b.dissolve_edge_col[2] * c2b.dissolve_edge_int,
            c2b.dissolve_edge_w,
        ],
    }
}

impl MeshPass {
    fn upload_default_textures_once(&self, queue: &wgpu::Queue) {
        if self.defaults_uploaded.get() {
            return;
        }
        let write_1x1 = |texture: &wgpu::Texture, bytes: &[u8; 4]| {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4),
                    rows_per_image: Some(1),
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
        };
        write_1x1(&self._default_normal_texture, &[128, 128, 255, 255]);
        write_1x1(&self._default_white_texture, &[255, 255, 255, 255]);
        self.defaults_uploaded.set(true);
    }

    pub fn upload_palette(&self, queue: &wgpu::Queue, palette: &Palette) {
        self.upload_default_textures_once(queue);

        let mut rgba = [255u8; 256 * 4];
        let mut lut_f16 = [0u16; 256 * 4 * 4];
        let def_rough = f32_to_f16_bits(0.85);
        let def_ior = f32_to_f16_bits(1.5);
        let def_sss = [
            f32_to_f16_bits(1.0),
            f32_to_f16_bits(0.35),
            f32_to_f16_bits(0.2),
            f32_to_f16_bits(6.0),
        ];
        for slot in 0..256usize {
            lut_f16[slot * 4] = def_rough;
            lut_f16[(256 + slot) * 4] = def_ior;
            let row2 = (512 + slot) * 4;
            lut_f16[row2..row2 + 4].copy_from_slice(&def_sss);
        }

        let mut any_palette_dissolve = false;
        let mut pal_dissolve_hash = 0xcbf2_9ce4_8422_2325u64;
        for raw in 1u8..=255 {
            let Ok(idx) = PaletteIndex::new(raw) else {
                continue;
            };
            let Some(entry) = palette.get(idx) else {
                continue;
            };
            let slot = usize::from(raw);
            let base = slot * 4;
            rgba[base..base + 4].copy_from_slice(&[
                entry.color.r,
                entry.color.g,
                entry.color.b,
                entry.color.a,
            ]);
            lut_f16[base] = f32_to_f16_bits(entry.roughness.clamp(0.05, 1.0));
            lut_f16[base + 1] = f32_to_f16_bits(entry.metallic.clamp(0.0, 1.0));
            lut_f16[base + 2] = f32_to_f16_bits(entry.emissive.clamp(0.0, 20.0));
            lut_f16[base + 3] = f32_to_f16_bits(entry.transmission.clamp(0.0, 1.0));

            let row1 = (256 + slot) * 4;
            let d_thresh = finite_or(entry.dissolve_threshold, 0.0).clamp(0.0, 1.0);
            let d_scale = finite_or(entry.dissolve_noise_scale, 6.0).clamp(0.5, 64.0);
            let signed_ior = if entry.thin_walled {
                -entry.ior.clamp(1.0, 2.5)
            } else {
                entry.ior.clamp(1.0, 2.5)
            };
            lut_f16[row1] = f32_to_f16_bits(signed_ior);
            lut_f16[row1 + 1] = f32_to_f16_bits(entry.wrap_sss_strength.clamp(0.0, 1.0));
            lut_f16[row1 + 2] = f32_to_f16_bits(entry.fresnel_fade_power.clamp(0.0, 8.0));
            lut_f16[row1 + 3] = f32_to_f16_bits(d_thresh);

            let row2 = (512 + slot) * 4;
            lut_f16[row2] = f32_to_f16_bits(entry.sss_tint[0].clamp(0.0, 1.0));
            lut_f16[row2 + 1] = f32_to_f16_bits(entry.sss_tint[1].clamp(0.0, 1.0));
            lut_f16[row2 + 2] = f32_to_f16_bits(entry.sss_tint[2].clamp(0.0, 1.0));
            lut_f16[row2 + 3] = f32_to_f16_bits(d_scale);

            let edge_lin = srgb_rgb_to_linear(entry.dissolve_edge_color, [1.0, 0.35, 0.05]);
            let edge_int = finite_or(entry.dissolve_edge_intensity, 0.0).clamp(0.0, 20.0);
            let edge_w = finite_or(entry.dissolve_edge_width, 0.0).clamp(0.0, 0.5);
            let row3 = (768 + slot) * 4;
            lut_f16[row3] = f32_to_f16_bits(edge_lin[0] * edge_int);
            lut_f16[row3 + 1] = f32_to_f16_bits(edge_lin[1] * edge_int);
            lut_f16[row3 + 2] = f32_to_f16_bits(edge_lin[2] * edge_int);
            lut_f16[row3 + 3] = f32_to_f16_bits(edge_w);

            if d_thresh > 1e-4 {
                any_palette_dissolve = true;
                pal_dissolve_hash = shadow_hash_u64(
                    pal_dissolve_hash,
                    (u64::from(raw) << 48)
                        | (u64::from(d_thresh.to_bits()) << 16) ^ u64::from(d_scale.to_bits()),
                );
            }
        }

        self.palette_has_dissolve.set(any_palette_dissolve);
        self.palette_dissolve_hash.set(if any_palette_dissolve {
            pal_dissolve_hash
        } else {
            0
        });
        let mut pal_hash = 0xcbf2_9ce4_8422_2325u64;
        for &b in &rgba {
            pal_hash ^= u64::from(b);
            pal_hash = pal_hash.wrapping_mul(0x1000_0000_01b3);
        }
        for &w in &lut_f16 {
            for b in w.to_le_bytes() {
                pal_hash ^= u64::from(b);
                pal_hash = pal_hash.wrapping_mul(0x1000_0000_01b3);
            }
        }
        if self.last_palette_hash.get() == Some(pal_hash) {
            return;
        }
        self.last_palette_hash.set(Some(pal_hash));

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.palette_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256 * 4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.palette_mat_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&lut_f16),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256 * 8),
                rows_per_image: Some(4),
            },
            wgpu::Extent3d {
                width: 256,
                height: 4,
                depth_or_array_layers: 1,
            },
        );
    }

    pub(crate) fn group_arena_matches(
        &self,
        key: &GroupArenaKey,
        geometry_fingerprint: u64,
    ) -> bool {
        self.group_arenas
            .matches_geometry(key, geometry_fingerprint)
    }

    pub(crate) fn update_group_arena_sub_draws(
        &mut self,
        key: &GroupArenaKey,
        sub_draws: Vec<ArenaSubDraw>,
        world_aabb: ([f32; 3], [f32; 3]),
    ) {
        self.group_arenas
            .update_sub_draws(key, sub_draws, world_aabb);
    }

    pub(crate) fn clear_group_arena_sub_draws(&mut self, key: &GroupArenaKey) {
        self.group_arenas.clear_sub_draws(key);
    }

    pub(crate) fn upload_group_arena(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        upload: GroupArenaUpload<'_>,
    ) {
        self.group_arenas.upload_group(
            device,
            queue,
            upload.key,
            upload.geometry_fingerprint,
            upload.studio_vertices,
            upload.structural_vertices,
            upload.indices,
            upload.sub_draws,
            upload.world_aabb,
        );
        self.geometry_generation = self.geometry_generation.saturating_add(1);
    }

    pub(crate) fn retain_group_arenas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        live_keys: &HashSet<GroupArenaKey>,
    ) {
        if self.group_arenas.retain_groups(device, queue, live_keys) {
            self.geometry_generation = self.geometry_generation.saturating_add(1);
        }
    }

    pub(crate) fn clear_group_arenas(&mut self) {
        if self.group_arenas.has_any_draws() || self.group_arenas.len() > 0 {
            self.group_arenas.clear();
            self.geometry_generation = self.geometry_generation.saturating_add(1);
        }
    }

    /// Uploads the GPU `ModelMatrix` storage buffer (`O2`) and `InstanceRaw` instance buffer (`B5`)
    /// only when transform bytes actually change.
    pub(crate) fn upload_transforms(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        model_matrices: &[GpuModelMatrix],
        instances: &[InstanceRaw],
    ) {
        if self
            .transform_pool
            .upload(device, queue, model_matrices, instances)
        {
            self.geometry_generation = self.geometry_generation.saturating_add(1);
        }
    }

    /// Returns `true` when `textured_draws` already holds an up-to-date GPU draw for `(cache_id, cache_fingerprint)`.
    pub(crate) fn has_custom_mesh(&self, cache_id: u64, cache_fingerprint: u64) -> bool {
        cache_id != 0
            && self
                .textured_draws
                .iter()
                .any(|d| d.cache_id == cache_id && d.cache_fingerprint == cache_fingerprint)
    }

    /// Synchronizes custom/textured GPU draws while reusing existing GPU textures & local-space
    /// vertex buffers for any draw whose `(cache_id, cache_fingerprint)` is unchanged (`A3`, `O2`).
    pub fn upload_custom_meshes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        items: &[CustomMeshUpload<'_>],
    ) {
        let mut existing: HashMap<u64, TexturedMeshDraw> = self
            .textured_draws
            .drain(..)
            .map(|d| (d.cache_id, d))
            .collect();
        let mut next_draws = Vec::with_capacity(items.len());
        let mut any_changed = false;

        for item in items {
            if item.cache_id != 0 {
                if let Some(mut prev) = existing.remove(&item.cache_id) {
                    if prev.cache_fingerprint == item.cache_fingerprint {
                        prev.arena_key = item.arena_key.clone();
                        prev.world_aabb = item.world_aabb;
                        prev.instance_start = item.instance_start;
                        prev.instance_count = item.instance_count;
                        prev.centroid = item.world_centroid;
                        prev.double_sided = prev.base_double_sided || item.flipped_winding;
                        if let Some((vb, svb)) = &item.preallocated_buffers {
                            prev.vertex_buffer = vb.clone();
                            prev.structural_vb = svb.clone();
                        }
                        next_draws.push(prev);
                        continue;
                    }
                    any_changed = true;
                }
            }
            if (item.preallocated_buffers.is_none() && item.vertices.is_empty())
                || item.indices.is_empty()
                || item.instance_count == 0
            {
                continue;
            }
            any_changed = true;
            self.custom_mesh_upload_count = self.custom_mesh_upload_count.saturating_add(1);
            next_draws.push(self.build_custom_mesh_draw(device, queue, item));
        }

        if any_changed || !existing.is_empty() {
            self.geometry_generation = self.geometry_generation.saturating_add(1);
        }
        self.textured_draws = next_draws;
    }

    fn build_custom_mesh_draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        item: &CustomMeshUpload<'_>,
    ) -> TexturedMeshDraw {
        let mat = item.material;
        let alpha_cutoff = match mat.alpha_mode {
            AlphaMode::Mask { cutoff } => cutoff.clamp(1e-4, 1.0),
            _ => 0.0,
        };
        let c2b = resolve_c2b_shading(item);
        let albedo_mip_filter = (!item.pixel_art_nearest).then_some(MipmapFilter::SrgbColor);
        let (gpu_tex, custom_view) = upload_optional_rgba_texture(
            device,
            queue,
            "tessel-lowpoly-rgba-tex",
            wgpu::TextureFormat::Rgba8UnormSrgb,
            item.texture,
            albedo_mip_filter,
        );
        let (gpu_norm_tex, custom_norm_view) = upload_optional_rgba_texture(
            device,
            queue,
            "tessel-lowpoly-normal-tex",
            wgpu::TextureFormat::Rgba8Unorm,
            item.normal_map,
            Some(MipmapFilter::NormalMap),
        );
        let (gpu_ao_tex, custom_ao_view) = upload_optional_rgba_texture(
            device,
            queue,
            "tessel-lowpoly-ao-tex",
            wgpu::TextureFormat::Rgba8Unorm,
            item.ao_map,
            Some(MipmapFilter::LinearData),
        );
        let hdr_lm_range = finite_or(mat.lightmap_hdr_range, 0.0).clamp(0.0, 64.0);
        let (gpu_lightmap_tex, custom_lightmap_view) = if hdr_lm_range > 0.0 {
            upload_optional_hdr_rgbm_lightmap_texture(
                device,
                queue,
                "tessel-lowpoly-hdr-lightmap-tex",
                item.lightmap,
                hdr_lm_range,
            )
        } else {
            upload_optional_rgba_texture(
                device,
                queue,
                "tessel-lowpoly-lightmap-tex",
                wgpu::TextureFormat::Rgba8UnormSrgb,
                item.lightmap,
                Some(MipmapFilter::SrgbColor),
            )
        };
        let (gpu_matcap_tex, custom_matcap_view) = upload_optional_rgba_texture(
            device,
            queue,
            "tessel-lowpoly-matcap-tex",
            wgpu::TextureFormat::Rgba8UnormSrgb,
            item.matcap_map,
            Some(MipmapFilter::SrgbColor),
        );
        let (gpu_sdf_tex, custom_sdf_view) = upload_optional_rgba_texture(
            device,
            queue,
            "tessel-lowpoly-facesdf-tex",
            wgpu::TextureFormat::Rgba8Unorm,
            item.face_sdf_map,
            Some(MipmapFilter::LinearData),
        );
        let (gpu_hatch_tex, custom_hatch_view) = upload_optional_rgba_texture(
            device,
            queue,
            "tessel-lowpoly-hatching-tex",
            wgpu::TextureFormat::Rgba8Unorm,
            item.hatching_ramp_map,
            Some(MipmapFilter::LinearData),
        );

        let presence = UploadedTexturePresence {
            has_albedo: custom_view.is_some(),
            has_normal: custom_norm_view.is_some(),
            has_lightmap: custom_lightmap_view.is_some(),
            has_matcap: custom_matcap_view.is_some(),
            has_sdf: custom_sdf_view.is_some(),
            has_hatch: custom_hatch_view.is_some(),
            hdr_lm_range,
        };
        let mat_uniform = build_material_uniform(item, alpha_cutoff, &c2b, &presence);
        let material_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-custom-material-uniform"),
            contents: bytemuck::bytes_of(&mat_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let has_tiled_uvs = item.vertices.iter().any(|v| {
            v.surface_uv[0] < -1e-4
                || v.surface_uv[0] > 1.0 + 1e-4
                || v.surface_uv[1] < -1e-4
                || v.surface_uv[1] > 1.0 + 1e-4
        });
        let surface_sampler_ref = if mat.triplanar_mapping || has_tiled_uvs {
            &self.aniso_repeat_sampler
        } else {
            &self.aniso_sampler
        };
        let albedo_sampler_ref = if custom_view.is_some() && !item.pixel_art_nearest {
            surface_sampler_ref
        } else {
            &self.sampler
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-lowpoly-custom-bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.camera_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        custom_view.as_ref().unwrap_or(&self.palette_view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(albedo_sampler_ref),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: material_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(
                        custom_norm_view
                            .as_ref()
                            .unwrap_or(&self.default_normal_view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(
                        custom_matcap_view
                            .as_ref()
                            .unwrap_or(&self.default_white_view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(
                        custom_sdf_view.as_ref().unwrap_or(&self.default_white_view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(
                        custom_hatch_view
                            .as_ref()
                            .unwrap_or(&self.default_white_view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&self.palette_mat_view),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(
                        custom_ao_view.as_ref().unwrap_or(&self.default_white_view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::Sampler(surface_sampler_ref),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: wgpu::BindingResource::TextureView(
                        custom_lightmap_view
                            .as_ref()
                            .unwrap_or(&self.default_white_view),
                    ),
                },
            ],
        });

        let (vertex_buffer, structural_vb) = if let Some((vb, svb)) = &item.preallocated_buffers {
            (vb.clone(), svb.clone())
        } else {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-custom-mesh-vb"),
                contents: bytemuck::cast_slice(&item.vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let structural_verts: Vec<StructuralVertex> = item
                .vertices
                .iter()
                .copied()
                .map(|v| {
                    StructuralVertex::from_studio(v, item.structural_tint, item.structural_flags)
                })
                .collect();
            let svb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-custom-mesh-structural-vb"),
                contents: bytemuck::cast_slice(&structural_verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            (vb, svb)
        };
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-custom-mesh-ib"),
            contents: bytemuck::cast_slice(&item.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let is_glass = item.force_palette_lut || mat.transmission > 0.0;
        TexturedMeshDraw {
            cache_id: item.cache_id,
            cache_fingerprint: item.cache_fingerprint,
            arena_key: item.arena_key.clone(),
            world_aabb: item.world_aabb,
            _texture: gpu_tex,
            _normal_texture: gpu_norm_tex,
            _ao_texture: gpu_ao_tex,
            _lightmap_texture: gpu_lightmap_tex,
            _matcap_texture: gpu_matcap_tex,
            _face_sdf_texture: gpu_sdf_tex,
            _hatching_texture: gpu_hatch_tex,
            _material_buffer: material_buffer,
            bind_group,
            vertex_buffer,
            structural_vb,
            index_buffer,
            index_count: item.indices.len() as u32,
            instance_start: item.instance_start,
            instance_count: item.instance_count,
            cast_shadow: mat.cast_shadow && !is_glass,
            has_alpha_mask: alpha_cutoff > 0.0,
            has_dissolve: c2b.dissolve_thresh > 1e-4,
            base_double_sided: mat.double_sided,
            double_sided: mat.double_sided || item.flipped_winding,
            is_glass,
            is_thin_glass: is_glass && mat.thin_walled,
            alpha_blend: !is_glass
                && (mat.alpha_mode == AlphaMode::Blend || c2b.fresnel_fade > 1e-4),
            centroid: item.world_centroid,
        }
    }
}

fn upload_optional_hdr_rgbm_lightmap_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    opt_tex: Option<&MeshTexture>,
    hdr_max_range: f32,
) -> (Option<wgpu::Texture>, Option<wgpu::TextureView>) {
    let Some(tex) = opt_tex else {
        return (None, None);
    };
    let expected = (tex.width as usize)
        .saturating_mul(tex.height as usize)
        .saturating_mul(4);
    if tex.width == 0 || tex.height == 0 || tex.rgba.len() < expected {
        return (None, None);
    }
    let mip_level_count = compute_mip_level_count(tex.width, tex.height);
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: tex.width,
            height: tex.height,
            depth_or_array_layers: 1,
        },
        mip_level_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });

    let mut cur_w = tex.width as usize;
    let mut cur_h = tex.height as usize;
    let mut cur_linear: Vec<[f32; 3]> = Vec::with_capacity(cur_w * cur_h);
    for &px in tex.rgba[..expected].as_chunks::<4>().0 {
        let lin = tessel_core::decode_rgbm_hdr(px, hdr_max_range);
        cur_linear.push([lin.x, lin.y, lin.z]);
    }
    let one_f16 = f32_to_f16_bits(1.0);
    for level in 0..mip_level_count {
        let mut f16_pixels: Vec<u16> = Vec::with_capacity(cur_w * cur_h * 4);
        for rgb in &cur_linear {
            f16_pixels.push(f32_to_f16_bits(rgb[0]));
            f16_pixels.push(f32_to_f16_bits(rgb[1]));
            f16_pixels.push(f32_to_f16_bits(rgb[2]));
            f16_pixels.push(one_f16);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &t,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&f16_pixels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some((cur_w as u32) * 8),
                rows_per_image: Some(cur_h as u32),
            },
            wgpu::Extent3d {
                width: cur_w as u32,
                height: cur_h as u32,
                depth_or_array_layers: 1,
            },
        );
        if level + 1 < mip_level_count {
            let next_w = (cur_w / 2).max(1);
            let next_h = (cur_h / 2).max(1);
            let mut next_linear = vec![[0.0f32; 3]; next_w * next_h];
            for ny in 0..next_h {
                let sy0 = (ny * 2).min(cur_h - 1);
                let sy1 = (sy0 + 1).min(cur_h - 1);
                for nx in 0..next_w {
                    let sx0 = (nx * 2).min(cur_w - 1);
                    let sx1 = (sx0 + 1).min(cur_w - 1);
                    let c00 = cur_linear[sy0 * cur_w + sx0];
                    let c10 = cur_linear[sy0 * cur_w + sx1];
                    let c01 = cur_linear[sy1 * cur_w + sx0];
                    let c11 = cur_linear[sy1 * cur_w + sx1];
                    next_linear[ny * next_w + nx] = [
                        (c00[0] + c10[0] + c01[0] + c11[0]) * 0.25,
                        (c00[1] + c10[1] + c01[1] + c11[1]) * 0.25,
                        (c00[2] + c10[2] + c01[2] + c11[2]) * 0.25,
                    ];
                }
            }
            cur_w = next_w;
            cur_h = next_h;
            cur_linear = next_linear;
        }
    }
    let view = t.create_view(&wgpu::TextureViewDescriptor::default());
    (Some(t), Some(view))
}

fn upload_optional_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    format: wgpu::TextureFormat,
    opt_tex: Option<&MeshTexture>,
    mipmap_filter: Option<MipmapFilter>,
) -> (Option<wgpu::Texture>, Option<wgpu::TextureView>) {
    let Some(tex) = opt_tex else {
        return (None, None);
    };
    let expected = (tex.width as usize)
        .saturating_mul(tex.height as usize)
        .saturating_mul(4);
    if tex.width == 0 || tex.height == 0 || tex.rgba.len() < expected {
        return (None, None);
    }
    let mip_level_count = if mipmap_filter.is_some() {
        compute_mip_level_count(tex.width, tex.height)
    } else {
        1
    };
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: tex.width,
            height: tex.height,
            depth_or_array_layers: 1,
        },
        mip_level_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &t,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &tex.rgba[..expected],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(tex.width * 4),
            rows_per_image: Some(tex.height),
        },
        wgpu::Extent3d {
            width: tex.width,
            height: tex.height,
            depth_or_array_layers: 1,
        },
    );
    if let Some(filter) = mipmap_filter {
        let mips = generate_rgba_mip_chain(tex.width, tex.height, &tex.rgba[..expected], filter);
        for (idx, (mw, mh, bytes)) in mips.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &t,
                    mip_level: (idx as u32) + 1,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mw * 4),
                    rows_per_image: Some(*mh),
                },
                wgpu::Extent3d {
                    width: *mw,
                    height: *mh,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    let v = t.create_view(&wgpu::TextureViewDescriptor::default());
    (Some(t), Some(v))
}
