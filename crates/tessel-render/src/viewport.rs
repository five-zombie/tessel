use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use image::{ImageFormat, RgbaImage};
use rayon::prelude::*;
use tessel_core::voxel::greedy_mesh_chunk_split;
use tessel_core::{
    compute_cascade_shadow_bounds, compute_near_mid_shadow_bounds, evaluate_unified_culling,
    AppMode, ChunkCoord, ColorGradingLut3D, CullingCameraInput, CullingStats, FrustumPlanes,
    NodeId, NodeKind, OccluderRole, Palette, PixelDirtyQuery, SceneState, ViewportBackgroundMode,
    ViewportShadingMode, VoxelCoord, MAX_GPU_REBUILD_REFS_PER_FRAME, PIXEL_TILE_SIZE,
};

use crate::arena::{transform_aabb, ArenaSubDraw, GroupArenaKey};
use crate::background_pass::BackgroundPass;
use crate::camera::{GizmoAxis, OrbitCamera, TransformGizmoMode};
use crate::decal_pass::DecalPass;
use crate::dynamic_visuals::{
    apply_foliage_wind_to_gpu_vertices, build_dynamic_rope_gpu_vertices,
    build_gerstner_water_patch_gpu_vertices, recompute_dynamic_gpu_normals, DynamicGpuMeshBuffer,
};
use crate::error::RenderError;
use crate::grid_pass::GridPass;
use crate::human_clay::WalkthroughHelperVisual;
use crate::mesh_pass::{MeshPass, ReflectionFrameParams};
use crate::overlay_pass::{
    CharacterViewportOverlay, OverlayPass, PlacementGhost, PolyFaceHandleOverlay,
    WalkthroughCapsuleOverlay,
};
use crate::pixel_pass::{PixelCamera2D, PixelPass};
use crate::post_process_pass::PostProcessPass;
use crate::reference_plane::ReferencePlanePass;
use crate::reflection_pass::{compute_arbitrary_planar_reflection_matrix, ReflectionPass};
use crate::shadow_pass::{ShadowPass, ShadowUniform};
use crate::skinning::{compute_skinned_world_aabb, GpuRestSkinVertex, GpuSkinningPool};
use crate::ssao_pass::SsaoPass;
use crate::static_batch::{
    bake_studio_vertex_world, extend_baked_indices, hash_mesh_material_state,
    hash_mesh_texture_set, hash_node_override_full, make_static_custom_batch_draw_id,
    CustomStaticBatchKey,
};
use crate::vertex::{
    srgb_rgb_to_linear, GpuModelMatrix, InstanceRaw, StructuralVertex, StudioVertex3D,
    CLAY_TINT_OCCLUDER, CLAY_TINT_PIXEL, CLAY_TINT_POLY, CLAY_TINT_TRANSPARENT, CLAY_TINT_VOXEL,
    STRUCTURAL_FLAG_PIXEL, STRUCTURAL_FLAG_POLY, STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
    STRUCTURAL_FLAG_VOXEL,
};

/// Converts an sRGB `[r, g, b]` color (`0.0..=1.0`) to a linear `wgpu::Color` for clear ops.
fn srgb_rgb_to_wgpu_clear_color(rgb: [f32; 3]) -> wgpu::Color {
    let lin = srgb_rgb_to_linear(rgb, [0.0, 0.0, 0.0]);
    wgpu::Color {
        r: f64::from(lin[0]),
        g: f64::from(lin[1]),
        b: f64::from(lin[2]),
        a: 1.0,
    }
}

pub const VIEWPORT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
pub const HDR_VIEWPORT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Default upper bound for synchronous GPU-to-CPU viewport readback before timing out.
pub const DEFAULT_READBACK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PixelUploadState {
    scene_uid: u64,
    tracker_uid: u64,
    node_id: tessel_core::NodeId,
    width: u32,
    height: u32,
    active_frame: usize,
    onion_skin: bool,
    onion_hash: u64,
    palette_hash: u64,
}

fn fnv1a_step(mut h: u64, byte: u8) -> u64 {
    h ^= u64::from(byte);
    h.wrapping_mul(0x1000_0000_01b3)
}

fn hash_palette_rgba(palette: &Palette) -> u64 {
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

fn hash_onion_settings(s: tessel_core::OnionSkinSettings) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.prev_color {
        h = fnv1a_step(h, b);
    }
    for b in s.next_color {
        h = fnv1a_step(h, b);
    }
    for b in s.opacity.to_bits().to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    h = fnv1a_step(h, s.prev_frames);
    h = fnv1a_step(h, s.next_frames);
    h
}

fn fnv1a_u64(mut h: u64, val: u64) -> u64 {
    for b in val.to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    h
}

fn fnv1a_f32(mut h: u64, val: f32) -> u64 {
    for b in val.to_bits().to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    h
}

fn hash_mat4(mut h: u64, mat: &glam::Mat4) -> u64 {
    for v in mat.to_cols_array() {
        for b in v.to_bits().to_le_bytes() {
            h = fnv1a_step(h, b);
        }
    }
    h
}

fn hash_palette_transmission(palette: &Palette) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for raw in 1u8..=255 {
        if let Ok(idx) = tessel_core::PaletteIndex::new(raw) {
            if let Some(entry) = palette.get(idx) {
                if entry.transmission > 0.0 || entry.fresnel_fade_power > 0.0 {
                    h = fnv1a_step(h, raw);
                    h = fnv1a_f32(h, entry.transmission);
                    h = fnv1a_f32(h, entry.fresnel_fade_power);
                }
            }
        }
    }
    h
}

