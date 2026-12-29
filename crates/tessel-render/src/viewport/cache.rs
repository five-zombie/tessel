use tessel_core::{
    AppMode, ChunkCoord, NodeId, NodeKind, OccluderRole, Palette, SceneState, ViewportShadingMode,
};

use crate::arena::GroupArenaKey;
use crate::camera::OrbitCamera;
use crate::pixel_pass::PixelCamera2D;
use crate::vertex::{
    srgb_rgb_to_linear, StudioVertex3D, CLAY_TINT_OCCLUDER, CLAY_TINT_TRANSPARENT,
    STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
};

pub(super) fn srgb_rgb_to_wgpu_clear_color(rgb: [f32; 3]) -> wgpu::Color {
    let lin = srgb_rgb_to_linear(rgb, [0.0, 0.0, 0.0]);
    wgpu::Color {
        r: f64::from(lin[0]),
        g: f64::from(lin[1]),
        b: f64::from(lin[2]),
        a: 1.0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PixelUploadState {
    pub(super) scene_uid: u64,
    pub(super) tracker_uid: u64,
    pub(super) node_id: NodeId,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) active_frame: usize,
    pub(super) onion_skin: bool,
    pub(super) onion_hash: u64,
    pub(super) palette_hash: u64,
}

pub(super) struct CachedVoxelChunk {
    pub(super) fingerprint: u64,
    pub(super) opaque_vertices: Vec<StudioVertex3D>,
    pub(super) opaque_indices: Vec<u32>,
    pub(super) has_translucent: bool,
    pub(super) has_opaque_custom: bool,
    pub(super) used_bones: Vec<u16>,
    pub(super) local_bounds: ([f32; 3], [f32; 3]),
    pub(super) local_translucent_centroid: [f32; 3],
}

pub(super) struct CachedLowPolyNode {
    pub(super) fingerprint: u64,
    pub(super) texture_set_fp: u64,
    pub(super) is_custom: bool,
    pub(super) is_gpu_skinned: bool,
    pub(super) has_geometry: bool,
    pub(super) used_bones: Vec<u16>,
    pub(super) palette_vertices: Vec<StudioVertex3D>,
    pub(super) palette_indices: Vec<u32>,
    pub(super) local_bounds: ([f32; 3], [f32; 3]),
    pub(super) local_centroid: [f32; 3],
}

/// `(scene_uid, render_settings_gen, lighting_gen, transform_gen)` key enabling O(1) reuse
/// of `hash_render_settings(scene)` across frames when render/lighting/transform state is unchanged (`MF4a`).
pub(super) type RenderSettingsCacheKey = (u64, u64, u64, u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ViewportFrameCacheKey {
    pub(super) size: (u32, u32),
    pub(super) active_mode: AppMode,
    pub(super) view_renderer_active: bool,
    pub(super) has_active_pixel_canvas: bool,
    pub(super) geometry_sync_generation: u64,
    pub(super) skinning_pose_generation: u64,
    pub(super) overlay_generation: u64,
    pub(super) reference_plane_generation: u64,
    pub(super) render_preview: bool,
    pub(super) draft_mode: bool,
    pub(super) structural_clay_only: bool,
    pub(super) shading_mode: ViewportShadingMode,
    pub(super) camera_hash: u64,
    pub(super) light_hash: u64,
    pub(super) render_settings_hash: u64,
}

#[inline]
pub(super) fn fnv1a_step(mut h: u64, byte: u8) -> u64 {
    h ^= u64::from(byte);
    h.wrapping_mul(0x1000_0000_01b3)
}

#[inline]
pub(super) fn fnv1a_u64(mut h: u64, val: u64) -> u64 {
    for b in val.to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    h
}

#[inline]
pub(super) fn fnv1a_f32(mut h: u64, val: f32) -> u64 {
    for b in val.to_bits().to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    h
}

pub(super) fn hash_mat4(mut h: u64, mat: &glam::Mat4) -> u64 {
    for v in mat.to_cols_array() {
        h = fnv1a_f32(h, v);
    }
    h
}

pub(super) fn hash_palette_rgba(palette: &Palette) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for raw in 1u8..=255 {
        if let Ok(idx) = tessel_core::PaletteIndex::new(raw) {
            if let Some(entry) = palette.get(idx) {
                h = fnv1a_step(h, raw);
                h = fnv1a_step(h, entry.color.r);
                h = fnv1a_step(h, entry.color.g);
                h = fnv1a_step(h, entry.color.b);
                h = fnv1a_step(h, entry.color.a);
            }
        }
    }
    h
}

pub(super) fn hash_onion_settings(s: tessel_core::OnionSkinSettings) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.prev_color {
        h = fnv1a_step(h, b);
    }
    for b in s.next_color {
        h = fnv1a_step(h, b);
    }
    h = fnv1a_f32(h, s.opacity);
    h = fnv1a_step(h, s.prev_frames);
    fnv1a_step(h, s.next_frames)
}

