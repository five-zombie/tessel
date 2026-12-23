use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use glam::Vec3;
use serde::{Deserialize, Serialize};

static NEXT_MESH_VERSION: AtomicU64 = AtomicU64::new(1);

/// Monotonic per-mesh edit version excluded from serialization and logical equality (`A2`, `A3`),
/// preserved across `Clone` so offscreen/autosave snapshots reuse GPU mesh caches.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshVersion(u64);

impl MeshVersion {
    fn next() -> Self {
        Self(NEXT_MESH_VERSION.fetch_add(1, Ordering::Relaxed))
    }
}

impl Default for MeshVersion {
    fn default() -> Self {
        Self::next()
    }
}

impl PartialEq for MeshVersion {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

/// Transparent cached local-space AABB excluded from serialization and logical equality (`A4`, `O4`).
#[derive(Debug, Default)]
pub(crate) struct CachedMeshBounds(OnceLock<(Vec3, Vec3)>);

impl Clone for CachedMeshBounds {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for CachedMeshBounds {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

/// Transparent cached local-space `Arc<MeshBvh>` excluded from serialization and logical equality (`O3`).
#[derive(Debug, Default)]
pub(crate) struct CachedMeshBvh(OnceLock<Arc<super::bvh::MeshBvh>>);

impl Clone for CachedMeshBvh {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for CachedMeshBvh {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

use crate::character::VertexSkinWeights;
use crate::palette::PaletteIndex;

use super::face::Face;
use super::layer::{composite_paint_layers, MeshPaintLayer};
use super::npr::AlphaMode;
use super::texture::{box_atlas_uv, MeshTexture};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TriVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub tangent: [f32; 4],
    pub palette_index: PaletteIndex,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TriangulatedMesh {
    pub vertices: Vec<TriVertex>,
    pub indices: Vec<u32>,
    /// Source `PolyMesh::vertices` index per output vertex (for manual
    /// skin-weight / morph lookups that triangulation otherwise erases).
    pub source_indices: Vec<usize>,
}

use crate::math::{default_one_f32 as default_one, default_true};

fn default_ior() -> f32 {
    1.5
}

/// Identifies an optional NPR / Sumi-e texture slot on a `PolyMesh` (`L2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NprTextureSlot {
    MatCap,
    FaceSdf,
    HatchingRamp,
}

/// Sub-Unit: PBR & NPR surface material properties for a `PolyMesh` (rendered live & exported to `.glb`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MeshMaterial {
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    #[serde(default)]
    pub double_sided: bool,
    #[serde(default = "default_true")]
    pub cast_shadow: bool,
    #[serde(default = "default_true")]
    pub receive_shadow: bool,
    #[serde(default)]
    pub alpha_mode: AlphaMode,
    #[serde(default)]
    pub unlit: bool,
    /// Blend strength (`0.0..=1.0`) for the optional custom MatCap texture slot (`L2`).
    #[serde(default)]
    pub matcap_strength: f32,
    /// UV tiling scale for the optional multi-level hatching ramp texture (`L2`).
    #[serde(default = "default_one")]
    pub hatching_scale: f32,
    /// Optional light direction override `[x, y, z]` for Face SDF shadow evaluation (`L2`).
    #[serde(default)]
    pub face_sdf_light_override: Option<[f32; 3]>,
    /// HDR emissive intensity multiplier (`0.0..=20.0`, default `1.0`).
    #[serde(default = "default_one")]
    pub emissive_intensity: f32,
    /// Glass/dielectric transmission factor (`0.0..=1.0`, default `0.0`).
    #[serde(default)]
    pub transmission: f32,
    /// Index of Refraction (`1.0..=2.5`, default `1.5`).
    #[serde(default = "default_ior")]
    pub ior: f32,
    /// When `true`, renders transmissive glass as a thin architectural sheet (zero lens refraction
    /// distortion, direct multi-layer optical alpha compositing for unlimited glass-behind-glass, `#35`).
    #[serde(default)]
    pub thin_walled: bool,
    /// Wrap lighting / cheap subsurface scattering strength (`0.0..=1.0`, default `0.0`, `C2b`).
    #[serde(default)]
    pub wrap_sss_strength: f32,
    /// Subsurface warm-shift tint RGB (`0.0..=1.0`, default `[1.0, 0.35, 0.2]`, `C2b`).
    #[serde(default = "default_sss_tint")]
    pub sss_tint: [f32; 3],
    /// Alpha-blend Fresnel soft-edge falloff power (`0.0..=8.0`, default `0.0` = disabled, `C2b`).
    #[serde(default)]
    pub fresnel_fade_power: f32,
    /// 3D procedural value-noise scale for dissolve (`0.5..=64.0`, default `6.0`, `C2b`).
    #[serde(default = "default_dissolve_noise_scale")]
    pub dissolve_noise_scale: f32,
    /// Procedural noise dissolve clip threshold (`0.0..=1.0`, default `0.0` = disabled, `C2b`).
    #[serde(default)]
    pub dissolve_threshold: f32,
    /// Emissive dissolve burn-edge band width above `dissolve_threshold` (`0.0..=0.5`, default `0.0`, `AR3.2`).
    #[serde(default)]
    pub dissolve_edge_width: f32,
    /// Emissive dissolve burn-edge sRGB color (`0.0..=1.0`, default `[1.0, 0.45, 0.08]`, `AR3.2`).
    #[serde(default = "default_dissolve_edge_color")]
    pub dissolve_edge_color: [f32; 3],
    /// Emissive dissolve burn-edge HDR intensity multiplier (`0.0..=20.0`, default `3.0`, `AR3.2`).
    #[serde(default = "default_dissolve_edge_intensity")]
    pub dissolve_edge_intensity: f32,
    /// Enable world-space triplanar texture & normal projection on custom-textured meshes (`C3a`).
    #[serde(default)]
    pub triplanar_mapping: bool,
    /// World-space tiling scale (cycles per meter) when `triplanar_mapping` is enabled (`0.05..=64.0`, default `1.0`, `C3a`).
    #[serde(default = "default_one")]
    pub triplanar_scale: f32,
    /// Triplanar axis blend sharpness exponent (`1.0..=16.0`, default `4.0`, `C3a`).
    #[serde(default = "default_triplanar_sharpness")]
    pub triplanar_sharpness: f32,
    /// When `true` alongside `triplanar_mapping`, projects triplanar textures & normals in object local space
    /// instead of world space so moving/animated meshes avoid texture swimming (`AR3.3`).
    #[serde(default)]
    pub triplanar_local_space: bool,
    /// GPU camera-facing billboard orientation mode (`None`, `Cylindrical`, `Spherical`, `D2b`).
    #[serde(default)]
    pub billboard_mode: super::ops::BillboardMode,
    /// Intensity multiplier for baked single-bounce GI lightmap preview (`0.0..=4.0`, default `1.0`, `D2d`).
    #[serde(default = "default_one")]
    pub lightmap_intensity: f32,
    /// When `> 0.0`, `PolyMesh::lightmap` stores RGBM-encoded linear HDR irradiance with max range
    /// `lightmap_hdr_range` (`1.0..=64.0`) and uploads to GPU as `Rgba16Float` without `[0..1]` clamping (`AR3.3`).
    #[serde(default)]
    pub lightmap_hdr_range: f32,
}

fn default_sss_tint() -> [f32; 3] {
    [1.0, 0.35, 0.2]
}

fn default_dissolve_noise_scale() -> f32 {
    6.0
}

fn default_dissolve_edge_color() -> [f32; 3] {
    [1.0, 0.45, 0.08]
}

fn default_dissolve_edge_intensity() -> f32 {
    3.0
}

fn default_triplanar_sharpness() -> f32 {
    4.0
}

impl MeshMaterial {
    /// Returns `true` when wrap/SSS, Fresnel soft-edge fade, or procedural noise dissolve is active (`C2b`, `AR3.2`).
    pub fn has_c2b_shading(&self) -> bool {
        self.wrap_sss_strength > 1e-4
            || self.fresnel_fade_power > 1e-4
            || self.dissolve_threshold > 1e-4
            || self.dissolve_edge_width > 1e-4
    }
}

impl Default for MeshMaterial {
    fn default() -> Self {
        Self {
            metallic: 0.0,
            roughness: 0.85,
            emissive: [0.0, 0.0, 0.0],
            double_sided: false,
            cast_shadow: true,
            receive_shadow: true,
            alpha_mode: AlphaMode::Opaque,
            unlit: false,
            matcap_strength: 0.0,
            hatching_scale: 1.0,
            face_sdf_light_override: None,
            emissive_intensity: 1.0,
            transmission: 0.0,
            ior: default_ior(),
            thin_walled: false,
            wrap_sss_strength: 0.0,
            sss_tint: default_sss_tint(),
            fresnel_fade_power: 0.0,
            dissolve_noise_scale: default_dissolve_noise_scale(),
            dissolve_threshold: 0.0,
            dissolve_edge_width: 0.0,
            dissolve_edge_color: default_dissolve_edge_color(),
            dissolve_edge_intensity: default_dissolve_edge_intensity(),
            triplanar_mapping: false,
            triplanar_scale: 1.0,
            triplanar_sharpness: default_triplanar_sharpness(),
            triplanar_local_space: false,
            billboard_mode: super::ops::BillboardMode::None,
            lightmap_intensity: 1.0,
            lightmap_hdr_range: 0.0,
        }
    }
}

/// Named blend-shape target: sparse per-vertex position deltas applied on
/// top of the base mesh (glTF morph target). Deltas accumulate via
/// `mesh_morph_delta` and survive index-stable edits; full rebuilds
/// (bevel/subdivide/decimate) clear all morphs.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MorphTarget {
    pub name: String,
    pub deltas: BTreeMap<usize, Vec3>,
    /// Optional sparse per-vertex normal deltas exported as glTF `targets[].NORMAL`.
    #[serde(default)]
    pub normal_deltas: BTreeMap<usize, Vec3>,
    /// Default rest weight (`0.0..=1.0`) exported as glTF `mesh.weights[]` and previewed live.
    #[serde(default)]
    pub default_weight: f32,
}

/// Unit Anchor: Editable indexed low-poly mesh supporting triangles & quads with flat/smooth shading,
/// PBR material properties, and optional auto-UV RGBA texture painting.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PolyMesh {
    pub vertices: Vec<Vec3>,
    pub faces: Vec<Face>,
    #[serde(default)]
    pub texture: Option<MeshTexture>,
    #[serde(default)]
    pub normal_map: Option<MeshTexture>,
    #[serde(default)]
    pub ao_map: Option<MeshTexture>,
    /// Optional per-texel roughness map (grayscale RGBA; packed into glTF 2.0 ORM green channel, `AR4.1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness_map: Option<MeshTexture>,
    /// Optional baked single-bounce GI lightmap RGBA texture (`D2d`).
    #[serde(default)]
    pub lightmap: Option<MeshTexture>,
    /// Optional custom MatCap spherical reflection texture (`L2`).
    #[serde(default)]
    pub matcap_map: Option<MeshTexture>,
    /// Optional Face SDF shadow threshold map for anime / sumi-e face lighting (`L2`).
    #[serde(default)]
    pub face_sdf_map: Option<MeshTexture>,
    /// Optional multi-level hatching ramp texture (`L2`).
    #[serde(default)]
    pub hatching_ramp_map: Option<MeshTexture>,
    #[serde(default)]
    pub smooth_shading: bool,
    /// Optional auto-smooth dihedral angle threshold in degrees (`0.0..=180.0`, e.g. `35.0..=45.0`, `D1c`).
    /// When `smooth_shading` is `true` and `Some(deg)` is set, shared-vertex normals average only
    /// across adjacent faces within `deg` and split cleanly across sharper hard edges.
    #[serde(default)]
    pub auto_smooth_angle_deg: Option<f32>,
    #[serde(default)]
    pub material: MeshMaterial,
    /// Sparse manual skin-weight overrides by vertex index (weight paint).
    /// Export prefers these over the auto solver. Index-stable edits
    /// (move/set/translate/extrude/inset) keep them; full rebuilds
    /// (bevel/subdivide/decimate) clear them since indices stop meaning
    /// the same corners.
    #[serde(default)]
    pub skin_weights: BTreeMap<usize, VertexSkinWeights>,
    /// Named morph targets (blend shapes) as sparse per-vertex deltas.
    #[serde(default)]
    pub morphs: Vec<MorphTarget>,
    /// Optional non-destructive RGBA paint layer stack; when non-empty, `texture` holds the composited result.
    #[serde(default)]
    pub paint_layers: Vec<MeshPaintLayer>,
    /// Active target layer id for paint commands when `paint_layers` is non-empty.
    #[serde(default)]
    pub active_paint_layer: Option<u32>,
    /// Sparse per-vertex RGBA attributes (`COLOR_0` glTF: R=outline weight, G=shadow bias, B=ink density, A=cavity).
    #[serde(default)]
    pub vertex_colors: BTreeMap<usize, [f32; 4]>,
    /// Explicit interior ink-crease edges `(vertex_a, vertex_b)` for NPR / stylized line art.
    #[serde(default)]
    pub crease_edges: Vec<(usize, usize)>,
    /// Explicit manual UV seam edges `(vertex_a, vertex_b)` canonicalized as `a <= b` (`M1`).
    #[serde(default)]
    pub uv_seams: Vec<(usize, usize)>,
    /// Optional custom/proxy vertex normals (e.g. transferred sphere normals for clean anime/sumi-e faces).
    #[serde(default)]
    pub proxy_normals: BTreeMap<usize, Vec3>,
    /// Non-destructive modifier stack evaluated on top of base mesh (`v5.9`).
    #[serde(default)]
    pub modifiers: Vec<super::pipeline::MeshModifier>,
    /// Optional radial segment count recorded for curved primitives (`GH-07`, `PE-03`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primitive_segments: Option<u32>,
    #[serde(skip, default)]
    pub(crate) version: MeshVersion,
    #[serde(skip, default)]
    pub(crate) cached_local_bounds: CachedMeshBounds,
    #[serde(skip, default)]
    pub(crate) cached_bvh: CachedMeshBvh,
}

impl PolyMesh {
    pub fn new() -> Self {
        Self::default()
    }