fn hash_node_override_c2b(mut h: u64, ov: tessel_core::NodeMaterialOverride) -> u64 {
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

fn voxel_custom_node_override(
    ov: tessel_core::NodeMaterialOverride,
) -> tessel_core::NodeMaterialOverride {
    // Voxel `color_tint` is already applied via `InstanceRaw::color_tint` (`B5`).
    tessel_core::NodeMaterialOverride {
        color_tint: [1.0, 1.0, 1.0],
        ..ov
    }
}

fn hash_rig_skin_config(rig: Option<&tessel_core::CharacterRig>) -> u64 {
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

fn hash_node_skin_binding(rig: Option<&tessel_core::CharacterRig>, node_id: NodeId) -> u64 {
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
    h = fnv1a_step(
        h,
        u8::from(rig.smooth_skinned_voxel_nodes.contains(&node_id)),
    );
    h
}

fn hash_morph_weights(scene: &SceneState, node_id: NodeId, mesh: &tessel_core::LowPolyMesh) -> u64 {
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

fn make_chunk_draw_id(node_id: NodeId, cc: ChunkCoord) -> u64 {
    let mut h: u64 = 0x9e37_79b9_7f4a_7c15;
    h = fnv1a_u64(h, node_id.0);
    h = fnv1a_u64(h, cc.x as i64 as u64);
    h = fnv1a_u64(h, cc.y as i64 as u64);
    h = fnv1a_u64(h, cc.z as i64 as u64);
    // Bit 63 = 1 distinguishes translucent voxel chunk draw IDs from low-poly node draw IDs.
    (h | (1u64 << 63)).max(1)
}

fn make_lowpoly_draw_id(node_id: NodeId) -> u64 {
    // Bit 63 = 0 for low-poly node draw IDs (never collides with chunk draw IDs or 0).
    (node_id.0 & !(1u64 << 63)).max(1)
}

fn make_pixel_3d_draw_id(node_id: NodeId) -> u64 {
    // Bit 63 = 0, bit 61 = 1 distinguishes 3D PixelCanvas billboard quads from low-poly and chunk IDs.
    ((node_id.0 & !(7u64 << 61)) | (1u64 << 61)).max(1)
}

fn compute_bounds_of(verts: &[StudioVertex3D]) -> ([f32; 3], [f32; 3]) {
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

fn merge_bounds(dst: &mut ([f32; 3], [f32; 3]), src: ([f32; 3], [f32; 3])) {
    for axis in 0..3 {
        dst.0[axis] = dst.0[axis].min(src.0[axis]);
        dst.1[axis] = dst.1[axis].max(src.1[axis]);
    }
}

fn compute_centroid_of(verts: &[StudioVertex3D]) -> [f32; 3] {
    if verts.is_empty() {
        return [0.0, 0.0, 0.0];
    }
    let mut sum = glam::Vec3::ZERO;
    for v in verts {
        sum += glam::Vec3::from_array(v.position);
    }
    (sum / (verts.len() as f32)).to_array()
}

fn resolve_node_group_meta(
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

struct CachedVoxelChunk {
    fingerprint: u64,
    opaque_vertices: Vec<StudioVertex3D>,
    opaque_indices: Vec<u32>,
    has_translucent: bool,
    has_opaque_custom: bool,
    used_bones: Vec<u16>,
    local_bounds: ([f32; 3], [f32; 3]),
    local_translucent_centroid: [f32; 3],
}

struct CachedLowPolyNode {
    fingerprint: u64,
    texture_set_fp: u64,
    is_custom: bool,
    is_gpu_skinned: bool,
    has_geometry: bool,
    used_bones: Vec<u16>,
    palette_vertices: Vec<StudioVertex3D>,
    palette_indices: Vec<u32>,
    local_bounds: ([f32; 3], [f32; 3]),
    local_centroid: [f32; 3],
}

/// `(scene_uid, render_settings_gen, lighting_gen, transform_gen)` key enabling O(1) reuse
/// of `hash_render_settings(scene)` across frames when render/lighting/transform state is unchanged (`MF4a`).
type RenderSettingsCacheKey = (u64, u64, u64, u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ViewportFrameCacheKey {
    size: (u32, u32),
    active_mode: AppMode,
    view_renderer_active: bool,
    has_active_pixel_canvas: bool,
    geometry_sync_generation: u64,
    skinning_pose_generation: u64,
    overlay_generation: u64,
    reference_plane_generation: u64,
    render_preview: bool,
    draft_mode: bool,
    structural_clay_only: bool,
    shading_mode: ViewportShadingMode,
    camera_hash: u64,
    light_hash: u64,
    render_settings_hash: u64,
}

fn hash_camera_3d(cam: &OrbitCamera) -> u64 {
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
    h = fnv1a_step(h, u8::from(cam.orthographic));
    h
}

fn hash_camera_2d(cam: &PixelCamera2D, ppp: f32) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [cam.pan[0], cam.pan[1], cam.zoom, ppp] {
        h = fnv1a_f32(h, v);
    }
    h = fnv1a_step(h, u8::from(cam.show_grid));
    h
}

/// Compact deterministic hash of Low-Poly Edit Mode selection & overlay modifiers (`UX3`),
/// ensuring `OverlayPass` refreshes immediately whenever sub-element selection or modifiers change.
fn hash_edit_overlay_state(scene: &SceneState) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h = fnv1a_step(h, scene.active_mode as u8);
    h = fnv1a_step(h, scene.mesh_edit_mode as u8);
    h = fnv1a_step(h, scene.mesh_sub_element_mode as u8);
    h = fnv1a_step(h, u8::from(scene.lowpoly_mirror_x));
    h = fnv1a_step(h, u8::from(scene.proportional_edit_enabled));
    h = fnv1a_step(h, scene.proportional_edit_falloff as u8);
    h = fnv1a_f32(h, scene.proportional_edit_radius);
    for b in scene.selected_node.map_or(0u64, |id| id.0).to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    for b in scene
        .selected_face
        .map_or(usize::MAX, |f| f.0)
        .to_le_bytes()
    {
        h = fnv1a_step(h, b);
    }
    for b in (scene.mesh_selection.vertices.len() as u64).to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    for &v in &scene.mesh_selection.vertices {
        for b in (v.0 as u64).to_le_bytes() {
            h = fnv1a_step(h, b);
        }
    }
    for b in (scene.mesh_selection.edges.len() as u64).to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    for &e in &scene.mesh_selection.edges {
        for b in (e.0 as u64).to_le_bytes() {
            h = fnv1a_step(h, b);
        }
        for b in (e.1 as u64).to_le_bytes() {
            h = fnv1a_step(h, b);
        }
    }
    for b in (scene.mesh_selection.faces.len() as u64).to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    for &f in &scene.mesh_selection.faces {
        for b in (f.0 as u64).to_le_bytes() {
            h = fnv1a_step(h, b);
        }
    }
    h
}

fn hash_render_settings(scene: &SceneState) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let e = &scene.environment;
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
    h = fnv1a_step(h, u8::from(e.shadow_cascade_enabled));
    h = fnv1a_step(h, u8::from(e.ibl_enabled));
    h = fnv1a_step(h, u8::from(e.reflection_probe_enabled));
    h = fnv1a_step(h, u8::from(e.planar_reflection_enabled));
    h = fnv1a_step(h, u8::from(e.show_grid));
    h = fnv1a_step(h, u8::from(e.show_ground_shadow));
    let l = &scene.lighting;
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
    let p = &scene.post_process;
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
    h = fnv1a_step(h, u8::from(p.bloom_enabled));
    h = fnv1a_step(h, u8::from(p.allow_post_process_in_npr));
    h = fnv1a_step(h, u8::from(p.aces_enabled));
    h = fnv1a_step(h, u8::from(p.fog_enabled));
    h = fnv1a_step(h, u8::from(p.ssao_enabled));
    h = fnv1a_step(h, u8::from(p.ssao_half_res));
    h = fnv1a_step(h, u8::from(p.ssao_ambient_only));
    h = fnv1a_step(h, u8::from(p.dof_enabled));
    h = fnv1a_step(h, u8::from(p.dof_half_res));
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
    h = fnv1a_step(h, scene.lookdev_preset as u8);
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

fn has_active_modifiers(mesh: &tessel_core::LowPolyMesh) -> bool {
    mesh.modifiers.iter().any(|m| match *m {
        tessel_core::MeshModifier::Mirror { enabled, .. }
        | tessel_core::MeshModifier::Bevel { enabled, .. }
        | tessel_core::MeshModifier::Solidify { enabled, .. }
        | tessel_core::MeshModifier::Decimate { enabled, .. } => enabled,
    })
}

fn hash_mesh_modifiers(mut h: u64, modifiers: &[tessel_core::MeshModifier]) -> u64 {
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

/// Per-frame render options controlling preview overlays and lightweight Draft mode.
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewportRenderOptions {
    pub render_preview: bool,
    pub draft_mode: bool,
}

/// Telemetry returned by [`ViewportRenderer::sync_scene_with_budget`] (`O7`, `MF4c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncBudgetReport {
    /// Distinct group refs uploaded to VRAM during this sync call (`<= 32` under default budget).
    pub uploaded_refs: usize,
    /// Distinct dirty group refs deferred to subsequent frames due to `gpu_rebuild_budget`.
    pub pending_refs: usize,
    /// Number of dirty voxel chunks meshed in parallel via Rayon during this sync call.
    pub parallel_meshed_chunks: usize,
    /// Number of dirty low-poly mesh groups triangulated in parallel via Rayon during this sync call.
    pub parallel_triangulated_meshes: usize,
}

/// Owns the offscreen viewport render targets and orchestrates 2D/3D HDR + post-process passes.
pub struct ViewportRenderer {
    size: (u32, u32),
    sample_count: u32,
    color_texture: wgpu::Texture,
    color_view: wgpu::TextureView,
    hdr_color_texture: wgpu::Texture,
    hdr_color_view: wgpu::TextureView,
    opaque_copy_texture: wgpu::Texture,
    opaque_copy_view: wgpu::TextureView,
    msaa_hdr_color_texture: Option<wgpu::Texture>,
    msaa_hdr_color_view: Option<wgpu::TextureView>,
    depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    background_pass: BackgroundPass,
    grid_pass: GridPass,
    shadow_pass: ShadowPass,
    mesh_pass: MeshPass,
    skinning_pool: GpuSkinningPool,
    reflection_pass: ReflectionPass,
    ssao_pass: SsaoPass,
    decal_pass: DecalPass,
    reference_plane_pass: ReferencePlanePass,
    post_process_pass: PostProcessPass,
    last_lut_fingerprint: Option<u64>,
    overlay_pass: OverlayPass,
    pixel_pass: PixelPass,
    last_uploaded_scene_uid: u64,
    last_uploaded_revision: u64,
    last_uploaded_geometry_gen: u64,
    last_uploaded_transform_gen: u64,
    last_uploaded_shading_mode: ViewportShadingMode,
    last_uploaded_view_renderer_active: bool,
    gpu_rebuild_budget: Option<usize>,
    pending_gpu_ref_rebuilds: usize,
    last_sync_report: SyncBudgetReport,
    geometry_sync_count: u64,
    live_group_world_bounds: BTreeMap<String, (glam::Vec3, glam::Vec3)>,
    last_culling_stats: RefCell<CullingStats>,
    last_pixel_cache_key: Option<(u64, u64, Option<tessel_core::NodeId>)>,
    last_pixel_upload_state: Option<PixelUploadState>,
    last_pixel_dirty_seq: u64,
    pixel_full_upload_count: u64,
    pixel_partial_upload_count: u64,
    has_active_pixel_canvas: bool,
    last_playback_time_bits: Option<u32>,
    last_hover_voxel: Option<VoxelCoord>,
    last_gizmo_axis: Option<GizmoAxis>,
    gizmo_mode: TransformGizmoMode,
    last_gizmo_mode: TransformGizmoMode,
    show_gizmo: bool,
    last_show_gizmo: bool,
    show_light_gizmos: bool,
    last_show_light_gizmos: bool,
    gizmo_origin_override: Option<[f32; 3]>,
    last_gizmo_origin_override: Option<[f32; 3]>,
    overlay_camera: OrbitCamera,
    last_overlay_camera_hash: u64,
    placement_ghost: Option<PlacementGhost>,
    last_placement_ghost: Option<PlacementGhost>,
    poly_face_handle: Option<PolyFaceHandleOverlay>,
    last_poly_face_handle: Option<PolyFaceHandleOverlay>,
    character_overlay: CharacterViewportOverlay,
    last_character_overlay: CharacterViewportOverlay,
    walkthrough_capsule: Option<WalkthroughCapsuleOverlay>,
    last_walkthrough_capsule: Option<WalkthroughCapsuleOverlay>,
    /// Opt-in live dynamic preview meshes (rope swept tubes, Gerstner water patches, foliage sway, `IM-21`).
    dynamic_previews: Vec<(u64, DynamicGpuMeshBuffer, tessel_core::MeshMaterial)>,
    dynamic_preview_generation: u64,
    last_uploaded_dynamic_preview_gen: u64,
    last_light_angles: (f32, f32),
    last_edit_overlay_hash: u64,
    scene_bounds: ([f32; 3], [f32; 3]),
    cached_voxel_chunks: HashMap<(NodeId, ChunkCoord), CachedVoxelChunk>,
    cached_lowpoly_nodes: HashMap<NodeId, CachedLowPolyNode>,
    cached_pixel_3d_textures: HashMap<NodeId, (u64, tessel_core::MeshTexture)>,
    voxel_chunk_rebuild_count: u64,
    lowpoly_node_rebuild_count: u64,
    static_batch_count: usize,
    static_batched_mesh_count: usize,
    geometry_sync_generation: u64,
    overlay_generation: u64,
    cached_render_settings_hash: Cell<Option<(RenderSettingsCacheKey, u64)>>,
    render_settings_hash_compute_count: Cell<u64>,
    last_rendered_frame_key: Cell<Option<ViewportFrameCacheKey>>,
    viewport_render_count: Cell<u64>,
    scratch_vertices: Vec<StudioVertex3D>,
    scratch_structural_vertices: Vec<StructuralVertex>,
    scratch_indices: Vec<u32>,
    scratch_model_matrices: Vec<GpuModelMatrix>,
    scratch_instances: Vec<InstanceRaw>,
    scratch_pixel_rgba: Vec<u8>,
    scratch_onion_rgba: Vec<u8>,
    scratch_onion_accum: Vec<u8>,
}

impl ViewportRenderer {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let safe_size = (width.max(1), height.max(1));
        let sample_count = 1u32;
        let (color_texture, color_view) = create_color_target(device, safe_size.0, safe_size.1);
        let (hdr_color_texture, hdr_color_view) =
            create_hdr_color_target(device, safe_size.0, safe_size.1);
        let (opaque_copy_texture, opaque_copy_view) =
            create_opaque_copy_target(device, safe_size.0, safe_size.1);
        let (depth_texture, depth_view) =
            create_depth_target(device, safe_size.0, safe_size.1, sample_count);
        let background_pass = BackgroundPass::new(
            device,
            HDR_VIEWPORT_FORMAT,
            VIEWPORT_FORMAT,
            DEPTH_FORMAT,
            sample_count,
        );
        let grid_pass = GridPass::new(device, HDR_VIEWPORT_FORMAT, DEPTH_FORMAT, sample_count);
        let shadow_pass = ShadowPass::new(device, HDR_VIEWPORT_FORMAT, DEPTH_FORMAT, sample_count);
        let reflection_pass = ReflectionPass::new(device, safe_size);
        let mut mesh_pass = MeshPass::new(
            device,
            HDR_VIEWPORT_FORMAT,
            DEPTH_FORMAT,
            sample_count,
            &opaque_copy_view,
            reflection_pass.cubemap_view(),
            reflection_pass.planar_view(),
            reflection_pass.dummy_planar_view(),
        );
        let ssao_pass = SsaoPass::new(
            device,
            safe_size,
            mesh_pass.model_bgl(),
            mesh_pass.mesh_bgl(),
        );
        mesh_pass.rebind_reflections_and_ssao(
            device,
            reflection_pass.cubemap_view(),
            reflection_pass.planar_view(),
            reflection_pass.dummy_planar_view(),
            ssao_pass.output_view(),
        );
        let skinning_pool = GpuSkinningPool::new(device);
        let decal_pass = DecalPass::new(
            device,
            HDR_VIEWPORT_FORMAT,
            safe_size,
            sample_count,
            ssao_pass.depth_view(),
            ssao_pass.normal_view(),
        );
        let reference_plane_pass =
            ReferencePlanePass::new(device, VIEWPORT_FORMAT, DEPTH_FORMAT, 1);
        let post_process_pass = PostProcessPass::new(
            device,
            VIEWPORT_FORMAT,
            safe_size,
            &hdr_color_view,
            ssao_pass.output_view(),
            ssao_pass.depth_view(),
        );
        let overlay_pass = OverlayPass::new(device, VIEWPORT_FORMAT);
        let pixel_pass = PixelPass::new(device, VIEWPORT_FORMAT);
        Self {
            size: safe_size,
            sample_count,
            color_texture,
            color_view,
            hdr_color_texture,
            hdr_color_view,
            opaque_copy_texture,
            opaque_copy_view,
            msaa_hdr_color_texture: None,
            msaa_hdr_color_view: None,
            depth_texture,
            depth_view,
            background_pass,
            grid_pass,
            shadow_pass,
            mesh_pass,
            skinning_pool,
            reflection_pass,
            ssao_pass,
            decal_pass,
            reference_plane_pass,
            post_process_pass,
            last_lut_fingerprint: None,
            overlay_pass,
            pixel_pass,
            last_uploaded_scene_uid: 0,
            last_uploaded_revision: u64::MAX,
            last_uploaded_geometry_gen: u64::MAX,
            last_uploaded_transform_gen: u64::MAX,
            last_uploaded_shading_mode: ViewportShadingMode::Pbr,
            last_uploaded_view_renderer_active: false,
            gpu_rebuild_budget: Some(MAX_GPU_REBUILD_REFS_PER_FRAME),
            pending_gpu_ref_rebuilds: 0,
            last_sync_report: SyncBudgetReport::default(),
            geometry_sync_count: 0,
            live_group_world_bounds: BTreeMap::new(),
            last_culling_stats: RefCell::new(CullingStats::default()),
            last_pixel_cache_key: None,
            last_pixel_upload_state: None,
            last_pixel_dirty_seq: 0,
            pixel_full_upload_count: 0,
            pixel_partial_upload_count: 0,
            has_active_pixel_canvas: false,
            last_playback_time_bits: None,
            last_hover_voxel: None,
            last_gizmo_axis: None,
            gizmo_mode: TransformGizmoMode::Move,
            last_gizmo_mode: TransformGizmoMode::Move,
            show_gizmo: true,
            last_show_gizmo: true,
            show_light_gizmos: true,
            last_show_light_gizmos: true,
            gizmo_origin_override: None,
            last_gizmo_origin_override: None,
            overlay_camera: OrbitCamera::new(),
            last_overlay_camera_hash: 0,
            placement_ghost: None,
            last_placement_ghost: None,
            poly_face_handle: None,
            last_poly_face_handle: None,
            character_overlay: CharacterViewportOverlay::default(),
            last_character_overlay: CharacterViewportOverlay::default(),
            walkthrough_capsule: None,
            last_walkthrough_capsule: None,
            dynamic_previews: Vec::new(),
            dynamic_preview_generation: 0,
            last_uploaded_dynamic_preview_gen: 0,
            last_light_angles: (f32::NAN, f32::NAN),
            last_edit_overlay_hash: 0,
            scene_bounds: ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]),
            cached_voxel_chunks: HashMap::new(),
            cached_lowpoly_nodes: HashMap::new(),
            cached_pixel_3d_textures: HashMap::new(),
            voxel_chunk_rebuild_count: 0,
            lowpoly_node_rebuild_count: 0,
            static_batch_count: 0,
            static_batched_mesh_count: 0,
            geometry_sync_generation: 1,
            overlay_generation: 1,
            cached_render_settings_hash: Cell::new(None),
            render_settings_hash_compute_count: Cell::new(0),
            last_rendered_frame_key: Cell::new(None),
            viewport_render_count: Cell::new(0),
            scratch_vertices: Vec::new(),
            scratch_structural_vertices: Vec::new(),
            scratch_indices: Vec::new(),
            scratch_model_matrices: Vec::new(),
            scratch_instances: Vec::new(),
            scratch_pixel_rgba: Vec::new(),
            scratch_onion_rgba: Vec::new(),
            scratch_onion_accum: Vec::new(),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn sample_count(&self) -> u32 {
        self.sample_count
    }

    pub fn color_view(&self) -> &wgpu::TextureView {
        &self.color_view
    }

    /// Number of full-canvas pixel GPU uploads performed by this renderer (`A2` telemetry/tests).
    pub const fn pixel_full_upload_count(&self) -> u64 {
        self.pixel_full_upload_count
    }

    /// Number of partial dirty-rect/tile pixel GPU uploads performed by this renderer (`A2` telemetry/tests).
    pub const fn pixel_partial_upload_count(&self) -> u64 {
        self.pixel_partial_upload_count
    }

    /// Number of `2048×2048` directional shadow depth passes actually executed (`A3` telemetry/tests).
    pub fn shadow_map_render_count(&self) -> u64 {
        self.mesh_pass.shadow_map_render_count()
    }

    /// Number of Mid-cascade (`layer 1`) directional shadow depth passes executed (`AR3.1`).
    pub fn shadow_cascade_render_count(&self) -> u64 {
        self.mesh_pass.shadow_cascade_render_count()
    }

    /// Number of real-time SSAO executions (0 when disabled or bypassed in Draft / Clay modes, `C1c`).
    pub fn ssao_render_count(&self) -> u64 {
        self.ssao_pass.render_count()
    }

    /// Number of half-resolution SSAO + depth/normal bilateral upsample executions (`AR3.2`).
    pub fn ssao_half_res_render_count(&self) -> u64 {
        self.ssao_pass.half_res_render_count()
    }

    /// Number of half-resolution DoF bokeh gather passes executed (`AR3.2`).
    pub fn dof_half_res_render_count(&self) -> u64 {
        self.post_process_pass.dof_half_res_count()
    }

    /// Number of 3D `.cube` color grading LUT GPU uploads performed (`AR3.2`).
    pub const fn lut_3d_upload_count(&self) -> u64 {
        self.post_process_pass.lut_3d_upload_count()
    }

    /// Uploads or clears a 3D `.cube` Color Grading LUT directly on the post-process pipeline (`AR3.2`).
    pub fn set_color_grading_lut(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lut: Option<&ColorGradingLut3D>,
    ) {
        self.post_process_pass.set_color_grading_lut(
            device,
            queue,
            lut,
            &self.hdr_color_view,
            self.ssao_pass.output_view(),
            self.ssao_pass.depth_view(),
        );
        self.last_lut_fingerprint = lut.map(ColorGradingLut3D::fingerprint);
        self.last_rendered_frame_key.set(None);
    }

    /// Number of screen-space depth-projected decal passes executed (`C2e`).
    pub fn decal_render_count(&self) -> u64 {
        self.decal_pass.render_count()
    }

    /// Number of active projected decals drawn during the last 3D frame (`C2e`).
    pub fn last_decal_count(&self) -> u32 {
        self.decal_pass.last_decal_count()
    }

    /// Number of editor-only 3D reference image plane draw calls executed (`E7`).
    pub fn reference_plane_draw_count(&self) -> u64 {
        self.reference_plane_pass.draw_call_count()
    }

    /// Configures the sandbox root directory for resolving and loading 3D reference image planes.
    ///
    /// Passing `None` fails closed and refuses to open any reference image files from disk.
    pub fn set_reference_plane_root(&mut self, root: Option<PathBuf>) {
        let prev_gen = self.reference_plane_pass.generation();
        self.reference_plane_pass.set_reference_plane_root(root);
        if self.reference_plane_pass.generation() != prev_gen {
            self.last_rendered_frame_key.set(None);
        }
    }

    /// Number of HDR Sky/Environment Cubemap Reflection Probe bakes executed (`C2d`).
    pub fn cubemap_bake_count(&self) -> u64 {
        self.reflection_pass.cubemap_bake_count()
    }

    /// Number of real-time arbitrary-plane Planar Reflection passes executed (`C2d`, `AR3.2`).
    pub fn planar_reflection_render_count(&self) -> u64 {
        self.reflection_pass.planar_render_count()
    }

    /// Number of planar reflection roughness mip blur passes executed (`AR3.2`).
    pub fn planar_reflection_mip_blur_count(&self) -> u64 {
        self.reflection_pass.planar_mip_blur_count()
    }

    /// Number of GPU compute skinning workgroup dispatches executed (`AR3.1`).
    pub fn gpu_skinning_dispatch_count(&self) -> u64 {
        self.skinning_pool.dispatch_count()
    }

    /// Number of immutable rest-pose vertex buffer uploads for GPU-skinned meshes (`AR3.1`).
    pub const fn gpu_skinning_rest_upload_count(&self) -> u64 {
        self.skinning_pool.rest_upload_count()
    }

    /// Number of full viewport render executions (excluding skipped cached frames) (`A3` telemetry/tests).
    pub fn viewport_render_count(&self) -> u64 {
        self.viewport_render_count.get()
    }

    /// Number of times `hash_render_settings` was recomputed on generation cache miss (`MF4a` telemetry/tests).
    pub fn render_settings_hash_compute_count(&self) -> u64 {
        self.render_settings_hash_compute_count.get()
    }

    /// O(1) generation-counter lookup for `hash_render_settings(scene)` (`MF4a`).
    /// Recomputes the FNV-1a hash only when `(scene_uid, render_settings_gen, lighting_gen, transform_gen)` changes.
    fn resolve_render_settings_hash(&self, scene: &SceneState) -> u64 {
        let key: RenderSettingsCacheKey = (
            scene.scene_uid(),
            scene.render_settings_generation(),
            scene.lighting_generation(),
            scene.transform_generation(),
        );
        if let Some((cached_key, cached_hash)) = self.cached_render_settings_hash.get() {
            if cached_key == key {
                return cached_hash;
            }
        }
        self.render_settings_hash_compute_count.set(
            self.render_settings_hash_compute_count
                .get()
                .saturating_add(1),
        );
        let computed = hash_render_settings(scene);
        self.cached_render_settings_hash.set(Some((key, computed)));
        computed
    }

    /// Number of individual voxel chunks re-meshed via `greedy_mesh_chunk_split` (`A3` telemetry/tests).
    pub const fn voxel_chunk_rebuild_count(&self) -> u64 {
        self.voxel_chunk_rebuild_count
    }

    /// Number of individual low-poly nodes re-triangulated (`A3` telemetry/tests).
    pub const fn lowpoly_node_rebuild_count(&self) -> u64 {
        self.lowpoly_node_rebuild_count
    }

    /// Number of active merged static draw-call batches (`>= 2` static opaque meshes coalesced into 1 draw call, `C2f`).
    pub const fn static_batch_count(&self) -> usize {
        self.static_batch_count
    }

    /// Total number of static opaque meshes currently folded into merged static draw-call batches (`C2f`).
    pub const fn static_batched_mesh_count(&self) -> usize {
        self.static_batched_mesh_count
    }

    /// Number of custom/textured GPU mesh uploads performed (`A3` telemetry/tests).
    pub const fn custom_mesh_upload_count(&self) -> u64 {
        self.mesh_pass.custom_mesh_upload_count()
    }

    /// Number of per-group GPU vertex/index arena uploads performed (`O1` telemetry/tests).
    pub const fn arena_upload_count(&self) -> u64 {
        self.mesh_pass.arena_upload_count()
    }

    /// Number of GPU-to-GPU unified slab compactions executed (`AR3.1` telemetry/tests).
    pub const fn arena_compaction_count(&self) -> u64 {
        self.mesh_pass.arena_compaction_count()
    }

    /// Current vertex slab fragmentation ratio (`0.0..=1.0`, `AR3.1`).
    pub fn arena_vertex_fragmentation(&self) -> f32 {
        self.mesh_pass.arena_vertex_fragmentation()
    }

    /// Current index slab fragmentation ratio (`0.0..=1.0`, `AR3.1`).
    pub fn arena_index_fragmentation(&self) -> f32 {
        self.mesh_pass.arena_index_fragmentation()
    }

    /// Forces immediate GPU-to-GPU compaction of the unified group arena vertex/index slabs (`AR3.1`).
    pub fn compact_arenas(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.mesh_pass.compact_arenas(device, queue);
    }

    /// Number of active per-group GPU arenas currently resident in VRAM (`O1` telemetry/tests).
    pub fn arena_count(&self) -> usize {
        self.mesh_pass.arena_count()
    }

    /// Number of arenas skipped by per-arena frustum culling during the last main draw (`AR3.1`).
    pub fn arena_frustum_culled_count(&self) -> u64 {
        self.mesh_pass.arena_frustum_culled_count()
    }

    /// Whether hardware `multi_draw_indexed_indirect` with `first_instance` is active (`AR3.1`).
    pub const fn supports_multi_draw_indirect(&self) -> bool {
        self.mesh_pass.supports_multi_draw_indirect()
    }

    /// Total `multi_draw_indexed_indirect` batches submitted across frames (`AR3.1`).
    pub fn indirect_multi_draw_batch_count(&self) -> u64 {
        self.mesh_pass.indirect_multi_draw_batch_count()
    }

    /// Total indirect sub-draw commands submitted across frames (`AR3.1`).
    pub fn indirect_draw_count(&self) -> u64 {
        self.mesh_pass.indirect_draw_count()
    }

    /// Number of GPU `ModelMatrix` / `InstanceRaw` transform buffer uploads performed (`O2` telemetry/tests).
    pub const fn transform_upload_count(&self) -> u64 {
        self.mesh_pass.transform_upload_count()
    }

    /// Number of `draw_indexed` calls executed during the last 3D frame (`B5` telemetry/tests).
    pub fn last_draw_call_count(&self) -> u64 {
        self.mesh_pass.last_draw_call_count()
    }

    /// Total GPU instances rendered during the last 3D frame (`B5` telemetry/tests).
    pub fn last_instanced_count(&self) -> u64 {
        self.mesh_pass.last_instanced_count()
    }

    /// Total `structural_clay.wgsl` draws executed across frames (`A6` telemetry/tests).
    pub fn structural_clay_draw_count(&self) -> u64 {
        self.mesh_pass.structural_clay_draw_count()
    }

    /// Active Near+Mid directional shadow frustum bounding-sphere radius in meters (`O6` telemetry/tests).
    pub fn last_shadow_frustum_radius_m(&self) -> f32 {
        self.mesh_pass.last_shadow_frustum_radius_m()
    }

    /// Configures the per-frame GPU arena upload budget (`Some(1..=32)` for interactive frames,
    /// `None` for unlimited single-shot offscreen capture). Defaults to `Some(32)` (`O7`).
    pub fn set_gpu_rebuild_budget(&mut self, budget: Option<usize>) {
        self.gpu_rebuild_budget = budget.map(|b| b.clamp(1, MAX_GPU_REBUILD_REFS_PER_FRAME));
    }

    /// Returns `true` while deferred dirty group refs remain queued for subsequent frame uploads (`O7`).
    pub const fn has_pending_gpu_rebuilds(&self) -> bool {
        self.pending_gpu_ref_rebuilds > 0
    }

    /// Number of dirty group refs currently deferred past `gpu_rebuild_budget` (`O7`).
    pub const fn pending_gpu_rebuilds(&self) -> usize {
        self.pending_gpu_ref_rebuilds
    }

    /// Telemetry snapshot from the most recent `sync_scene*` call (`O7`).
    pub const fn last_sync_report(&self) -> SyncBudgetReport {
        self.last_sync_report
    }

    /// Total number of 3D geometry sync passes executed (excludes `studio/config`-only skips, §5.2 B.2).
    pub const fn geometry_sync_count(&self) -> u64 {
        self.geometry_sync_count
    }

    /// Per-frame unified culling telemetry from the most recent 3D render pass (`MF4c`).
    pub fn last_culling_stats(&self) -> CullingStats {
        self.last_culling_stats.borrow().clone()
    }

    /// Switches the 3D viewport MSAA sample count (`1` or `4`) and rebuilds multisampled
    /// attachments and 3D render pipelines only when changed (`L1`).
    pub fn set_sample_count(&mut self, device: &wgpu::Device, requested: u32) -> bool {
        let normalized = if requested >= 4 { 4 } else { 1 };
        if normalized == self.sample_count {
            return false;
        }
        self.sample_count = normalized;
        let (w, h) = self.size;
        let (msaa_tex, msaa_view) = if normalized > 1 {
            let (t, v) = create_msaa_hdr_color_target(device, w, h, normalized);
            (Some(t), Some(v))
        } else {
            (None, None)
        };
        let (dtex, dview) = create_depth_target(device, w, h, normalized);
        self.msaa_hdr_color_texture = msaa_tex;
        self.msaa_hdr_color_view = msaa_view;
        self.depth_texture = dtex;
        self.depth_view = dview;
        self.background_pass = BackgroundPass::new(
            device,
            HDR_VIEWPORT_FORMAT,
            VIEWPORT_FORMAT,
            DEPTH_FORMAT,
            normalized,
        );
        self.grid_pass = GridPass::new(device, HDR_VIEWPORT_FORMAT, DEPTH_FORMAT, normalized);
        self.shadow_pass = ShadowPass::new(device, HDR_VIEWPORT_FORMAT, DEPTH_FORMAT, normalized);
        self.mesh_pass = MeshPass::new(
            device,
            HDR_VIEWPORT_FORMAT,
            DEPTH_FORMAT,
            normalized,
            &self.opaque_copy_view,
            self.reflection_pass.cubemap_view(),
            self.reflection_pass.planar_view(),
            self.reflection_pass.dummy_planar_view(),
        );
        self.ssao_pass.rebind_model_bgl(
            device,
            self.mesh_pass.model_bgl(),
            self.mesh_pass.mesh_bgl(),
        );
        self.mesh_pass.rebind_reflections_and_ssao(
            device,
            self.reflection_pass.cubemap_view(),
            self.reflection_pass.planar_view(),
            self.reflection_pass.dummy_planar_view(),
            self.ssao_pass.output_view(),
        );
        self.skinning_pool.retain_ids(&HashSet::new());
        self.decal_pass.set_sample_count(device, normalized);
        self.last_uploaded_revision = u64::MAX;
        self.last_uploaded_geometry_gen = u64::MAX;
        self.last_uploaded_transform_gen = u64::MAX;
        self.pending_gpu_ref_rebuilds = 0;
        self.cached_voxel_chunks.clear();
        self.cached_lowpoly_nodes.clear();
        self.live_group_world_bounds.clear();
        self.geometry_sync_generation = self.geometry_sync_generation.saturating_add(1);
        self.last_rendered_frame_key.set(None);
        true
    }

    /// Resizes offscreen color, HDR, opaque copy, MSAA, & depth targets only when physical pixel dimensions change.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) -> bool {
        let next = (width.max(1), height.max(1));
        if next == self.size {
            return false;
        }
        self.size = next;
        let (tex, view) = create_color_target(device, next.0, next.1);
        let (hdr_tex, hdr_view) = create_hdr_color_target(device, next.0, next.1);
        let (opaque_tex, opaque_view) = create_opaque_copy_target(device, next.0, next.1);
        let (msaa_tex, msaa_view) = if self.sample_count > 1 {
            let (t, v) = create_msaa_hdr_color_target(device, next.0, next.1, self.sample_count);
            (Some(t), Some(v))
        } else {
            (None, None)
        };
        let (dtex, dview) = create_depth_target(device, next.0, next.1, self.sample_count);
        self.color_texture = tex;
        self.color_view = view;
        self.hdr_color_texture = hdr_tex;
        self.hdr_color_view = hdr_view;
        self.opaque_copy_texture = opaque_tex;
        self.opaque_copy_view = opaque_view;
        self.msaa_hdr_color_texture = msaa_tex;
        self.msaa_hdr_color_view = msaa_view;
        self.depth_texture = dtex;
        self.depth_view = dview;
        self.reflection_pass.resize(device, next);
        self.ssao_pass.resize(device, next);
        self.mesh_pass
            .rebind_opaque_copy(device, &self.opaque_copy_view);
        self.mesh_pass.rebind_reflections_and_ssao(
            device,
            self.reflection_pass.cubemap_view(),
            self.reflection_pass.planar_view(),
            self.reflection_pass.dummy_planar_view(),
            self.ssao_pass.output_view(),
        );
        self.decal_pass.resize(
            device,
            next,
            self.ssao_pass.depth_view(),
            self.ssao_pass.normal_view(),
        );
        self.post_process_pass.resize(
            device,
            next,
            &self.hdr_color_view,
            self.ssao_pass.output_view(),
            self.ssao_pass.depth_view(),
        );
        self.last_rendered_frame_key.set(None);
        true
    }

    /// Sets the active 3D transform gizmo mode (`Move`, `Rotate`, or `Scale`).
    pub fn set_gizmo_mode(&mut self, mode: TransformGizmoMode) {
        self.gizmo_mode = mode;
    }

    /// Shows or hides the 3D viewport transform gizmo overlay.
    pub fn set_show_gizmo(&mut self, show: bool) {
        self.show_gizmo = show;
    }

    /// Shows or hides 3D wireframe `SceneLight` gizmos (`Point`/`Spot`/`Rim`) (`ARP3`, `au-035`).
    pub fn set_show_light_gizmos(&mut self, show: bool) {
        self.show_light_gizmos = show;
    }

    /// Overrides the 3D Move gizmo world origin (e.g. when the Showcase Camera, Sun, or Light Target is selected).
    pub fn set_gizmo_origin_override(&mut self, origin: Option<[f32; 3]>) {
        self.gizmo_origin_override = origin;
    }

    /// Updates the 3D camera used to compute screen-space constant gizmo scaling (`G2`).
    pub fn set_overlay_camera(&mut self, camera: OrbitCamera) {
        self.overlay_camera = camera;
    }

    /// Sets or clears the 3D wireframe ghost box shown during interactive object placement.
    pub fn set_placement_ghost(&mut self, ghost: Option<PlacementGhost>) {
        self.placement_ghost = ghost;
    }

    /// Sets or clears the 3D normal drag handle shown during Low-Poly `Extrude`/`Inset` (`ARP3`, `au-034`).
    pub fn set_poly_face_handle(&mut self, handle: Option<PolyFaceHandleOverlay>) {
        self.poly_face_handle = handle;
    }

    pub fn set_character_overlay(&mut self, overlay: CharacterViewportOverlay) {
        self.character_overlay = overlay;
    }

    /// Sets or clears the 3D test character capsule overlay rendered during `View Renderer`
    /// `Spawn Character Helper` walkthroughs (`§5.1`).
    pub fn set_walkthrough_capsule(&mut self, capsule: Option<WalkthroughCapsuleOverlay>) {
        self.walkthrough_capsule = capsule;
    }

    /// Uploads or replaces a live dynamic swept-tube rope preview mesh (`IM-21`).
    pub fn set_dynamic_rope_preview(
        &mut self,
        slot_id: u64,
        rope: &tessel_core::math::VerletRopeState,
        radius: f32,
        radial_sides: usize,
        material: tessel_core::PaletteIndex,
    ) {
        let buf = build_dynamic_rope_gpu_vertices(rope, radius, radial_sides, material);
        self.upsert_dynamic_preview(slot_id, buf, tessel_core::MeshMaterial::default());
    }

    /// Uploads or replaces a live dynamic Gerstner water patch preview mesh (`IM-21`).
    #[allow(clippy::too_many_arguments)]
    pub fn set_dynamic_water_preview(
        &mut self,
        slot_id: u64,
        center_xz: glam::Vec2,
        size_xz: glam::Vec2,
        grid_x: usize,
        grid_z: usize,
        time_s: f32,
        waves: &[tessel_core::math::GerstnerWaveComponent],
        material: tessel_core::PaletteIndex,
    ) {
        let buf = build_gerstner_water_patch_gpu_vertices(
            center_xz, size_xz, grid_x, grid_z, time_s, waves, material,
        );
        let water_mat = tessel_core::MeshMaterial {
            roughness: 0.14,
            transmission: 0.35,
            ior: 1.333,
            double_sided: true,
            ..tessel_core::MeshMaterial::default()
        };
        self.upsert_dynamic_preview(slot_id, buf, water_mat);
    }

    /// Applies multi-harmonic foliage wind displacement and refreshes vertex normals on an active
    /// dynamic preview buffer (`IM-21`).
    pub fn apply_dynamic_foliage_wind_preview(
        &mut self,
        slot_id: u64,
        time_s: f32,
        params: &tessel_core::math::FoliageWindParams,
    ) -> bool {
        if let Some((_, buf, _)) = self
            .dynamic_previews
            .iter_mut()
            .find(|(id, _, _)| *id == slot_id)
        {
            apply_foliage_wind_to_gpu_vertices(&mut buf.vertices, time_s, params);
            recompute_dynamic_gpu_normals(buf);
            self.dynamic_preview_generation = self.dynamic_preview_generation.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Clears all opt-in dynamic preview buffers (zero cost when unused).
    pub fn clear_dynamic_previews(&mut self) {
        if !self.dynamic_previews.is_empty() {
            self.dynamic_previews.clear();
            self.dynamic_preview_generation = self.dynamic_preview_generation.wrapping_add(1);
        }
    }

    /// Number of active opt-in dynamic preview meshes registered on this viewport.
    pub fn dynamic_preview_count(&self) -> usize {
        self.dynamic_previews.len()
    }

    fn upsert_dynamic_preview(
        &mut self,
        slot_id: u64,
        buf: DynamicGpuMeshBuffer,
        mat: tessel_core::MeshMaterial,
    ) {
        if let Some(entry) = self
            .dynamic_previews
            .iter_mut()
            .find(|(id, _, _)| *id == slot_id)
        {
            entry.1 = buf;
            entry.2 = mat;
        } else {
            self.dynamic_previews.push((slot_id, buf, mat));
        }
        self.dynamic_preview_generation = self.dynamic_preview_generation.wrapping_add(1);
    }

    pub fn sync_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        hover_voxel: Option<VoxelCoord>,
        active_gizmo_axis: Option<GizmoAxis>,
    ) {
        self.sync_scene_with_draft(device, queue, scene, hover_voxel, active_gizmo_axis, false);
    }

    /// Synchronizes scene geometry to GPU buffers using the renderer's configured
    /// `gpu_rebuild_budget` (default `<= 32 ref/frame`, `O7`). When `draft_mode` is `true`, forces
    /// 1x MSAA so lightweight offscreen previews skip 4x multisample allocation and resolve overhead.
    pub fn sync_scene_with_draft(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        hover_voxel: Option<VoxelCoord>,
        active_gizmo_axis: Option<GizmoAxis>,
        draft_mode: bool,
    ) {
        let _ = self.sync_scene_with_budget(
            device,
            queue,
            scene,
            hover_voxel,
            active_gizmo_axis,
            draft_mode,
            self.gpu_rebuild_budget,
        );
    }

    /// Synchronizes scene geometry to GPU buffers with an explicit per-frame ref upload budget
    /// (`Some(n)` enforces `<= n` distinct dirty group refs uploaded per frame; `None` uploads all
    /// dirty refs immediately for single-shot offscreen capture) and parallel Rayon meshing (`O7`).
    #[allow(clippy::too_many_arguments)]
    pub fn sync_scene_with_budget(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        hover_voxel: Option<VoxelCoord>,
        active_gizmo_axis: Option<GizmoAxis>,
        draft_mode: bool,
        max_ref_uploads: Option<usize>,
    ) -> SyncBudgetReport {
        // Synchronize optional 3D `.cube` Color Grading LUT in O(1) when unchanged (`AR3.2`).
        let next_lut_fp = scene
            .color_grading_lut
            .as_ref()
            .map(|lut| lut.fingerprint());
        if next_lut_fp != self.last_lut_fingerprint {
            self.post_process_pass.set_color_grading_lut(
                device,
                queue,
                scene.color_grading_lut.as_deref(),
                &self.hdr_color_view,
                self.ssao_pass.output_view(),
                self.ssao_pass.depth_view(),
            );
            self.last_lut_fingerprint = next_lut_fp;
            self.last_rendered_frame_key.set(None);
        }
        // Synchronize custom decal albedo & tangent-space normal-map textures (`AR3.3`).
        if self.decal_pass.sync_scene_textures(device, queue, scene) {
            self.last_rendered_frame_key.set(None);
        }
        // Synchronize editor-only 3D reference image plane quads & GPU textures (`E7`).
        if self
            .reference_plane_pass
            .sync_planes(device, queue, &scene.reference_planes)
        {
            self.last_rendered_frame_key.set(None);
        }

        let is_pixel_mode = scene.active_mode == AppMode::Pixel && !scene.view_renderer.active;
        let requested_msaa =
            if is_pixel_mode || draft_mode || scene.studio_render_config.structural_clay_only {
                1
            } else {
                scene.npr_look.msaa_samples
            };
        let msaa_changed = if is_pixel_mode {
            false
        } else {
            self.set_sample_count(device, requested_msaa)
        };
        let rig_bits = scene
            .character_rig
            .as_ref()
            .map(|r| r.playback_time.to_bits());
        let scene_anim_bits = scene
            .scene_animation
            .has_clips()
            .then(|| scene.scene_animation.playback_time.to_bits());
        let playback_time_bits = match (rig_bits, scene_anim_bits) {
            (Some(a), Some(b)) => Some(a ^ b.rotate_left(16)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let shading_needs_outline_changed = (self.last_uploaded_shading_mode
            == ViewportShadingMode::NprSumie)
            != (scene.shading_mode == ViewportShadingMode::NprSumie);
        let view_renderer_changed =
            self.last_uploaded_view_renderer_active != scene.view_renderer.active;
        let dynamic_preview_changed =
            self.last_uploaded_dynamic_preview_gen != self.dynamic_preview_generation;
        let scene_changed = msaa_changed
            || shading_needs_outline_changed
            || view_renderer_changed
            || dynamic_preview_changed
            || self.last_uploaded_scene_uid != scene.scene_uid()
            || self.last_uploaded_revision != scene.revision
            || self.last_playback_time_bits != playback_time_bits
            || scene.dirty_viewport
            || self.pending_gpu_ref_rebuilds > 0;
        let geometry_sync_needed = msaa_changed
            || shading_needs_outline_changed
            || view_renderer_changed
            || dynamic_preview_changed
            || self.last_uploaded_scene_uid != scene.scene_uid()
            || self.last_uploaded_geometry_gen != scene.geometry_gen()
            || self.last_uploaded_transform_gen != scene.transform_gen()
            || self.last_playback_time_bits != playback_time_bits
            || self.pending_gpu_ref_rebuilds > 0;
        if !is_pixel_mode {
            let hover_changed = self.last_hover_voxel != hover_voxel;
            let gizmo_changed = self.last_gizmo_axis != active_gizmo_axis
                || self.last_gizmo_mode != self.gizmo_mode
                || self.last_show_gizmo != self.show_gizmo
                || self.last_show_light_gizmos != self.show_light_gizmos
                || self.last_gizmo_origin_override != self.gizmo_origin_override
                || self.last_poly_face_handle != self.poly_face_handle;
            let ghost_changed = self.last_placement_ghost != self.placement_ghost;
            let capsule_changed = self.last_walkthrough_capsule != self.walkthrough_capsule;
            let char_overlay_changed = self.last_character_overlay != self.character_overlay;
            let light_angles = (scene.light_azimuth, scene.light_elevation);
            let light_changed = self.last_light_angles != light_angles;
            let edit_overlay_hash = hash_edit_overlay_state(scene);
            let edit_overlay_changed = self.last_edit_overlay_hash != edit_overlay_hash;
            let overlay_camera_hash = hash_camera_3d(&self.overlay_camera);
            let overlay_camera_changed = (self.show_gizmo
                || self.poly_face_handle.is_some()
                || self.character_overlay.ik_target.is_some()
                || self.character_overlay.ik_pole.is_some())
                && self.last_overlay_camera_hash != overlay_camera_hash;
            if scene_changed
                || hover_changed
                || gizmo_changed
                || ghost_changed
                || capsule_changed
                || char_overlay_changed
                || light_changed
                || edit_overlay_changed
                || overlay_camera_changed
            {
                self.overlay_pass.update_lines(
                    device,
                    queue,
                    scene,
                    &self.overlay_camera,
                    hover_voxel,
                    active_gizmo_axis,
                    self.gizmo_mode,
                    self.show_gizmo,
                    self.show_light_gizmos,
                    self.gizmo_origin_override,
                    self.placement_ghost,
                    self.poly_face_handle,
                    self.walkthrough_capsule,
                    self.character_overlay,
                );
                self.last_hover_voxel = hover_voxel;
                self.last_gizmo_axis = active_gizmo_axis;
                self.last_gizmo_mode = self.gizmo_mode;
                self.last_show_gizmo = self.show_gizmo;
                self.last_show_light_gizmos = self.show_light_gizmos;
                self.last_gizmo_origin_override = self.gizmo_origin_override;
                self.last_placement_ghost = self.placement_ghost;
                self.last_poly_face_handle = self.poly_face_handle;
                self.last_walkthrough_capsule = self.walkthrough_capsule;
                self.last_character_overlay = self.character_overlay;
                self.last_light_angles = light_angles;
                self.last_edit_overlay_hash = edit_overlay_hash;
                self.last_overlay_camera_hash = overlay_camera_hash;
                self.overlay_generation = self.overlay_generation.saturating_add(1);
            }
        }
        const SHRINK_THRESHOLD_BYTES: usize = 4 * 1024 * 1024;
        if !is_pixel_mode {
            if self.scratch_pixel_rgba.capacity() > SHRINK_THRESHOLD_BYTES {
                self.scratch_pixel_rgba.clear();
                self.scratch_pixel_rgba.shrink_to_fit();
            }
            if self.scratch_onion_rgba.capacity() > SHRINK_THRESHOLD_BYTES {
                self.scratch_onion_rgba.clear();
                self.scratch_onion_rgba.shrink_to_fit();
            }
            if self.scratch_onion_accum.capacity() > SHRINK_THRESHOLD_BYTES {
                self.scratch_onion_accum.clear();
                self.scratch_onion_accum.shrink_to_fit();
            }
        }
        let active_pixel_node = scene.active_pixel_node();
        let pixel_key = (scene.scene_uid(), scene.revision, active_pixel_node);
        let pixel_needs_sync =
            is_pixel_mode && (self.last_pixel_cache_key != Some(pixel_key) || scene.dirty_viewport);
        if !scene_changed && !pixel_needs_sync {
            let report = SyncBudgetReport {
                uploaded_refs: 0,
                pending_refs: self.pending_gpu_ref_rebuilds,
                parallel_meshed_chunks: 0,
                parallel_triangulated_meshes: 0,
            };
            self.last_sync_report = report;
            return report;
        }
        if pixel_needs_sync {
            if let Some((node_id, canvas)) =
                active_pixel_node.and_then(|id| scene.pixel_canvases.get(&id).map(|c| (id, c)))
            {
                let cur_state = PixelUploadState {
                    scene_uid: scene.scene_uid(),
                    tracker_uid: canvas.dirty_tracker_uid(),
                    node_id,
                    width: canvas.width,
                    height: canvas.height,
                    active_frame: canvas.active_frame,
                    onion_skin: canvas.onion_skin,
                    onion_hash: hash_onion_settings(canvas.onion_skin_settings),
                    palette_hash: hash_palette_rgba(&scene.palette),
                };
                let same_canvas_state = self.last_pixel_upload_state == Some(cur_state);
                let dirty_query = if same_canvas_state && self.has_active_pixel_canvas {
                    canvas.dirty_since(self.last_pixel_dirty_seq)
                } else {
                    PixelDirtyQuery::Full
                };

                let total_area = u64::from(canvas.width) * u64::from(canvas.height);
                match dirty_query {
                    PixelDirtyQuery::Clean => {}
                    PixelDirtyQuery::Rect(rect) if rect.area().saturating_mul(2) < total_area => {
                        let tiles = rect.split_into_tiles(PIXEL_TILE_SIZE);
                        let mut upload_ok = true;
                        for tile in tiles {
                            canvas.composite_viewport_rgba_rect_with_scratches(
                                tile,
                                &scene.palette,
                                &mut self.scratch_pixel_rgba,
                                &mut self.scratch_onion_rgba,
                                &mut self.scratch_onion_accum,
                            );
                            if let Err(err) = self.pixel_pass.upload_canvas_region(
                                queue,
                                tile.x,
                                tile.y,
                                tile.width,
                                tile.height,
                                &self.scratch_pixel_rgba,
                            ) {
                                tracing::warn!(
                                    error = %err,
                                    "Skipping partial pixel tile GPU upload"
                                );
                                upload_ok = false;
                                break;
                            }
                        }
                        if upload_ok {
                            self.has_active_pixel_canvas = true;
                            self.pixel_partial_upload_count =
                                self.pixel_partial_upload_count.saturating_add(1);
                            self.last_pixel_upload_state = Some(cur_state);
                            self.last_pixel_dirty_seq = canvas.dirty_seq();
                            self.geometry_sync_generation =
                                self.geometry_sync_generation.saturating_add(1);
                        } else {
                            self.has_active_pixel_canvas = false;
                            self.last_pixel_upload_state = None;
                            self.geometry_sync_generation =
                                self.geometry_sync_generation.saturating_add(1);
                        }
                    }
                    PixelDirtyQuery::Rect(_) | PixelDirtyQuery::Full => {
                        canvas.composite_viewport_rgba_with_scratches(
                            &scene.palette,
                            &mut self.scratch_pixel_rgba,
                            &mut self.scratch_onion_rgba,
                            &mut self.scratch_onion_accum,
                        );
                        if self.scratch_pixel_rgba.capacity() > SHRINK_THRESHOLD_BYTES
                            && self.scratch_pixel_rgba.len().saturating_mul(4)
                                < self.scratch_pixel_rgba.capacity()
                        {
                            self.scratch_pixel_rgba.shrink_to_fit();
                        }
                        for buf in [&mut self.scratch_onion_rgba, &mut self.scratch_onion_accum] {
                            if !canvas.onion_skin && buf.capacity() > SHRINK_THRESHOLD_BYTES {
                                buf.clear();
                                buf.shrink_to_fit();
                            } else if buf.capacity() > SHRINK_THRESHOLD_BYTES
                                && buf.len().saturating_mul(4) < buf.capacity()
                            {
                                buf.shrink_to_fit();
                            }
                        }
                        match self.pixel_pass.upload_canvas(
                            device,
                            queue,
                            canvas.width,
                            canvas.height,
                            &self.scratch_pixel_rgba,
                        ) {
                            Ok(()) => {
                                self.has_active_pixel_canvas = true;
                                self.pixel_full_upload_count =
                                    self.pixel_full_upload_count.saturating_add(1);
                                self.last_pixel_upload_state = Some(cur_state);
                                self.last_pixel_dirty_seq = canvas.dirty_seq();
                                self.geometry_sync_generation =
                                    self.geometry_sync_generation.saturating_add(1);
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "Skipping pixel canvas GPU upload");
                                self.has_active_pixel_canvas = false;
                                self.last_pixel_upload_state = None;
                                self.geometry_sync_generation =
                                    self.geometry_sync_generation.saturating_add(1);
                            }
                        }
                    }
                }
            } else {
                self.has_active_pixel_canvas = false;
                self.last_pixel_upload_state = None;
                self.last_pixel_dirty_seq = 0;
                self.geometry_sync_generation = self.geometry_sync_generation.saturating_add(1);
                for buf in [
                    &mut self.scratch_pixel_rgba,
                    &mut self.scratch_onion_rgba,
                    &mut self.scratch_onion_accum,
                ] {
                    if buf.capacity() > SHRINK_THRESHOLD_BYTES {
                        buf.clear();
                        buf.shrink_to_fit();
                    }
                }
            }
            self.last_pixel_cache_key = Some(pixel_key);
        }
        // Mode-gated & generation-isolated 3D sync (§5.2 B.2):
        // - Skips 3D meshing while editing in 2D Pixel mode (`A3`).
        // - Skips 3D geometry sync in O(1) when only `studio/config` (fog/clay/view-range),
        //   environment, lighting, or post-process settings changed (`geometry_gen` & `transform_gen`
        //   unchanged and no pending budgeted ref uploads).
        if !geometry_sync_needed || is_pixel_mode {
            if !is_pixel_mode && self.pending_gpu_ref_rebuilds == 0 {
                self.last_uploaded_revision = scene.revision;
            }
            let report = SyncBudgetReport {
                uploaded_refs: 0,
                pending_refs: self.pending_gpu_ref_rebuilds,
                parallel_meshed_chunks: 0,
                parallel_triangulated_meshes: 0,
            };
            self.last_sync_report = report;
            return report;
        }
        self.geometry_sync_count = self.geometry_sync_count.saturating_add(1);
        if self.last_uploaded_scene_uid != scene.scene_uid() {
            self.cached_voxel_chunks.clear();
            self.cached_lowpoly_nodes.clear();
            self.cached_pixel_3d_textures.clear();
            self.live_group_world_bounds.clear();
            self.pending_gpu_ref_rebuilds = 0;
            self.mesh_pass.clear_group_arenas();
            self.skinning_pool.retain_ids(&HashSet::new());
        }
        self.last_uploaded_scene_uid = scene.scene_uid();
        self.last_uploaded_shading_mode = scene.shading_mode;
        self.last_uploaded_view_renderer_active = scene.view_renderer.active;
        self.last_playback_time_bits = playback_time_bits;
        self.mesh_pass.upload_palette(queue, &scene.palette);

        let skin_solver = scene
            .character_rig
            .as_ref()
            .and_then(|r| tessel_core::AutoSkinSolver::from_rig(r, 1.0));
        let skin_mats = skin_solver
            .as_ref()
            .zip(scene.character_rig.as_ref())
            .map(|(solver, rig)| solver.skin_matrices(rig));
        if let Some(mats) = skin_mats.as_deref() {
            self.skinning_pool.upload_bone_matrices(device, queue, mats);
        }
        let rig_skin_config_hash = hash_rig_skin_config(scene.character_rig.as_ref());
        let palette_trans_hash = hash_palette_transmission(&scene.palette);
        let need_outline_normals = scene.shading_mode == ViewportShadingMode::NprSumie;
        let mut live_skin_ids: HashSet<u64> = HashSet::new();

        let is_visible = |node_id: tessel_core::NodeId| -> bool {
            let mut curr = Some(node_id);
            let mut visited = 0usize;
            while let Some(nid) = curr {
                if visited >= tessel_core::MAX_NODE_HIERARCHY_DEPTH {
                    break;
                }
                visited += 1;
                let vis = scene
                    .effective_node_visibility_override(nid)
                    .unwrap_or_else(|| scene.nodes.get(&nid).map(|n| n.visible).unwrap_or(true));
                if !vis {
                    return false;
                }
                curr = scene.nodes.get(&nid).and_then(|n| n.parent);
            }
            true
        };
        let rig_pose_mats = scene
            .character_rig
            .as_ref()
            .filter(|r| !r.node_parent_overrides.is_empty())
            .map(|r| (r.world_pose_matrices(), r.world_rest_matrices()));
        let cached_world_table = rig_pose_mats
            .is_none()
            .then(|| scene.cached_world_matrices());
        let effective_node_world = |node_id: tessel_core::NodeId| -> (glam::Mat4, bool) {
            if let Some(table) = cached_world_table {
                return (table.matrix_or_identity(node_id), false);
            }
            let Some((world_mats, rest_mats)) = &rig_pose_mats else {
                return (scene.node_world_matrix(node_id), false);
            };
            let Some(rig) = scene.character_rig.as_ref() else {
                return (scene.node_world_matrix(node_id), false);
            };
            let mut chain = Vec::new();
            let mut curr = Some(node_id);
            while let Some(nid) = curr {
                if chain.len() >= tessel_core::MAX_NODE_HIERARCHY_DEPTH || chain.contains(&nid) {
                    break;
                }
                let Some(node) = scene.nodes.get(&nid) else {
                    break;
                };
                chain.push(nid);
                curr = node.parent;
            }
            let mut mat = glam::Mat4::IDENTITY;
            let mut overridden = false;
            for nid in chain.into_iter().rev() {
                if let Some(&ps_key) = rig.node_parent_overrides.get(&nid) {
                    let base_mat = scene.node_world_matrix(nid);
                    mat = tessel_core::CharacterRig::compute_node_override_matrix(
                        ps_key, base_mat, world_mats, rest_mats,
                    );
                    overridden = true;
                } else if let Some(node) = scene.nodes.get(&nid) {
                    let mut tr = node.transform;
                    if let Some(delta) = rig.node_transform_overrides.get(&nid) {
                        tr.translation += delta.translation;
                        tr.rotation =
                            tessel_core::safe_quat_normalize(tr.rotation * delta.rotation);
                        tr.scale *= delta.scale;
                    }
                    mat *= glam::Mat4::from_scale_rotation_translation(
                        tr.scale,
                        tessel_core::safe_quat_normalize(tr.rotation),
                        tr.translation,
                    );
                }
            }
            (mat, overridden)
        };

        self.scratch_model_matrices.clear();
        self.scratch_instances.clear();
        // Reserve slot 0 as the shared identity transform for world-baked static draw-call batches (`C2f`).
        let identity_model_index = 0u32;
        self.scratch_model_matrices.push(GpuModelMatrix::default());
        let identity_instance_start = 0u32;
        self.scratch_instances
            .push(InstanceRaw::identity_with_model(
                identity_model_index,
                [1.0, 1.0, 1.0, 1.0],
            ));

        struct ArenaVoxelEntry {
            node_id: NodeId,
            chunks: Vec<ChunkCoord>,
            node_mat: glam::Mat4,
            is_static_batchable: bool,
            instance_start: u32,
            instance_count: u32,
            double_sided: bool,
            cast_shadow: bool,
            clay_tint: [u8; 4],
            structural_flags: u32,
        }
        struct ArenaLowPolyEntry {
            leader_node_id: NodeId,
            node_mat: glam::Mat4,
            is_static_batchable: bool,
            instance_start: u32,
            instance_count: u32,
            double_sided: bool,
            material_double_sided: bool,
            cast_shadow: bool,
            clay_tint: [u8; 4],
            structural_flags: u32,
        }
        #[derive(Default)]
        struct GroupArenaPlan {
            voxel_nodes: Vec<ArenaVoxelEntry>,
            palette_meshes: Vec<ArenaLowPolyEntry>,
        }

        let mut arena_plans: BTreeMap<GroupArenaKey, GroupArenaPlan> = BTreeMap::new();
        let mut group_world_bounds: BTreeMap<GroupArenaKey, ([f32; 3], [f32; 3])> = BTreeMap::new();
        let mut custom_items = Vec::new();
        let mut scene_bounds = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        let mut live_voxel_chunks: HashSet<(NodeId, ChunkCoord)> = HashSet::new();
        let mut live_lowpoly_nodes: HashSet<NodeId> = HashSet::new();

        // Phase 1 (Voxels): scan chunks, record transforms, and collect cache-miss chunks for
        // parallel Rayon greedy meshing (`O7`).
        struct VoxelNodeSyncInfo<'a> {
            node_id: NodeId,
            vol: &'a tessel_core::VoxelVolume,
            node_mat: glam::Mat4,
            normal_mat: glam::Mat4,
            rest_node_mat: glam::Mat4,
            gpu_model_mat: glam::Mat4,
            is_skinned: bool,
            flipped_winding: bool,
            voxel_inst_start: u32,
            needs_opaque_custom: bool,
            node_ov: tessel_core::NodeMaterialOverride,
            arena_key: GroupArenaKey,
            clay_tint: [u8; 4],
            structural_flags: u32,
            group_cast_shadow: bool,
            chunks: Vec<(ChunkCoord, u64, u64, u64, u64)>,
        }
        struct DirtyVoxelTask {
            node_idx: usize,
            cc: ChunkCoord,
            chunk_fp: u64,
            draw_id: u64,
            opaque_custom_draw_id: u64,
            custom_mat_fp: u64,
        }
        struct BuiltVoxelChunk {
            node_idx: usize,
            cc: ChunkCoord,
            chunk_fp: u64,
            draw_id: u64,
            opaque_custom_draw_id: u64,
            custom_mat_fp: u64,
            opaque_verts: Vec<StudioVertex3D>,
            opaque_rest_skin: Vec<GpuRestSkinVertex>,
            opaque_indices: Vec<u32>,
            trans_verts: Vec<StudioVertex3D>,
            trans_rest_skin: Vec<GpuRestSkinVertex>,
            trans_indices: Vec<u32>,
            used_bones: Vec<u16>,
            cbounds: ([f32; 3], [f32; 3]),
            local_translucent_centroid: [f32; 3],
        }

        let mut voxel_nodes_info: Vec<VoxelNodeSyncInfo<'_>> = Vec::new();
        let mut dirty_voxel_tasks: Vec<DirtyVoxelTask> = Vec::new();

        for (node_id, vol) in &scene.voxel_volumes {
            let visible = is_visible(*node_id);
            if !visible || vol.is_empty() {
                continue;
            }
            let (node_mat, has_parent_override) = effective_node_world(*node_id);
            let skip_skin = has_parent_override
                || !scene.character_rig.as_ref().is_some_and(|r| {
                    r.should_skin_node_with_kind(*node_id, tessel_core::NodeKind::VoxelVolume)
                });
            let is_skinned = !skip_skin && skin_solver.is_some();
            let normal_mat = if is_skinned && node_mat.determinant().abs() > 1e-8 {
                node_mat.inverse().transpose()
            } else {
                glam::Mat4::IDENTITY
            };
            let rest_node_mat = if is_skinned {
                scene.node_rest_world_matrix(*node_id)
            } else {
                glam::Mat4::IDENTITY
            };
            // Rest-pose skin fingerprint (`AR3.1`): excludes animated bone matrices & `node_mat`
            // so GPU compute skinning deforms rest vertices with zero CPU re-meshing or re-upload.
            let node_rest_skin_fp = if !is_skinned {
                0
            } else {
                fnv1a_u64(
                    rig_skin_config_hash,
                    hash_node_skin_binding(scene.character_rig.as_ref(), *node_id),
                )
            };

            let node_ov = scene
                .node_material_overrides
                .get(node_id)
                .copied()
                .unwrap_or_default();
            let needs_opaque_custom =
                is_skinned || node_ov.roughness_offset.abs() > 1e-5 || node_ov.has_c2b_shading();
            let (arena_key, clay_tint, structural_flags, group_cast_shadow) =
                resolve_node_group_meta(scene, *node_id, CLAY_TINT_VOXEL, STRUCTURAL_FLAG_VOXEL);

            // Local-space geometry fingerprint (`O2`, `AR3.1`): excludes `node_mat` and animated bone
            // poses so transforms & skeletal animation skip chunk re-meshing and VRAM vertex re-upload.
            let mut base_fp = 0xcbf2_9ce4_8422_2325u64;
            base_fp = fnv1a_u64(base_fp, palette_trans_hash);
            base_fp = fnv1a_f32(base_fp, scene.unit_scale);
            base_fp = fnv1a_step(base_fp, u8::from(needs_opaque_custom));
            base_fp = fnv1a_step(base_fp, u8::from(need_outline_normals));
            base_fp = fnv1a_step(base_fp, u8::from(is_skinned));
            if is_skinned {
                base_fp = fnv1a_u64(base_fp, node_rest_skin_fp);
                base_fp = hash_mat4(base_fp, &rest_node_mat);
            }

            let gpu_model_mat = if is_skinned {
                glam::Mat4::IDENTITY
            } else {
                node_mat
            };
            let flipped_winding = gpu_model_mat.determinant() < 0.0;
            let model_index = self.scratch_model_matrices.len() as u32;
            self.scratch_model_matrices
                .push(GpuModelMatrix::from_mat4(gpu_model_mat));
            let voxel_inst_start = self.scratch_instances.len() as u32;
            let voxel_tint = [
                node_ov.color_tint[0],
                node_ov.color_tint[1],
                node_ov.color_tint[2],
                1.0,
            ];
            self.scratch_instances
                .push(InstanceRaw::identity_with_model(model_index, voxel_tint));

            let node_idx = voxel_nodes_info.len();
            let mut chunk_meta = Vec::with_capacity(vol.chunks().len());
            for &cc in vol.chunks().keys() {
                let chunk_key = (*node_id, cc);
                live_voxel_chunks.insert(chunk_key);
                let chunk_fp = fnv1a_u64(base_fp, vol.chunk_version(cc));
                let draw_id = make_chunk_draw_id(*node_id, cc);
                let opaque_custom_draw_id = draw_id ^ (1u64 << 62);
                let custom_mat_fp = hash_node_override_c2b(
                    fnv1a_u64(
                        fnv1a_step(chunk_fp, u8::from(group_cast_shadow)),
                        u64::from(u32::from_le_bytes(clay_tint))
                            ^ (u64::from(structural_flags) << 32),
                    ),
                    node_ov,
                );
                let cache_hit = self.cached_voxel_chunks.get(&chunk_key).is_some_and(|c| {
                    c.fingerprint == chunk_fp
                        && (!c.has_translucent
                            || (self.mesh_pass.has_custom_mesh(draw_id, custom_mat_fp)
                                && (!is_skinned
                                    || self
                                        .skinning_pool
                                        .has_mesh_with_fingerprint(draw_id, chunk_fp))))
                        && if is_skinned {
                            !c.has_opaque_custom
                                || (self
                                    .mesh_pass
                                    .has_custom_mesh(opaque_custom_draw_id, custom_mat_fp)
                                    && self
                                        .skinning_pool
                                        .has_mesh_with_fingerprint(opaque_custom_draw_id, chunk_fp))
                        } else {
                            !needs_opaque_custom
                                || !c.opaque_vertices.is_empty()
                                || self
                                    .mesh_pass
                                    .has_custom_mesh(opaque_custom_draw_id, custom_mat_fp)
                        }
                });
                if !cache_hit {
                    dirty_voxel_tasks.push(DirtyVoxelTask {
                        node_idx,
                        cc,
                        chunk_fp,
                        draw_id,
                        opaque_custom_draw_id,
                        custom_mat_fp,
                    });
                }
                chunk_meta.push((cc, chunk_fp, draw_id, opaque_custom_draw_id, custom_mat_fp));
            }
            voxel_nodes_info.push(VoxelNodeSyncInfo {
                node_id: *node_id,
                vol,
                node_mat,
                normal_mat,
                rest_node_mat,
                gpu_model_mat,
                is_skinned,
                flipped_winding,
                voxel_inst_start,
                needs_opaque_custom,
                node_ov,
                arena_key,
                clay_tint,
                structural_flags,
                group_cast_shadow,
                chunks: chunk_meta,
            });
        }

        // Phase 2 (Voxels): mesh dirty chunks in parallel via Rayon when >= 2 chunks are dirty (`O7`).
        let run_voxel_task = |task: &DirtyVoxelTask| -> BuiltVoxelChunk {
            let info = &voxel_nodes_info[task.node_idx];
            let split =
                greedy_mesh_chunk_split(info.vol, task.cc, &scene.palette, scene.unit_scale);
            let mut cbounds = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            let mut used_bones: Vec<u16> = Vec::new();
            let (
                opaque_verts,
                opaque_rest_skin,
                trans_verts,
                trans_rest_skin,
                local_translucent_centroid,
            ) = if info.is_skinned {
                let pack_rest = |verts: Vec<tessel_core::VoxelVertex>,
                                 bones: &mut Vec<u16>,
                                 bounds: &mut ([f32; 3], [f32; 3])|
                 -> (Vec<GpuRestSkinVertex>, [f32; 3]) {
                    let mut out = Vec::with_capacity(verts.len());
                    let mut sum = glam::Vec3::ZERO;
                    for v in &verts {
                        for axis in 0..3 {
                            bounds.0[axis] = bounds.0[axis].min(v.position[axis]);
                            bounds.1[axis] = bounds.1[axis].max(v.position[axis]);
                        }
                        sum += glam::Vec3::from_array(v.position);
                        let u = (f32::from(v.palette_index.get()) + 0.5) / 256.0;
                        let skin_w = if let Some(solver) = &skin_solver {
                            let rest_wp = info
                                .rest_node_mat
                                .transform_point3(glam::Vec3::from_array(v.position));
                            solver.weights_for_vertex(Some(info.node_id), rest_wp)
                        } else {
                            tessel_core::VertexSkinWeights {
                                joints: [0; 4],
                                weights: [0.0; 4],
                            }
                        };
                        for (j, w) in skin_w.joints.iter().zip(skin_w.weights.iter()) {
                            if *w > 1e-6 && !bones.contains(j) {
                                bones.push(*j);
                            }
                        }
                        out.push(GpuRestSkinVertex::new(
                            v.position,
                            v.normal,
                            [u, 0.5],
                            v.ao,
                            [1.0, 0.0, 0.0, 1.0],
                            v.normal,
                            [0.0, 0.0],
                            [1.0, 1.0, 1.0, 1.0],
                            skin_w,
                        ));
                    }
                    if need_outline_normals {
                        fill_smooth_outline_normals_rest_skin(&mut out);
                    }
                    let centroid = if verts.is_empty() {
                        [0.0, 0.0, 0.0]
                    } else {
                        (sum / verts.len() as f32).to_array()
                    };
                    (out, centroid)
                };
                let (op_rest, _) = pack_rest(split.opaque.vertices, &mut used_bones, &mut cbounds);
                let (tr_rest, tr_cent) =
                    pack_rest(split.translucent.vertices, &mut used_bones, &mut cbounds);
                used_bones.sort_unstable();
                (Vec::new(), op_rest, Vec::new(), tr_rest, tr_cent)
            } else {
                let pack_vert = |v: tessel_core::VoxelVertex| -> StudioVertex3D {
                    let u = (f32::from(v.palette_index.get()) + 0.5) / 256.0;
                    StudioVertex3D::new(
                        v.position,
                        v.normal,
                        [u, 0.5],
                        v.ao,
                        [1.0, 0.0, 0.0, 1.0],
                        v.normal,
                        [0.0, 0.0],
                        [1.0, 1.0, 1.0, 1.0],
                    )
                };
                let op_v: Vec<StudioVertex3D> =
                    split.opaque.vertices.into_iter().map(&pack_vert).collect();
                let tr_v: Vec<StudioVertex3D> = split
                    .translucent
                    .vertices
                    .into_iter()
                    .map(&pack_vert)
                    .collect();
                cbounds = compute_bounds_of(&op_v);
                merge_bounds(&mut cbounds, compute_bounds_of(&tr_v));
                let tr_cent = compute_centroid_of(&tr_v);
                (op_v, Vec::new(), tr_v, Vec::new(), tr_cent)
            };
            BuiltVoxelChunk {
                node_idx: task.node_idx,
                cc: task.cc,
                chunk_fp: task.chunk_fp,
                draw_id: task.draw_id,
                opaque_custom_draw_id: task.opaque_custom_draw_id,
                custom_mat_fp: task.custom_mat_fp,
                opaque_verts,
                opaque_rest_skin,
                opaque_indices: split.opaque.indices,
                trans_verts,
                trans_rest_skin,
                trans_indices: split.translucent.indices,
                used_bones,
                cbounds,
                local_translucent_centroid,
            }
        };

        let parallel_meshed_chunks = if dirty_voxel_tasks.len() >= 2 {
            dirty_voxel_tasks.len()
        } else {
            0
        };
        let built_voxel_chunks: Vec<BuiltVoxelChunk> = if dirty_voxel_tasks.len() >= 2 {
            dirty_voxel_tasks.par_iter().map(run_voxel_task).collect()
        } else {
            dirty_voxel_tasks.iter().map(run_voxel_task).collect()
        };

        // Phase 3 (Voxels): commit built chunks into cache and populate custom draws & arena plans.
        let mut newly_built_voxel_keys: HashSet<(NodeId, ChunkCoord)> =
            HashSet::with_capacity(built_voxel_chunks.len());
        let skin_mats_slice = skin_mats.as_deref().unwrap_or(&[]);
        for built in built_voxel_chunks {
            self.voxel_chunk_rebuild_count = self.voxel_chunk_rebuild_count.saturating_add(1);
            let info = &voxel_nodes_info[built.node_idx];
            let chunk_key = (info.node_id, built.cc);
            newly_built_voxel_keys.insert(chunk_key);
            let world_cbounds = if info.is_skinned {
                compute_skinned_world_aabb(
                    built.cbounds,
                    info.node_mat,
                    &built.used_bones,
                    skin_mats_slice,
                )
            } else {
                transform_aabb(info.gpu_model_mat, built.cbounds)
            };
            let has_translucent = if info.is_skinned {
                !built.trans_rest_skin.is_empty() && !built.trans_indices.is_empty()
            } else {
                !built.trans_verts.is_empty() && !built.trans_indices.is_empty()
            };
            if has_translucent {
                let prealloc = if info.is_skinned {
                    live_skin_ids.insert(built.draw_id);
                    self.skinning_pool.upsert_mesh(
                        device,
                        queue,
                        built.draw_id,
                        built.chunk_fp,
                        Some(&built.trans_rest_skin),
                        info.node_mat,
                        info.normal_mat,
                        CLAY_TINT_TRANSPARENT,
                        info.structural_flags | STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
                    )
                } else {
                    None
                };
                let world_centroid = if info.is_skinned {
                    [
                        (world_cbounds.0[0] + world_cbounds.1[0]) * 0.5,
                        (world_cbounds.0[1] + world_cbounds.1[1]) * 0.5,
                        (world_cbounds.0[2] + world_cbounds.1[2]) * 0.5,
                    ]
                } else {
                    info.gpu_model_mat
                        .transform_point3(glam::Vec3::from_array(built.local_translucent_centroid))
                        .to_array()
                };
                custom_items.push(crate::mesh_pass::CustomMeshUpload {
                    cache_id: built.draw_id,
                    cache_fingerprint: built.custom_mat_fp,
                    arena_key: info.arena_key.clone(),
                    world_aabb: world_cbounds,
                    texture: None,
                    normal_map: None,
                    ao_map: None,
                    lightmap: None,
                    matcap_map: None,
                    face_sdf_map: None,
                    hatching_ramp_map: None,
                    material: tessel_core::MeshMaterial {
                        cast_shadow: info.group_cast_shadow,
                        ..tessel_core::MeshMaterial::default()
                    },
                    node_override: voxel_custom_node_override(info.node_ov),
                    force_palette_lut: true,
                    pixel_art_nearest: false,
                    instance_start: info.voxel_inst_start,
                    instance_count: 1,
                    world_centroid,
                    flipped_winding: info.flipped_winding,
                    structural_tint: CLAY_TINT_TRANSPARENT,
                    structural_flags: info.structural_flags | STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
                    preallocated_buffers: prealloc,
                    vertices: built.trans_verts,
                    indices: built.trans_indices,
                });
            }
            let has_opaque = if info.is_skinned {
                !built.opaque_rest_skin.is_empty() && !built.opaque_indices.is_empty()
            } else {
                !built.opaque_verts.is_empty() && !built.opaque_indices.is_empty()
            };
            let has_opaque_custom = info.needs_opaque_custom && has_opaque;
            let (stored_opaque_verts, stored_opaque_indices) = if has_opaque_custom {
                let prealloc = if info.is_skinned {
                    live_skin_ids.insert(built.opaque_custom_draw_id);
                    self.skinning_pool.upsert_mesh(
                        device,
                        queue,
                        built.opaque_custom_draw_id,
                        built.chunk_fp,
                        Some(&built.opaque_rest_skin),
                        info.node_mat,
                        info.normal_mat,
                        info.clay_tint,
                        info.structural_flags,
                    )
                } else {
                    None
                };
                let opaque_centroid = if info.is_skinned {
                    [
                        (world_cbounds.0[0] + world_cbounds.1[0]) * 0.5,
                        (world_cbounds.0[1] + world_cbounds.1[1]) * 0.5,
                        (world_cbounds.0[2] + world_cbounds.1[2]) * 0.5,
                    ]
                } else {
                    info.gpu_model_mat
                        .transform_point3(glam::Vec3::from_array(compute_centroid_of(
                            &built.opaque_verts,
                        )))
                        .to_array()
                };
                custom_items.push(crate::mesh_pass::CustomMeshUpload {
                    cache_id: built.opaque_custom_draw_id,
                    cache_fingerprint: built.custom_mat_fp,
                    arena_key: info.arena_key.clone(),
                    world_aabb: world_cbounds,
                    texture: None,
                    normal_map: None,
                    ao_map: None,
                    lightmap: None,
                    matcap_map: None,
                    face_sdf_map: None,
                    hatching_ramp_map: None,
                    material: tessel_core::MeshMaterial {
                        cast_shadow: info.group_cast_shadow,
                        ..tessel_core::MeshMaterial::default()
                    },
                    node_override: voxel_custom_node_override(info.node_ov),
                    force_palette_lut: false,
                    pixel_art_nearest: false,
                    instance_start: info.voxel_inst_start,
                    instance_count: 1,
                    world_centroid: opaque_centroid,
                    flipped_winding: info.flipped_winding,
                    structural_tint: info.clay_tint,
                    structural_flags: info.structural_flags,
                    preallocated_buffers: prealloc,
                    vertices: built.opaque_verts,
                    indices: built.opaque_indices,
                });
                (Vec::new(), Vec::new())
            } else {
                (built.opaque_verts, built.opaque_indices)
            };
            self.cached_voxel_chunks.insert(
                chunk_key,
                CachedVoxelChunk {
                    fingerprint: built.chunk_fp,
                    opaque_vertices: stored_opaque_verts,
                    opaque_indices: stored_opaque_indices,
                    has_translucent,
                    has_opaque_custom,
                    used_bones: built.used_bones,
                    local_bounds: built.cbounds,
                    local_translucent_centroid: built.local_translucent_centroid,
                },
            );
        }

        for info in &voxel_nodes_info {
            let mut node_arena_chunks: Vec<ChunkCoord> = Vec::new();
            for &(cc, chunk_fp, draw_id, opaque_custom_draw_id, custom_mat_fp) in &info.chunks {
                let chunk_key = (info.node_id, cc);
                if let Some(cached) = self.cached_voxel_chunks.get(&chunk_key) {
                    let world_cbounds = if info.is_skinned {
                        compute_skinned_world_aabb(
                            cached.local_bounds,
                            info.node_mat,
                            &cached.used_bones,
                            skin_mats_slice,
                        )
                    } else {
                        transform_aabb(info.gpu_model_mat, cached.local_bounds)
                    };
                    if !newly_built_voxel_keys.contains(&chunk_key) {
                        if cached.has_translucent {
                            let prealloc = if info.is_skinned {
                                live_skin_ids.insert(draw_id);
                                self.skinning_pool.upsert_mesh(
                                    device,
                                    queue,
                                    draw_id,
                                    chunk_fp,
                                    None,
                                    info.node_mat,
                                    info.normal_mat,
                                    CLAY_TINT_TRANSPARENT,
                                    info.structural_flags | STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
                                )
                            } else {
                                None
                            };
                            let world_centroid = if info.is_skinned {
                                [
                                    (world_cbounds.0[0] + world_cbounds.1[0]) * 0.5,
                                    (world_cbounds.0[1] + world_cbounds.1[1]) * 0.5,
                                    (world_cbounds.0[2] + world_cbounds.1[2]) * 0.5,
                                ]
                            } else {
                                info.gpu_model_mat
                                    .transform_point3(glam::Vec3::from_array(
                                        cached.local_translucent_centroid,
                                    ))
                                    .to_array()
                            };
                            custom_items.push(crate::mesh_pass::CustomMeshUpload {
                                cache_id: draw_id,
                                cache_fingerprint: custom_mat_fp,
                                arena_key: info.arena_key.clone(),
                                world_aabb: world_cbounds,
                                texture: None,
                                normal_map: None,
                                ao_map: None,
                                lightmap: None,
                                matcap_map: None,
                                face_sdf_map: None,
                                hatching_ramp_map: None,
                                material: tessel_core::MeshMaterial {
                                    cast_shadow: info.group_cast_shadow,
                                    ..tessel_core::MeshMaterial::default()
                                },
                                node_override: voxel_custom_node_override(info.node_ov),
                                force_palette_lut: true,
                                pixel_art_nearest: false,
                                instance_start: info.voxel_inst_start,
                                instance_count: 1,
                                world_centroid,
                                flipped_winding: info.flipped_winding,
                                structural_tint: CLAY_TINT_TRANSPARENT,
                                structural_flags: info.structural_flags
                                    | STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
                                preallocated_buffers: prealloc,
                                vertices: Vec::new(),
                                indices: Vec::new(),
                            });
                        }
                        if cached.has_opaque_custom {
                            let prealloc = if info.is_skinned {
                                live_skin_ids.insert(opaque_custom_draw_id);
                                self.skinning_pool.upsert_mesh(
                                    device,
                                    queue,
                                    opaque_custom_draw_id,
                                    chunk_fp,
                                    None,
                                    info.node_mat,
                                    info.normal_mat,
                                    info.clay_tint,
                                    info.structural_flags,
                                )
                            } else {
                                None
                            };
                            let world_centroid = if info.is_skinned {
                                [
                                    (world_cbounds.0[0] + world_cbounds.1[0]) * 0.5,
                                    (world_cbounds.0[1] + world_cbounds.1[1]) * 0.5,
                                    (world_cbounds.0[2] + world_cbounds.1[2]) * 0.5,
                                ]
                            } else {
                                let local_mid = [
                                    (cached.local_bounds.0[0] + cached.local_bounds.1[0]) * 0.5,
                                    (cached.local_bounds.0[1] + cached.local_bounds.1[1]) * 0.5,
                                    (cached.local_bounds.0[2] + cached.local_bounds.1[2]) * 0.5,
                                ];
                                info.gpu_model_mat
                                    .transform_point3(glam::Vec3::from_array(local_mid))
                                    .to_array()
                            };
                            custom_items.push(crate::mesh_pass::CustomMeshUpload {
                                cache_id: opaque_custom_draw_id,
                                cache_fingerprint: custom_mat_fp,
                                arena_key: info.arena_key.clone(),
                                world_aabb: world_cbounds,
                                texture: None,
                                normal_map: None,
                                ao_map: None,
                                lightmap: None,
                                matcap_map: None,
                                face_sdf_map: None,
                                hatching_ramp_map: None,
                                material: tessel_core::MeshMaterial {
                                    cast_shadow: info.group_cast_shadow,
                                    ..tessel_core::MeshMaterial::default()
                                },
                                node_override: voxel_custom_node_override(info.node_ov),
                                force_palette_lut: false,
                                pixel_art_nearest: false,
                                instance_start: info.voxel_inst_start,
                                instance_count: 1,
                                world_centroid,
                                flipped_winding: info.flipped_winding,
                                structural_tint: info.clay_tint,
                                structural_flags: info.structural_flags,
                                preallocated_buffers: prealloc,
                                vertices: Vec::new(),
                                indices: Vec::new(),
                            });
                        }
                    }
                    if !cached.opaque_vertices.is_empty() && !cached.opaque_indices.is_empty() {
                        node_arena_chunks.push(cc);
                    }
                    merge_bounds(&mut scene_bounds, world_cbounds);
                    let gbounds = group_world_bounds
                        .entry(info.arena_key.clone())
                        .or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
                    merge_bounds(gbounds, world_cbounds);
                }
            }
            if !node_arena_chunks.is_empty() {
                let has_anim_override = scene.character_rig.as_ref().is_some_and(|r| {
                    r.node_transform_overrides.contains_key(&info.node_id)
                        || r.node_parent_overrides.contains_key(&info.node_id)
                });
                let voxel_static_batchable =
                    !info.is_skinned && !has_anim_override && info.node_ov.is_identity();
                arena_plans
                    .entry(info.arena_key.clone())
                    .or_default()
                    .voxel_nodes
                    .push(ArenaVoxelEntry {
                        node_id: info.node_id,
                        chunks: node_arena_chunks,
                        node_mat: info.gpu_model_mat,
                        is_static_batchable: voxel_static_batchable,
                        instance_start: info.voxel_inst_start,
                        instance_count: 1,
                        double_sided: info.flipped_winding,
                        cast_shadow: info.group_cast_shadow,
                        clay_tint: info.clay_tint,
                        structural_flags: info.structural_flags,
                    });
            }
        }
        self.cached_voxel_chunks
            .retain(|k, _| live_voxel_chunks.contains(k));

        // Hardware GPU Instancing (`B5`): group opaque unskinned low-poly nodes sharing identical
        // `Arc<LowPolyMesh>` + material/override state into single instanced draw calls, and fold
        // each node's `SceneState::mesh_instances` into contiguous `InstanceRaw` spans.
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        enum LowPolyInstanceGroupKey {
            PaletteShared {
                arena_key: GroupArenaKey,
                arc_ptr: usize,
                version: u64,
                morph_fp: u64,
                clay_tint: [u8; 4],
                structural_flags: u32,
                cast_shadow: bool,
            },
            CustomShared {
                arc_ptr: usize,
                version: u64,
                morph_fp: u64,
                node_ov_bits: [u32; 16],
                clay_tint: [u8; 4],
                structural_flags: u32,
                cast_shadow: bool,
            },
            Unique(NodeId),
        }

        struct LowPolyMember<'a> {
            node_id: NodeId,
            mesh: &'a std::sync::Arc<tessel_core::LowPolyMesh>,
            node_mat: glam::Mat4,
            rest_node_mat: glam::Mat4,
            is_skinned: bool,
            is_translucent: bool,
            has_anim_override: bool,
            node_rest_skin_fp: u64,
            morph_fp: u64,
            has_custom: bool,
            node_ov: tessel_core::NodeMaterialOverride,
            arena_key: GroupArenaKey,
            clay_tint: [u8; 4],
            structural_flags: u32,
            cast_shadow: bool,
        }

        let mut lp_group_map: HashMap<LowPolyInstanceGroupKey, usize> = HashMap::new();
        let mut lp_groups: Vec<Vec<LowPolyMember<'_>>> = Vec::new();

        for (node_id, mesh) in &scene.lowpoly_meshes {
            let visible = is_visible(*node_id);
            if !visible || mesh.faces.is_empty() {
                continue;
            }
            let (node_mat, has_parent_override) = effective_node_world(*node_id);
            let skip_skin = has_parent_override
                || !scene.character_rig.as_ref().is_some_and(|r| {
                    r.should_skin_node_with_kind(*node_id, tessel_core::NodeKind::LowPolyMesh)
                });
            let is_skinned = !skip_skin && skin_solver.is_some();
            let rest_node_mat = if is_skinned {
                scene.node_rest_world_matrix(*node_id)
            } else {
                glam::Mat4::IDENTITY
            };
            // Rest-pose skin fingerprint (`AR3.1`): excludes animated bone matrices so GPU compute
            // skinning animates without CPU vertex re-triangulation or vertex buffer re-upload.
            let node_rest_skin_fp = if !is_skinned {
                0
            } else {
                fnv1a_u64(
                    rig_skin_config_hash,
                    hash_node_skin_binding(scene.character_rig.as_ref(), *node_id),
                )
            };
            let morph_fp = hash_morph_weights(scene, *node_id, mesh);
            let node_ov = scene
                .node_material_overrides
                .get(node_id)
                .copied()
                .unwrap_or_default();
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
                    arc_ptr: std::sync::Arc::as_ptr(mesh) as usize,
                    version: mesh.version(),
                    morph_fp,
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
                    arc_ptr: std::sync::Arc::as_ptr(mesh) as usize,
                    version: mesh.version(),
                    morph_fp,
                    clay_tint,
                    structural_flags,
                    cast_shadow,
                }
            };

            let has_anim_override = has_parent_override
                || scene.character_rig.as_ref().is_some_and(|r| {
                    r.node_transform_overrides.contains_key(node_id)
                        || r.node_parent_overrides.contains_key(node_id)
                });
            let member = LowPolyMember {
                node_id: *node_id,
                mesh,
                node_mat,
                rest_node_mat,
                is_skinned,
                is_translucent,
                has_anim_override,
                node_rest_skin_fp,
                morph_fp,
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

        let mut prepared_lp_groups: Vec<PreparedLowPolyGroup<'_>> =
            Vec::with_capacity(lp_groups.len());
        let mut dirty_lp_indices: Vec<usize> = Vec::new();

        for group_members in lp_groups {
            let Some(leader) = group_members.first() else {
                continue;
            };
            let leader_id = leader.node_id;
            let mesh = leader.mesh;
            live_lowpoly_nodes.insert(leader_id);

            // Local-space geometry fingerprint (`O2`): unskinned meshes exclude `node_mat`.
            let mut local_geo_fp = 0xcbf2_9ce4_8422_2325u64;
            local_geo_fp = fnv1a_u64(local_geo_fp, mesh.version());
            local_geo_fp = fnv1a_step(local_geo_fp, u8::from(mesh.smooth_shading));
            local_geo_fp = match mesh.auto_smooth_angle_deg {
                Some(deg) => fnv1a_f32(fnv1a_step(local_geo_fp, 1), deg),
                None => fnv1a_step(local_geo_fp, 0),
            };
            local_geo_fp = fnv1a_u64(local_geo_fp, leader.morph_fp);
            local_geo_fp = hash_mesh_modifiers(local_geo_fp, &mesh.modifiers);
            local_geo_fp = fnv1a_step(local_geo_fp, u8::from(leader.has_custom));
            local_geo_fp = fnv1a_step(local_geo_fp, u8::from(need_outline_normals));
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

            // Emit contiguous GPU transforms + hardware instance records for all members
            // and all `SceneState::mesh_instances` offsets (`O2`, `B5`).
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
            let prep_idx = prepared_lp_groups.len();
            if !cache_hit {
                dirty_lp_indices.push(prep_idx);
            }
            prepared_lp_groups.push(PreparedLowPolyGroup {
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

        // Phase 2 (Low-Poly): triangulate dirty low-poly mesh groups in parallel via Rayon when >= 2 (`O7`).
        let run_lp_task = |&prep_idx: &usize| -> BuiltLowPolyGroup {
            let prep = &prepared_lp_groups[prep_idx];
            let leader = &prep.members[0];
            let leader_id = prep.leader_id;
            let mesh = leader.mesh;

            let morphed_mesh = {
                let has_active_morph = mesh.morphs.iter().any(|m| {
                    let w = scene
                        .effective_morph_weight(leader_id, &m.name)
                        .unwrap_or(m.default_weight);
                    w.abs() > 1e-5
                });
                if !has_active_morph {
                    None
                } else {
                    let mut deformed: tessel_core::LowPolyMesh = (**mesh).clone();
                    let has_normal_deltas = mesh.morphs.iter().any(|m| !m.normal_deltas.is_empty());
                    let computed_base_normals = if has_normal_deltas {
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
                                let (Some(&i1), Some(&i2)) =
                                    (face.vertices.get(fan), face.vertices.get(fan + 1))
                                else {
                                    continue;
                                };
                                let (Some(&p1), Some(&p2)) =
                                    (deformed.vertices.get(i1), deformed.vertices.get(i2))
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
                        Some(acc)
                    } else {
                        None
                    };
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
            };
            let morphed_or_base = morphed_mesh.as_ref().unwrap_or(mesh);
            // Live non-destructive modifier stack preview before `mesh_apply_modifiers` (`AR3.3`).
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

            let (verts, rest_skin_verts, used_bones, raw_bounds, local_centroid) =
                if leader.is_skinned {
                    let rest_out = build_lowpoly_rest_skin_vertices(
                        &tri,
                        active_mesh,
                        skin_base_mesh,
                        leader_id,
                        &leader.rest_node_mat,
                        skin_solver.as_ref(),
                        leader.has_custom,
                        need_outline_normals,
                    );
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
                    });
                    let rb = compute_bounds_of(&v);
                    let rc = compute_centroid_of(&v);
                    (v, Vec::new(), Vec::new(), rb, rc)
                };
            let local_bounds = match mesh.material.billboard_mode {
                tessel_core::BillboardMode::None => raw_bounds,
                tessel_core::BillboardMode::Cylindrical => {
                    let r_xz = raw_bounds.0[0]
                        .abs()
                        .max(raw_bounds.1[0].abs())
                        .max(raw_bounds.0[2].abs())
                        .max(raw_bounds.1[2].abs());
                    (
                        [-r_xz, raw_bounds.0[1], -r_xz],
                        [r_xz, raw_bounds.1[1], r_xz],
                    )
                }
                tessel_core::BillboardMode::Spherical => {
                    let r = raw_bounds
                        .0
                        .iter()
                        .chain(raw_bounds.1.iter())
                        .map(|v| v.abs())
                        .fold(0.0_f32, f32::max);
                    ([-r, -r, -r], [r, r, r])
                }
            };
            BuiltLowPolyGroup {
                prep_idx,
                verts,
                rest_skin_verts,
                used_bones,
                indices: tri.indices,
                local_bounds,
                local_centroid,
            }
        };

        let parallel_triangulated_meshes = if dirty_lp_indices.len() >= 2 {
            dirty_lp_indices.len()
        } else {
            0
        };
        let built_lp_groups: Vec<BuiltLowPolyGroup> = if dirty_lp_indices.len() >= 2 {
            dirty_lp_indices.par_iter().map(run_lp_task).collect()
        } else {
            dirty_lp_indices.iter().map(run_lp_task).collect()
        };

        let mut built_lp_map: HashMap<usize, BuiltLowPolyGroup> =
            HashMap::with_capacity(built_lp_groups.len());
        for built in built_lp_groups {
            self.lowpoly_node_rebuild_count = self.lowpoly_node_rebuild_count.saturating_add(1);
            built_lp_map.insert(built.prep_idx, built);
        }

        // Phase 3 (Low-Poly): commit caches, compute live per-group world AABBs, and collect
        // draws (grouping static opaque custom-material meshes into C2f static batches).
        let mut custom_static_buckets: BTreeMap<CustomStaticBatchKey, Vec<usize>> = BTreeMap::new();
        let mut static_batch_count = 0usize;
        let mut static_batched_mesh_count = 0usize;

        for (prep_idx, prep) in prepared_lp_groups.iter().enumerate() {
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
                let has_geo = if leader.is_skinned {
                    !built.rest_skin_verts.is_empty() && !built.indices.is_empty()
                } else {
                    !built.verts.is_empty() && !built.indices.is_empty()
                };
                let tex_set_fp = if leader.has_custom {
                    hash_mesh_texture_set(mesh)
                } else {
                    0
                };
                let use_custom_draw = leader.has_custom || leader.is_skinned;
                if use_custom_draw {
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
                                local_bounds: built.local_bounds,
                                local_centroid: built.local_centroid,
                            },
                        );
                    } else {
                        if has_geo {
                            let prealloc = if leader.is_skinned {
                                live_skin_ids.insert(prep.draw_id);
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
                            let mut draw_world_bounds =
                                ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                            for member in &prep.members {
                                let wb = if member.is_skinned {
                                    compute_skinned_world_aabb(
                                        built.local_bounds,
                                        member.node_mat,
                                        &built.used_bones,
                                        skin_mats_slice,
                                    )
                                } else {
                                    transform_aabb(member.node_mat, built.local_bounds)
                                };
                                merge_bounds(&mut draw_world_bounds, wb);
                                if !member.is_skinned {
                                    if let Some(extra_instances) =
                                        scene.mesh_instances.get(&member.node_id)
                                    {
                                        for tr in extra_instances {
                                            let inst_mat =
                                                glam::Mat4::from_scale_rotation_translation(
                                                    tr.scale,
                                                    tessel_core::safe_quat_normalize(tr.rotation),
                                                    tr.translation,
                                                );
                                            merge_bounds(
                                                &mut draw_world_bounds,
                                                transform_aabb(
                                                    member.node_mat * inst_mat,
                                                    built.local_bounds,
                                                ),
                                            );
                                        }
                                    }
                                }
                            }
                            let mut upload_mat = mesh.material;
                            upload_mat.cast_shadow = leader.cast_shadow;
                            let world_centroid = if leader.is_skinned {
                                [
                                    (draw_world_bounds.0[0] + draw_world_bounds.1[0]) * 0.5,
                                    (draw_world_bounds.0[1] + draw_world_bounds.1[1]) * 0.5,
                                    (draw_world_bounds.0[2] + draw_world_bounds.1[2]) * 0.5,
                                ]
                            } else {
                                leader
                                    .node_mat
                                    .transform_point3(glam::Vec3::from_array(built.local_centroid))
                                    .to_array()
                            };
                            custom_items.push(crate::mesh_pass::CustomMeshUpload {
                                cache_id: prep.draw_id,
                                cache_fingerprint: prep.custom_cache_fp,
                                arena_key: leader.arena_key.clone(),
                                world_aabb: draw_world_bounds,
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
                                preallocated_buffers: prealloc,
                                vertices: built.verts,
                                indices: built.indices,
                            });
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
                                local_bounds: built.local_bounds,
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
                            local_bounds: built.local_bounds,
                            local_centroid: built.local_centroid,
                        },
                    );
                }
                built.local_bounds
            } else if let Some(cached) = self.cached_lowpoly_nodes.get(&leader_id) {
                if !is_static_opaque_custom
                    && prep.cache_hit
                    && cached.is_custom
                    && cached.has_geometry
                {
                    let prealloc = if leader.is_skinned {
                        live_skin_ids.insert(prep.draw_id);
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
                    let mut draw_world_bounds = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                    for member in &prep.members {
                        let wb = if member.is_skinned {
                            compute_skinned_world_aabb(
                                cached.local_bounds,
                                member.node_mat,
                                &cached.used_bones,
                                skin_mats_slice,
                            )
                        } else {
                            transform_aabb(member.node_mat, cached.local_bounds)
                        };
                        merge_bounds(&mut draw_world_bounds, wb);
                        if !member.is_skinned {
                            if let Some(extra_instances) = scene.mesh_instances.get(&member.node_id)
                            {
                                for tr in extra_instances {
                                    let inst_mat = glam::Mat4::from_scale_rotation_translation(
                                        tr.scale,
                                        tessel_core::safe_quat_normalize(tr.rotation),
                                        tr.translation,
                                    );
                                    merge_bounds(
                                        &mut draw_world_bounds,
                                        transform_aabb(
                                            member.node_mat * inst_mat,
                                            cached.local_bounds,
                                        ),
                                    );
                                }
                            }
                        }
                    }
                    let world_centroid = if leader.is_skinned {
                        [
                            (draw_world_bounds.0[0] + draw_world_bounds.1[0]) * 0.5,
                            (draw_world_bounds.0[1] + draw_world_bounds.1[1]) * 0.5,
                            (draw_world_bounds.0[2] + draw_world_bounds.1[2]) * 0.5,
                        ]
                    } else {
                        leader
                            .node_mat
                            .transform_point3(glam::Vec3::from_array(cached.local_centroid))
                            .to_array()
                    };
                    let mut upload_mat = mesh.material;
                    upload_mat.cast_shadow = leader.cast_shadow;
                    custom_items.push(crate::mesh_pass::CustomMeshUpload {
                        cache_id: prep.draw_id,
                        cache_fingerprint: prep.custom_cache_fp,
                        arena_key: leader.arena_key.clone(),
                        world_aabb: draw_world_bounds,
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
                        preallocated_buffers: prealloc,
                        vertices: Vec::new(),
                        indices: Vec::new(),
                    });
                }
                cached.local_bounds
            } else {
                continue;
            };

            if let Some(cached) = self.cached_lowpoly_nodes.get(&leader_id) {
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
                        let mut draw_world_bounds = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                        for member in &prep.members {
                            merge_bounds(
                                &mut draw_world_bounds,
                                transform_aabb(member.node_mat, cached.local_bounds),
                            );
                            if let Some(extra_instances) = scene.mesh_instances.get(&member.node_id)
                            {
                                for tr in extra_instances {
                                    let inst_mat = glam::Mat4::from_scale_rotation_translation(
                                        tr.scale,
                                        tessel_core::safe_quat_normalize(tr.rotation),
                                        tr.translation,
                                    );
                                    merge_bounds(
                                        &mut draw_world_bounds,
                                        transform_aabb(
                                            member.node_mat * inst_mat,
                                            cached.local_bounds,
                                        ),
                                    );
                                }
                            }
                        }
                        let world_centroid = leader
                            .node_mat
                            .transform_point3(glam::Vec3::from_array(cached.local_centroid))
                            .to_array();
                        let mut upload_mat = mesh.material;
                        upload_mat.cast_shadow = leader.cast_shadow;
                        let gpu_hit = self
                            .mesh_pass
                            .has_custom_mesh(prep.draw_id, prep.custom_cache_fp);
                        custom_items.push(crate::mesh_pass::CustomMeshUpload {
                            cache_id: prep.draw_id,
                            cache_fingerprint: prep.custom_cache_fp,
                            arena_key: leader.arena_key.clone(),
                            world_aabb: draw_world_bounds,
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
                            preallocated_buffers: None,
                            vertices: if gpu_hit {
                                Vec::new()
                            } else {
                                cached.palette_vertices.clone()
                            },
                            indices: if gpu_hit {
                                Vec::new()
                            } else {
                                cached.palette_indices.clone()
                            },
                        });
                    }
                } else if !cached.is_custom && cached.has_geometry {
                    let is_static_batchable = !leader.is_skinned
                        && !leader.has_anim_override
                        && prep.inst_count == 1
                        && prep.members.len() == 1;
                    arena_plans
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
                            skin_mats_slice,
                        )
                    } else {
                        transform_aabb(member.node_mat, local_bounds)
                    };
                    merge_bounds(&mut scene_bounds, wb);
                    let gbounds = group_world_bounds
                        .entry(member.arena_key.clone())
                        .or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
                    merge_bounds(gbounds, wb);
                    if !member.is_skinned {
                        if let Some(extra_instances) = scene.mesh_instances.get(&member.node_id) {
                            for tr in extra_instances {
                                let inst_mat = glam::Mat4::from_scale_rotation_translation(
                                    tr.scale,
                                    tessel_core::safe_quat_normalize(tr.rotation),
                                    tr.translation,
                                );
                                let inst_wb =
                                    transform_aabb(member.node_mat * inst_mat, local_bounds);
                                merge_bounds(&mut scene_bounds, inst_wb);
                                merge_bounds(gbounds, inst_wb);
                            }
                        }
                    }
                }
            }
        }
        // Emit standalone or merged Static Draw-Call Batches (`C2f`) for opaque custom-material meshes.
        for (batch_key, prep_indices) in custom_static_buckets {
            if prep_indices.len() == 1 {
                let prep = &prepared_lp_groups[prep_indices[0]];
                let leader = &prep.members[0];
                let Some(cached) = self.cached_lowpoly_nodes.get(&prep.leader_id) else {
                    continue;
                };
                let draw_world_bounds = transform_aabb(leader.node_mat, cached.local_bounds);
                let world_centroid = leader
                    .node_mat
                    .transform_point3(glam::Vec3::from_array(cached.local_centroid))
                    .to_array();
                let mut upload_mat = leader.mesh.material;
                upload_mat.cast_shadow = leader.cast_shadow;
                let gpu_hit = self
                    .mesh_pass
                    .has_custom_mesh(prep.draw_id, prep.custom_cache_fp);
                custom_items.push(crate::mesh_pass::CustomMeshUpload {
                    cache_id: prep.draw_id,
                    cache_fingerprint: prep.custom_cache_fp,
                    arena_key: leader.arena_key.clone(),
                    world_aabb: draw_world_bounds,
                    texture: leader.mesh.texture.as_ref(),
                    normal_map: leader.mesh.normal_map.as_ref(),
                    ao_map: leader.mesh.ao_map.as_ref(),
                    lightmap: leader.mesh.lightmap.as_ref(),
                    matcap_map: leader.mesh.matcap_map.as_ref(),
                    face_sdf_map: leader.mesh.face_sdf_map.as_ref(),
                    hatching_ramp_map: leader.mesh.hatching_ramp_map.as_ref(),
                    material: upload_mat,
                    node_override: leader.node_ov,
                    force_palette_lut: false,
                    pixel_art_nearest: false,
                    instance_start: prep.inst_start,
                    instance_count: 1,
                    world_centroid,
                    flipped_winding: prep.any_flipped_winding,
                    structural_tint: leader.clay_tint,
                    structural_flags: leader.structural_flags,
                    preallocated_buffers: None,
                    vertices: if gpu_hit {
                        Vec::new()
                    } else {
                        cached.palette_vertices.clone()
                    },
                    indices: if gpu_hit {
                        Vec::new()
                    } else {
                        cached.palette_indices.clone()
                    },
                });
                continue;
            }

            let first_prep = &prepared_lp_groups[prep_indices[0]];
            let first_leader = &first_prep.members[0];
            let batch_draw_id = make_static_custom_batch_draw_id(&batch_key);
            let mut batch_fp = fnv1a_step(0xcbf2_9ce4_8422_2325, u8::from(need_outline_normals));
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
                let prep = &prepared_lp_groups[p_idx];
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
            static_batch_count = static_batch_count.saturating_add(1);
            static_batched_mesh_count =
                static_batched_mesh_count.saturating_add(prep_indices.len());
            let world_centroid = (centroid_acc / (prep_indices.len() as f32)).to_array();
            let batch_gpu_hit = self.mesh_pass.has_custom_mesh(batch_draw_id, batch_fp);
            let (batched_verts, batched_indices) = if batch_gpu_hit {
                (Vec::new(), Vec::new())
            } else {
                let mut verts = Vec::with_capacity(total_verts);
                let mut indices = Vec::with_capacity(total_indices);
                for &p_idx in &prep_indices {
                    let prep = &prepared_lp_groups[p_idx];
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
            custom_items.push(crate::mesh_pass::CustomMeshUpload {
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
                instance_start: identity_instance_start,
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
        self.cached_lowpoly_nodes
            .retain(|k, _| live_lowpoly_nodes.contains(k));

        // Phase 4 (3D PixelCanvas Quads): when `View Renderer` is active or a `.tesselstudio` scene
        // hosts modular groups (`Poly + Voxel + Pixel` unified 3D view, §5.1), render visible
        // `PixelCanvas` nodes as double-sided upright 3D quads so 2D signage/sprites appear live in 3D.
        let render_pixel_in_3d = !scene.pixel_canvases.is_empty()
            && (scene.view_renderer.active || !scene.render_refs.is_empty());
        let mut live_pixel_3d_nodes: HashSet<NodeId> = HashSet::new();
        struct PreparedPixel3D {
            node_id: NodeId,
            draw_id: u64,
            cache_fp: u64,
            arena_key: GroupArenaKey,
            world_aabb: ([f32; 3], [f32; 3]),
            world_centroid: [f32; 3],
            instance_start: u32,
            flipped_winding: bool,
            cast_shadow: bool,
            clay_tint: [u8; 4],
            structural_flags: u32,
            half_w: f32,
            height: f32,
            needs_upload: bool,
        }
        let mut prepared_pixel_3d: Vec<PreparedPixel3D> = Vec::new();
        if render_pixel_in_3d {
            let palette_rgba_hash = hash_palette_rgba(&scene.palette);
            for (&node_id, canvas) in &scene.pixel_canvases {
                if !is_visible(node_id) || canvas.width == 0 || canvas.height == 0 {
                    continue;
                }
                live_pixel_3d_nodes.insert(node_id);
                let (node_mat, _) = effective_node_world(node_id);
                let flipped_winding = node_mat.determinant() < 0.0;
                let (arena_key, clay_tint, structural_flags, cast_shadow) =
                    resolve_node_group_meta(scene, node_id, CLAY_TINT_PIXEL, STRUCTURAL_FLAG_PIXEL);
                let tex_fp = {
                    let mut h = 0xcbf2_9ce4_8422_2325u64;
                    h = fnv1a_u64(h, canvas.dirty_tracker_uid());
                    h = fnv1a_u64(h, canvas.dirty_seq());
                    h = fnv1a_u64(h, u64::from(canvas.width));
                    h = fnv1a_u64(h, u64::from(canvas.height));
                    h = fnv1a_u64(h, canvas.active_frame as u64);
                    h = fnv1a_u64(h, palette_rgba_hash);
                    h
                };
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
                merge_bounds(&mut scene_bounds, world_aabb);
                let gbounds = group_world_bounds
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
                prepared_pixel_3d.push(PreparedPixel3D {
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
            custom_items.push(crate::mesh_pass::CustomMeshUpload {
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

        // Refresh live world AABBs per modular `GroupPath` for unified culling (`MF4c`).
        self.live_group_world_bounds.clear();
        for (key, &(bmin, bmax)) in &group_world_bounds {
            if let GroupArenaKey::ModularGroup(gp) = key {
                let mn = glam::Vec3::from_array(bmin);
                let mx = glam::Vec3::from_array(bmax);
                if mn.is_finite() && mx.is_finite() && mn.x <= mx.x && mn.y <= mx.y && mn.z <= mx.z
                {
                    self.live_group_world_bounds.insert(gp.clone(), (mn, mx));
                }
            }
        }

        // Per-Group Local Vertex Arena Sync (`O1`) with `<= 32 ref/frame` GPU upload budget (`O7`):
        // - Unchanged & transform-only arenas reuse VRAM with 0 budget cost.
        // - Dirty arenas upload up to `effective_budget` distinct group refs per frame; remaining
        //   dirty refs are deferred cleanly to the next frame so the viewport stays responsive.
        let effective_budget = max_ref_uploads.unwrap_or(usize::MAX);
        let mut uploaded_refs: HashSet<GroupArenaKey> = HashSet::new();
        let mut deferred_refs: HashSet<GroupArenaKey> = HashSet::new();
        let mut live_arena_keys: HashSet<GroupArenaKey> = HashSet::with_capacity(arena_plans.len());

        for (group_key, plan) in arena_plans {
            let mut group_geo_fp =
                fnv1a_step(0xcbf2_9ce4_8422_2325, u8::from(need_outline_normals));
            let mut sub_draws: Vec<ArenaSubDraw> =
                Vec::with_capacity(plan.voxel_nodes.len() + plan.palette_meshes.len());
            let mut running_index_start = 0u32;

            // Partition static batchable voxel + palette meshes by identical shader state
            // `(double_sided, cast_shadow)` so >= 2 static opaque meshes coalesce into 1 draw call (`C2f`),
            // while single-member buckets keep local-space + GPU `ModelMatrix` zero-reupload (`O2`).
            let mut unbatched_voxels: Vec<usize> = Vec::new();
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
            let mut batched_voxel_groups: Vec<(bool, Vec<usize>)> = Vec::new();
            for (cast_shadow, indices) in voxel_buckets {
                if indices.len() >= 2 {
                    batched_voxel_groups.push((cast_shadow, indices));
                } else {
                    unbatched_voxels.extend(indices);
                }
            }

            let mut unbatched_lp: Vec<usize> = Vec::new();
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
            let mut batched_lp_groups: Vec<((bool, bool), Vec<usize>)> = Vec::new();
            for (state_key, indices) in lp_buckets {
                if indices.len() >= 2 {
                    batched_lp_groups.push((state_key, indices));
                } else {
                    unbatched_lp.extend(indices);
                }
            }

            // 1. Unbatched voxel nodes (local-space + GPU ModelMatrix).
            for &v_idx in &unbatched_voxels {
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

            // 2. Static-batched voxel groups (`>= 2` static opaque voxel nodes -> 1 draw call).
            for (cast_shadow, indices) in &batched_voxel_groups {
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
                            batch_index_count = batch_index_count
                                .saturating_add(cached.opaque_indices.len() as u32);
                        }
                    }
                }
                if batch_index_count > 0 {
                    static_batch_count = static_batch_count.saturating_add(1);
                    static_batched_mesh_count =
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

            // 3. Unbatched palette low-poly meshes (local-space + GPU ModelMatrix / hardware instancing).
            for &lp_idx in &unbatched_lp {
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

            // 4. Static-batched palette low-poly meshes (`>= 2` static opaque meshes -> 1 draw call).
            for &((double_sided, cast_shadow), ref indices) in &batched_lp_groups {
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
                    static_batch_count = static_batch_count.saturating_add(1);
                    static_batched_mesh_count =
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

            if sub_draws.is_empty() {
                continue;
            }
            live_arena_keys.insert(group_key.clone());
            let gbounds = group_world_bounds
                .get(&group_key)
                .copied()
                .unwrap_or(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));

            if self.mesh_pass.group_arena_matches(&group_key, group_geo_fp) {
                self.mesh_pass
                    .update_group_arena_sub_draws(&group_key, sub_draws, gbounds);
            } else if uploaded_refs.contains(&group_key) || uploaded_refs.len() < effective_budget {
                self.scratch_vertices.clear();
                self.scratch_structural_vertices.clear();
                self.scratch_indices.clear();

                // 1. Unbatched voxel nodes (local space).
                for &v_idx in &unbatched_voxels {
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
                        fill_smooth_outline_normals(
                            &mut self.scratch_vertices[vert_start..vert_end],
                        );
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

                // 2. Static-batched voxel groups (world-baked per member so outlines stay isolated).
                for (_, indices) in &batched_voxel_groups {
                    for &v_idx in indices {
                        let vnode = &plan.voxel_nodes[v_idx];
                        let vert_start = self.scratch_vertices.len();
                        let flipped = vnode.node_mat.determinant() < 0.0;
                        for &cc in &vnode.chunks {
                            if let Some(cached) = self.cached_voxel_chunks.get(&(vnode.node_id, cc))
                            {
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
                            fill_smooth_outline_normals(
                                &mut self.scratch_vertices[vert_start..vert_end],
                            );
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

                // 3. Unbatched palette low-poly meshes (local space).
                for &lp_idx in &unbatched_lp {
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

                // 4. Static-batched palette low-poly meshes (world-baked into contiguous spans).
                for (_, indices) in &batched_lp_groups {
                    for &lp_idx in indices {
                        let lp = &plan.palette_meshes[lp_idx];
                        if let Some(cached) = self.cached_lowpoly_nodes.get(&lp.leader_node_id) {
                            let base = self.scratch_vertices.len() as u32;
                            let flipped = lp.node_mat.determinant() < 0.0;
                            for &v in &cached.palette_vertices {
                                let baked = bake_studio_vertex_world(v, &lp.node_mat);
                                self.scratch_vertices.push(baked);
                                self.scratch_structural_vertices.push(
                                    StructuralVertex::from_studio(
                                        baked,
                                        lp.clay_tint,
                                        lp.structural_flags,
                                    ),
                                );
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

                self.mesh_pass.upload_group_arena(
                    device,
                    queue,
                    group_key.clone(),
                    group_geo_fp,
                    &self.scratch_vertices,
                    &self.scratch_structural_vertices,
                    &self.scratch_indices,
                    sub_draws,
                    gbounds,
                );
                uploaded_refs.insert(group_key);
            } else {
                // Deferred past per-frame budget: clear any stale sub-draws so instance ranges stay safe.
                self.mesh_pass.clear_group_arena_sub_draws(&group_key);
                deferred_refs.insert(group_key);
            }
        }
        self.static_batch_count = static_batch_count;
        self.static_batched_mesh_count = static_batched_mesh_count;
        self.skinning_pool.retain_ids(&live_skin_ids);
        self.mesh_pass
            .retain_group_arenas(device, queue, &live_arena_keys);
        // Append opt-in dynamic preview buffers (rope/water/foliage, `IM-21`); zero cost when empty.
        if !self.dynamic_previews.is_empty() {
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
                custom_items.push(crate::mesh_pass::CustomMeshUpload {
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
        self.last_uploaded_dynamic_preview_gen = self.dynamic_preview_generation;

        self.mesh_pass.ensure_indirect_capacity(device);
        self.mesh_pass.upload_transforms(
            device,
            queue,
            &self.scratch_model_matrices,
            &self.scratch_instances,
        );

        // Enforce the same per-frame ref budget on newly uploaded custom/textured meshes (`O7`).
        let mut budgeted_custom_items = Vec::with_capacity(custom_items.len());
        for item in custom_items {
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
        self.shadow_pass.update_bounds(
            queue,
            &ShadowUniform::from_bounds_with_env(
                scene_bounds.0,
                scene_bounds.1,
                &scene.environment,
            ),
        );
        self.pending_gpu_ref_rebuilds = deferred_refs.len();
        if self.pending_gpu_ref_rebuilds == 0 {
            self.last_uploaded_geometry_gen = scene.geometry_gen();
            self.last_uploaded_transform_gen = scene.transform_gen();
            self.last_uploaded_revision = scene.revision;
        }
        self.geometry_sync_generation = self.geometry_sync_generation.saturating_add(1);
        let report = SyncBudgetReport {
            uploaded_refs: uploaded_refs.len(),
            pending_refs: deferred_refs.len(),
            parallel_meshed_chunks,
            parallel_triangulated_meshes,
        };
        self.last_sync_report = report;
        report
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &SceneState,
        camera_3d: &OrbitCamera,
        camera_2d: &PixelCamera2D,
        pixels_per_point: f32,
        render_preview: bool,
    ) {
        self.render_with_light(
            queue,
            encoder,
            scene,
            camera_3d,
            camera_2d,
            pixels_per_point,
            render_preview,
            scene.light_azimuth,
            scene.light_elevation,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_with_light(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &SceneState,
        camera_3d: &OrbitCamera,
        camera_2d: &PixelCamera2D,
        pixels_per_point: f32,
        render_preview: bool,
        light_azimuth: f32,
        light_elevation: f32,
    ) {
        self.render_with_options(
            queue,
            encoder,
            scene,
            camera_3d,
            camera_2d,
            pixels_per_point,
            ViewportRenderOptions {
                render_preview,
                draft_mode: false,
            },
            light_azimuth,
            light_elevation,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_with_options(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &SceneState,
        camera_3d: &OrbitCamera,
        camera_2d: &PixelCamera2D,
        pixels_per_point: f32,
        options: ViewportRenderOptions,
        light_azimuth: f32,
        light_elevation: f32,
    ) {
        let render_preview = options.render_preview;
        let draft_mode = options.draft_mode;
        let structural_clay_only = scene.studio_render_config.structural_clay_only;
        let is_pixel_2d_mode = scene.active_mode == AppMode::Pixel && !scene.view_renderer.active;
        let camera_hash = if is_pixel_2d_mode {
            hash_camera_2d(camera_2d, pixels_per_point)
        } else {
            hash_camera_3d(camera_3d)
        };
        let mut light_hash = 0xcbf2_9ce4_8422_2325u64;
        light_hash = fnv1a_f32(light_hash, light_azimuth);
        light_hash = fnv1a_f32(light_hash, light_elevation);
        let frame_key = ViewportFrameCacheKey {
            size: self.size,
            active_mode: scene.active_mode,
            view_renderer_active: scene.view_renderer.active,
            has_active_pixel_canvas: self.has_active_pixel_canvas,
            geometry_sync_generation: self.geometry_sync_generation,
            skinning_pose_generation: self.skinning_pool.pose_generation(),
            overlay_generation: if is_pixel_2d_mode {
                0
            } else {
                self.overlay_generation
            },
            reference_plane_generation: if is_pixel_2d_mode {
                0
            } else {
                self.reference_plane_pass.generation()
            },
            render_preview,
            draft_mode,
            structural_clay_only,
            shading_mode: scene.shading_mode,
            camera_hash,
            light_hash,
            render_settings_hash: self.resolve_render_settings_hash(scene),
        };
        if self.last_rendered_frame_key.get() == Some(frame_key) {
            return;
        }
        self.last_rendered_frame_key.set(Some(frame_key));
        self.viewport_render_count
            .set(self.viewport_render_count.get().saturating_add(1));

        let clear_color = srgb_rgb_to_wgpu_clear_color(scene.environment.background_color);
        let bg_mode = scene.environment.background_mode;
        if is_pixel_2d_mode {
            let draw_2d_bg = matches!(
                bg_mode,
                ViewportBackgroundMode::Gradient | ViewportBackgroundMode::Checkerboard
            );
            if draw_2d_bg {
                self.background_pass
                    .update_2d(queue, &scene.environment, self.size);
            }
            self.pixel_pass
                .update_view(queue, self.size, camera_2d, pixels_per_point);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-pixel-viewport-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            if draw_2d_bg {
                self.background_pass.draw_ldr(&mut pass);
            }
            if self.has_active_pixel_canvas {
                self.pixel_pass.draw(&mut pass);
            }
        } else {
            // Reset indirect multi-draw bump pool and run GPU compute skinning before all 3D passes (`AR3.1`).
            self.mesh_pass.begin_frame();
            self.skinning_pool.dispatch_if_needed(encoder);

            let aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
            let uniform = camera_3d.to_uniform(aspect, light_azimuth, light_elevation);
            let cam_pos = glam::Vec3::new(
                uniform.camera_pos[0],
                uniform.camera_pos[1],
                uniform.camera_pos[2],
            );
            let cam_forward = (camera_3d.target - cam_pos).normalize_or_zero();
            let view_proj = camera_3d.view_proj(aspect);
            let camera_frustum = FrustumPlanes::from_view_proj(view_proj);

            // Stage 3–6 Unified Culling Pipeline (`MF4c`): Zone/Portal -> Frustum ->
            // 3-Ring View-Range -> Wall Occluder vs TransparentDivider -> Shadow Policy.
            let culling = if !scene.render_refs.is_empty() {
                let res = evaluate_unified_culling(
                    &scene.render_refs,
                    &scene.studio_render_config,
                    CullingCameraInput {
                        position: cam_pos,
                        forward: cam_forward,
                        view_proj,
                        orthographic: camera_3d.orthographic,
                    },
                    |gp, _entry| self.live_group_world_bounds.get(gp.as_str()).copied(),
                );
                *self.last_culling_stats.borrow_mut() = res.stats.clone();
                Some(res)
            } else {
                *self.last_culling_stats.borrow_mut() = CullingStats::default();
                None
            };

            let draw_3d_bg = bg_mode != ViewportBackgroundMode::Solid;
            if draw_3d_bg {
                self.background_pass
                    .update_3d(queue, &uniform, &scene.environment, self.size);
            }
            self.grid_pass.update_camera(queue, &uniform);
            self.grid_pass.update_settings(queue, &scene.environment);
            self.shadow_pass.update_camera(queue, &uniform);
            self.shadow_pass.update_bounds(
                queue,
                &ShadowUniform::from_bounds_with_env(
                    self.scene_bounds.0,
                    self.scene_bounds.1,
                    &scene.environment,
                ),
            );
            self.mesh_pass.update_camera(queue, &uniform);
            self.overlay_pass.update_camera(queue, &uniform);
            let draw_ref_planes = !render_preview
                && !scene.view_renderer.active
                && self.reference_plane_pass.has_draws();
            if draw_ref_planes {
                self.reference_plane_pass.update_camera(queue, &uniform);
            }

            let composite_shading_mode = if structural_clay_only {
                ViewportShadingMode::Pbr
            } else {
                scene.shading_mode
            };
            let post_process_bypassed = match composite_shading_mode {
                ViewportShadingMode::Pbr => false,
                ViewportShadingMode::NprSumie => !scene.post_process.allow_post_process_in_npr,
                ViewportShadingMode::SilhouetteCheck | ViewportShadingMode::LuminanceValueCheck => {
                    true
                }
            };

            let run_ssao = !draft_mode
                && !structural_clay_only
                && !post_process_bypassed
                && scene.post_process.ssao_enabled
                && scene.post_process.ssao_intensity.is_finite()
                && scene.post_process.ssao_intensity > 0.0;
            // Ambient/IBL-only SSAO applies inside `mesh_3d.wgsl` PBR path (avoiding double AO in post-composite, `AR3.2`).
            let ssao_in_mesh = run_ssao
                && scene.post_process.ssao_ambient_only
                && composite_shading_mode == ViewportShadingMode::Pbr;
            let ssao_in_post = run_ssao && !ssao_in_mesh;
            let run_dof = !draft_mode
                && !structural_clay_only
                && !post_process_bypassed
                && scene.post_process.dof_enabled
                && scene.post_process.dof_aperture.is_finite()
                && scene.post_process.dof_aperture > 0.0;
            let active_decals = if !structural_clay_only
                && !scene.decals.is_empty()
                && !matches!(
                    composite_shading_mode,
                    ViewportShadingMode::SilhouetteCheck | ViewportShadingMode::LuminanceValueCheck
                ) {
                tessel_core::select_active_scene_decals(scene)
            } else {
                Vec::new()
            };

            let active_solid_helper = self
                .walkthrough_capsule
                .filter(|c| scene.view_renderer.active && c.visual.is_solid());

            if structural_clay_only {
                self.mesh_pass
                    .update_clay_uniform(queue, &scene.studio_render_config);
            } else {
                if active_solid_helper.is_some() {
                    self.mesh_pass
                        .update_clay_uniform(queue, &tessel_core::StudioRenderConfig::default());
                }
                let light_dir = glam::Vec3::new(
                    uniform.light_dir[0],
                    uniform.light_dir[1],
                    uniform.light_dir[2],
                );
                // Synchronize `StudioRenderConfig` V-Fog into PBR/NPR forward fog (`§5.2 A.2`).
                let effective_fog_pp = scene
                    .studio_render_config
                    .effective_fog_for_post_process(&scene.post_process);
                // Focus directional shadow frustum on Near+Mid ring (`0..mid_max_m`, `O6`) and optional
                // 2-cascade Near (`0..shadow_cascade_split_m`) + Mid split (`AR3.1`).
                let cascade_split_m = if scene.environment.shadow_cascade_split_m.is_finite() {
                    scene.environment.shadow_cascade_split_m.clamp(2.0, 30.0)
                } else {
                    10.0
                };
                let (near_cascade_bounds, near_mid_shadow_bounds) =
                    if scene.environment.shadow_cascade_enabled {
                        match compute_cascade_shadow_bounds(
                            self.scene_bounds.0,
                            self.scene_bounds.1,
                            cam_pos,
                            cam_forward,
                            cascade_split_m,
                            scene.studio_render_config.mid_max_m,
                        ) {
                            Some((near_b, mid_b)) => (Some(near_b), Some(mid_b)),
                            None => (None, None),
                        }
                    } else {
                        (
                            None,
                            compute_near_mid_shadow_bounds(
                                self.scene_bounds.0,
                                self.scene_bounds.1,
                                cam_pos,
                                scene.studio_render_config.mid_max_m,
                            ),
                        )
                    };
                let run_reflection_probe = !draft_mode
                    && scene.environment.ibl_enabled
                    && scene.environment.reflection_probe_enabled;
                if run_reflection_probe {
                    self.reflection_pass.update_cubemap_if_needed(
                        queue,
                        encoder,
                        &scene.environment,
                        light_dir,
                    );
                }
                let plane_h = if scene.environment.planar_reflection_height.is_finite() {
                    scene
                        .environment
                        .planar_reflection_height
                        .clamp(-1000.0, 1000.0)
                } else {
                    0.0
                };
                let raw_pn = glam::Vec3::from_array(scene.environment.planar_reflection_normal);
                let plane_n = if raw_pn.is_finite() && raw_pn.length_squared() > 1e-6 {
                    raw_pn.normalize()
                } else {
                    glam::Vec3::Y
                };
                let run_planar_reflection = !draft_mode
                    && !post_process_bypassed
                    && scene.environment.planar_reflection_enabled
                    && scene.environment.planar_reflection_intensity.is_finite()
                    && scene.environment.planar_reflection_intensity > 0.0
                    && (cam_pos.dot(plane_n) - plane_h) > 0.01;
                let planar_view_proj = if run_planar_reflection {
                    view_proj * compute_arbitrary_planar_reflection_matrix(plane_n, plane_h)
                } else {
                    glam::Mat4::IDENTITY
                };
                let planar_blur = if scene.environment.planar_reflection_blur.is_finite() {
                    scene.environment.planar_reflection_blur.clamp(0.0, 2.0)
                } else {
                    1.0
                };
                let max_planar_mip =
                    self.reflection_pass.planar_mip_count().saturating_sub(1) as f32;
                let planar_max_mip_lod = (max_planar_mip * planar_blur.min(1.0)).clamp(0.0, 4.0);
                self.mesh_pass.update_scene_lights(queue, scene);
                self.mesh_pass
                    .render_shadow_map_with_culling_and_reflections(
                        queue,
                        encoder,
                        light_dir,
                        near_mid_shadow_bounds,
                        scene.shading_mode,
                        &effective_fog_pp,
                        &scene.sumie,
                        &scene.environment,
                        &scene.lighting,
                        scene.lookdev_preset,
                        draft_mode,
                        culling.as_ref(),
                        ReflectionFrameParams {
                            viewport_size: self.size,
                            reflection_probe_active: run_reflection_probe,
                            planar_active: run_planar_reflection,
                            planar_view_proj,
                            planar_normal: plane_n,
                            planar_max_mip_lod,
                            ssao_ambient_active: ssao_in_mesh,
                            skinning_pose_generation: self.skinning_pool.pose_generation(),
                            near_cascade_bounds,
                            cascade_split_m,
                        },
                    );
                if run_planar_reflection {
                    let planar_frustum = FrustumPlanes::from_view_proj(planar_view_proj);
                    self.reflection_pass.render_planar(
                        queue,
                        encoder,
                        &self.mesh_pass,
                        scene.shading_mode,
                        culling.as_ref(),
                        Some(&planar_frustum),
                        planar_blur,
                    );
                }
            }

            // Pass 1.5: Real-Time SSAO (`C1c`, `AR3.2` half-res bilateral upsample & cutout prepass)
            // & shared 1x Depth+Normal Prepass for DoF (`C2c`), Decals (`C2e`), and 4x-MSAA
            // post-tonemap Reference Planes (`DP-13`).
            if run_ssao {
                self.ssao_pass.execute(
                    queue,
                    encoder,
                    camera_3d,
                    &scene.post_process,
                    &self.mesh_pass,
                    culling.as_ref(),
                );
            } else if run_dof
                || !active_decals.is_empty()
                || (draw_ref_planes && self.sample_count > 1)
            {
                self.ssao_pass.execute_depth_prepass_only(
                    queue,
                    encoder,
                    camera_3d,
                    &self.mesh_pass,
                    culling.as_ref(),
                );
            }

            if let Some(capsule) = active_solid_helper {
                match capsule.visual {
                    WalkthroughHelperVisual::HumanClay => {
                        self.mesh_pass.update_human_clay_instance(queue, &capsule);
                    }
                    WalkthroughHelperVisual::VoxelCharacter => {
                        self.mesh_pass
                            .update_voxel_character_instance(queue, &capsule);
                    }
                    WalkthroughHelperVisual::WireframeCapsule => {}
                }
            }

            // Pass 2: Main 3D HDR Opaque Pass (or Structural Clay Pass when `structural_clay_only == true`)
            let (hdr_target, resolve_target) =
                if let Some(msaa_view) = self.msaa_hdr_color_view.as_ref() {
                    (msaa_view, Some(&self.hdr_color_view))
                } else {
                    (&self.hdr_color_view, None)
                };
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(if structural_clay_only {
                        "tessel-3d-structural-clay-pass"
                    } else {
                        "tessel-3d-hdr-viewport-pass"
                    }),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: hdr_target,
                        resolve_target,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(clear_color),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    occlusion_query_set: None,
                    timestamp_writes: None,
                });
                if draw_3d_bg {
                    self.background_pass.draw_hdr(&mut pass);
                }
                if !render_preview && scene.environment.show_grid {
                    self.grid_pass.draw(&mut pass);
                }
                if scene.environment.show_ground_shadow {
                    self.shadow_pass.draw(&mut pass);
                }
                if structural_clay_only {
                    self.mesh_pass.draw_structural_clay_culled(
                        queue,
                        &mut pass,
                        culling.as_ref(),
                        Some(&camera_frustum),
                    );
                } else {
                    self.mesh_pass.draw_opaque_culled(
                        queue,
                        &mut pass,
                        scene.shading_mode,
                        culling.as_ref(),
                        Some(&camera_frustum),
                    );
                }
                if let Some(capsule) = active_solid_helper {
                    match capsule.visual {
                        WalkthroughHelperVisual::HumanClay => {
                            self.mesh_pass.draw_human_clay(&mut pass);
                        }
                        WalkthroughHelperVisual::VoxelCharacter => {
                            self.mesh_pass.draw_voxel_character(&mut pass);
                        }
                        WalkthroughHelperVisual::WireframeCapsule => {}
                    }
                }
            }

            // Pass 2.2: Screen-Space Depth-Projected Decals (`C2e`, zero z-fighting).
            if !active_decals.is_empty() {
                let decal_light_dir = glam::Vec3::new(
                    uniform.light_dir[0],
                    uniform.light_dir[1],
                    uniform.light_dir[2],
                );
                let mut decal_render_pass =
                    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("tessel-3d-projected-decals-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: hdr_target,
                            resolve_target,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        occlusion_query_set: None,
                        timestamp_writes: None,
                    });
                self.decal_pass.execute(
                    queue,
                    &mut decal_render_pass,
                    camera_3d,
                    decal_light_dir,
                    scene,
                    &active_decals,
                );
            }

            // Pass 2.5: Glass Refraction & Back-to-Front Translucent Pass
            // Completely bypassed in `.tesselstudio` Structural Clay mode (`A6`) where glass
            // dividers are already rendered structurally in Pass 2.
            if !structural_clay_only
                && self
                    .mesh_pass
                    .has_translucent_draws_culled(culling.as_ref())
            {
                if !draft_mode {
                    encoder.copy_texture_to_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &self.hdr_color_texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyTextureInfo {
                            texture: &self.opaque_copy_texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::Extent3d {
                            width: self.size.0,
                            height: self.size.1,
                            depth_or_array_layers: 1,
                        },
                    );
                }
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("tessel-3d-glass-translucent-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: hdr_target,
                        resolve_target,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    occlusion_query_set: None,
                    timestamp_writes: None,
                });
                self.mesh_pass.draw_translucent_culled(
                    &mut pass,
                    scene.shading_mode,
                    cam_pos,
                    draft_mode,
                    culling.as_ref(),
                );
            }

            // Pass 3 & 4: Dual-Kawase Bloom (bypassed in Draft & Structural Clay mode) + HDR/DoF/SSAO/Grading/Vignette -> LDR Composite
            let effective_pp = if draft_mode || structural_clay_only {
                let mut pp = scene.post_process;
                pp.bloom_enabled = false;
                pp.bloom_intensity = 0.0;
                pp.ssao_enabled = false;
                pp.dof_enabled = false;
                pp
            } else {
                scene.post_process
            };
            self.post_process_pass.execute(
                queue,
                encoder,
                &effective_pp,
                composite_shading_mode,
                ssao_in_post,
                run_dof,
                camera_3d,
                &self.color_view,
            );

            // Pass 4.5: Editor-only 3D Reference Image Planes (`E7`, `DP-13`), rendered in the
            // post-tonemap SDR stage directly onto `color_view` (`VIEWPORT_FORMAT`, 1x) so ACES,
            // bloom, DoF, and color grading never distort blueprint/reference imagery, while depth-
            // testing (`LessEqual`, no depth write) against the matching 1x depth attachment.
            if draw_ref_planes {
                let ref_depth_view = if self.sample_count > 1 {
                    self.ssao_pass.depth_view()
                } else {
                    &self.depth_view
                };
                let mut ref_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("tessel-3d-reference-planes-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.color_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: ref_depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    occlusion_query_set: None,
                    timestamp_writes: None,
                });
                self.reference_plane_pass.draw(&mut ref_pass, cam_pos);
            }

            // Pass 5: Crisp UI & Overlay Pass directly over post-ACES LDR color_view
            if !render_preview {
                let mut overlay = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("tessel-3d-overlay-ldr-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.color_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    occlusion_query_set: None,
                    timestamp_writes: None,
                });
                self.overlay_pass.draw(&mut overlay);
            }
        }
    }

    /// Captures the current offscreen viewport texture as raw sRGB RGBA8 bytes `(width, height, rgba)`.
    ///
    /// Fails with [`RenderError::ReadbackTimeout`] if GPU readback does not complete within
    /// [`DEFAULT_READBACK_TIMEOUT`].
    pub fn capture_rgba_bytes(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(u32, u32, Vec<u8>), RenderError> {
        self.capture_rgba_bytes_with_timeout(device, queue, DEFAULT_READBACK_TIMEOUT)
    }

    /// Captures the current offscreen viewport texture as raw sRGB RGBA8 bytes `(width, height, rgba)`,
    /// aborting with [`RenderError::ReadbackTimeout`] if mapping does not finish within `timeout`.
    pub fn capture_rgba_bytes_with_timeout(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        timeout: Duration,
    ) -> Result<(u32, u32, Vec<u8>), RenderError> {
        let (width, height) = self.size;
        let bytes_per_pixel = 4u32;
        let unpadded_bpr = width * bytes_per_pixel;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;

        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tessel-viewport-readback"),
            size: u64::from(padded_bpr) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-viewport-capture-encoder"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.color_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        wait_for_map_with_timeout(&rx, timeout, || {
            device.poll(wgpu::Maintain::Poll);
        })?;

        let mapped = slice.get_mapped_range();
        let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
        for row in 0..height as usize {
            let start = row * (padded_bpr as usize);
            rgba.extend_from_slice(&mapped[start..start + (unpadded_bpr as usize)]);
        }
        drop(mapped);
        staging.unmap();
        Ok((width, height, rgba))
    }

    /// Captures the current offscreen viewport texture as PNG bytes for MCP `tessel://viewport/preview`.
    pub fn capture_png_bytes(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Vec<u8>, RenderError> {
        let (width, height, rgba) = self.capture_rgba_bytes(device, queue)?;
        let img = RgbaImage::from_raw(width, height, rgba)
            .ok_or_else(|| RenderError::PreviewEncode("invalid image buffer size".into()))?;
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png)
            .map_err(|e| RenderError::PreviewEncode(e.to_string()))?;
        Ok(out.into_inner())
    }
}

fn quantize_outline_key(pos: [f32; 3]) -> Option<[i64; 3]> {
    if !pos.iter().all(|c| c.is_finite()) {
        return None;
    }
    const MAX_COORD: f32 = 1e10;
    Some([
        (pos[0].clamp(-MAX_COORD, MAX_COORD) * 10_000.0).round() as i64,
        (pos[1].clamp(-MAX_COORD, MAX_COORD) * 10_000.0).round() as i64,
        (pos[2].clamp(-MAX_COORD, MAX_COORD) * 10_000.0).round() as i64,
    ])
}

/// Computes position-welded smooth extrusion normals for `outline_hull.wgsl` so flat-shaded
/// low-poly and voxel meshes never split apart at sharp corners.
struct LowPolyVertexBuildParams<'a> {
    tri: &'a tessel_core::TriangulatedMesh,
    active_mesh: &'a tessel_core::LowPolyMesh,
    base_mesh: &'a tessel_core::LowPolyMesh,
    node_id: NodeId,
    node_mat: &'a glam::Mat4,
    normal_mat: &'a glam::Mat4,
    rest_node_mat: &'a glam::Mat4,
    skin: Option<(&'a tessel_core::AutoSkinSolver, &'a [glam::Mat4])>,
    has_custom: bool,
    need_outline_normals: bool,
}

fn build_lowpoly_studio_vertices(params: &LowPolyVertexBuildParams<'_>) -> Vec<StudioVertex3D> {
    let mut verts = Vec::with_capacity(params.tri.vertices.len());
    for (corner, v) in params.tri.vertices.iter().enumerate() {
        let mut wp = params
            .node_mat
            .transform_point3(glam::Vec3::from_array(v.position));
        let mut wn = params
            .normal_mat
            .transform_vector3(glam::Vec3::from_array(v.normal))
            .normalize_or_zero();
        let mut wt = if params.has_custom {
            params
                .normal_mat
                .transform_vector3(glam::Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]))
                .normalize_or_zero()
        } else {
            glam::Vec3::X
        };
        if let Some((solver, mats)) = params.skin {
            let w = params
                .tri
                .source_indices
                .get(corner)
                .and_then(|src| params.active_mesh.skin_weights.get(src).copied())
                .unwrap_or_else(|| {
                    let rest_local = params
                        .tri
                        .source_indices
                        .get(corner)
                        .and_then(|src| params.base_mesh.vertices.get(*src).copied())
                        .unwrap_or_else(|| glam::Vec3::from_array(v.position));
                    let rest_wp = params.rest_node_mat.transform_point3(rest_local);
                    solver.weights_for_vertex(Some(params.node_id), rest_wp)
                });
            let (sp, sn) = solver.deform_point_normal(mats, w, wp, wn);
            if params.has_custom {
                let (_, st) = solver.deform_point_normal(mats, w, wp, wt);
                wt = st;
            }
            wp = sp;
            wn = sn;
        }
        let palette_uv = if params.has_custom && params.active_mesh.texture.is_some() {
            v.uv
        } else {
            [(f32::from(v.palette_index.get()) + 0.5) / 256.0, 0.5]
        };
        let tangent = if params.has_custom {
            [wt.x, wt.y, wt.z, v.tangent[3]]
        } else {
            [1.0, 0.0, 0.0, 1.0]
        };
        let vcol = params
            .tri
            .source_indices
            .get(corner)
            .and_then(|src| params.active_mesh.vertex_colors.get(src).copied())
            .unwrap_or([1.0, 1.0, 1.0, 1.0]);
        verts.push(StudioVertex3D::new(
            wp.to_array(),
            wn.to_array(),
            palette_uv,
            1.0,
            tangent,
            wn.to_array(),
            v.uv,
            vcol,
        ));
    }
    if params.need_outline_normals {
        fill_smooth_outline_normals(&mut verts);
    }
    verts
}

struct RestSkinBuildOutput {
    verts: Vec<GpuRestSkinVertex>,
    used_bones: Vec<u16>,
    local_bounds: ([f32; 3], [f32; 3]),
    local_centroid: [f32; 3],
}

/// Builds immutable rest-pose `GpuRestSkinVertex` buffers and the sorted set of influencing bone
/// indices for a rigged low-poly mesh so `gpu_skinning.wgsl` deforms it on the GPU (`AR3.1`).
#[allow(clippy::too_many_arguments)]
fn build_lowpoly_rest_skin_vertices(
    tri: &tessel_core::TriangulatedMesh,
    active_mesh: &tessel_core::LowPolyMesh,
    base_mesh: &tessel_core::LowPolyMesh,
    node_id: NodeId,
    rest_node_mat: &glam::Mat4,
    skin_solver: Option<&tessel_core::AutoSkinSolver>,
    has_custom: bool,
    need_outline_normals: bool,
) -> RestSkinBuildOutput {
    let mut verts = Vec::with_capacity(tri.vertices.len());
    let mut used_bones: Vec<u16> = Vec::new();
    let mut bmin = [f32::INFINITY; 3];
    let mut bmax = [f32::NEG_INFINITY; 3];
    let mut sum = glam::Vec3::ZERO;

    for (corner, v) in tri.vertices.iter().enumerate() {
        for axis in 0..3 {
            bmin[axis] = bmin[axis].min(v.position[axis]);
            bmax[axis] = bmax[axis].max(v.position[axis]);
        }
        sum += glam::Vec3::from_array(v.position);
        let skin_w = tri
            .source_indices
            .get(corner)
            .and_then(|src| active_mesh.skin_weights.get(src).copied())
            .unwrap_or_else(|| {
                if let Some(solver) = skin_solver {
                    let rest_local = tri
                        .source_indices
                        .get(corner)
                        .and_then(|src| base_mesh.vertices.get(*src).copied())
                        .unwrap_or_else(|| glam::Vec3::from_array(v.position));
                    let rest_wp = rest_node_mat.transform_point3(rest_local);
                    solver.weights_for_vertex(Some(node_id), rest_wp)
                } else {
                    tessel_core::VertexSkinWeights {
                        joints: [0; 4],
                        weights: [0.0; 4],
                    }
                }
            });
        for (j, w) in skin_w.joints.iter().zip(skin_w.weights.iter()) {
            if *w > 1e-6 && !used_bones.contains(j) {
                used_bones.push(*j);
            }
        }
        let palette_uv = if has_custom && active_mesh.texture.is_some() {
            v.uv
        } else {
            [(f32::from(v.palette_index.get()) + 0.5) / 256.0, 0.5]
        };
        let tangent = if has_custom {
            v.tangent
        } else {
            [1.0, 0.0, 0.0, 1.0]
        };
        let vcol = tri
            .source_indices
            .get(corner)
            .and_then(|src| active_mesh.vertex_colors.get(src).copied())
            .unwrap_or([1.0, 1.0, 1.0, 1.0]);
        verts.push(GpuRestSkinVertex::new(
            v.position, v.normal, palette_uv, 1.0, tangent, v.normal, v.uv, vcol, skin_w,
        ));
    }
    if need_outline_normals {
        fill_smooth_outline_normals_rest_skin(&mut verts);
    }
    used_bones.sort_unstable();
    let centroid = if verts.is_empty() {
        [0.0, 0.0, 0.0]
    } else {
        (sum / (verts.len() as f32)).to_array()
    };
    RestSkinBuildOutput {
        verts,
        used_bones,
        local_bounds: (bmin, bmax),
        local_centroid: centroid,
    }
}

fn fill_smooth_outline_normals_rest_skin(vertices: &mut [GpuRestSkinVertex]) {
    if vertices.is_empty() {
        return;
    }
    let mut accum: std::collections::HashMap<[i64; 3], glam::Vec3> =
        std::collections::HashMap::with_capacity(vertices.len());
    for v in vertices.iter() {
        let pos = [v.pos_ao[0], v.pos_ao[1], v.pos_ao[2]];
        let Some(key) = quantize_outline_key(pos) else {
            continue;
        };
        let n = glam::Vec3::new(v.norm_pad[0], v.norm_pad[1], v.norm_pad[2]);
        if n.is_finite() {
            *accum.entry(key).or_insert(glam::Vec3::ZERO) += n;
        }
    }
    for v in vertices.iter_mut() {
        let pos = [v.pos_ao[0], v.pos_ao[1], v.pos_ao[2]];
        let Some(key) = quantize_outline_key(pos) else {
            continue;
        };
        if let Some(sum) = accum.get(&key) {
            let smooth = sum.normalize_or_zero();
            if smooth.length_squared() > 1e-6 {
                v.outline_pad = [smooth.x, smooth.y, smooth.z, 0.0];
            }
        }
    }
}

fn fill_smooth_outline_normals(vertices: &mut [StudioVertex3D]) {
    if vertices.is_empty() {
        return;
    }
    let mut accum: std::collections::HashMap<[i64; 3], glam::Vec3> =
        std::collections::HashMap::with_capacity(vertices.len());
    for v in vertices.iter() {
        let Some(key) = quantize_outline_key(v.position) else {
            continue;
        };
        let n = glam::Vec3::from_array(v.unpack_normal());
        if n.is_finite() {
            *accum.entry(key).or_insert(glam::Vec3::ZERO) += n;
        }
    }
    for v in vertices.iter_mut() {
        let Some(key) = quantize_outline_key(v.position) else {
            continue;
        };
        if let Some(sum) = accum.get(&key) {
            let smooth = sum.normalize_or_zero();
            if smooth.length_squared() > 1e-6 {
                v.set_outline_normal(smooth.to_array());
            }
        }
    }
}

fn create_color_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-viewport-color"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: VIEWPORT_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_hdr_color_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-viewport-hdr-color"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_VIEWPORT_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_opaque_copy_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-viewport-opaque-copy"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_VIEWPORT_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_msaa_hdr_color_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    sample_count: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-viewport-msaa-hdr-color"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_VIEWPORT_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_depth_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    sample_count: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-viewport-depth"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn wait_for_map_with_timeout<E, F>(
    rx: &Receiver<Result<(), E>>,
    timeout: Duration,
    mut poll_device: F,
) -> Result<(), RenderError>
where
    E: std::fmt::Display,
    F: FnMut(),
{
    let deadline = Instant::now().checked_add(timeout);
    loop {
        poll_device();
        match rx.try_recv() {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(e)) => return Err(RenderError::PreviewEncode(e.to_string())),
            Err(TryRecvError::Disconnected) => {
                return Err(RenderError::PreviewEncode(
                    "GPU readback channel disconnected".into(),
                ));
            }
            Err(TryRecvError::Empty) => {
                let wait_step = match deadline {
                    Some(dl) => {
                        let Some(remaining) = dl.checked_duration_since(Instant::now()) else {
                            return Err(RenderError::ReadbackTimeout(timeout));
                        };
                        if remaining.is_zero() {
                            return Err(RenderError::ReadbackTimeout(timeout));
                        }
                        remaining.min(Duration::from_millis(1))
                    }
                    None => Duration::from_millis(1),
                };
                match rx.recv_timeout(wait_step) {
                    Ok(Ok(())) => return Ok(()),
                    Ok(Err(e)) => return Err(RenderError::PreviewEncode(e.to_string())),
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(RenderError::PreviewEncode(
                            "GPU readback channel disconnected".into(),
                        ));
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_for_map_times_out_when_gpu_never_signals() {
        let (_tx, rx) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        let mut polls = 0usize;
        let timeout = Duration::from_millis(15);
        let err = wait_for_map_with_timeout(&rx, timeout, || {
            polls += 1;
        })
        .unwrap_err();
        assert!(matches!(err, RenderError::ReadbackTimeout(d) if d == timeout));
        assert!(polls >= 1);
    }

    #[test]
    fn wait_for_map_succeeds_after_poll_triggers_callback() {
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        let mut polls = 0usize;
        let res = wait_for_map_with_timeout(&rx, Duration::from_millis(100), || {
            polls += 1;
            if polls == 2 {
                let _ = tx.send(Ok(()));
            }
        });
        assert!(res.is_ok());
        assert_eq!(polls, 2);
    }

    #[test]
    fn wait_for_map_errors_on_disconnected_channel() {
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        drop(tx);
        let err = wait_for_map_with_timeout(&rx, Duration::from_millis(50), || {}).unwrap_err();
        assert!(matches!(err, RenderError::PreviewEncode(_)));
    }

    #[test]
    fn wait_for_map_handles_zero_max_duration_and_map_error() {
        let (_tx0, rx0) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        let err0 = wait_for_map_with_timeout(&rx0, Duration::ZERO, || {}).unwrap_err();
        assert!(matches!(err0, RenderError::ReadbackTimeout(d) if d.is_zero()));

        let (tx_max, rx_max) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        let res_max = wait_for_map_with_timeout(&rx_max, Duration::MAX, || {
            let _ = tx_max.send(Ok(()));
        });
        assert!(res_max.is_ok());

        let (tx_err, rx_err) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        tx_err.send(Err("buffer map failed")).unwrap();
        let err_map =
            wait_for_map_with_timeout(&rx_err, Duration::from_millis(50), || {}).unwrap_err();
        assert!(matches!(err_map, RenderError::PreviewEncode(msg) if msg.contains("map failed")));
    }

    #[test]
    fn render_settings_generation_cache_hits_on_unchanged_generations_and_invalidates_on_mutations()
    {
        let mut scene = SceneState::new();
        let cache: Cell<Option<(RenderSettingsCacheKey, u64)>> = Cell::new(None);
        let compute_count = Cell::new(0u64);

        let lookup = |sc: &SceneState| -> u64 {
            let key: RenderSettingsCacheKey = (
                sc.scene_uid(),
                sc.render_settings_generation(),
                sc.lighting_generation(),
                sc.transform_generation(),
            );
            if let Some((cached_key, cached_hash)) = cache.get() {
                if cached_key == key {
                    return cached_hash;
                }
            }
            compute_count.set(compute_count.get() + 1);
            let h = hash_render_settings(sc);
            cache.set(Some((key, h)));
            h
        };

        let h0 = lookup(&scene);
        assert_eq!(compute_count.get(), 1);

        // Repeated lookups with unchanged generation counters must be O(1) cache hits.
        assert_eq!(lookup(&scene), h0);
        assert_eq!(lookup(&scene), h0);
        assert_eq!(compute_count.get(), 1);

        let mut history = tessel_core::HistoryStack::new();
        history
            .execute(
                &mut scene,
                tessel_core::Command::CreateVoxelVolume { name: "Vol".into() },
            )
            .unwrap();
        let h_after_node = lookup(&scene);
        assert_eq!(compute_count.get(), 2);
        assert_eq!(lookup(&scene), h_after_node);
        assert_eq!(compute_count.get(), 2);

        let vol_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::SetVoxels {
                    node_id: vol_id,
                    edits: vec![tessel_core::VoxelEdit {
                        coord: VoxelCoord::new(1, 1, 1),
                        color: Some(tessel_core::PaletteIndex::new(2).unwrap()),
                    }],
                },
            )
            .unwrap();
        // Pure voxel edit bumps geometry_gen only, keeping render_settings_hash cache warm.
        assert_eq!(lookup(&scene), h_after_node);
        assert_eq!(compute_count.get(), 2);

        // Mutating post-process settings bumps render_settings_gen -> invalidates cache & updates hash.
        history
            .execute(
                &mut scene,
                tessel_core::Command::SetPostProcess(tessel_core::PostProcessSettings {
                    bloom_enabled: true,
                    bloom_intensity: 1.4,
                    ..tessel_core::PostProcessSettings::default()
                }),
            )
            .unwrap();
        let h_after_pp = lookup(&scene);
        assert_eq!(compute_count.get(), 3);
        assert_ne!(h_after_pp, h_after_node);
        assert_eq!(lookup(&scene), h_after_pp);
        assert_eq!(compute_count.get(), 3);

        // Mutating lighting bumps lighting_gen -> invalidates cache & updates hash.
        history
            .execute(
                &mut scene,
                tessel_core::Command::SetLightingSettings(tessel_core::LightingSettings {
                    key_intensity: 1.75,
                    ..tessel_core::LightingSettings::default()
                }),
            )
            .unwrap();
        let h_after_light = lookup(&scene);
        assert_eq!(compute_count.get(), 4);
        assert_ne!(h_after_light, h_after_pp);

        // A brand-new SceneState with identical default counters has a distinct scene_uid -> cache miss.
        let fresh_scene = SceneState::new();
        let _ = lookup(&fresh_scene);
        assert_eq!(compute_count.get(), 5);
    }
}