pub(super) fn hash_palette_transmission(palette: &Palette) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for raw in 1u8..=255 {
        if let Ok(idx) = tessel_core::PaletteIndex::new(raw) {
            if let Some(entry) = palette.get(idx) {
                if entry.transmission > 0.0 || entry.fresnel_fade_power > 0.0 {
                    h = fnv1a_step(h, raw);
                    h = fnv1a_f32(h, entry.transmission);
                    h = fnv1a_step(h, u8::from(entry.thin_walled));
                    h = fnv1a_f32(h, entry.fresnel_fade_power);
                }
            }
        }
    }
    h
}

pub(super) fn hash_node_override_c2b(mut h: u64, ov: tessel_core::NodeMaterialOverride) -> u64 {
    for v in [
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

pub(super) fn voxel_custom_node_override(
    ov: tessel_core::NodeMaterialOverride,
) -> tessel_core::NodeMaterialOverride {
    tessel_core::NodeMaterialOverride {
        color_tint: [1.0, 1.0, 1.0],
        ..ov
    }
}

pub(super) fn hash_rig_skin_config(rig: Option<&tessel_core::CharacterRig>) -> u64 {
    let Some(rig) = rig else {
        return 0;
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h = fnv1a_u64(h, rig.bones.len() as u64);
    for bone in &rig.bones {
        h = fnv1a_u64(h, u64::from(bone.id.0));
        h = fnv1a_u64(h, bone.parent.map_or(u64::MAX, |p| u64::from(p.0)));
        h = fnv1a_step(h, u8::from(bone.deform));
        for b in bone.name.as_bytes() {
            h = fnv1a_step(h, *b);
        }
        for v in [
            bone.rest_local.translation.x,
            bone.rest_local.translation.y,
            bone.rest_local.translation.z,
            bone.rest_local.rotation.x,
            bone.rest_local.rotation.y,
            bone.rest_local.rotation.z,
            bone.rest_local.rotation.w,
            bone.rest_local.scale.x,
            bone.rest_local.scale.y,
            bone.rest_local.scale.z,
        ] {
            h = fnv1a_f32(h, v);
        }
    }
    h
}

pub(super) fn hash_node_skin_binding(
    rig: Option<&tessel_core::CharacterRig>,
    node_id: NodeId,
) -> u64 {
    let Some(rig) = rig else {
        return 0;
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for binding in &rig.bindings {
        if binding.node_id == node_id {
            h = fnv1a_u64(h, u64::from(binding.bone_id.0));
        }
    }
    if let Some(mask) = rig.node_bone_masks.get(&node_id) {
        h = fnv1a_step(h, 1);
        h = fnv1a_u64(h, mask.len() as u64);
        for bid in mask {
            h = fnv1a_u64(h, u64::from(bid.0));
        }
    } else {
        h = fnv1a_step(h, 0);
    }
    fnv1a_step(
        h,
        u8::from(rig.smooth_skinned_voxel_nodes.contains(&node_id)),
    )
}

pub(super) fn hash_morph_weights(
    scene: &SceneState,
    node_id: NodeId,
    mesh: &tessel_core::PolyMesh,
) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let has_live = scene.has_live_morph_weights();
    for morph in &mesh.morphs {
        let w = if has_live {
            scene
                .effective_morph_weight(node_id, &morph.name)
                .unwrap_or(morph.default_weight)
        } else {
            morph.default_weight
        };
        h = fnv1a_f32(h, w);
    }
    h
}

pub(super) fn make_chunk_draw_id(node_id: NodeId, cc: ChunkCoord) -> u64 {
    let mut h: u64 = 0x9e37_79b9_7f4a_7c15;
    h = fnv1a_u64(h, node_id.0);
    h = fnv1a_u64(h, cc.x as i64 as u64);
    h = fnv1a_u64(h, cc.y as i64 as u64);
    h = fnv1a_u64(h, cc.z as i64 as u64);
    (h | (1u64 << 63)).max(1)
}

pub(super) fn make_lowpoly_draw_id(node_id: NodeId) -> u64 {
    (node_id.0 & !(1u64 << 63)).max(1)
}

pub(super) fn make_pixel_3d_draw_id(node_id: NodeId) -> u64 {
    ((node_id.0 & !(7u64 << 61)) | (1u64 << 61)).max(1)
}

pub(super) fn compute_bounds_of(verts: &[StudioVertex3D]) -> ([f32; 3], [f32; 3]) {
    let mut bmin = [f32::INFINITY; 3];
    let mut bmax = [f32::NEG_INFINITY; 3];
    for v in verts {
        for axis in 0..3 {
            bmin[axis] = bmin[axis].min(v.position[axis]);
            bmax[axis] = bmax[axis].max(v.position[axis]);
        }
    }
    (bmin, bmax)
}

pub(super) fn merge_bounds(dst: &mut ([f32; 3], [f32; 3]), src: ([f32; 3], [f32; 3])) {
    for axis in 0..3 {
        dst.0[axis] = dst.0[axis].min(src.0[axis]);
        dst.1[axis] = dst.1[axis].max(src.1[axis]);
    }
}

pub(super) fn compute_centroid_of(verts: &[StudioVertex3D]) -> [f32; 3] {
    if verts.is_empty() {
        return [0.0, 0.0, 0.0];
    }
    let mut sum = glam::Vec3::ZERO;
    for v in verts {
        sum += glam::Vec3::from_array(v.position);
    }
    (sum / (verts.len() as f32)).to_array()
}

pub(super) fn resolve_node_group_meta(
    scene: &SceneState,
    node_id: NodeId,
    default_tint: [u8; 4],
    default_flags: u32,
) -> (GroupArenaKey, [u8; 4], u32, bool) {
    if let Some(gp) = scene.group_path_for_node(node_id) {
        let (tint, flags, cast_shadow) = if let Some(entry) = scene.render_refs.get(gp) {
            let (t, f) = match entry.occluder_role {
                OccluderRole::Occluder => (CLAY_TINT_OCCLUDER, default_flags),
                OccluderRole::TransparentDivider => (
                    CLAY_TINT_TRANSPARENT,
                    default_flags | STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
                ),
                OccluderRole::Occludee | OccluderRole::IgnoreOcclusion => {
                    (default_tint, default_flags)
                }
            };
            (t, f, entry.cast_shadow)
        } else {
            (default_tint, default_flags, true)
        };
        return (
            GroupArenaKey::ModularGroup(gp.as_str().to_string()),
            tint,
            flags,
            cast_shadow,
        );
    }
    let mut curr = scene.nodes.get(&node_id).and_then(|n| n.parent);
    let mut hops = 0usize;
    while let Some(pid) = curr {
        if hops >= tessel_core::MAX_NODE_HIERARCHY_DEPTH {
            break;
        }
        hops += 1;
        if let Some(pnode) = scene.nodes.get(&pid) {
            if pnode.kind == NodeKind::Group {
                return (
                    GroupArenaKey::NodeGroup(pid),
                    default_tint,
                    default_flags,
                    true,
                );
            }
            curr = pnode.parent;
        } else {
            break;
        }
    }
    (GroupArenaKey::Root, default_tint, default_flags, true)
}

pub(super) fn hash_camera_3d(cam: &OrbitCamera) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [
        cam.target.x,
        cam.target.y,
        cam.target.z,
        cam.yaw,
        cam.pitch,
        cam.distance,
        cam.fov_y_radians,
        cam.near,
        cam.far,
    ] {
        h = fnv1a_f32(h, v);
    }
    fnv1a_step(h, u8::from(cam.orthographic))
}

pub(super) fn hash_camera_2d(cam: &PixelCamera2D, ppp: f32) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [cam.pan[0], cam.pan[1], cam.zoom, ppp] {
        h = fnv1a_f32(h, v);
    }
    fnv1a_step(h, u8::from(cam.show_grid))
}

pub(super) fn hash_edit_overlay_state(scene: &SceneState) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h = fnv1a_step(h, scene.active_mode as u8);
    h = fnv1a_step(h, scene.mesh_edit_mode as u8);
    h = fnv1a_step(h, scene.mesh_sub_element_mode as u8);
    h = fnv1a_step(h, u8::from(scene.lowpoly_mirror_x));
    h = fnv1a_step(h, u8::from(scene.proportional_edit_enabled));
    h = fnv1a_step(h, scene.proportional_edit_falloff as u8);
    h = fnv1a_f32(h, scene.proportional_edit_radius);
    h = fnv1a_u64(h, scene.selected_node.map_or(0u64, |id| id.0));
    h = fnv1a_u64(
        h,
        scene
            .selected_face
            .map_or(usize::MAX as u64, |f| f.0 as u64),
    );
    h = fnv1a_u64(h, scene.mesh_selection.vertices.len() as u64);
    for &v in &scene.mesh_selection.vertices {
        h = fnv1a_u64(h, v.0 as u64);
    }
    h = fnv1a_u64(h, scene.mesh_selection.edges.len() as u64);
    for &e in &scene.mesh_selection.edges {
        h = fnv1a_u64(h, e.0 as u64);
        h = fnv1a_u64(h, e.1 as u64);
    }
    h = fnv1a_u64(h, scene.mesh_selection.faces.len() as u64);
    for &f in &scene.mesh_selection.faces {
        h = fnv1a_u64(h, f.0 as u64);
    }
    h
}

