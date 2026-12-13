use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};

use glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::palette::{Palette, PaletteIndex};
use crate::scene::{
    is_node_effectively_visible, select_active_scene_lights, ActiveSceneLight, EnvironmentSettings,
    LightingSettings, NodeId, SceneLightKind, SceneState,
};
use crate::voxel::greedy_mesh_volume;

use super::bake::{
    collect_initial_frontier, edge_fn, fibonacci_cosine_hemisphere, float_to_u8, ray_aabb_hit,
    rgb_to_texture, tangent_basis, BakeMapKind, BakeParams, DILATION_OFFSETS,
};
use super::lowpoly::LowPolyMesh;
use super::polyguard::{evaluate_texture_bake_guard, ABSOLUTE_POLYGUARD_MAX_TRIANGLES};
use super::texture::{MeshTexture, MAX_MESH_TEX_SIZE};

/// Maximum total world-space triangles indexed into a single CPU GI scene BVH (`D2d`).
pub const MAX_GI_SCENE_BVH_TRIANGLES: usize = ABSOLUTE_POLYGUARD_MAX_TRIANGLES * 2;

/// Default maximum linear irradiance range encoded by HDR RGBM lightmaps (`AR3.3`).
pub const DEFAULT_HDR_LIGHTMAP_RANGE: f32 = 8.0;

/// Minimum UV lightmap resolution (`>= 512px`) at which row-parallel Rayon GI raytracing activates (`AR4.3`, `au-027`).
pub const PARALLEL_GI_LIGHTMAP_MIN_RES: u32 = 512;

fn default_gi_one() -> f32 {
    1.0
}

fn default_gi_true() -> bool {
    true
}

fn default_gi_bounces() -> u8 {
    1
}

fn default_hdr_lightmap_range() -> f32 {
    DEFAULT_HDR_LIGHTMAP_RANGE
}

/// Encodes linear HDR irradiance (`>= 0.0`, exceeding `1.0` without clamping) into 8-bit RGBM RGBA
/// using perceptual sqrt compression (`rgb = sqrt(clamp(linear / max_range, 0, 1))`, `m = max(rgb)`),
/// preserving shadow precision and roundtripping cleanly into `Rgba16Float` on GPU (`AR3.3`).
pub fn encode_rgbm_hdr(linear_rgb: Vec3, max_range: f32) -> [u8; 4] {
    let range = if max_range.is_finite() {
        max_range.clamp(1.0, 64.0)
    } else {
        DEFAULT_HDR_LIGHTMAP_RANGE
    };
    let inv_range = 1.0 / range;
    let r_lin = if linear_rgb.x.is_finite() {
        linear_rgb.x.max(0.0)
    } else {
        0.0
    };
    let g_lin = if linear_rgb.y.is_finite() {
        linear_rgb.y.max(0.0)
    } else {
        0.0
    };
    let b_lin = if linear_rgb.z.is_finite() {
        linear_rgb.z.max(0.0)
    } else {
        0.0
    };
    let sr = (r_lin * inv_range).clamp(0.0, 1.0).sqrt();
    let sg = (g_lin * inv_range).clamp(0.0, 1.0).sqrt();
    let sb = (b_lin * inv_range).clamp(0.0, 1.0).sqrt();
    let max_c = sr.max(sg).max(sb);
    if max_c <= 1e-6 {
        return [0, 0, 0, 0];
    }
    let m = (max_c * 255.0).ceil().clamp(1.0, 255.0) / 255.0;
    let inv_m = 1.0 / m;
    [
        float_to_u8(sr * inv_m),
        float_to_u8(sg * inv_m),
        float_to_u8(sb * inv_m),
        float_to_u8(m),
    ]
}

/// Decodes an 8-bit RGBM RGBA texel back into linear HDR irradiance (`[0.0 ..= max_range]`, `AR3.3`).
pub fn decode_rgbm_hdr(rgba: [u8; 4], max_range: f32) -> Vec3 {
    let range = if max_range.is_finite() {
        max_range.clamp(1.0, 64.0)
    } else {
        DEFAULT_HDR_LIGHTMAP_RANGE
    };
    let m = f32::from(rgba[3]) / 255.0;
    let r = (f32::from(rgba[0]) / 255.0) * m;
    let g = (f32::from(rgba[1]) / 255.0) * m;
    let b = (f32::from(rgba[2]) / 255.0) * m;
    Vec3::new(r * r * range, g * g * range, b * b * range)
}

/// Configuration for deterministic CPU Single-Bounce GI Lightmap & Vertex Bounce baking (`D2d`, `AR3.3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GiBakeParams {
    /// Multiplier on direct illumination (key directional sun + active point/spot lights) (`0.0..=4.0`, default `1.0`).
    #[serde(default = "default_gi_one")]
    pub direct_intensity: f32,
    /// Multiplier on 1st-bounce diffuse indirect illumination & emissive color bleed (`0.0..=4.0`, default `1.0`).
    #[serde(default = "default_gi_one")]
    pub bounce_intensity: f32,
    /// Multiplier on sky/hemisphere ambient visibility (`0.0..=4.0`, default `1.0`).
    #[serde(default = "default_gi_one")]
    pub sky_intensity: f32,
    /// Include all visible scene meshes and voxel volumes as world-space occluders and bounce reflectors (`true` default).
    #[serde(default = "default_gi_true")]
    pub include_scene_occluders: bool,
    /// When `true`, encodes the baked lightmap using HDR RGBM (`0.0..=hdr_max_range`) instead of clamping to LDR `[0..1]` (`AR3.3`).
    #[serde(default)]
    pub hdr_lightmap: bool,
    /// Maximum linear HDR radiance represented when `hdr_lightmap` is enabled (`1.0..=64.0`, default `8.0`, `AR3.3`).
    #[serde(default = "default_hdr_lightmap_range")]
    pub hdr_max_range: f32,
    /// Number of diffuse GI bounces (`1` = single bounce default, `2` = optional 2nd-bounce color bleed, `AR4.3`, `au-027`).
    #[serde(default = "default_gi_bounces")]
    pub bounces: u8,
}

impl Default for GiBakeParams {
    fn default() -> Self {
        Self {
            direct_intensity: 1.0,
            bounce_intensity: 1.0,
            sky_intensity: 1.0,
            include_scene_occluders: true,
            hdr_lightmap: false,
            hdr_max_range: DEFAULT_HDR_LIGHTMAP_RANGE,
            bounces: 1,
        }
    }
}

impl GiBakeParams {
    /// Validates finite values and clamps all multipliers into safe physical bounds.
    pub fn validated(&self) -> Result<Self, CoreError> {
        if !self.direct_intensity.is_finite()
            || !self.bounce_intensity.is_finite()
            || !self.sky_intensity.is_finite()
            || !self.hdr_max_range.is_finite()
        {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            direct_intensity: self.direct_intensity.clamp(0.0, 4.0),
            bounce_intensity: self.bounce_intensity.clamp(0.0, 4.0),
            sky_intensity: self.sky_intensity.clamp(0.0, 4.0),
            include_scene_occluders: self.include_scene_occluders,
            hdr_lightmap: self.hdr_lightmap,
            hdr_max_range: self.hdr_max_range.clamp(1.0, 64.0),
            bounces: self.bounces.clamp(1, 2),
        })
    }
}

/// Output of the single-bounce GI bake pass (`D2d`, `AR3.3`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GiBakeOutput {
    pub lightmap: Option<MeshTexture>,
    pub lightmap_hdr_range: f32,
    pub vertex_gi: Option<BTreeMap<usize, [f32; 4]>>,
    pub covered_texels: usize,
    pub scene_triangles: usize,
    pub scene_lights: usize,
}

#[derive(Debug, Clone, Copy)]
struct GiTri {
    p0: Vec3,
    p1: Vec3,
    p2: Vec3,
    n0: Vec3,
    n1: Vec3,
    n2: Vec3,
    uv0: Vec2,
    uv1: Vec2,
    uv2: Vec2,
    aabb_min: Vec3,
    aabb_max: Vec3,
    centroid: Vec3,
    geo_normal: Vec3,
    /// Linear diffuse albedo (already includes palette color, node tint, and metallic diffuse weight).
    albedo_linear: Vec3,
    /// Linear emissive radiance (already scaled by `emissive_intensity`).
    emissive_linear: Vec3,
    /// Optional index into `textures` when the hit mesh has a custom RGBA albedo texture.
    tex_idx: Option<usize>,
    double_sided: bool,
    tri_uid: usize,
    /// Original target mesh vertex indices when this triangle belongs to the target mesh (for vertex GI self-hit exclusion).
    target_src_verts: [usize; 3],
    is_target: bool,
}

#[derive(Debug, Clone, Copy)]
struct GiBvhNode {
    aabb_min: Vec3,
    aabb_max: Vec3,
    left_or_first: u32,
    count: u32,
}

#[derive(Debug, Clone, Copy)]
struct GiRayHit {
    tri_index: usize,
    t: f32,
    w0: f32,
    w1: f32,
    w2: f32,
}

struct GiBvh {
    nodes: Vec<GiBvhNode>,
    tris: Vec<GiTri>,
    scene_min: Vec3,
    scene_max: Vec3,
}

impl GiBvh {
    const MAX_LEAF_TRIS: usize = 4;

    fn build(tris: Vec<GiTri>) -> Self {
        if tris.is_empty() {
            return Self {
                nodes: Vec::new(),
                tris,
                scene_min: Vec3::ZERO,
                scene_max: Vec3::ONE,
            };
        }
        let mut nodes = Vec::with_capacity(tris.len().saturating_mul(2).min(262_144));
        let root_count = tris.len() as u32;
        nodes.push(GiBvhNode {
            aabb_min: Vec3::splat(f32::INFINITY),
            aabb_max: Vec3::splat(f32::NEG_INFINITY),
            left_or_first: 0,
            count: root_count,
        });
        let mut bvh = Self {
            nodes,
            tris,
            scene_min: Vec3::ZERO,
            scene_max: Vec3::ONE,
        };
        bvh.update_bounds(0);
        if let Some(root) = bvh.nodes.first() {
            bvh.scene_min = root.aabb_min;
            bvh.scene_max = root.aabb_max;
        }
        bvh.subdivide(0, 0);
        bvh
    }

    fn update_bounds(&mut self, node_idx: usize) {
        let Some(node) = self.nodes.get(node_idx).copied() else {
            return;
        };
        let start = node.left_or_first as usize;
        let end = start
            .saturating_add(node.count as usize)
            .min(self.tris.len());
        let mut bmin = Vec3::splat(f32::INFINITY);
        let mut bmax = Vec3::splat(f32::NEG_INFINITY);
        for tri in &self.tris[start..end] {
            bmin = bmin.min(tri.aabb_min);
            bmax = bmax.max(tri.aabb_max);
        }
        if let Some(n) = self.nodes.get_mut(node_idx) {
            n.aabb_min = bmin;
            n.aabb_max = bmax;
        }
    }