    /// Wraps this mesh in a shared `Arc` handle for Copy-on-Write snapshots (`A1`).
    pub fn share(&self) -> Arc<Self> {
        Arc::new(self.clone())
    }

    /// Returns a mutable reference to the inner `PolyMesh`, cloning only when shared (`A1`).
    pub fn cow_mut(shared: &mut Arc<Self>) -> &mut Self {
        Arc::make_mut(shared)
    }

    /// Constructs a `PolyMesh` from vertices and faces with default material/metadata and a fresh version.
    pub fn from_geometry(vertices: Vec<Vec3>, faces: Vec<Face>) -> Self {
        Self {
            vertices,
            faces,
            ..Self::default()
        }
    }

    /// Returns the monotonic geometry/material edit version for per-node renderer caching (`A3`).
    pub const fn version(&self) -> u64 {
        self.version.0
    }

    /// Invalidates cached local bounds and cached BLAS BVH when geometry is mutated directly.
    pub fn invalidate_bounds(&mut self) {
        self.cached_local_bounds = CachedMeshBounds::default();
        self.cached_bvh = CachedMeshBvh::default();
    }

    /// Returns a shared, lazily-built local-space [`super::bvh::MeshBvh`] (`O3`), invalidated on
    /// `mark_dirty()` / `invalidate_bounds()`.
    pub fn bvh(&self) -> Arc<super::bvh::MeshBvh> {
        Arc::clone(
            self.cached_bvh
                .0
                .get_or_init(|| Arc::new(super::bvh::MeshBvh::from_mesh(self))),
        )
    }