fn hash_env_lighting_post(mut h: u64, scene: &SceneState) -> u64 {
    if let Some(ref solo) = scene.solo_group {
        h = fnv1a_step(h, 1);
        for &b in solo.as_str().as_bytes() {
            h = fnv1a_step(h, b);
        }
    } else {
        h = fnv1a_step(h, 0);
    }
    h = fnv1a_step(h, u8::from(scene.section_plane.enabled));
    for v in scene.section_plane.origin {
        h = fnv1a_f32(h, v);
    }
    for v in scene.section_plane.normal {
        h = fnv1a_f32(h, v);
    }
    if let Some(active) = scene.studio_scenarios.active_scenario.as_deref() {
        h = fnv1a_step(h, 1);
        for &b in active.as_bytes() {
            h = fnv1a_step(h, b);
        }
    } else {
        h = fnv1a_step(h, 0);
    }
    let (eff_az, eff_el, eff_l, eff_e, eff_p) = scene.effective_lighting_and_env();
    h = fnv1a_f32(h, eff_az);
    h = fnv1a_f32(h, eff_el);
    let e = &eff_e;
    h = fnv1a_step(h, e.background_mode as u8);
    h = fnv1a_step(h, e.sky_preset as u8);
    for v in [
        e.background_color[0],
        e.background_color[1],
        e.background_color[2],
        e.background_secondary_color[0],
        e.background_secondary_color[1],
        e.background_secondary_color[2],
        e.sky_sun_glow,
        e.sky_horizon_color[0],
        e.sky_horizon_color[1],
        e.sky_horizon_color[2],
        e.sky_zenith_color[0],
        e.sky_zenith_color[1],
        e.sky_zenith_color[2],
        e.ibl_intensity,
        e.ibl_rotation_deg,
        e.hemisphere_sky_color[0],
        e.hemisphere_sky_color[1],
        e.hemisphere_sky_color[2],
        e.hemisphere_ground_color[0],
        e.hemisphere_ground_color[1],
        e.hemisphere_ground_color[2],
        e.hemisphere_intensity,
        e.grid_spacing,
        e.grid_opacity,
        e.grid_color[0],
        e.grid_color[1],
        e.grid_color[2],
        e.ground_shadow_opacity,
        e.pedestal_color[0],
        e.pedestal_color[1],
        e.pedestal_color[2],
        e.shadow_softness,
        e.shadow_bias,
        e.shadow_normal_bias,
        e.shadow_cascade_split_m,
        e.reflection_probe_intensity,
        e.planar_reflection_height,
        e.planar_reflection_normal[0],
        e.planar_reflection_normal[1],
        e.planar_reflection_normal[2],
        e.planar_reflection_intensity,
        e.planar_reflection_roughness_cutoff,
        e.planar_reflection_blur,
    ] {
        h = fnv1a_f32(h, v);
    }
    for flag in [
        e.shadow_cascade_enabled,
        e.ibl_enabled,
        e.reflection_probe_enabled,
        e.planar_reflection_enabled,
        e.show_grid,
        e.show_ground_shadow,
    ] {
        h = fnv1a_step(h, u8::from(flag));
    }
    let l = &eff_l;
    for v in [
        l.shadow_strength,
        l.key_light_color[0],
        l.key_light_color[1],
        l.key_light_color[2],
        l.key_intensity,
        l.ambient_intensity,
        l.fill_intensity,
        l.rim_intensity,
    ] {
        h = fnv1a_f32(h, v);
    }
    let p = &eff_p;
    for v in [
        p.bloom_threshold,
        p.bloom_intensity,
        p.bloom_radius,
        p.exposure,
        p.fog_color[0],
        p.fog_color[1],
        p.fog_color[2],
        p.fog_density,
        p.fog_start,
        p.fog_height_falloff,
        p.ssao_radius,
        p.ssao_intensity,
        p.ssao_bias,
        p.contrast,
        p.saturation,
        p.shadow_tint[0],
        p.shadow_tint[1],
        p.shadow_tint[2],
        p.highlight_tint[0],
        p.highlight_tint[1],
        p.highlight_tint[2],
        p.vignette_strength,
        p.dof_focus_distance,
        p.dof_aperture,
        p.lut_intensity,
    ] {
        h = fnv1a_f32(h, v);
    }
    for flag in [
        p.bloom_enabled,
        p.allow_post_process_in_npr,
        p.aces_enabled,
        p.fog_enabled,
        p.ssao_enabled,
        p.ssao_half_res,
        p.ssao_ambient_only,
        p.dof_enabled,
        p.dof_half_res,
    ] {
        h = fnv1a_step(h, u8::from(flag));
    }
    h = fnv1a_u64(
        h,
        scene
            .color_grading_lut
            .as_ref()
            .map_or(0, |l| l.fingerprint()),
    );
    let s = &scene.sumie;
    for v in [
        s.outline_width,
        s.paper_grain,
        s.ink_rim_strength,
        s.specular_strength,
        s.ink_color[0],
        s.ink_color[1],
        s.ink_color[2],
        s.band_thresholds[0],
        s.band_thresholds[1],
        s.paper_grain_scale,
        s.ink_rim_power,
        s.outline_distance_scale,
    ] {
        h = fnv1a_f32(h, v);
    }
    fnv1a_step(h, scene.lookdev_preset as u8)
}