    fn subdivide(&mut self, node_idx: usize, depth: usize) {
        if depth >= 32 {
            return;
        }
        let Some(node) = self.nodes.get(node_idx).copied() else {
            return;
        };
        let count = node.count as usize;
        if count <= Self::MAX_LEAF_TRIS {
            return;
        }
        let start = node.left_or_first as usize;
        let end = start.saturating_add(count).min(self.tris.len());
        if end <= start + Self::MAX_LEAF_TRIS {
            return;
        }
        let extent = node.aabb_max - node.aabb_min;
        let axis = if extent.y > extent.x && extent.y >= extent.z {
            1
        } else if extent.z > extent.x && extent.z > extent.y {
            2
        } else {
            0
        };
        let split_pos = (node.aabb_min[axis] + node.aabb_max[axis]) * 0.5;
        let mut i = start;
        let mut j = end;
        while i < j {
            if self.tris[i].centroid[axis] < split_pos {
                i += 1;
            } else {
                j -= 1;
                self.tris.swap(i, j);
            }
        }
        let mut left_count = i - start;
        if left_count == 0 || left_count == count {
            left_count = count / 2;
        }
        let right_count = count - left_count;
        if left_count == 0 || right_count == 0 {
            return;
        }
        let left_idx = self.nodes.len();
        let right_idx = left_idx + 1;
        self.nodes.push(GiBvhNode {
            aabb_min: Vec3::splat(f32::INFINITY),
            aabb_max: Vec3::splat(f32::NEG_INFINITY),
            left_or_first: start as u32,
            count: left_count as u32,
        });
        self.nodes.push(GiBvhNode {
            aabb_min: Vec3::splat(f32::INFINITY),
            aabb_max: Vec3::splat(f32::NEG_INFINITY),
            left_or_first: (start + left_count) as u32,
            count: right_count as u32,
        });
        if let Some(n) = self.nodes.get_mut(node_idx) {
            n.left_or_first = left_idx as u32;
            n.count = 0;
        }
        self.update_bounds(left_idx);
        self.update_bounds(right_idx);
        self.subdivide(left_idx, depth + 1);
        self.subdivide(right_idx, depth + 1);
    }

    #[inline]
    fn inv_dir(dir: Vec3) -> Vec3 {
        Vec3::new(
            if dir.x.abs() > 1e-8 {
                1.0 / dir.x
            } else {
                f32::INFINITY
            },
            if dir.y.abs() > 1e-8 {
                1.0 / dir.y
            } else {
                f32::INFINITY
            },
            if dir.z.abs() > 1e-8 {
                1.0 / dir.z
            } else {
                f32::INFINITY
            },
        )
    }

    #[inline]
    fn should_skip(
        tri: &GiTri,
        skip_tri_uid: Option<usize>,
        skip_target_vert: Option<usize>,
    ) -> bool {
        if let Some(uid) = skip_tri_uid {
            if tri.tri_uid == uid {
                return true;
            }
        }
        if let Some(vi) = skip_target_vert {
            if tri.is_target
                && (tri.target_src_verts[0] == vi
                    || tri.target_src_verts[1] == vi
                    || tri.target_src_verts[2] == vi)
            {
                return true;
            }
        }
        false
    }

    fn ray_any_hit(
        &self,
        origin: Vec3,
        dir: Vec3,
        skip_tri_uid: Option<usize>,
        skip_target_vert: Option<usize>,
        max_dist: f32,
    ) -> bool {
        if self.nodes.is_empty() || max_dist <= 1e-5 {
            return false;
        }
        let inv_dir = Self::inv_dir(dir);
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;
        while sp > 0 {
            sp -= 1;
            let Some(node) = self.nodes.get(stack[sp] as usize) else {
                continue;
            };
            if !ray_aabb_hit(origin, dir, inv_dir, node.aabb_min, node.aabb_max, max_dist) {
                continue;
            }
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start
                    .saturating_add(node.count as usize)
                    .min(self.tris.len());
                for tri in &self.tris[start..end] {
                    if Self::should_skip(tri, skip_tri_uid, skip_target_vert) {
                        continue;
                    }
                    if !ray_aabb_hit(origin, dir, inv_dir, tri.aabb_min, tri.aabb_max, max_dist) {
                        continue;
                    }
                    if let Some((t, _, _)) = ray_triangle_bary(origin, dir, tri.p0, tri.p1, tri.p2)
                    {
                        if t > 1e-5 && t <= max_dist {
                            return true;
                        }
                    }
                }
            } else if sp + 2 <= stack.len() {
                stack[sp] = node.left_or_first;
                stack[sp + 1] = node.left_or_first + 1;
                sp += 2;
            }
        }
        false
    }

    fn ray_closest_hit(
        &self,
        origin: Vec3,
        dir: Vec3,
        skip_tri_uid: Option<usize>,
        skip_target_vert: Option<usize>,
        max_dist: f32,
    ) -> Option<GiRayHit> {
        if self.nodes.is_empty() || max_dist <= 1e-5 {
            return None;
        }
        let inv_dir = Self::inv_dir(dir);
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;
        let mut best_t = max_dist;
        let mut best_hit: Option<GiRayHit> = None;
        while sp > 0 {
            sp -= 1;
            let Some(node) = self.nodes.get(stack[sp] as usize) else {
                continue;
            };
            if !ray_aabb_hit(origin, dir, inv_dir, node.aabb_min, node.aabb_max, best_t) {
                continue;
            }
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start
                    .saturating_add(node.count as usize)
                    .min(self.tris.len());
                for (local_i, tri) in self.tris[start..end].iter().enumerate() {
                    if Self::should_skip(tri, skip_tri_uid, skip_target_vert) {
                        continue;
                    }
                    if !ray_aabb_hit(origin, dir, inv_dir, tri.aabb_min, tri.aabb_max, best_t) {
                        continue;
                    }
                    if let Some((t, u, v)) = ray_triangle_bary(origin, dir, tri.p0, tri.p1, tri.p2)
                    {
                        if t > 1e-5 && t < best_t {
                            best_t = t;
                            best_hit = Some(GiRayHit {
                                tri_index: start + local_i,
                                t,
                                w0: (1.0 - u - v).max(0.0),
                                w1: u,
                                w2: v,
                            });
                        }
                    }
                }
            } else if sp + 2 <= stack.len() {
                stack[sp] = node.left_or_first;
                stack[sp + 1] = node.left_or_first + 1;
                sp += 2;
            }
        }
        best_hit
    }
}

/// Exact Moller-Trumbore ray-triangle intersection returning `(t, u, v)` barycentrics.
#[inline]
fn ray_triangle_bary(
    orig: Vec3,
    dir: Vec3,
    v0: Vec3,
    v1: Vec3,
    v2: Vec3,
) -> Option<(f32, f32, f32)> {
    let eps = 1e-6;
    let e1 = v1 - v0;
    let e2 = v2 - v0;
    let h = dir.cross(e2);
    let a = e1.dot(h);
    if a.abs() < eps {
        return None;
    }
    let f = 1.0 / a;
    let s = orig - v0;
    let u = f * s.dot(h);
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = f * dir.dot(q);
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = f * e2.dot(q);
    (t > eps).then_some((t, u, v))
}