    /// Marks this mesh's geometry/material/textures as modified so renderer caches rebuild it (`A3`).
    pub fn mark_dirty(&mut self) {
        self.version = MeshVersion::next();
        self.invalidate_bounds();
    }

    /// Recomputes the flattened `texture` cache from `paint_layers` when layers exist.
    pub fn recomposite_paint_layers(&mut self) {
        if !self.paint_layers.is_empty() {
            self.texture = composite_paint_layers(&self.paint_layers);
        }
    }

    /// Returns the index of the currently active paint layer (falling back to the top layer).
    pub fn active_paint_layer_index(&self) -> Option<usize> {
        if self.paint_layers.is_empty() {
            return None;
        }
        if let Some(active_id) = self.active_paint_layer {
            if let Some(pos) = self.paint_layers.iter().position(|l| l.id == active_id) {
                return Some(pos);
            }
        }
        Some(self.paint_layers.len() - 1)
    }

    /// Allocates the next monotonically increasing paint layer ID.
    pub fn next_paint_layer_id(&self) -> u32 {
        self.paint_layers
            .iter()
            .map(|l| l.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    /// Returns cached local-space `(min, max)` bounds, recomputing only after `mark_dirty()`/`invalidate_bounds()` (`A4`, `O4`).
    pub fn bounds(&self) -> (Vec3, Vec3) {
        *self
            .cached_local_bounds
            .0
            .get_or_init(|| self.compute_bounds_uncached())
    }

    fn compute_bounds_uncached(&self) -> (Vec3, Vec3) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for &v in &self.vertices {
            min = min.min(v);
            max = max.max(v);
        }
        if !min.is_finite() || !max.is_finite() {
            (Vec3::ZERO, Vec3::ONE)
        } else {
            (min, max)
        }
    }

    pub fn triangle_count(&self) -> usize {
        self.faces
            .iter()
            .map(|f| f.vertices.len().saturating_sub(2))
            .sum()
    }

    /// Triangulates all faces into indexed triangles with flat, full-smooth, or angle-based
    /// auto-smooth split vertex normals (`D1c`) and auto-UVs.
    pub fn to_triangulated_flat(&self) -> TriangulatedMesh {
        let mut out = TriangulatedMesh::default();
        let (min_b, max_b) = self.bounds();

        let auto_smooth_cos: Option<f32> = if self.smooth_shading {
            self.auto_smooth_angle_deg
                .filter(|deg| deg.is_finite())
                .map(|deg| deg.clamp(0.0, 180.0).to_radians().cos())
        } else {
            None
        };

        // Precompute per-face weighted normals & vertex->incident-face adjacency when auto-smooth
        // is active, or classic full-smooth vertex normals when `smooth_shading` has no angle limit.
        let (smooth_normals, face_weighted_normals, face_unit_normals, vert_faces) =
            if !self.smooth_shading {
                (None, Vec::new(), Vec::new(), Vec::new())
            } else if auto_smooth_cos.is_some() {
                let mut f_weighted = vec![Vec3::ZERO; self.faces.len()];
                let mut f_unit = vec![Vec3::ZERO; self.faces.len()];
                let mut v_faces: Vec<Vec<usize>> = vec![Vec::new(); self.vertices.len()];
                for (fi, face) in self.faces.iter().enumerate() {
                    if face.vertices.len() < 3 {
                        continue;
                    }
                    let Some(&i0) = face.vertices.first() else {
                        continue;
                    };
                    let Some(&p0) = self.vertices.get(i0) else {
                        continue;
                    };
                    let mut sum_cross = Vec3::ZERO;
                    for fan in 1..(face.vertices.len() - 1) {
                        let (Some(&i1), Some(&i2)) =
                            (face.vertices.get(fan), face.vertices.get(fan + 1))
                        else {
                            continue;
                        };
                        let (Some(&p1), Some(&p2)) = (self.vertices.get(i1), self.vertices.get(i2))
                        else {
                            continue;
                        };
                        let cross = (p1 - p0).cross(p2 - p0);
                        if cross.is_finite() && cross.length_squared() >= 1e-20 {
                            sum_cross += cross;
                        }
                    }
                    if sum_cross.length_squared() >= 1e-20 {
                        f_weighted[fi] = sum_cross;
                        f_unit[fi] = sum_cross.normalize();
                        for &vi in &face.vertices {
                            if let Some(list) = v_faces.get_mut(vi) {
                                if !list.contains(&fi) {
                                    list.push(fi);
                                }
                            }
                        }
                    }
                }
                (None, f_weighted, f_unit, v_faces)
            } else {
                let mut acc = vec![Vec3::ZERO; self.vertices.len()];
                for face in &self.faces {
                    if face.vertices.len() < 3 {
                        continue;
                    }
                    let Some(&i0) = face.vertices.first() else {
                        continue;
                    };
                    let Some(&p0) = self.vertices.get(i0) else {
                        continue;
                    };
                    for fan in 1..(face.vertices.len() - 1) {
                        let (Some(&i1), Some(&i2)) =
                            (face.vertices.get(fan), face.vertices.get(fan + 1))
                        else {
                            continue;
                        };
                        let (Some(&p1), Some(&p2)) = (self.vertices.get(i1), self.vertices.get(i2))
                        else {
                            continue;
                        };
                        let cross = (p1 - p0).cross(p2 - p0);
                        if cross.length_squared() >= 1e-20 {
                            acc[i0] += cross;
                            acc[i1] += cross;
                            acc[i2] += cross;
                        }
                    }
                }
                for n in &mut acc {
                    *n = n.normalize_or_zero();
                }
                (Some(acc), Vec::new(), Vec::new(), Vec::new())
            };

        for (fi, face) in self.faces.iter().enumerate() {
            if face.vertices.len() < 3 {
                continue;
            }
            let Some(&i0) = face.vertices.first() else {
                continue;
            };
            let Some(&p0) = self.vertices.get(i0) else {
                continue;
            };

            for fan in 1..(face.vertices.len() - 1) {
                let (Some(&i1), Some(&i2)) = (face.vertices.get(fan), face.vertices.get(fan + 1))
                else {
                    continue;
                };
                let (Some(&p1), Some(&p2)) = (self.vertices.get(i1), self.vertices.get(i2)) else {
                    continue;
                };
                let face_normal = (p1 - p0).cross(p2 - p0).normalize_or_zero();
                if face_normal.length_squared() < 1e-8 {
                    continue;
                }
                let resolve_n = |vi: usize| -> [f32; 3] {
                    if let Some(&pn) = self.proxy_normals.get(&vi) {
                        if pn.is_finite() && pn.length_squared() > 1e-6 {
                            return pn.normalize().to_array();
                        }
                    }
                    if let Some(cos_thresh) = auto_smooth_cos {
                        let ref_n = face_unit_normals
                            .get(fi)
                            .copied()
                            .filter(|n| n.length_squared() > 1e-6)
                            .unwrap_or(face_normal);
                        let mut acc = Vec3::ZERO;
                        if let Some(adj_faces) = vert_faces.get(vi) {
                            for &adj_fi in adj_faces {
                                let adj_unit = face_unit_normals[adj_fi];
                                if adj_unit.length_squared() > 1e-6
                                    && ref_n.dot(adj_unit) >= cos_thresh - 1e-5
                                {
                                    acc += face_weighted_normals[adj_fi];
                                }
                            }
                        }
                        let split_n = acc.normalize_or_zero();
                        return if split_n.length_squared() > 1e-6 {
                            split_n.to_array()
                        } else {
                            face_normal.to_array()
                        };
                    }
                    smooth_normals
                        .as_ref()
                        .and_then(|sn| sn.get(vi).copied())
                        .filter(|n| n.length_squared() > 1e-6)
                        .unwrap_or(face_normal)
                        .to_array()
                };
                let n0 = resolve_n(i0);
                let n1 = resolve_n(i1);
                let n2 = resolve_n(i2);
                let has_face_uvs = face.uvs.len() == face.vertices.len();
                let uv0 = if has_face_uvs {
                    face.uvs[0]
                } else {
                    box_atlas_uv(p0, face_normal, min_b, max_b)
                };
                let uv1 = if has_face_uvs {
                    face.uvs[fan]
                } else {
                    box_atlas_uv(p1, face_normal, min_b, max_b)
                };
                let uv2 = if has_face_uvs {
                    face.uvs[fan + 1]
                } else {
                    box_atlas_uv(p2, face_normal, min_b, max_b)
                };
                let tangent = compute_triangle_tangent(p0, p1, p2, uv0, uv1, uv2, face_normal);

                let base = out.vertices.len() as u32;
                out.vertices.push(TriVertex {
                    position: p0.to_array(),
                    normal: n0,
                    uv: uv0,
                    tangent,
                    palette_index: face.material,
                });
                out.vertices.push(TriVertex {
                    position: p1.to_array(),
                    normal: n1,
                    uv: uv1,
                    tangent,
                    palette_index: face.material,
                });
                out.vertices.push(TriVertex {
                    position: p2.to_array(),
                    normal: n2,
                    uv: uv2,
                    tangent,
                    palette_index: face.material,
                });
                out.source_indices.extend_from_slice(&[i0, i1, i2]);
                out.indices.extend_from_slice(&[base, base + 1, base + 2]);
            }
        }
        out
    }
}

fn compute_triangle_tangent(
    p0: Vec3,
    p1: Vec3,
    p2: Vec3,
    uv0: [f32; 2],
    uv1: [f32; 2],
    uv2: [f32; 2],
    normal: Vec3,
) -> [f32; 4] {
    let e1 = p1 - p0;
    let e2 = p2 - p0;
    let du1 = uv1[0] - uv0[0];
    let dv1 = uv1[1] - uv0[1];
    let du2 = uv2[0] - uv0[0];
    let dv2 = uv2[1] - uv0[1];
    let det = du1 * dv2 - du2 * dv1;
    let (t, b) = if det.abs() > 1e-8 {
        let inv = 1.0 / det;
        (
            ((e1 * dv2 - e2 * dv1) * inv).normalize_or_zero(),
            ((e2 * du1 - e1 * du2) * inv).normalize_or_zero(),
        )
    } else {
        let fallback_axis = if normal.y.abs() < 0.9 {
            Vec3::Y
        } else {
            Vec3::X
        };
        let t = fallback_axis.cross(normal).normalize_or_zero();
        (t, normal.cross(t).normalize_or_zero())
    };
    let ortho_t = (t - normal * normal.dot(t)).normalize_or_zero();
    let ortho_t = if ortho_t.length_squared() < 1e-6 {
        Vec3::X
    } else {
        ortho_t
    };
    let w = if normal.cross(ortho_t).dot(b) < 0.0 {
        -1.0
    } else {
        1.0
    };
    [ortho_t.x, ortho_t.y, ortho_t.z, w]
}