fn hash_studio_refs_lights_decals(mut h: u64, scene: &SceneState) -> u64 {
    let sc = &scene.studio_render_config;
    h = fnv1a_step(h, u8::from(sc.structural_clay_only));
    h = fnv1a_step(h, u8::from(sc.fog_enabled));
    for v in [
        sc.near_max_m,
        sc.mid_max_m,
        sc.far_max_m,
        sc.cull_beyond_m,
        sc.fog_start_m,
        sc.fog_density,
        sc.fog_height_falloff,
        sc.fog_color[0],
        sc.fog_color[1],
        sc.fog_color[2],
    ] {
        h = fnv1a_f32(h, v);
    }
    h = fnv1a_u64(h, scene.render_refs.len() as u64);
    for (gp, entry) in &scene.render_refs {
        for &b in gp.as_str().as_bytes() {
            h = fnv1a_step(h, b);
        }
        h = fnv1a_step(h, 0xff);
        for &b in entry.zone_id.as_bytes() {
            h = fnv1a_step(h, b);
        }
        h = fnv1a_u64(h, entry.connected_zones.len() as u64);
        for conn in &entry.connected_zones {
            for &b in conn.as_bytes() {
                h = fnv1a_step(h, b);
            }
            h = fnv1a_step(h, 0xfe);
        }
        h = fnv1a_step(h, u8::from(entry.macro_landmark));
        h = fnv1a_step(h, entry.occluder_role as u8);
        h = fnv1a_step(h, u8::from(entry.cast_shadow));
        h = fnv1a_step(h, u8::from(entry.receive_shadow));
        h = fnv1a_f32(h, entry.shadow_cull_distance_m);
        if let Some([n, m, f]) = entry.view_range_override {
            h = fnv1a_step(h, 1);
            h = fnv1a_f32(h, n);
            h = fnv1a_f32(h, m);
            h = fnv1a_f32(h, f);
        } else {
            h = fnv1a_step(h, 0);
        }
        for corner in entry.world_aabb {
            for v in corner {
                h = fnv1a_f32(h, v);
            }
        }
    }
    let (active_lights, light_count) = tessel_core::select_active_scene_lights(scene);
    h = fnv1a_u64(h, light_count as u64);
    for entry in active_lights.iter().take(light_count).flatten() {
        h = fnv1a_u64(h, entry.node_id.0);
        h = fnv1a_step(h, entry.light.kind as u8);
        for v in [
            entry.world_position.x,
            entry.world_position.y,
            entry.world_position.z,
            entry.world_direction.x,
            entry.world_direction.y,
            entry.world_direction.z,
            entry.light.color[0],
            entry.light.color[1],
            entry.light.color[2],
            entry.light.intensity,
            entry.light.range,
            entry.light.inner_cone_deg,
            entry.light.outer_cone_deg,
        ] {
            h = fnv1a_f32(h, v);
        }
    }
    let active_decals = tessel_core::select_active_scene_decals(scene);
    h = fnv1a_u64(h, active_decals.len() as u64);
    for entry in &active_decals {
        h = fnv1a_u64(h, entry.node_id.0);
        h = fnv1a_step(h, entry.decal.preset as u8);
        h = fnv1a_step(h, entry.decal.blend_mode as u8);
        h = fnv1a_u64(h, u64::from(entry.decal.seed));
        h = hash_mat4(h, &entry.box_world_matrix);
        for v in [
            entry.decal.color[0],
            entry.decal.color[1],
            entry.decal.color[2],
            entry.decal.opacity,
            entry.decal.normal_fade,
            entry.decal.normal_strength,
        ] {
            h = fnv1a_f32(h, v);
        }
        if let Some(tid) = entry.decal.texture_id.as_deref() {
            h = fnv1a_step(h, 1);
            for &b in tid.as_bytes() {
                h = fnv1a_step(h, b);
            }
        } else {
            h = fnv1a_step(h, 0);
        }
        let (opt_albedo, opt_normal) = scene.resolve_decal_textures(&entry.decal);
        for opt_t in [opt_albedo, opt_normal] {
            if let Some(t) = opt_t {
                h = fnv1a_step(h, 1);
                h = fnv1a_u64(h, u64::from(t.width));
                h = fnv1a_u64(h, u64::from(t.height));
                h = fnv1a_u64(h, t.rgba.len() as u64);
                if let Some(first) = t.rgba.first() {
                    h = fnv1a_step(h, *first);
                }
                if let Some(mid) = t.rgba.get(t.rgba.len() / 2) {
                    h = fnv1a_step(h, *mid);
                }
                if let Some(last) = t.rgba.last() {
                    h = fnv1a_step(h, *last);
                }
            } else {
                h = fnv1a_step(h, 0);
            }
        }
    }
    h
}