#[inline]
fn srgb_to_linear_channel(c: f32) -> f32 {
    let s = if c.is_finite() {
        c.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb_channel(c: f32) -> f32 {
    let l = if c.is_finite() {
        c.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

#[inline]
fn srgb_rgb_to_linear(rgb: [f32; 3]) -> Vec3 {
    Vec3::new(
        srgb_to_linear_channel(rgb[0]),
        srgb_to_linear_channel(rgb[1]),
        srgb_to_linear_channel(rgb[2]),
    )
}

#[inline]
fn palette_entry_albedo_emissive_linear(
    palette: &Palette,
    idx: PaletteIndex,
    node_tint: Vec3,
    mesh_metallic_override: Option<f32>,
    mesh_emissive_override: Option<(Vec3, f32)>,
) -> (Vec3, Vec3) {
    let entry = palette.get(idx);
    let base_srgb = entry.map_or([0.75, 0.75, 0.75], |e| {
        [
            f32::from(e.color.r) / 255.0,
            f32::from(e.color.g) / 255.0,
            f32::from(e.color.b) / 255.0,
        ]
    });
    let base_lin = srgb_rgb_to_linear(base_srgb) * node_tint;
    let metallic = mesh_metallic_override
        .unwrap_or_else(|| entry.map_or(0.0, |e| e.metallic))
        .clamp(0.0, 1.0);
    let diff_albedo = base_lin * (1.0 - metallic * 0.65);

    let emissive_lin = if let Some((em, intensity)) = mesh_emissive_override {
        em * intensity.max(0.0)
    } else {
        let em_strength = entry.map_or(0.0, |e| e.emissive).max(0.0);
        base_lin * em_strength
    };
    (diff_albedo, emissive_lin)
}

#[inline]
fn sample_texture_linear(tex: &MeshTexture, uv: Vec2) -> Vec3 {
    if tex.width == 0 || tex.height == 0 || tex.rgba.len() < 4 {
        return Vec3::ONE;
    }
    let u = uv.x.clamp(0.0, 1.0);
    let v = uv.y.clamp(0.0, 1.0);
    let x = ((u * (tex.width as f32)).floor() as u32).min(tex.width - 1) as usize;
    let y = ((v * (tex.height as f32)).floor() as u32).min(tex.height - 1) as usize;
    let off = (y * (tex.width as usize) + x) * 4;
    if off + 3 >= tex.rgba.len() {
        return Vec3::ONE;
    }
    Vec3::new(
        srgb_to_linear_channel(f32::from(tex.rgba[off]) / 255.0),
        srgb_to_linear_channel(f32::from(tex.rgba[off + 1]) / 255.0),
        srgb_to_linear_channel(f32::from(tex.rgba[off + 2]) / 255.0),
    )
}

/// Transforms a local-space normal to world space using the exact 3x3 cofactor formula matching
/// `assets/shaders/common/model_transform.wgsl` so non-uniform scales & reflections stay accurate.
#[inline]
fn transform_world_normal(world_mat: &Mat4, local_n: Vec3) -> Vec3 {
    let c0 = world_mat.x_axis.truncate();
    let c1 = world_mat.y_axis.truncate();
    let c2 = world_mat.z_axis.truncate();
    let cof0 = c1.cross(c2);
    let cof1 = c2.cross(c0);
    let cof2 = c0.cross(c1);
    let det = c0.dot(cof0);
    if det.abs() <= 1e-8 {
        return local_n.normalize_or_zero();
    }
    let sgn = if det >= 0.0 { 1.0 } else { -1.0 };
    let wn = (cof0 * local_n.x + cof1 * local_n.y + cof2 * local_n.z) * sgn;
    let len = wn.length();
    if len > 1e-5 {
        wn / len
    } else {
        local_n.normalize_or_zero()
    }
}

/// Computes the directional key light vector from `(light_azimuth, light_elevation)`, matching
/// `tessel-render::camera::OrbitCamera::to_uniform`.
#[inline]
pub(crate) fn key_light_direction(light_azimuth: f32, light_elevation: f32) -> Vec3 {
    let safe_az = if light_azimuth.is_finite() {
        light_azimuth
    } else {
        0.72
    };
    let safe_el = if light_elevation.is_finite() {
        light_elevation
    } else {
        0.92
    };
    let cos_e = safe_el.cos();
    let d = Vec3::new(cos_e * safe_az.sin(), safe_el.sin(), cos_e * safe_az.cos());
    let len = d.length();
    if len > 1e-5 {
        d / len
    } else {
        Vec3::new(0.4, 0.8, 0.4).normalize()
    }
}

#[inline]
fn hash_u32_2d(a: u32, b: u32) -> u32 {
    let mut x = a.wrapping_mul(0x9e37_79b1) ^ b.wrapping_mul(0x85eb_ca77);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2c1b_3c6d);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297a_2d39);
    x ^= x >> 15;
    x
}

struct GiLightingContext<'a> {
    key_dir: Vec3,
    key_radiance: Vec3,
    hemi_sky_lin: Vec3,
    hemi_ground_lin: Vec3,
    hemi_scale: f32,
    active_lights: Vec<GiPunctualLight>,
    textures: Vec<&'a MeshTexture>,
    direct_intensity: f32,
    bounce_intensity: f32,
    sky_intensity: f32,
    bounces: u8,
    shadow_max_dist: f32,
    bounce_max_dist: f32,
    bias: f32,
}

#[derive(Debug, Clone, Copy)]
struct GiPunctualLight {
    is_spot: bool,
    position: Vec3,
    forward: Vec3,
    color_intensity: Vec3,
    range: f32,
    cos_inner: f32,
    cos_outer: f32,
}

impl<'a> GiLightingContext<'a> {
    #[allow(clippy::too_many_arguments)]
    fn from_lighting_env(
        light_azimuth: f32,
        light_elevation: f32,
        lighting: &LightingSettings,
        env: &EnvironmentSettings,
        scene_lights: &[Option<ActiveSceneLight>],
        textures: Vec<&'a MeshTexture>,
        gi_params: &GiBakeParams,
        shadow_max_dist: f32,
        bounce_max_dist: f32,
        bias: f32,
    ) -> Self {
        let key_dir = key_light_direction(light_azimuth, light_elevation);
        let key_col = srgb_rgb_to_linear(lighting.key_light_color);
        let key_int = if lighting.key_intensity.is_finite() {
            lighting.key_intensity.clamp(0.0, 3.0)
        } else {
            1.0
        };
        // Matches `mesh_3d.wgsl` diffuse key light scaling (`ndl * 0.68 * key_intensity`).
        let key_radiance = key_col * (key_int * 0.68);

        let amb = if lighting.ambient_intensity.is_finite() {
            lighting.ambient_intensity.clamp(0.0, 2.0)
        } else {
            1.0
        };
        let hemi_int = if env.hemisphere_intensity.is_finite() {
            env.hemisphere_intensity.clamp(0.0, 3.0)
        } else {
            1.0
        };
        let hemi_sky_lin = srgb_rgb_to_linear(env.hemisphere_sky_color);
        let hemi_ground_lin = srgb_rgb_to_linear(env.hemisphere_ground_color);
        // Matches `ibl_and_hemisphere.wgsl::eval_hemisphere_light`: `hemi_color * 0.55 * hemi_intensity * amb_scale`.
        let hemi_scale = 0.55 * hemi_int * amb;

        let mut active_lights = Vec::new();
        for entry in scene_lights.iter().flatten() {
            if entry.light.kind == SceneLightKind::Rim {
                continue;
            }
            let intensity = if entry.light.intensity.is_finite() {
                entry.light.intensity.clamp(0.0, 50.0)
            } else {
                0.0
            };
            if intensity <= 1e-5 {
                continue;
            }
            let outer_rad = entry.light.outer_cone_deg.clamp(1.0, 89.5).to_radians();
            let inner_rad = entry
                .light
                .inner_cone_deg
                .clamp(0.0, entry.light.outer_cone_deg.min(89.0))
                .to_radians();
            active_lights.push(GiPunctualLight {
                is_spot: entry.light.kind == SceneLightKind::Spot,
                position: entry.world_position,
                forward: entry.world_direction.normalize_or_zero(),
                color_intensity: srgb_rgb_to_linear(entry.light.color) * (intensity * 0.68),
                range: entry.light.range.clamp(0.05, 500.0),
                cos_inner: inner_rad.cos(),
                cos_outer: outer_rad.cos(),
            });
        }

        Self {
            key_dir,
            key_radiance,
            hemi_sky_lin,
            hemi_ground_lin,
            hemi_scale,
            active_lights,
            textures,
            direct_intensity: gi_params.direct_intensity,
            bounce_intensity: gi_params.bounce_intensity,
            sky_intensity: gi_params.sky_intensity,
            bounces: gi_params.bounces.clamp(1, 2),
            shadow_max_dist,
            bounce_max_dist,
            bias,
        }
    }

    #[inline]
    fn eval_sky_radiance(&self, dir: Vec3) -> Vec3 {
        let up_factor = (dir.y * 0.5 + 0.5).clamp(0.0, 1.0);
        self.hemi_ground_lin.lerp(self.hemi_sky_lin, up_factor)
            * (self.hemi_scale * self.sky_intensity)
    }

    fn eval_direct_irradiance(
        &self,
        origin: Vec3,
        shading_n: Vec3,
        bvh: &GiBvh,
        skip_tri_uid: Option<usize>,
        skip_target_vert: Option<usize>,
    ) -> Vec3 {
        if self.direct_intensity <= 1e-5 || shading_n.length_squared() < 1e-6 {
            return Vec3::ZERO;
        }
        let mut accum = Vec3::ZERO;

        // 1. Directional key sun light with shadow ray visibility.
        let key_ndl = shading_n.dot(self.key_dir).max(0.0);
        if key_ndl > 0.0
            && self.key_radiance.max_element() > 1e-5
            && !bvh.ray_any_hit(
                origin,
                self.key_dir,
                skip_tri_uid,
                skip_target_vert,
                self.shadow_max_dist,
            )
        {
            accum += self.key_radiance * key_ndl;
        }

        // 2. Active scene Point & Spot lights (exact `multi_light.wgsl` attenuation + shadow rays).
        for light in &self.active_lights {
            let to_light = light.position - origin;
            let dist_sq = to_light.length_squared();
            let dist = dist_sq.max(1e-8).sqrt();
            if dist >= light.range {
                continue;
            }
            let l_dir = to_light / dist;
            let ndl = shading_n.dot(l_dir).max(0.0);
            if ndl <= 0.0 {
                continue;
            }
            let ratio = dist / light.range;
            let ratio2 = ratio * ratio;
            let window = (1.0 - ratio2 * ratio2).clamp(0.0, 1.0);
            let mut atten = (window * window) / (dist_sq + 0.5);
            if light.is_spot {
                let cos_theta = (-l_dir).dot(light.forward).clamp(-1.0, 1.0);
                let denom = (light.cos_inner - light.cos_outer).max(1e-4);
                let t = ((cos_theta - light.cos_outer) / denom).clamp(0.0, 1.0);
                atten *= t * t * (3.0 - 2.0 * t);
            }
            if atten <= 1e-5 {
                continue;
            }
            let max_t = (dist - self.bias * 2.0).max(0.0);
            if max_t > 1e-4 && bvh.ray_any_hit(origin, l_dir, skip_tri_uid, skip_target_vert, max_t)
            {
                continue;
            }
            accum += light.color_intensity * (atten * ndl);
        }

        accum * self.direct_intensity
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_sample_point(
        &self,
        world_pos: Vec3,
        shading_n: Vec3,
        geo_n: Vec3,
        hemi_dirs: &[Vec3],
        bvh: &GiBvh,
        skip_tri_uid: Option<usize>,
        skip_target_vert: Option<usize>,
        rot_angle: f32,
    ) -> Vec3 {
        let origin = world_pos + geo_n * self.bias;
        let direct =
            self.eval_direct_irradiance(origin, shading_n, bvh, skip_tri_uid, skip_target_vert);

        if hemi_dirs.is_empty()
            || (self.bounce_intensity <= 1e-5 && self.sky_intensity <= 1e-5)
            || shading_n.length_squared() < 1e-6
        {
            return direct;
        }

        let (t_base, b_base) = tangent_basis(shading_n);
        let (sa, ca) = rot_angle.sin_cos();
        let t_axis = t_base * ca + b_base * sa;
        let b_axis = -t_base * sa + b_base * ca;

        let mut indirect_accum = Vec3::ZERO;
        for &local in hemi_dirs {
            let dir =
                (t_axis * local.x + b_axis * local.y + shading_n * local.z).normalize_or_zero();
            if dir.length_squared() < 1e-6 {
                continue;
            }
            if let Some(hit) = bvh.ray_closest_hit(
                origin,
                dir,
                skip_tri_uid,
                skip_target_vert,
                self.bounce_max_dist,
            ) {
                if self.bounce_intensity <= 1e-5 {
                    continue;
                }
                let Some(tri) = bvh.tris.get(hit.tri_index) else {
                    continue;
                };
                let mut hit_n =
                    (tri.n0 * hit.w0 + tri.n1 * hit.w1 + tri.n2 * hit.w2).normalize_or_zero();
                if hit_n.length_squared() < 1e-6 {
                    hit_n = tri.geo_normal;
                }
                let mut hit_geo_n = tri.geo_normal;
                if hit_n.dot(-dir) <= 0.0 {
                    if tri.double_sided {
                        hit_n = -hit_n;
                        hit_geo_n = -hit_geo_n;
                    } else {
                        // Backface hit on single-sided geometry blocks sky without leaking interior light.
                        continue;
                    }
                }
                let hit_pos = origin + dir * hit.t;
                let hit_origin = hit_pos + hit_geo_n * self.bias;
                let hit_direct =
                    self.eval_direct_irradiance(hit_origin, hit_n, bvh, Some(tri.tri_uid), None);

                let hit_albedo = self.sample_tri_albedo(tri, hit.w0, hit.w1, hit.w2);

                // Optional 2nd-bounce indirect illumination (`AR4.3`, `au-027`): traces a compact
                // deterministic cosine-hemisphere subset from the 1st-bounce hit point so light
                // bouncing twice (e.g. Sun -> Wall A -> Wall B -> Target) propagates accurately.
                let hit_second_bounce = if self.bounces >= 2 && !hemi_dirs.is_empty() {
                    let h2 = hash_u32_2d(tri.tri_uid as u32, (hit.t * 4096.0) as u32);
                    let rot2 = (h2 as f32 / (u32::MAX as f32)) * TAU;
                    self.eval_second_bounce_irradiance(
                        hit_origin,
                        hit_n,
                        hemi_dirs,
                        bvh,
                        tri.tri_uid,
                        rot2,
                    )
                } else {
                    Vec3::ZERO
                };

                // Cosine-weighted hemisphere estimator cancels Lambertian 1/pi: reflected bounce
                // irradiance contribution equals `albedo * (direct + second_bounce) + emissive`.
                let bounced = hit_albedo * (hit_direct + hit_second_bounce) + tri.emissive_linear;
                indirect_accum += bounced * self.bounce_intensity;
            } else if self.sky_intensity > 1e-5 {
                indirect_accum += self.eval_sky_radiance(dir);
            }
        }

        direct + indirect_accum / (hemi_dirs.len() as f32)
    }

    #[inline]
    fn sample_tri_albedo(&self, tri: &GiTri, w0: f32, w1: f32, w2: f32) -> Vec3 {
        if let Some(t_idx) = tri.tex_idx {
            if let Some(tex) = self.textures.get(t_idx) {
                let hit_uv = tri.uv0 * w0 + tri.uv1 * w1 + tri.uv2 * w2;
                return sample_texture_linear(tex, hit_uv) * tri.albedo_linear;
            }
        }
        tri.albedo_linear
    }

    fn eval_second_bounce_irradiance(
        &self,
        origin: Vec3,
        shading_n: Vec3,
        hemi_dirs: &[Vec3],
        bvh: &GiBvh,
        skip_tri_uid: usize,
        rot_angle: f32,
    ) -> Vec3 {
        let step = (hemi_dirs.len() / 8).max(1);
        let (t_base, b_base) = tangent_basis(shading_n);
        let (sa, ca) = rot_angle.sin_cos();
        let t_axis = t_base * ca + b_base * sa;
        let b_axis = -t_base * sa + b_base * ca;

        let mut accum = Vec3::ZERO;
        let mut count = 0usize;
        for &local in hemi_dirs.iter().step_by(step).take(8) {
            let dir =
                (t_axis * local.x + b_axis * local.y + shading_n * local.z).normalize_or_zero();
            if dir.length_squared() < 1e-6 {
                continue;
            }
            count += 1;
            if let Some(hit) =
                bvh.ray_closest_hit(origin, dir, Some(skip_tri_uid), None, self.bounce_max_dist)
            {
                let Some(tri) = bvh.tris.get(hit.tri_index) else {
                    continue;
                };
                let mut hit_n =
                    (tri.n0 * hit.w0 + tri.n1 * hit.w1 + tri.n2 * hit.w2).normalize_or_zero();
                if hit_n.length_squared() < 1e-6 {
                    hit_n = tri.geo_normal;
                }
                let mut hit_geo_n = tri.geo_normal;
                if hit_n.dot(-dir) <= 0.0 {
                    if tri.double_sided {
                        hit_n = -hit_n;
                        hit_geo_n = -hit_geo_n;
                    } else {
                        continue;
                    }
                }
                let hit_pos = origin + dir * hit.t;
                let hit_origin = hit_pos + hit_geo_n * self.bias;
                let hit_direct =
                    self.eval_direct_irradiance(hit_origin, hit_n, bvh, Some(tri.tri_uid), None);
                let hit_albedo = self.sample_tri_albedo(tri, hit.w0, hit.w1, hit.w2);
                accum += (hit_albedo * hit_direct + tri.emissive_linear) * self.bounce_intensity;
            } else if self.sky_intensity > 1e-5 {
                accum += self.eval_sky_radiance(dir);
            }
        }
        if count > 0 {
            accum / (count as f32)
        } else {
            Vec3::ZERO
        }
    }
}

/// Pushes a `LowPolyMesh` instance's world-space triangles into `tris`, returning the starting
/// `tri_uid` for target-mesh triangles.
#[allow(clippy::too_many_arguments)]
fn append_lowpoly_to_gi_tris<'a>(
    mesh: &'a LowPolyMesh,
    world_mat: Mat4,
    palette: &Palette,
    node_tint: Vec3,
    is_target: bool,
    tris: &mut Vec<GiTri>,
    textures: &mut Vec<&'a MeshTexture>,
) -> Result<usize, CoreError> {
    let tri_mesh = mesh.to_triangulated_flat();
    let tri_count = tri_mesh.indices.len() / 3;
    if tris.len().saturating_add(tri_count) > MAX_GI_SCENE_BVH_TRIANGLES {
        return Err(CoreError::PolycountGuardExceeded {
            operation: "mesh_bake_maps (GI scene BVH)".into(),
            estimated: tris.len().saturating_add(tri_count) as u64,
            limit: MAX_GI_SCENE_BVH_TRIANGLES as u64,
            reason: "Total visible scene triangles exceed CPU GI BVH safety cap. Pass 'include_scene_occluders: false' or hide distant geometry.".into(),
        });
    }

    let start_uid = tris.len();
    let tex_idx = mesh.texture.as_ref().map(|tex| {
        let idx = textures.len();
        textures.push(tex);
        idx
    });
    let det_neg = world_mat.determinant() < 0.0;
    let has_custom_mat = mesh.texture.is_some()
        || mesh.material.metallic != 0.0
        || (mesh.material.roughness - 0.85).abs() >= 1e-4
        || mesh.material.emissive != [0.0, 0.0, 0.0];
    let mesh_metallic_opt = has_custom_mat.then_some(mesh.material.metallic);
    let mesh_emissive_opt = if mesh.material.emissive.iter().any(|&c| c > 0.0) {
        Some((
            srgb_rgb_to_linear(mesh.material.emissive),
            mesh.material.emissive_intensity.clamp(0.0, 20.0),
        ))
    } else if has_custom_mat {
        Some((Vec3::ZERO, 0.0))
    } else {
        None
    };

    for t in 0..tri_count {
        let i0 = tri_mesh.indices[t * 3] as usize;
        let i1 = tri_mesh.indices[t * 3 + 1] as usize;
        let i2 = tri_mesh.indices[t * 3 + 2] as usize;
        let v0 = tri_mesh.vertices[i0];
        let v1 = tri_mesh.vertices[i1];
        let v2 = tri_mesh.vertices[i2];

        let p0 = world_mat.transform_point3(Vec3::from_array(v0.position));
        let p1 = world_mat.transform_point3(Vec3::from_array(v1.position));
        let p2 = world_mat.transform_point3(Vec3::from_array(v2.position));
        if !p0.is_finite() || !p1.is_finite() || !p2.is_finite() {
            continue;
        }
        let mut geo_normal = (p1 - p0).cross(p2 - p0).normalize_or_zero();
        if det_neg {
            geo_normal = -geo_normal;
        }
        let n0 = transform_world_normal(&world_mat, Vec3::from_array(v0.normal));
        let n1 = transform_world_normal(&world_mat, Vec3::from_array(v1.normal));
        let n2 = transform_world_normal(&world_mat, Vec3::from_array(v2.normal));

        let (albedo_linear, emissive_linear) = if tex_idx.is_some() {
            let diff_w = 1.0 - mesh.material.metallic.clamp(0.0, 1.0) * 0.65;
            let em = mesh_emissive_opt.map_or(Vec3::ZERO, |(e, i)| e * i);
            (node_tint * diff_w, em)
        } else {
            palette_entry_albedo_emissive_linear(
                palette,
                v0.palette_index,
                node_tint,
                mesh_metallic_opt,
                mesh_emissive_opt,
            )
        };

        let src_verts = if is_target {
            [
                tri_mesh.source_indices.get(i0).copied().unwrap_or(0),
                tri_mesh.source_indices.get(i1).copied().unwrap_or(0),
                tri_mesh.source_indices.get(i2).copied().unwrap_or(0),
            ]
        } else {
            [usize::MAX; 3]
        };

        let uid = tris.len();
        tris.push(GiTri {
            p0,
            p1,
            p2,
            n0: if n0.length_squared() > 1e-6 {
                n0
            } else {
                geo_normal
            },
            n1: if n1.length_squared() > 1e-6 {
                n1
            } else {
                geo_normal
            },
            n2: if n2.length_squared() > 1e-6 {
                n2
            } else {
                geo_normal
            },
            uv0: Vec2::from_array(v0.uv),
            uv1: Vec2::from_array(v1.uv),
            uv2: Vec2::from_array(v2.uv),
            aabb_min: p0.min(p1).min(p2),
            aabb_max: p0.max(p1).max(p2),
            centroid: (p0 + p1 + p2) * (1.0 / 3.0),
            geo_normal,
            albedo_linear,
            emissive_linear,
            tex_idx,
            double_sided: mesh.material.double_sided,
            tri_uid: uid,
            target_src_verts: src_verts,
            is_target,
        });
    }
    Ok(start_uid)
}

fn append_voxel_volume_to_gi_tris(
    volume: &crate::voxel::VoxelVolume,
    unit_scale: f32,
    world_mat: Mat4,
    palette: &Palette,
    node_tint: Vec3,
    tris: &mut Vec<GiTri>,
) -> Result<(), CoreError> {
    if volume.is_empty() {
        return Ok(());
    }
    let mesh = greedy_mesh_volume(volume, unit_scale);
    let tri_count = mesh.indices.len() / 3;
    if tris.len().saturating_add(tri_count) > MAX_GI_SCENE_BVH_TRIANGLES {
        return Err(CoreError::PolycountGuardExceeded {
            operation: "mesh_bake_maps (GI scene BVH)".into(),
            estimated: tris.len().saturating_add(tri_count) as u64,
            limit: MAX_GI_SCENE_BVH_TRIANGLES as u64,
            reason: "Total visible scene triangles exceed CPU GI BVH safety cap. Pass 'include_scene_occluders: false' or hide distant geometry.".into(),
        });
    }
    let det_neg = world_mat.determinant() < 0.0;
    for t in 0..tri_count {
        let i0 = mesh.indices[t * 3] as usize;
        let i1 = mesh.indices[t * 3 + 1] as usize;
        let i2 = mesh.indices[t * 3 + 2] as usize;
        let v0 = mesh.vertices[i0];
        let v1 = mesh.vertices[i1];
        let v2 = mesh.vertices[i2];
        let p0 = world_mat.transform_point3(Vec3::from_array(v0.position));
        let p1 = world_mat.transform_point3(Vec3::from_array(v1.position));
        let p2 = world_mat.transform_point3(Vec3::from_array(v2.position));
        if !p0.is_finite() || !p1.is_finite() || !p2.is_finite() {
            continue;
        }
        let mut geo_normal = (p1 - p0).cross(p2 - p0).normalize_or_zero();
        if det_neg {
            geo_normal = -geo_normal;
        }
        let n = transform_world_normal(&world_mat, Vec3::from_array(v0.normal));
        let final_n = if n.length_squared() > 1e-6 {
            n
        } else {
            geo_normal
        };
        let (albedo_linear, emissive_linear) =
            palette_entry_albedo_emissive_linear(palette, v0.palette_index, node_tint, None, None);
        let uid = tris.len();
        tris.push(GiTri {
            p0,
            p1,
            p2,
            n0: final_n,
            n1: final_n,
            n2: final_n,
            uv0: Vec2::ZERO,
            uv1: Vec2::ZERO,
            uv2: Vec2::ZERO,
            aabb_min: p0.min(p1).min(p2),
            aabb_max: p0.max(p1).max(p2),
            centroid: (p0 + p1 + p2) * (1.0 / 3.0),
            geo_normal,
            albedo_linear,
            emissive_linear,
            tex_idx: None,
            double_sided: false,
            tri_uid: uid,
            target_src_verts: [usize::MAX; 3],
            is_target: false,
        });
    }
    Ok(())
}

/// Multi-source BFS frontier dilation for RGB lightmap textures to avoid dark UV seam halos.
fn dilate_rgb(buf: &mut [[u8; 3]], covered: &[bool], res: u32, passes: u32) {
    if passes == 0 || res == 0 {
        return;
    }
    let w = res as usize;
    let size = res as i32;
    let mut mask = covered.to_vec();
    let (mut queued, mut frontier) = collect_initial_frontier(covered, res);
    let mut next_frontier = Vec::new();
    let mut updates: Vec<(usize, [u8; 3])> = Vec::new();

    for _ in 0..passes {
        if frontier.is_empty() {
            break;
        }
        updates.clear();
        next_frontier.clear();
        for &idx in &frontier {
            let x = (idx % w) as i32;
            let y = (idx / w) as i32;
            let mut sum_r = 0u32;
            let mut sum_g = 0u32;
            let mut sum_b = 0u32;
            let mut cnt = 0u32;
            for (dx, dy) in DILATION_OFFSETS {
                let nx = x + dx;
                let ny = y + dy;
                if nx >= 0 && nx < size && ny >= 0 && ny < size {
                    let n_idx = (ny as usize) * w + (nx as usize);
                    if mask[n_idx] {
                        let px = buf[n_idx];
                        sum_r += u32::from(px[0]);
                        sum_g += u32::from(px[1]);
                        sum_b += u32::from(px[2]);
                        cnt += 1;
                    } else if !queued[n_idx] {
                        queued[n_idx] = true;
                        next_frontier.push(n_idx);
                    }
                }
            }
            if let (Some(r), Some(g), Some(b)) = (
                sum_r.checked_div(cnt),
                sum_g.checked_div(cnt),
                sum_b.checked_div(cnt),
            ) {
                updates.push((idx, [r as u8, g as u8, b as u8]));
            }
        }
        for &(idx, rgb) in &updates {
            buf[idx] = rgb;
            mask[idx] = true;
        }
        std::mem::swap(&mut frontier, &mut next_frontier);
    }
}

/// Multi-source BFS frontier dilation in linear HDR space for RGBM lightmaps (`AR3.3`),
/// averaging decoded linear HDR irradiance across covered neighbors before re-encoding RGBM.
fn dilate_hdr_linear(buf: &mut [Vec3], covered: &[bool], res: u32, passes: u32) {
    if passes == 0 || res == 0 {
        return;
    }
    let w = res as usize;
    let size = res as i32;
    let mut mask = covered.to_vec();
    let (mut queued, mut frontier) = collect_initial_frontier(covered, res);
    let mut next_frontier = Vec::new();
    let mut updates: Vec<(usize, Vec3)> = Vec::new();

    for _ in 0..passes {
        if frontier.is_empty() {
            break;
        }
        updates.clear();
        next_frontier.clear();
        for &idx in &frontier {
            let x = (idx % w) as i32;
            let y = (idx / w) as i32;
            let mut sum = Vec3::ZERO;
            let mut cnt = 0u32;
            for (dx, dy) in DILATION_OFFSETS {
                let nx = x + dx;
                let ny = y + dy;
                if nx >= 0 && nx < size && ny >= 0 && ny < size {
                    let n_idx = (ny as usize) * w + (nx as usize);
                    if mask[n_idx] {
                        sum += buf[n_idx];
                        cnt += 1;
                    } else if !queued[n_idx] {
                        queued[n_idx] = true;
                        next_frontier.push(n_idx);
                    }
                }
            }
            if cnt > 0 {
                updates.push((idx, sum / (cnt as f32)));
            }
        }
        for &(idx, hdr) in &updates {
            buf[idx] = hdr;
            mask[idx] = true;
        }
        std::mem::swap(&mut frontier, &mut next_frontier);
    }
}

/// Evaluates Single-Bounce GI Lightmap and/or Vertex Bounce GI for `mesh` in standalone mode
/// (self-shadowing + self-bounce using default studio lighting & palette).
pub(crate) fn bake_single_bounce_gi_standalone(
    mesh: &LowPolyMesh,
    params: &BakeParams,
    gi_params: &GiBakeParams,
) -> Result<GiBakeOutput, CoreError> {
    let gi = gi_params.validated()?;
    let palette = Palette::default();
    let lighting = LightingSettings::default();
    let env = EnvironmentSettings::dark_studio();
    let mut tris = Vec::new();
    let mut textures = Vec::new();
    let target_start_uid = append_lowpoly_to_gi_tris(
        mesh,
        Mat4::IDENTITY,
        &palette,
        Vec3::ONE,
        true,
        &mut tris,
        &mut textures,
    )?;
    bake_gi_core(
        mesh,
        Mat4::IDENTITY,
        target_start_uid,
        tris,
        textures,
        0.72,
        0.92,
        &lighting,
        &env,
        &[],
        params,
        &gi,
    )
}

/// Evaluates Single-Bounce GI Lightmap and/or Vertex Bounce GI for `node_id` inside `scene`
/// using world-space scene occluders, palette/texture bounce albedos, emissive emitters,
/// directional key light, sky hemisphere, and active Point/Spot `SceneLight` nodes (`D2d`).
pub(crate) fn bake_single_bounce_gi_in_scene(
    scene: &SceneState,
    node_id: NodeId,
    params: &BakeParams,
    gi_params: &GiBakeParams,
) -> Result<GiBakeOutput, CoreError> {
    let gi = gi_params.validated()?;
    let target_mesh = scene
        .lowpoly_meshes
        .get(&node_id)
        .ok_or(CoreError::LowPolyMeshNotFound(node_id))?;

    let world_table = scene.cached_world_matrices();
    let target_world_mat = world_table.get(node_id).unwrap_or(Mat4::IDENTITY);
    let target_tint = scene
        .node_material_overrides
        .get(&node_id)
        .map_or(Vec3::ONE, |ov| {
            Vec3::new(
                ov.color_tint[0].clamp(0.0, 2.0),
                ov.color_tint[1].clamp(0.0, 2.0),
                ov.color_tint[2].clamp(0.0, 2.0),
            )
        });

    let mut tris = Vec::new();
    let mut textures = Vec::new();

    // Always index target mesh first at `target_start_uid = 0` so target triangle UIDs stay 1:1.
    let target_start_uid = append_lowpoly_to_gi_tris(
        target_mesh,
        target_world_mat,
        &scene.palette,
        target_tint,
        true,
        &mut tris,
        &mut textures,
    )?;

    if gi.include_scene_occluders {
        for (&other_id, other_mesh) in &scene.lowpoly_meshes {
            if other_id == node_id || other_mesh.faces.is_empty() {
                continue;
            }
            if !is_node_effectively_visible(scene, other_id) || !other_mesh.material.cast_shadow {
                continue;
            }
            let base_mat = world_table.get(other_id).unwrap_or(Mat4::IDENTITY);
            let tint = scene
                .node_material_overrides
                .get(&other_id)
                .map_or(Vec3::ONE, |ov| {
                    Vec3::new(
                        ov.color_tint[0].clamp(0.0, 2.0),
                        ov.color_tint[1].clamp(0.0, 2.0),
                        ov.color_tint[2].clamp(0.0, 2.0),
                    )
                });
            append_lowpoly_to_gi_tris(
                other_mesh,
                base_mat,
                &scene.palette,
                tint,
                false,
                &mut tris,
                &mut textures,
            )?;
            if let Some(instances) = scene.mesh_instances.get(&other_id) {
                for tr in instances {
                    let inst_mat = Mat4::from_scale_rotation_translation(
                        tr.scale,
                        crate::character::safe_quat_normalize(tr.rotation),
                        tr.translation,
                    );
                    append_lowpoly_to_gi_tris(
                        other_mesh,
                        base_mat * inst_mat,
                        &scene.palette,
                        tint,
                        false,
                        &mut tris,
                        &mut textures,
                    )?;
                }
            }
        }
        for (&vox_id, vol) in &scene.voxel_volumes {
            if vol.is_empty() || !is_node_effectively_visible(scene, vox_id) {
                continue;
            }
            let base_mat = world_table.get(vox_id).unwrap_or(Mat4::IDENTITY);
            let tint = scene
                .node_material_overrides
                .get(&vox_id)
                .map_or(Vec3::ONE, |ov| {
                    Vec3::new(
                        ov.color_tint[0].clamp(0.0, 2.0),
                        ov.color_tint[1].clamp(0.0, 2.0),
                        ov.color_tint[2].clamp(0.0, 2.0),
                    )
                });
            append_voxel_volume_to_gi_tris(
                vol,
                scene.unit_scale,
                base_mat,
                &scene.palette,
                tint,
                &mut tris,
            )?;
        }
    }

    let (active_lights, light_count) = select_active_scene_lights(scene);
    bake_gi_core(
        target_mesh,
        target_world_mat,
        target_start_uid,
        tris,
        textures,
        scene.light_azimuth,
        scene.light_elevation,
        &scene.lighting,
        &scene.environment,
        &active_lights[..light_count],
        params,
        &gi,
    )
}

#[allow(clippy::too_many_arguments)]
fn bake_gi_core<'a>(
    target_mesh: &'a LowPolyMesh,
    target_world_mat: Mat4,
    target_start_uid: usize,
    tris: Vec<GiTri>,
    textures: Vec<&'a MeshTexture>,
    light_azimuth: f32,
    light_elevation: f32,
    lighting: &LightingSettings,
    env: &EnvironmentSettings,
    active_lights: &[Option<ActiveSceneLight>],
    params: &BakeParams,
    gi_params: &GiBakeParams,
) -> Result<GiBakeOutput, CoreError> {
    let want_lightmap = params.maps.contains(&BakeMapKind::Lightmap);
    let want_vertex_gi = params.maps.contains(&BakeMapKind::VertexGi);
    if !want_lightmap && !want_vertex_gi {
        return Ok(GiBakeOutput {
            lightmap: None,
            lightmap_hdr_range: 0.0,
            vertex_gi: None,
            covered_texels: 0,
            scene_triangles: 0,
            scene_lights: 0,
        });
    }

    let tri_mesh = target_mesh.to_triangulated_flat();
    let target_tri_count = tri_mesh.indices.len() / 3;
    if target_tri_count == 0 {
        return Err(CoreError::OutOfBounds);
    }

    let res = params.resolution.clamp(16, MAX_MESH_TEX_SIZE);
    let samples = params.samples.clamp(4, 64);
    let dilation_px = params.dilation_px.clamp(0, 16);

    // Enforce Polycount & Ray-Work Budget Guard before tracing (`D2c`/`D2d`).
    // Lightmap casts hemisphere bounce rays + secondary direct shadow rays (~2x AO cost).
    let gi_ray_units = if want_lightmap { 2 } else { 0 };
    evaluate_texture_bake_guard(
        "mesh_bake_maps",
        target_tri_count,
        res,
        samples,
        gi_ray_units,
        params.max_triangles,
    )
    .into_result()?;

    let scene_triangles = tris.len();
    let bvh = GiBvh::build(tris);
    let scene_diag = (bvh.scene_max - bvh.scene_min).length().max(1e-2);
    let bounce_max_dist = if params.max_distance > 0.0 && params.max_distance.is_finite() {
        params.max_distance.clamp(1e-3, 100.0)
    } else {
        (scene_diag * 1.5).clamp(1.0, 100.0)
    };
    let shadow_max_dist = (scene_diag * 2.5).clamp(2.0, 500.0);
    let bias = if params.bias > 0.0 && params.bias.is_finite() {
        params.bias.clamp(1e-5, bounce_max_dist * 0.25)
    } else {
        (scene_diag * 1e-3).clamp(1e-4, 2e-2)
    };

    let ctx = GiLightingContext::from_lighting_env(
        light_azimuth,
        light_elevation,
        lighting,
        env,
        active_lights,
        textures,
        gi_params,
        shadow_max_dist,
        bounce_max_dist,
        bias,
    );
    let scene_lights_used = ctx.active_lights.len();
    let hemi_dirs = fibonacci_cosine_hemisphere(samples as usize);
    let det_neg = target_world_mat.determinant() < 0.0;

    // 1. Optional UV-Space Lightmap Texture Bake (`BakeMapKind::Lightmap`, LDR sRGB or HDR RGBM `AR3.3`,
    //    row-parallelized via Rayon for `res >= 512` under `#[cfg(feature = "parallel")]` in `AR4.3`).
    let mut covered_texels = 0usize;
    let lightmap_hdr_range = if want_lightmap && gi_params.hdr_lightmap {
        gi_params.hdr_max_range.clamp(1.0, 64.0)
    } else {
        0.0
    };
    let lightmap = if want_lightmap {
        #[derive(Clone, Copy)]
        struct LightmapTexelSample {
            world_pos: Vec3,
            shading_n: Vec3,
            offset_n: Vec3,
            tri_uid: usize,
            rot_angle: f32,
        }

        let pixel_count = (res as usize).saturating_mul(res as usize);
        let mut texel_samples: Vec<Option<LightmapTexelSample>> = vec![None; pixel_count];
        let res_f = res as f32;
        let max_coord = (res - 1) as i32;

        // Stage 1: Deterministic UV-space triangle rasterization into per-texel surface descriptors.
        let mut target_uid_cursor = target_start_uid;
        for t in 0..target_tri_count {
            let i0 = tri_mesh.indices[t * 3] as usize;
            let i1 = tri_mesh.indices[t * 3 + 1] as usize;
            let i2 = tri_mesh.indices[t * 3 + 2] as usize;
            let v0 = tri_mesh.vertices[i0];
            let v1 = tri_mesh.vertices[i1];
            let v2 = tri_mesh.vertices[i2];

            let wp0 = target_world_mat.transform_point3(Vec3::from_array(v0.position));
            let wp1 = target_world_mat.transform_point3(Vec3::from_array(v1.position));
            let wp2 = target_world_mat.transform_point3(Vec3::from_array(v2.position));
            if !wp0.is_finite() || !wp1.is_finite() || !wp2.is_finite() {
                continue;
            }
            let tri_uid = target_uid_cursor;
            target_uid_cursor += 1;

            let uv0_raw = Vec2::from_array(v0.uv);
            let uv1_raw = Vec2::from_array(v1.uv);
            let uv2_raw = Vec2::from_array(v2.uv);
            if !uv0_raw.is_finite() || !uv1_raw.is_finite() || !uv2_raw.is_finite() {
                continue;
            }
            let uv0 = uv0_raw.clamp(Vec2::ZERO, Vec2::ONE);
            let uv1 = uv1_raw.clamp(Vec2::ZERO, Vec2::ONE);
            let uv2 = uv2_raw.clamp(Vec2::ZERO, Vec2::ONE);

            let area = edge_fn(uv0, uv1, uv2);
            if !area.is_finite() || area.abs() < 1e-10 {
                continue;
            }
            let inv_area = 1.0 / area;

            let min_px = ((uv0.x.min(uv1.x).min(uv2.x) * res_f).floor() as i32).clamp(0, max_coord);
            let max_px = ((uv0.x.max(uv1.x).max(uv2.x) * res_f).ceil() as i32).clamp(0, max_coord);
            let min_py = ((uv0.y.min(uv1.y).min(uv2.y) * res_f).floor() as i32).clamp(0, max_coord);
            let max_py = ((uv0.y.max(uv1.y).max(uv2.y) * res_f).ceil() as i32).clamp(0, max_coord);

            let mut geo_n = (wp1 - wp0).cross(wp2 - wp0).normalize_or_zero();
            if det_neg {
                geo_n = -geo_n;
            }
            let wn0 = transform_world_normal(&target_world_mat, Vec3::from_array(v0.normal));
            let wn1 = transform_world_normal(&target_world_mat, Vec3::from_array(v1.normal));
            let wn2 = transform_world_normal(&target_world_mat, Vec3::from_array(v2.normal));

            for py in min_py..=max_py {
                let tv = (py as f32 + 0.5) / res_f;
                for px in min_px..=max_px {
                    let tu = (px as f32 + 0.5) / res_f;
                    let p_uv = Vec2::new(tu, tv);
                    let w0 = edge_fn(uv1, uv2, p_uv) * inv_area;
                    let w1 = edge_fn(uv2, uv0, p_uv) * inv_area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }

                    let idx = (py as usize) * (res as usize) + (px as usize);
                    let world_pos = wp0 * w0 + wp1 * w1 + wp2 * w2;
                    let interp_n = (wn0 * w0 + wn1 * w1 + wn2 * w2).normalize_or_zero();
                    let shading_n = if interp_n.length_squared() > 1e-6 {
                        interp_n
                    } else {
                        geo_n
                    };
                    let offset_n = if geo_n.length_squared() > 1e-6 {
                        geo_n
                    } else {
                        shading_n
                    };
                    let h = hash_u32_2d(px as u32, py as u32);
                    let rot_angle = (h as f32 / (u32::MAX as f32)) * TAU;
                    texel_samples[idx] = Some(LightmapTexelSample {
                        world_pos,
                        shading_n,
                        offset_n,
                        tri_uid,
                        rot_angle,
                    });
                }
            }
        }

        let covered: Vec<bool> = texel_samples.iter().map(Option::is_some).collect();
        covered_texels = covered.iter().filter(|&&c| c).count();

        // Stage 2: Evaluate GI irradiance per covered texel (row-parallel via Rayon when `res >= 512`).
        let mut raw_irradiance = vec![Vec3::ZERO; pixel_count];
        let eval_row = |row_samples: &[Option<LightmapTexelSample>], row_out: &mut [Vec3]| {
            for (sample_opt, out_irr) in row_samples.iter().zip(row_out.iter_mut()) {
                if let Some(s) = sample_opt {
                    let irr = ctx.eval_sample_point(
                        s.world_pos,
                        s.shading_n,
                        s.offset_n,
                        &hemi_dirs,
                        &bvh,
                        Some(s.tri_uid),
                        None,
                        s.rot_angle,
                    );
                    *out_irr = Vec3::new(
                        if irr.x.is_finite() {
                            irr.x.max(0.0)
                        } else {
                            0.0
                        },
                        if irr.y.is_finite() {
                            irr.y.max(0.0)
                        } else {
                            0.0
                        },
                        if irr.z.is_finite() {
                            irr.z.max(0.0)
                        } else {
                            0.0
                        },
                    );
                }
            }
        };

        #[cfg(feature = "parallel")]
        let used_parallel = if res >= PARALLEL_GI_LIGHTMAP_MIN_RES {
            use rayon::prelude::*;
            let row_len = res as usize;
            raw_irradiance
                .par_chunks_mut(row_len)
                .enumerate()
                .for_each(|(row_idx, row_out)| {
                    let start = row_idx * row_len;
                    eval_row(&texel_samples[start..start + row_len], row_out);
                });
            true
        } else {
            false
        };
        #[cfg(not(feature = "parallel"))]
        let used_parallel = false;

        if !used_parallel {
            let row_len = res as usize;
            for (row_idx, row_out) in raw_irradiance.chunks_mut(row_len).enumerate() {
                let start = row_idx * row_len;
                eval_row(&texel_samples[start..start + row_len], row_out);
            }
        }

        if gi_params.hdr_lightmap {
            dilate_hdr_linear(&mut raw_irradiance, &covered, res, dilation_px);
            let mut rgba = Vec::with_capacity(pixel_count * 4);
            for hdr in raw_irradiance {
                rgba.extend_from_slice(&encode_rgbm_hdr(hdr, lightmap_hdr_range));
            }
            Some(MeshTexture {
                width: res,
                height: res,
                rgba,
            })
        } else {
            let mut lm_buf: Vec<[u8; 3]> = raw_irradiance
                .iter()
                .map(|irr| {
                    [
                        float_to_u8(linear_to_srgb_channel(irr.x)),
                        float_to_u8(linear_to_srgb_channel(irr.y)),
                        float_to_u8(linear_to_srgb_channel(irr.z)),
                    ]
                })
                .collect();
            dilate_rgb(&mut lm_buf, &covered, res, dilation_px);
            Some(rgb_to_texture(res, &lm_buf))
        }
    } else {
        None
    };

    // 2. Optional Per-Vertex Bounce GI Bake (`BakeMapKind::VertexGi` -> `COLOR_0` linear RGBA).
    let vertex_gi = if want_vertex_gi {
        let smooth_local = super::ops::compute_smooth_vertex_normals(target_mesh);
        let mut out_colors = BTreeMap::new();
        for (vi, &local_pos) in target_mesh.vertices.iter().enumerate() {
            let world_pos = target_world_mat.transform_point3(local_pos);
            if !world_pos.is_finite() {
                continue;
            }
            let local_n = target_mesh
                .proxy_normals
                .get(&vi)
                .copied()
                .filter(|n| n.is_finite() && n.length_squared() > 1e-6)
                .or_else(|| {
                    smooth_local
                        .get(vi)
                        .copied()
                        .filter(|n| n.is_finite() && n.length_squared() > 1e-6)
                })
                .unwrap_or(Vec3::Y);
            let world_n = transform_world_normal(&target_world_mat, local_n);
            let n = if world_n.length_squared() > 1e-6 {
                world_n
            } else {
                Vec3::Y
            };
            let h = hash_u32_2d(vi as u32, 0x517c_c1b7);
            let rot_angle = (h as f32 / (u32::MAX as f32)) * PI * 2.0;

            let irradiance =
                ctx.eval_sample_point(world_pos, n, n, &hemi_dirs, &bvh, None, Some(vi), rot_angle);
            out_colors.insert(
                vi,
                [
                    if irradiance.x.is_finite() {
                        irradiance.x.clamp(0.0, 1.0)
                    } else {
                        0.0
                    },
                    if irradiance.y.is_finite() {
                        irradiance.y.clamp(0.0, 1.0)
                    } else {
                        0.0
                    },
                    if irradiance.z.is_finite() {
                        irradiance.z.clamp(0.0, 1.0)
                    } else {
                        0.0
                    },
                    1.0,
                ],
            );
        }
        Some(out_colors)
    } else {
        None
    };

    Ok(GiBakeOutput {
        lightmap,
        lightmap_hdr_range,
        vertex_gi,
        covered_texels,
        scene_triangles,
        scene_lights: scene_lights_used,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::Command;
    use crate::mesh::bake::{bake_mesh_maps, bake_mesh_maps_in_scene};
    use crate::mesh::face::Face;
    use crate::mesh::nano::PrimitiveKind;
    use crate::mesh::ops::create_primitive;
    use crate::palette::{PaletteEntry, Rgba8};
    use crate::scene::{SceneLight, Transform};

    fn avg_rgb_linear(tex: &MeshTexture) -> Vec3 {
        let mut sum = Vec3::ZERO;
        let count = (tex.width as f32 * tex.height as f32).max(1.0);
        for px in tex.rgba.as_chunks::<4>().0 {
            sum += Vec3::new(
                srgb_to_linear_channel(f32::from(px[0]) / 255.0),
                srgb_to_linear_channel(f32::from(px[1]) / 255.0),
                srgb_to_linear_channel(f32::from(px[2]) / 255.0),
            );
        }
        sum / count
    }

    #[test]
    fn cornell_single_bounce_gi_bleeds_red_wall_color_onto_white_floor() {
        let mut scene = SceneState::new();
        let white_idx = PaletteIndex::new(20).unwrap();
        let red_idx = PaletteIndex::new(21).unwrap();
        scene.palette.set(
            white_idx,
            PaletteEntry::matte("WhitePlaster", Rgba8::rgb(245, 245, 245)),
        );
        scene.palette.set(
            red_idx,
            PaletteEntry::matte("RedBrick", Rgba8::rgb(245, 20, 20)),
        );

        // White horizontal floor at y=0, x in [-1, 1], z in [-1, 1]
        let mut floor = LowPolyMesh::new();
        floor.vertices = vec![
            Vec3::new(-1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(-1.0, 0.0, 1.0),
        ];
        floor.faces = vec![Face::with_uvs(
            vec![0, 3, 2, 1],
            white_idx,
            vec![[0.05, 0.05], [0.05, 0.95], [0.95, 0.95], [0.95, 0.05]],
        )];
        Command::ImportLowPolyMesh {
            name: "WhiteFloor".into(),
            mesh: Box::new(floor),
        }
        .apply(&mut scene)
        .unwrap();
        let floor_id = scene.selected_node.unwrap();

        // Tall bright-red vertical wall on +Z facing -Z so sunlight from -Z hits it directly
        // and bounces red light back onto the white floor!
        let mut red_wall = LowPolyMesh::new();
        red_wall.vertices = vec![
            Vec3::new(-1.5, 0.0, 0.8),
            Vec3::new(1.5, 0.0, 0.8),
            Vec3::new(1.5, 2.5, 0.8),
            Vec3::new(-1.5, 2.5, 0.8),
        ];
        red_wall.faces = vec![Face::new(vec![0, 1, 2, 3], red_idx)];
        red_wall.material.double_sided = true;
        Command::ImportLowPolyMesh {
            name: "RedWall".into(),
            mesh: Box::new(red_wall),
        }
        .apply(&mut scene)
        .unwrap();

        // Low-elevation sun shining from -Z onto the +Z red wall; disable sky so only direct + 1-bounce GI contribute.
        scene.light_azimuth = PI;
        scene.light_elevation = 0.25;
        scene.lighting.key_intensity = 2.0;
        scene.lighting.key_light_color = [1.0, 1.0, 1.0];

        let params = BakeParams {
            resolution: 32,
            samples: 32,
            max_distance: 8.0,
            bias: 1e-3,
            dilation_px: 2,
            maps: vec![BakeMapKind::Lightmap, BakeMapKind::VertexGi],
            max_triangles: None,
        };
        let gi_no_bounce = GiBakeParams {
            direct_intensity: 1.0,
            bounce_intensity: 0.0,
            sky_intensity: 0.0,
            include_scene_occluders: true,
            ..GiBakeParams::default()
        };
        let gi_with_bounce = GiBakeParams {
            direct_intensity: 1.0,
            bounce_intensity: 2.0,
            sky_intensity: 0.0,
            include_scene_occluders: true,
            ..GiBakeParams::default()
        };

        let baked_direct_only =
            bake_mesh_maps_in_scene(&scene, floor_id, &params, &gi_no_bounce).unwrap();
        let baked_gi = bake_mesh_maps_in_scene(&scene, floor_id, &params, &gi_with_bounce).unwrap();
        let baked_gi_repeat =
            bake_mesh_maps_in_scene(&scene, floor_id, &params, &gi_with_bounce).unwrap();
        assert_eq!(baked_gi, baked_gi_repeat, "GI bake must be deterministic");

        let direct_rgb = avg_rgb_linear(baked_direct_only.lightmap.as_ref().unwrap());
        let gi_rgb = avg_rgb_linear(baked_gi.lightmap.as_ref().unwrap());

        // Direct white sun hits the white floor neutrally (R == G == B).
        assert!(
            (direct_rgb.x - direct_rgb.z).abs() < 0.02,
            "direct-only white lightmap should be neutral, got {direct_rgb:?}"
        );
        // Single-bounce GI from the red wall must add strictly warmer red energy (R > G, R > B).
        assert!(
            gi_rgb.x > direct_rgb.x + 0.04,
            "expected red bounce to increase R channel: direct={direct_rgb:?}, gi={gi_rgb:?}"
        );
        assert!(
            gi_rgb.x - gi_rgb.z > 0.04,
            "expected warm red color bleed (R > B) on white floor, got {gi_rgb:?}"
        );

        // Vertex GI must also capture the warm red bounce on the floor vertices!
        let vgi = baked_gi.vertex_gi.as_ref().unwrap();
        assert_eq!(vgi.len(), 4);
        let avg_vr = vgi.values().map(|c| c[0]).sum::<f32>() / 4.0;
        let avg_vb = vgi.values().map(|c| c[2]).sum::<f32>() / 4.0;
        assert!(
            avg_vr > avg_vb + 0.03,
            "expected vertex GI red bounce (R={avg_vr:.3} > B={avg_vb:.3})"
        );
    }

    #[test]
    fn scene_occluder_casts_shadow_and_point_light_illuminates_lightmap() {
        let mut scene = SceneState::new();
        let white_idx = PaletteIndex::new(22).unwrap();
        scene.palette.set(
            white_idx,
            PaletteEntry::matte("White", Rgba8::rgb(240, 240, 240)),
        );

        let mut floor = create_primitive(PrimitiveKind::Plane, 2.0, white_idx);
        if let Some(f) = floor.faces.first_mut() {
            f.uvs = vec![[0.05, 0.05], [0.05, 0.95], [0.95, 0.95], [0.95, 0.05]];
        }
        Command::ImportLowPolyMesh {
            name: "Floor".into(),
            mesh: Box::new(floor),
        }
        .apply(&mut scene)
        .unwrap();
        let floor_id = scene.selected_node.unwrap();

        // Overhead blocker right above the floor casts a shadow from overhead sun.
        let blocker = create_primitive(PrimitiveKind::Plane, 4.0, white_idx);
        Command::ImportLowPolyMesh {
            name: "RoofBlocker".into(),
            mesh: Box::new(blocker),
        }
        .apply(&mut scene)
        .unwrap();
        let blocker_id = scene.selected_node.unwrap();
        Command::SetNodeTransform {
            node_id: blocker_id,
            transform: Transform {
                translation: Vec3::new(0.0, 1.5, 0.0),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();

        scene.light_azimuth = 0.0;
        scene.light_elevation = 1.50; // nearly straight overhead
        let params = BakeParams {
            resolution: 24,
            samples: 12,
            max_distance: 6.0,
            bias: 1e-3,
            dilation_px: 1,
            maps: vec![BakeMapKind::Lightmap],
            max_triangles: None,
        };
        let gi_no_sky = GiBakeParams {
            direct_intensity: 1.0,
            bounce_intensity: 0.0,
            sky_intensity: 0.0,
            include_scene_occluders: true,
            ..GiBakeParams::default()
        };

        let shadowed = bake_mesh_maps_in_scene(&scene, floor_id, &params, &gi_no_sky).unwrap();
        let shadowed_luma = avg_rgb_linear(shadowed.lightmap.as_ref().unwrap()).x;

        let unoccluded = bake_mesh_maps_in_scene(
            &scene,
            floor_id,
            &params,
            &GiBakeParams {
                include_scene_occluders: false,
                ..gi_no_sky
            },
        )
        .unwrap();
        let unoccluded_luma = avg_rgb_linear(unoccluded.lightmap.as_ref().unwrap()).x;

        assert!(
            shadowed_luma < 0.05 && unoccluded_luma > 0.4,
            "expected roof blocker to shadow floor: shadowed={shadowed_luma:.3}, unoccluded={unoccluded_luma:.3}"
        );

        // Now place a blue Point Light underneath the roof right above the floor -> floor lights up blue!
        Command::AddLightNode {
            name: "UnderRoofLamp".into(),
            light: SceneLight {
                kind: SceneLightKind::Point,
                color: [0.1, 0.3, 1.0],
                intensity: 4.0,
                range: 8.0,
                ..SceneLight::default()
            },
            transform: Transform {
                translation: Vec3::new(0.0, 0.8, 0.0),
                ..Transform::default()
            },
            parent: None,
        }
        .apply(&mut scene)
        .unwrap();

        let lit_by_point = bake_mesh_maps_in_scene(&scene, floor_id, &params, &gi_no_sky).unwrap();
        let point_rgb = avg_rgb_linear(lit_by_point.lightmap.as_ref().unwrap());
        assert_eq!(lit_by_point.gi_scene_lights, 1);
        assert!(
            point_rgb.z > point_rgb.x + 0.15 && point_rgb.z > 0.25,
            "expected blue point light under roof to illuminate shadowed floor, got {point_rgb:?}"
        );
    }

    #[test]
    fn standalone_bake_mesh_maps_supports_lightmap_and_vertex_gi() {
        let mat = PaletteIndex::new(3).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        let params = BakeParams {
            resolution: 32,
            samples: 8,
            max_distance: 2.0,
            bias: 1e-3,
            dilation_px: 2,
            maps: vec![
                BakeMapKind::Ao,
                BakeMapKind::Lightmap,
                BakeMapKind::VertexGi,
            ],
            max_triangles: None,
        };
        let baked = bake_mesh_maps(&cube, &params).unwrap();
        assert!(baked.ao.is_some());
        assert!(baked.lightmap.is_some());
        assert_eq!(baked.vertex_gi.as_ref().map(BTreeMap::len), Some(8));
    }

    #[test]
    fn ar3_3_hdr_rgbm_lightmap_codec_and_bake_preserve_irradiance_above_one() {
        let range = DEFAULT_HDR_LIGHTMAP_RANGE;
        for sample in [
            Vec3::ZERO,
            Vec3::new(0.12, 0.25, 0.5),
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(3.2, 1.75, 0.4),
            Vec3::new(6.8, 4.2, 2.1),
        ] {
            let encoded = encode_rgbm_hdr(sample, range);
            let decoded = decode_rgbm_hdr(encoded, range);
            assert!(
                (decoded - sample).length() < 0.08,
                "RGBM roundtrip drift too high for {sample:?}: got {decoded:?} (encoded={encoded:?})"
            );
        }

        // Bake a scene with bright direct sun (`direct_intensity = 3.5`) + strong key intensity
        // so HDR RGBM lightmap captures irradiance > 1.0 without LDR clamping.
        let mut scene = SceneState::new();
        scene.lighting.key_intensity = 2.0;
        let mat = PaletteIndex::new(1).unwrap();
        let floor = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        let floor_id = scene.allocate_node_id();
        scene.nodes.insert(
            floor_id,
            crate::scene::SceneNode {
                id: floor_id,
                name: "Floor".into(),
                kind: crate::scene::NodeKind::LowPolyMesh,
                visible: true,
                parent: None,
                transform: crate::scene::Transform::default(),
            },
        );
        scene.lowpoly_meshes.insert(floor_id, floor.share());

        let params = BakeParams {
            resolution: 32,
            samples: 8,
            max_distance: 2.0,
            bias: 1e-3,
            dilation_px: 1,
            maps: vec![BakeMapKind::Lightmap],
            max_triangles: None,
        };
        let gi = GiBakeParams {
            direct_intensity: 3.5,
            bounce_intensity: 0.0,
            sky_intensity: 0.5,
            include_scene_occluders: true,
            hdr_lightmap: true,
            hdr_max_range: 8.0,
            bounces: 1,
        };
        let baked = bake_mesh_maps_in_scene(&scene, floor_id, &params, &gi).unwrap();
        assert_eq!(baked.lightmap_hdr_range, 8.0);
        let lm = baked.lightmap.as_ref().expect("HDR lightmap");
        let max_hdr = lm
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&px| decode_rgbm_hdr(px, baked.lightmap_hdr_range))
            .map(|v| v.x.max(v.y).max(v.z))
            .fold(0.0_f32, f32::max);
        assert!(
            max_hdr > 1.5,
            "HDR RGBM lightmap must preserve linear irradiance > 1.0 without clamping (max={max_hdr})"
        );
    }

    #[test]
    fn ar4_3_second_bounce_gi_propagates_indirect_energy_deterministically() {
        // 3-panel Cornell-style relay: emissive red wall (`x = -1`) -> white reflector wall (`x = +1`)
        // -> floor (`y = 0`) facing +Y, with an overhead blocker preventing direct visibility from
        // emissive wall to floor so 2nd bounce (`bounces: 2`) adds distinct indirect bounce energy.
        let mut scene = SceneState::new();
        scene.lighting.key_intensity = 0.0;
        let white_mat = PaletteIndex::new(1).unwrap();
        let red_mat = PaletteIndex::new(2).unwrap();
        scene.palette.set(
            white_mat,
            crate::palette::PaletteEntry::matte("White", crate::palette::Rgba8::rgb(240, 240, 240)),
        );
        scene.palette.set(
            red_mat,
            crate::palette::PaletteEntry::matte("Red", crate::palette::Rgba8::rgb(240, 40, 40)),
        );

        let add_lp = |sc: &mut SceneState, name: &str, mesh: LowPolyMesh, pos: Vec3| -> NodeId {
            let id = sc.allocate_node_id();
            sc.nodes.insert(
                id,
                crate::scene::SceneNode {
                    id,
                    name: name.into(),
                    kind: crate::scene::NodeKind::LowPolyMesh,
                    visible: true,
                    parent: None,
                    transform: crate::scene::Transform {
                        translation: pos,
                        ..crate::scene::Transform::default()
                    },
                },
            );
            sc.lowpoly_meshes.insert(id, mesh.share());
            id
        };

        let floor = create_primitive(PrimitiveKind::Plane, 2.0, white_mat);
        let floor_id = add_lp(&mut scene, "Floor", floor, Vec3::ZERO);

        // Tall white bounce wall at z = -0.8 facing +Z (visible from floor and from emissive wall).
        let mut back_wall = create_primitive(PrimitiveKind::Cube, 2.0, white_mat);
        for v in &mut back_wall.vertices {
            v.z *= 0.1;
        }
        add_lp(&mut scene, "BackWall", back_wall, Vec3::new(0.0, 1.0, -0.9));

        // Emissive red ceiling/side radiator placed behind a baffle so it illuminates BackWall directly.
        let mut emitter = create_primitive(PrimitiveKind::Cube, 2.0, red_mat);
        emitter.material.emissive = [1.0, 0.1, 0.05];
        emitter.material.emissive_intensity = 6.0;
        add_lp(&mut scene, "RedEmitter", emitter, Vec3::new(0.0, 1.0, 2.2));

        // Baffle right in front of emitter bottom half so floor sees mostly BackWall.
        let mut baffle = create_primitive(PrimitiveKind::Cube, 2.0, white_mat);
        for v in &mut baffle.vertices {
            v.z *= 0.05;
            v.y *= 0.5;
        }
        add_lp(&mut scene, "Baffle", baffle, Vec3::new(0.0, 0.5, 1.1));

        let params = BakeParams {
            resolution: 32,
            samples: 16,
            max_distance: 8.0,
            bias: 1e-3,
            dilation_px: 1,
            maps: vec![BakeMapKind::Lightmap],
            max_triangles: None,
        };
        let b1 = bake_mesh_maps_in_scene(
            &scene,
            floor_id,
            &params,
            &GiBakeParams {
                direct_intensity: 0.0,
                bounce_intensity: 1.5,
                sky_intensity: 0.0,
                include_scene_occluders: true,
                hdr_lightmap: true,
                hdr_max_range: 8.0,
                bounces: 1,
            },
        )
        .unwrap();
        let b2 = bake_mesh_maps_in_scene(
            &scene,
            floor_id,
            &params,
            &GiBakeParams {
                direct_intensity: 0.0,
                bounce_intensity: 1.5,
                sky_intensity: 0.0,
                include_scene_occluders: true,
                hdr_lightmap: true,
                hdr_max_range: 8.0,
                bounces: 2,
            },
        )
        .unwrap();
        let b2_repeat = bake_mesh_maps_in_scene(
            &scene,
            floor_id,
            &params,
            &GiBakeParams {
                direct_intensity: 0.0,
                bounce_intensity: 1.5,
                sky_intensity: 0.0,
                include_scene_occluders: true,
                hdr_lightmap: true,
                hdr_max_range: 8.0,
                bounces: 2,
            },
        )
        .unwrap();
        assert_eq!(
            b2.lightmap, b2_repeat.lightmap,
            "2nd-bounce GI bake must be deterministic"
        );

        let mean_hdr_r = |tex: &MeshTexture| -> f32 {
            let mut sum = 0.0f32;
            let mut cnt = 0.0f32;
            for &px in tex.rgba.as_chunks::<4>().0 {
                sum += decode_rgbm_hdr(px, 8.0).x;
                cnt += 1.0;
            }
            sum / cnt.max(1.0)
        };
        let r1 = mean_hdr_r(b1.lightmap.as_ref().unwrap());
        let r2 = mean_hdr_r(b2.lightmap.as_ref().unwrap());
        assert!(
            r2 > r1 + 0.015,
            "2nd-bounce GI must add indirect bounced radiance via BackWall (1-bounce={r1}, 2-bounce={r2})"
        );
    }
}