pub(super) fn hash_render_settings(scene: &SceneState) -> u64 {
    let h = hash_env_lighting_post(0xcbf2_9ce4_8422_2325, scene);
    hash_studio_refs_lights_decals(h, scene)
}

pub(super) fn has_active_modifiers(mesh: &tessel_core::PolyMesh) -> bool {
    mesh.modifiers.iter().any(|m| match *m {
        tessel_core::MeshModifier::Mirror { enabled, .. }
        | tessel_core::MeshModifier::Bevel { enabled, .. }
        | tessel_core::MeshModifier::Solidify { enabled, .. }
        | tessel_core::MeshModifier::Decimate { enabled, .. } => enabled,
    })
}

pub(super) fn hash_mesh_modifiers(mut h: u64, modifiers: &[tessel_core::MeshModifier]) -> u64 {
    h = fnv1a_u64(h, modifiers.len() as u64);
    for m in modifiers {
        match *m {
            tessel_core::MeshModifier::Mirror { axis, enabled } => {
                h = fnv1a_step(h, 1);
                h = fnv1a_step(h, axis);
                h = fnv1a_step(h, u8::from(enabled));
            }
            tessel_core::MeshModifier::Bevel { width, enabled } => {
                h = fnv1a_step(h, 2);
                h = fnv1a_f32(h, width);
                h = fnv1a_step(h, u8::from(enabled));
            }
            tessel_core::MeshModifier::Solidify { thickness, enabled } => {
                h = fnv1a_step(h, 3);
                h = fnv1a_f32(h, thickness);
                h = fnv1a_step(h, u8::from(enabled));
            }
            tessel_core::MeshModifier::Decimate { ratio, enabled } => {
                h = fnv1a_step(h, 4);
                h = fnv1a_f32(h, ratio);
                h = fnv1a_step(h, u8::from(enabled));
            }
        }
    }
    h
}
