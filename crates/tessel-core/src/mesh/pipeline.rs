use std::collections::{BTreeMap, BTreeSet};

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::mesh::{MeshTexture, PolyMesh};
use crate::palette::Rgba8;
use crate::scene::{is_node_effectively_visible, NodeId, SceneState};

/// Non-visual collision hull metadata attached to a scene node (`v5.8`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum CollisionHull {
    Box {
        half_extents: [f32; 3],
        offset: [f32; 3],
    },
    Capsule {
        radius: f32,
        height: f32,
        offset: [f32; 3],
    },
    ConvexHull {
        points: Vec<[f32; 3]>,
    },
}

/// Non-destructive mesh modifier stack entry (`v5.9`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MeshModifier {
    Mirror {
        axis: u8,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Bevel {
        width: f32,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Solidify {
        thickness: f32,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Decimate {
        ratio: f32,
        #[serde(default = "default_true")]
        enabled: bool,
    },
}

use crate::math::default_true;

/// Target engine texture VRAM budget preset for `mesh_preflight` (`AR4.1`, `au-028`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightVramPreset {
    /// Mobile / WebGL budget (`64 MiB`).
    Mobile,
    /// Godot 4 mid-tier desktop budget (`256 MiB`).
    Godot,
    /// Unity mid-tier desktop budget (`256 MiB`).
    Unity,
    /// Unreal Engine 5 desktop budget (`512 MiB`).
    Unreal,
    /// High-end desktop budget (`512 MiB`).
    Desktop,
}

impl PreflightVramPreset {
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = super::normalize_strict_enum_token(raw)?;
        match norm.as_str() {
            "mobile" | "web" | "webgl" => Some(Self::Mobile),
            "godot" | "godot4" => Some(Self::Godot),
            "unity" => Some(Self::Unity),
            "unreal" | "ue5" => Some(Self::Unreal),
            "desktop" | "pc" => Some(Self::Desktop),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mobile => "mobile",
            Self::Godot => "godot",
            Self::Unity => "unity",
            Self::Unreal => "unreal",
            Self::Desktop => "desktop",
        }
    }

    pub const fn max_texture_vram_bytes(self) -> usize {
        match self {
            Self::Mobile => 64 * 1024 * 1024,
            Self::Godot | Self::Unity => 256 * 1024 * 1024,
            Self::Unreal | Self::Desktop => 512 * 1024 * 1024,
        }
    }
}

/// Severity level for `preflight_check_scene` (`v5.9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightSeverity {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightIssue {
    pub severity: PreflightSeverity,
    pub code: String,
    pub node_id: Option<u64>,
    pub message: String,
}

/// Per-node weight breakdown inside [`SceneBudgetReport`] (`D3b`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightHeavyNode {
    pub node_id: u64,
    pub name: String,
    pub kind: String,
    pub triangles: usize,
    pub instance_count: usize,
    pub texture_memory_bytes: usize,
}

/// Per-tier resource budget bucket inside [`PreflightTierBudgets`] (`DT3`, `#21`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PreflightTierBudget {
    pub triangles: usize,
    pub vertices: usize,
    pub visible_nodes: usize,
    pub instances: usize,
    pub texture_memory_bytes: usize,
    pub max_triangles_per_mesh: usize,
    #[serde(default)]
    pub canvas_pixels: usize,
}

/// Authoritative 6-tier budget breakdown inside [`SceneBudgetReport`] (`DT3`, `#21`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightTierBudgets {
    pub low_poly: PreflightTierBudget,
    pub low_mid_poly: PreflightTierBudget,
    pub mid_poly: PreflightTierBudget,
    pub mid_high_poly: PreflightTierBudget,
    pub voxel: PreflightTierBudget,
    pub pixel: PreflightTierBudget,
}

impl Default for PreflightTierBudgets {
    fn default() -> Self {
        use crate::scene::GroupTypeFile;
        Self {
            low_poly: PreflightTierBudget {
                max_triangles_per_mesh: GroupTypeFile::LowPoly.max_triangles_per_mesh(),
                ..Default::default()
            },
            low_mid_poly: PreflightTierBudget {
                max_triangles_per_mesh: GroupTypeFile::LowMidPoly.max_triangles_per_mesh(),
                ..Default::default()
            },
            mid_poly: PreflightTierBudget {
                max_triangles_per_mesh: GroupTypeFile::MidPoly.max_triangles_per_mesh(),
                ..Default::default()
            },
            mid_high_poly: PreflightTierBudget {
                max_triangles_per_mesh: GroupTypeFile::MidHighPoly.max_triangles_per_mesh(),
                ..Default::default()
            },
            voxel: PreflightTierBudget::default(),
            pixel: PreflightTierBudget::default(),
        }
    }
}

impl PreflightTierBudgets {
    fn bucket_mut(&mut self, tf: crate::scene::GroupTypeFile) -> &mut PreflightTierBudget {
        use crate::scene::GroupTypeFile;
        match tf {
            GroupTypeFile::LowPoly => &mut self.low_poly,
            GroupTypeFile::LowMidPoly => &mut self.low_mid_poly,
            GroupTypeFile::MidPoly => &mut self.mid_poly,
            GroupTypeFile::MidHighPoly => &mut self.mid_high_poly,
            GroupTypeFile::Voxel => &mut self.voxel,
            GroupTypeFile::Pixel => &mut self.pixel,
        }
    }
}

/// Per-ChildGroup (or standalone `group-scene`) resource budget entry (`DT3`, `#21`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightGroupBudget {
    pub group_path: String,
    pub type_file: crate::scene::GroupTypeFile,
    pub max_triangles_per_mesh: usize,
    pub triangles: usize,
    pub max_single_mesh_triangles: usize,
    pub vertices: usize,
    pub visible_nodes: usize,
    pub instances: usize,
    pub texture_memory_bytes: usize,
    #[serde(default)]
    pub canvas_pixels: usize,
    pub exceeds_tier_cap: bool,
}

/// Scene budget and runtime performance summary returned by `mesh_preflight` (`D3b`, `DT3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneBudgetReport {
    pub total_triangles: usize,
    pub lowpoly_triangles: usize,
    #[serde(default)]
    pub poly_triangles: usize,
    pub voxel_triangles: usize,
    pub total_vertices: usize,
    pub visible_node_count: usize,
    pub total_instance_count: usize,
    pub unique_draw_calls: usize,
    pub unique_materials: usize,
    pub unique_textures: usize,
    pub texture_memory_bytes: usize,
    /// Optional target texture VRAM budget in bytes checked by `mesh_preflight` (`AR4.1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_budget_bytes: Option<usize>,
    pub top_heavy_nodes: Vec<PreflightHeavyNode>,
    /// Per-tier breakdown separating `low_poly`, `low_mid_poly`, `mid_poly`, `mid_high_poly`,
    /// `voxel`, and `pixel` (`DT3`, `#21`).
    #[serde(default)]
    pub tier_budgets: PreflightTierBudgets,
    /// Per-ChildGroup (or standalone `group-scene`) breakdown sorted deterministically (`DT3`, `#21`).
    #[serde(default)]
    pub group_budgets: Vec<PreflightGroupBudget>,
}

/// Unified pre-export QA report (`v5.9`, enriched with [`SceneBudgetReport`] in `D3b` and tier identity in `TE2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightReport {
    pub status: PreflightSeverity,
    pub type_file: crate::scene::GroupTypeFile,
    pub total_triangles: usize,
    pub max_triangles: usize,
    pub issues: Vec<PreflightIssue>,
    pub budget: SceneBudgetReport,
}

/// One-command mesh cleanup: welds near-duplicate vertices and drops degenerate faces (`v5.8`).
pub fn cleanup_mesh(mesh: &mut PolyMesh, weld_epsilon: f32) -> (usize, usize) {
    let before_verts = mesh.vertices.len();
    let eps = if weld_epsilon.is_finite() && weld_epsilon > 0.0 {
        weld_epsilon
    } else {
        1e-4
    };
    if let Ok((welded, _)) = crate::mesh::ops::weld_vertices(mesh, eps) {
        *mesh = welded;
    }
    let before_faces = mesh.faces.len();
    mesh.faces.retain(|f| {
        if f.vertices.len() < 3 {
            return false;
        }
        let (Some(&i0), Some(&i1), Some(&i2)) =
            (f.vertices.first(), f.vertices.get(1), f.vertices.get(2))
        else {
            return false;
        };
        let (Some(&p0), Some(&p1), Some(&p2)) = (
            mesh.vertices.get(i0),
            mesh.vertices.get(i1),
            mesh.vertices.get(i2),
        ) else {
            return false;
        };
        (p1 - p0).cross(p2 - p0).length_squared() > 1e-20
    });
    (
        before_verts.saturating_sub(mesh.vertices.len()),
        before_faces.saturating_sub(mesh.faces.len()),
    )
}

/// Packs Occlusion (R), Roughness (G), and Metallic (B) channels into a single glTF ORM texture (`v5.8`).
pub fn pack_orm_texture(
    ao: Option<&MeshTexture>,
    roughness: Option<&MeshTexture>,
    metallic: Option<&MeshTexture>,
    default_roughness: f32,
    default_metallic: f32,
) -> Option<MeshTexture> {
    let (w, h) = ao.or(roughness).or(metallic).map(|t| (t.width, t.height))?;
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        return None;
    }
    for tex in [ao, roughness, metallic].into_iter().flatten() {
        if tex.width != w || tex.height != h {
            return None;
        }
    }
    let pixel_count = (w as usize).checked_mul(h as usize)?;
    let byte_count = pixel_count.checked_mul(4)?;
    let mut rgba = vec![255u8; byte_count];
    let def_r = if default_roughness.is_finite() {
        (default_roughness.clamp(0.0, 1.0) * 255.0).round() as u8
    } else {
        204
    };
    let def_m = if default_metallic.is_finite() {
        (default_metallic.clamp(0.0, 1.0) * 255.0).round() as u8
    } else {
        0
    };
    for i in 0..pixel_count {
        let base = i * 4;
        rgba[base] = ao
            .filter(|t| t.rgba.len() >= byte_count)
            .map_or(255, |t| t.rgba[base]);
        rgba[base + 1] = roughness
            .filter(|t| t.rgba.len() >= byte_count)
            .map_or(def_r, |t| t.rgba[base + 1]);
        rgba[base + 2] = metallic
            .filter(|t| t.rgba.len() >= byte_count)
            .map_or(def_m, |t| t.rgba[base + 2]);
        rgba[base + 3] = 255;
    }
    Some(MeshTexture {
        width: w,
        height: h,
        rgba,
    })
}

/// Evaluates a non-destructive `MeshModifier` stack over `base` without mutating `base` (`v5.9`).
/// Enforces `ABSOLUTE_POLYGUARD_MAX_TRIANGLES` before geometry-expanding modifiers (`D05-01`).
pub fn evaluate_modifier_stack(base: &PolyMesh, modifiers: &[MeshModifier]) -> PolyMesh {
    let max_tris = super::polyguard::ABSOLUTE_POLYGUARD_MAX_TRIANGLES;
    let mut out = base.clone();
    for m in modifiers {
        match *m {
            MeshModifier::Mirror { axis, enabled } if enabled => {
                if out.triangle_count().saturating_mul(2) > max_tris {
                    continue;
                }
                if let Ok(m) = crate::mesh::ops::mirror_mesh(&out, axis.min(2), true) {
                    out = m;
                }
            }
            MeshModifier::Bevel { width, enabled }
                if enabled && width.is_finite() && width > 0.0 =>
            {
                // Bevel splits each edge into a quad strip and adds corner caps (~5x upper bound).
                if out.triangle_count().saturating_mul(5) > max_tris {
                    continue;
                }
                if let Ok(m) = crate::mesh::ops::bevel_mesh(&out, width.clamp(0.05, 0.45)) {
                    out = m;
                }
            }
            MeshModifier::Solidify { thickness, enabled }
                if enabled && thickness.is_finite() && thickness.abs() > 1e-5 =>
            {
                if out.triangle_count().saturating_mul(2) > max_tris {
                    continue;
                }
                let orig_v = out.vertices.len();
                let mut normals = vec![Vec3::ZERO; orig_v];
                for f in &out.faces {
                    if f.vertices.len() < 3 {
                        continue;
                    }
                    let (Some(&i0), Some(&i1), Some(&i2)) =
                        (f.vertices.first(), f.vertices.get(1), f.vertices.get(2))
                    else {
                        continue;
                    };
                    if let (Some(&p0), Some(&p1), Some(&p2)) = (
                        out.vertices.get(i0),
                        out.vertices.get(i1),
                        out.vertices.get(i2),
                    ) {
                        let n = (p1 - p0).cross(p2 - p0).normalize_or_zero();
                        for &vi in &f.vertices {
                            if let Some(acc) = normals.get_mut(vi) {
                                *acc += n;
                            }
                        }
                    }
                }
                for (i, n) in normals.into_iter().enumerate() {
                    let dir = if n.length_squared() > 1e-6 {
                        n.normalize()
                    } else {
                        Vec3::Y
                    };
                    out.vertices.push(out.vertices[i] - dir * thickness);
                }
                let orig_faces = out.faces.clone();
                for mut f in orig_faces {
                    if f.vertices.iter().any(|&vi| vi >= orig_v) {
                        continue;
                    }
                    f.vertices = f.vertices.into_iter().rev().map(|vi| vi + orig_v).collect();
                    if f.uvs.len() == f.vertices.len() {
                        f.uvs.reverse();
                    }
                    out.faces.push(f);
                }
            }
            MeshModifier::Decimate { ratio, enabled }
                if enabled && ratio.is_finite() && ratio > 0.0 && ratio < 1.0 =>
            {
                if let Ok(m) = crate::mesh::ops::decimate_mesh(&out, ratio.clamp(0.05, 0.99)) {
                    out = m;
                }
            }
            _ => {}
        }
    }
    out
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn tex_fingerprint(tex: &MeshTexture) -> (u32, u32, u64) {
    (tex.width, tex.height, fnv1a_64(&tex.rgba))
}

/// Runs unified pre-export QA checks across all meshes, textures, and naming conventions (`v5.9`),
/// including the Scene Budget & Performance Report (`D3b`).
pub fn preflight_check_scene(scene: &SceneState, max_triangles: usize) -> PreflightReport {
    preflight_check_scene_with_top_n(scene, max_triangles, 10)
}

/// Runs unified pre-export QA checks and limits `budget.top_heavy_nodes` to `top_n` entries (`D3b`).
pub fn preflight_check_scene_with_top_n(
    scene: &SceneState,
    max_triangles: usize,
    top_n: usize,
) -> PreflightReport {
    preflight_check_scene_with_options(scene, max_triangles, top_n, None)
}

/// Runs unified pre-export QA checks with an optional engine texture VRAM ceiling in bytes (`AR4.1`).
/// Emits a `TEXTURE_VRAM_BUDGET` warning whenever `budget.texture_memory_bytes` exceeds `max_vram_bytes`.
pub fn preflight_check_scene_with_options(
    scene: &SceneState,
    max_triangles: usize,
    top_n: usize,
    max_vram_bytes: Option<usize>,
) -> PreflightReport {
    let mut issues = Vec::new();
    let mut lowpoly_triangles = 0usize;
    let mut voxel_triangles = 0usize;
    let mut total_vertices = 0usize;
    let mut visible_node_count = 0usize;
    let mut total_instance_count = 0usize;
    let mut seen_object_names: BTreeMap<String, Vec<NodeId>> = BTreeMap::new();
    let mut seen_group_names: BTreeMap<(Option<NodeId>, String), Vec<NodeId>> = BTreeMap::new();
    let mut unique_tex_bytes: BTreeMap<(u32, u32, u64), usize> = BTreeMap::new();
    let mut unique_palette_slots: BTreeSet<u8> = BTreeSet::new();
    let mut unique_custom_draw_keys: BTreeSet<u64> = BTreeSet::new();
    let mut unique_custom_material_keys: BTreeSet<u64> = BTreeSet::new();
    let mut uses_palette_lut = false;
    let mut heavy_nodes: Vec<PreflightHeavyNode> = Vec::new();
    let mut tier_budgets = PreflightTierBudgets::default();
    let mut group_budget_map: BTreeMap<String, PreflightGroupBudget> = BTreeMap::new();
    for (gp, entry) in &scene.render_refs {
        if gp.is_studio_direct_child_group() || gp.is_single_asset_root() {
            group_budget_map.insert(
                gp.as_str().to_string(),
                PreflightGroupBudget {
                    group_path: gp.as_str().to_string(),
                    type_file: entry.type_file,
                    max_triangles_per_mesh: entry.type_file.max_triangles_per_mesh(),
                    triangles: 0,
                    max_single_mesh_triangles: 0,
                    vertices: 0,
                    visible_nodes: 0,
                    instances: 0,
                    texture_memory_bytes: 0,
                    canvas_pixels: 0,
                    exceeds_tier_cap: false,
                },
            );
        }
    }

    for (&nid, node) in &scene.nodes {
        if node.kind == crate::scene::NodeKind::Group {
            seen_group_names
                .entry((node.parent, node.name.clone()))
                .or_default()
                .push(nid);
        } else {
            seen_object_names
                .entry(node.name.clone())
                .or_default()
                .push(nid);
        }
    }
    for (name, ids) in &seen_object_names {
        if ids.len() > 1 {
            issues.push(PreflightIssue {
                severity: PreflightSeverity::Warn,
                code: "DUPLICATE_NODE_NAME".into(),
                node_id: ids.first().map(|n| n.0),
                message: format!("duplicate node name '{name}' used {} times", ids.len()),
            });
        }
    }
    for ((_, name), ids) in &seen_group_names {
        if ids.len() > 1 {
            issues.push(PreflightIssue {
                severity: PreflightSeverity::Warn,
                code: "DUPLICATE_NODE_NAME".into(),
                node_id: ids.first().map(|n| n.0),
                message: format!(
                    "duplicate sibling group name '{name}' used {} times",
                    ids.len()
                ),
            });
        }
    }

    for (&nid, mesh) in &scene.lowpoly_meshes {
        let visible = is_node_effectively_visible(scene, nid);
        let extra_instances = scene.mesh_instances.get(&nid).map_or(0usize, Vec::len);
        let inst_count = 1usize.saturating_add(extra_instances);
        let base_tris: usize = mesh
            .faces
            .iter()
            .map(|f| f.vertices.len().saturating_sub(2))
            .sum();
        let tris = base_tris.saturating_mul(inst_count);

        if mesh.faces.is_empty() {
            issues.push(PreflightIssue {
                severity: PreflightSeverity::Fail,
                code: "EMPTY_MESH".into(),
                node_id: Some(nid.0),
                message: "mesh has zero faces".into(),
            });
            continue;
        }

        if visible {
            visible_node_count = visible_node_count.saturating_add(1);
            total_instance_count = total_instance_count.saturating_add(inst_count);
            lowpoly_triangles = lowpoly_triangles.saturating_add(tris);
            total_vertices =
                total_vertices.saturating_add(mesh.vertices.len().saturating_mul(inst_count));

            let mut node_tex_bytes = 0usize;
            for tex in [
                mesh.texture.as_ref(),
                mesh.normal_map.as_ref(),
                mesh.ao_map.as_ref(),
                mesh.roughness_map.as_ref(),
                mesh.lightmap.as_ref(),
                mesh.matcap_map.as_ref(),
                mesh.face_sdf_map.as_ref(),
                mesh.hatching_ramp_map.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                let bytes = (tex.width as usize)
                    .saturating_mul(tex.height as usize)
                    .saturating_mul(4);
                node_tex_bytes = node_tex_bytes.saturating_add(bytes);
                unique_tex_bytes
                    .entry(tex_fingerprint(tex))
                    .or_insert(bytes);
            }

            let has_custom_material = mesh.texture.is_some()
                || mesh.normal_map.is_some()
                || mesh.ao_map.is_some()
                || mesh.lightmap.is_some()
                || !mesh.vertex_colors.is_empty()
                || mesh.material != crate::mesh::MeshMaterial::default();

            if mesh.texture.is_none() {
                uses_palette_lut = true;
            }

            if !has_custom_material {
                for face in &mesh.faces {
                    unique_palette_slots.insert(face.material.get());
                }
            } else {
                // Hash custom material signature + texture fingerprints so shared materials/draws deduplicate accurately.
                let mut mhash = 0xcbf2_9ce4_8422_2325u64;
                let mut mix = |v: u64| {
                    mhash ^= v;
                    mhash = mhash.wrapping_mul(0x0100_0000_01b3);
                };
                mix(u64::from(mesh.material.metallic.to_bits()));
                mix(u64::from(mesh.material.roughness.to_bits()));
                mix(u64::from(mesh.material.emissive[0].to_bits()));
                mix(u64::from(mesh.material.emissive[1].to_bits()));
                mix(u64::from(mesh.material.emissive[2].to_bits()));
                mix(u64::from(mesh.material.emissive_intensity.to_bits()));
                mix(u64::from(mesh.material.transmission.to_bits()));
                mix(u64::from(mesh.material.ior.to_bits()));
                mix(u64::from(mesh.material.double_sided));
                mix(u64::from(mesh.material.unlit));
                for opt_tex in [
                    mesh.texture.as_ref(),
                    mesh.normal_map.as_ref(),
                    mesh.ao_map.as_ref(),
                    mesh.lightmap.as_ref(),
                ] {
                    match opt_tex {
                        Some(t) => {
                            let (w, h, fp) = tex_fingerprint(t);
                            mix(u64::from(w));
                            mix(u64::from(h));
                            mix(fp);
                        }
                        None => mix(0),
                    }
                }
                unique_custom_material_keys.insert(mhash);
                // Shared Arc<PolyMesh> instances + mesh_instances share one instanced draw call.
                let arc_ptr = std::sync::Arc::as_ptr(mesh) as usize as u64;
                unique_custom_draw_keys.insert(mhash ^ arc_ptr.rotate_left(17));
            }

            let name = scene
                .nodes
                .get(&nid)
                .map(|n| n.name.clone())
                .unwrap_or_else(|| format!("Node_{}", nid.0));
            let node_tier = scene.resolve_node_type_file(nid);
            let node_verts = mesh.vertices.len().saturating_mul(inst_count);
            {
                let bucket = tier_budgets.bucket_mut(node_tier);
                bucket.triangles = bucket.triangles.saturating_add(tris);
                bucket.vertices = bucket.vertices.saturating_add(node_verts);
                bucket.visible_nodes = bucket.visible_nodes.saturating_add(1);
                bucket.instances = bucket.instances.saturating_add(inst_count);
                bucket.texture_memory_bytes =
                    bucket.texture_memory_bytes.saturating_add(node_tex_bytes);
            }
            if let Some(gp) = scene.group_path_for_node(nid) {
                if let Some(gb) = group_budget_map.get_mut(gp.as_str()) {
                    gb.triangles = gb.triangles.saturating_add(tris);
                    gb.max_single_mesh_triangles = gb.max_single_mesh_triangles.max(base_tris);
                    gb.vertices = gb.vertices.saturating_add(node_verts);
                    gb.visible_nodes = gb.visible_nodes.saturating_add(1);
                    gb.instances = gb.instances.saturating_add(inst_count);
                    gb.texture_memory_bytes =
                        gb.texture_memory_bytes.saturating_add(node_tex_bytes);
                }
            }
            heavy_nodes.push(PreflightHeavyNode {
                node_id: nid.0,
                name,
                kind: node_tier.as_str().to_string(),
                triangles: tris,
                instance_count: inst_count,
                texture_memory_bytes: node_tex_bytes,
            });
        }

        let node_tier = scene.resolve_node_type_file(nid);
        if matches!(
            node_tier,
            crate::scene::GroupTypeFile::MidPoly | crate::scene::GroupTypeFile::MidHighPoly
        ) {
            if let Some(segs) = mesh.primitive_segments {
                if segs <= 8 {
                    let recommended = node_tier
                        .poly_tier_profile()
                        .map_or(16, |p| p.default_radial_segments);
                    issues.push(PreflightIssue {
                        severity: PreflightSeverity::Warn,
                        code: "COARSE_PRIMITIVE_FOR_TIER".into(),
                        node_id: Some(nid.0),
                        message: format!(
                            "curved primitive uses coarse segments ({segs} <= 8) in '{}' tier; consider >= {recommended} segments",
                            node_tier.as_str()
                        ),
                    });
                }
            }
        }
        let topo = crate::mesh::npr::validate_mesh_topology(mesh);
        if topo.degenerate_normals > 0 {
            issues.push(PreflightIssue {
                severity: PreflightSeverity::Warn,
                code: "DEGENERATE_FACES".into(),
                node_id: Some(nid.0),
                message: format!("{} degenerate face(s) detected", topo.degenerate_normals),
            });
        }
        if topo.non_manifold_edges > 0 {
            issues.push(PreflightIssue {
                severity: PreflightSeverity::Warn,
                code: "NON_MANIFOLD_EDGES".into(),
                node_id: Some(nid.0),
                message: format!("{} non-manifold edge(s) detected", topo.non_manifold_edges),
            });
        }
        if topo.inconsistent_winding_edges > 0 {
            issues.push(PreflightIssue {
                severity: PreflightSeverity::Warn,
                code: "INCONSISTENT_WINDING".into(),
                node_id: Some(nid.0),
                message: format!(
                    "{} edge(s) with inconsistent face winding detected",
                    topo.inconsistent_winding_edges
                ),
            });
        }
        if topo.inverted_shell_count > 0 {
            issues.push(PreflightIssue {
                severity: PreflightSeverity::Warn,
                code: "INVERTED_NORMALS".into(),
                node_id: Some(nid.0),
                message: format!(
                    "{} closed shell(s) with inverted (inward) normals detected",
                    topo.inverted_shell_count
                ),
            });
        }
        let has_uv_maps = mesh.texture.is_some()
            || mesh.normal_map.is_some()
            || mesh.ao_map.is_some()
            || mesh.roughness_map.is_some()
            || mesh.lightmap.is_some();
        if has_uv_maps && mesh.faces.iter().any(|f| f.uvs.len() != f.vertices.len()) {
            issues.push(PreflightIssue {
                severity: PreflightSeverity::Warn,
                code: "MISSING_UVS".into(),
                node_id: Some(nid.0),
                message: "textured mesh has faces with missing or mismatched UVs".into(),
            });
        }
        for (label, opt_tex) in [
            ("albedo", mesh.texture.as_ref()),
            ("normal_map", mesh.normal_map.as_ref()),
            ("ao_map", mesh.ao_map.as_ref()),
            ("roughness_map", mesh.roughness_map.as_ref()),
            ("lightmap", mesh.lightmap.as_ref()),
        ] {
            if let Some(tex) = opt_tex {
                if tex.width > 2048 || tex.height > 2048 {
                    issues.push(PreflightIssue {
                        severity: PreflightSeverity::Warn,
                        code: "OVERSIZED_TEXTURE".into(),
                        node_id: Some(nid.0),
                        message: format!(
                            "{label} texture {}x{} exceeds 2048px budget",
                            tex.width, tex.height
                        ),
                    });
                }
            }
        }
    }

    for (&nid, vol) in &scene.voxel_volumes {
        if vol.is_empty() || !is_node_effectively_visible(scene, nid) {
            continue;
        }
        let meshed = crate::voxel::greedy_mesh_volume(vol, scene.unit_scale);
        let v_tris = meshed.indices.len() / 3;
        if v_tris == 0 {
            continue;
        }
        uses_palette_lut = true;
        visible_node_count = visible_node_count.saturating_add(1);
        total_instance_count = total_instance_count.saturating_add(1);
        voxel_triangles = voxel_triangles.saturating_add(v_tris);
        total_vertices = total_vertices.saturating_add(meshed.vertices.len());
        for v in &meshed.vertices {
            unique_palette_slots.insert(v.palette_index.get());
        }
        let name = scene
            .nodes
            .get(&nid)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| format!("Voxel_{}", nid.0));
        heavy_nodes.push(PreflightHeavyNode {
            node_id: nid.0,
            name,
            kind: "voxel".into(),
            triangles: v_tris,
            instance_count: 1,
            texture_memory_bytes: 0,
        });
        {
            let bucket = &mut tier_budgets.voxel;
            bucket.triangles = bucket.triangles.saturating_add(v_tris);
            bucket.vertices = bucket.vertices.saturating_add(meshed.vertices.len());
            bucket.visible_nodes = bucket.visible_nodes.saturating_add(1);
            bucket.instances = bucket.instances.saturating_add(1);
        }
        if let Some(gp) = scene.group_path_for_node(nid) {
            if let Some(gb) = group_budget_map.get_mut(gp.as_str()) {
                gb.triangles = gb.triangles.saturating_add(v_tris);
                gb.max_single_mesh_triangles = gb.max_single_mesh_triangles.max(v_tris);
                gb.vertices = gb.vertices.saturating_add(meshed.vertices.len());
                gb.visible_nodes = gb.visible_nodes.saturating_add(1);
                gb.instances = gb.instances.saturating_add(1);
            }
        }
    }

    for (&nid, canvas) in &scene.pixel_canvases {
        if !is_node_effectively_visible(scene, nid) {
            continue;
        }
        let pixels = (canvas.width as usize).saturating_mul(canvas.height as usize);
        let canvas_bytes = pixels.saturating_mul(4);
        visible_node_count = visible_node_count.saturating_add(1);
        total_instance_count = total_instance_count.saturating_add(1);
        {
            let bucket = &mut tier_budgets.pixel;
            bucket.visible_nodes = bucket.visible_nodes.saturating_add(1);
            bucket.instances = bucket.instances.saturating_add(1);
            bucket.canvas_pixels = bucket.canvas_pixels.saturating_add(pixels);
            bucket.texture_memory_bytes = bucket.texture_memory_bytes.saturating_add(canvas_bytes);
        }
        if let Some(gp) = scene.group_path_for_node(nid) {
            if let Some(gb) = group_budget_map.get_mut(gp.as_str()) {
                gb.visible_nodes = gb.visible_nodes.saturating_add(1);
                gb.instances = gb.instances.saturating_add(1);
                gb.canvas_pixels = gb.canvas_pixels.saturating_add(pixels);
                gb.texture_memory_bytes = gb.texture_memory_bytes.saturating_add(canvas_bytes);
            }
        }
    }

    let mut group_budgets: Vec<PreflightGroupBudget> = group_budget_map.into_values().collect();
    for gb in &mut group_budgets {
        if gb.max_triangles_per_mesh > 0 && gb.max_single_mesh_triangles > gb.max_triangles_per_mesh
        {
            gb.exceeds_tier_cap = true;
            issues.push(PreflightIssue {
                severity: PreflightSeverity::Warn,
                code: "GROUP_TIER_CAP_EXCEEDED".into(),
                node_id: None,
                message: format!(
                    "group '{}' ({}) contains a mesh with {} triangles exceeding per-mesh tier cap ({})",
                    gb.group_path,
                    gb.type_file.as_str(),
                    gb.max_single_mesh_triangles,
                    gb.max_triangles_per_mesh
                ),
            });
        }
    }

    let total_triangles = lowpoly_triangles.saturating_add(voxel_triangles);
    if total_triangles > max_triangles {
        issues.push(PreflightIssue {
            severity: PreflightSeverity::Warn,
            code: "POLYCOUNT_BUDGET".into(),
            node_id: None,
            message: format!(
                "scene triangle count ({total_triangles}) exceeds budget ({max_triangles})"
            ),
        });
    }

    heavy_nodes.sort_by(|a, b| {
        b.triangles
            .cmp(&a.triangles)
            .then_with(|| b.texture_memory_bytes.cmp(&a.texture_memory_bytes))
            .then_with(|| a.node_id.cmp(&b.node_id))
    });
    heavy_nodes.truncate(top_n.clamp(1, 50));

    let palette_lut_bytes = if uses_palette_lut { 256 * 4 } else { 0 };
    let unique_textures = unique_tex_bytes
        .len()
        .saturating_add(usize::from(uses_palette_lut));
    let texture_memory_bytes = unique_tex_bytes
        .values()
        .copied()
        .fold(palette_lut_bytes, usize::saturating_add);
    if let Some(vram_limit) = max_vram_bytes {
        if texture_memory_bytes > vram_limit {
            issues.push(PreflightIssue {
                severity: PreflightSeverity::Warn,
                code: "TEXTURE_VRAM_BUDGET".into(),
                node_id: None,
                message: format!(
                    "estimated texture memory ({:.2} MiB) exceeds target VRAM budget ({:.2} MiB)",
                    texture_memory_bytes as f64 / (1024.0 * 1024.0),
                    vram_limit as f64 / (1024.0 * 1024.0),
                ),
            });
        }
    }
    let unique_materials = unique_palette_slots
        .len()
        .saturating_add(unique_custom_material_keys.len());
    let unique_draw_calls = unique_palette_slots
        .len()
        .saturating_add(unique_custom_draw_keys.len());

    let status = if issues.iter().any(|i| i.severity == PreflightSeverity::Fail) {
        PreflightSeverity::Fail
    } else if issues.iter().any(|i| i.severity == PreflightSeverity::Warn) {
        PreflightSeverity::Warn
    } else {
        PreflightSeverity::Pass
    };

    PreflightReport {
        status,
        type_file: scene.active_type_file(),
        total_triangles,
        max_triangles,
        issues,
        budget: SceneBudgetReport {
            total_triangles,
            lowpoly_triangles,
            poly_triangles: lowpoly_triangles,
            voxel_triangles,
            total_vertices,
            visible_node_count,
            total_instance_count,
            unique_draw_calls,
            unique_materials,
            unique_textures,
            texture_memory_bytes,
            vram_budget_bytes: max_vram_bytes,
            top_heavy_nodes: heavy_nodes,
            tier_budgets,
            group_budgets,
        },
    }
}

/// Result of extracting silhouette bounds and dominant palette colors from an RGBA image (`E7`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageSilhouettePalette {
    pub width: u32,
    pub height: u32,
    pub opaque_pixels: usize,
    pub bbox_min: [u32; 2],
    pub bbox_max: [u32; 2],
    pub aspect_ratio: f32,
    pub palette_hex: Vec<String>,
}

/// Extracts opaque silhouette bounding box and top `max_colors` quantized palette colors from RGBA8 bytes (`E7`).
pub fn extract_rgba_silhouette_and_palette(
    rgba: &[u8],
    width: u32,
    height: u32,
    max_colors: usize,
) -> Option<ImageSilhouettePalette> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if width == 0 || height == 0 || rgba.len() < expected {
        return None;
    }
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut opaque = 0usize;
    let mut hist: BTreeMap<[u8; 3], usize> = BTreeMap::new();

    for y in 0..height {
        for x in 0..width {
            let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
            let a = rgba[idx + 3];
            if a >= 16 {
                opaque += 1;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
                // Quantize to 5-bit per channel for clean dominant color grouping.
                let q = [rgba[idx] & 0xF8, rgba[idx + 1] & 0xF8, rgba[idx + 2] & 0xF8];
                *hist.entry(q).or_insert(0) += 1;
            }
        }
    }
    let mut sorted: Vec<([u8; 3], usize)> = hist.into_iter().collect();
    sorted.sort_by_key(|b| std::cmp::Reverse(b.1));
    let cap = max_colors.clamp(1, 32);
    let palette_hex = sorted
        .into_iter()
        .take(cap)
        .map(|(rgb, _)| {
            let c = Rgba8::rgb(rgb[0], rgb[1], rgb[2]);
            format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
        })
        .collect();
    let (bbox_min, bbox_max, aspect_ratio) = if opaque > 0 {
        let bw = (max_x - min_x + 1) as f32;
        let bh = (max_y - min_y + 1) as f32;
        ([min_x, min_y], [max_x, max_y], bw / bh.max(1.0))
    } else {
        ([0, 0], [0, 0], 1.0)
    };
    Some(ImageSilhouettePalette {
        width,
        height,
        opaque_pixels: opaque,
        bbox_min,
        bbox_max,
        aspect_ratio,
        palette_hex,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    #[test]
    fn orm_packing_modifier_stack_preflight_and_silhouette_work() {
        let mat = PaletteIndex::new(1).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        let solid = evaluate_modifier_stack(
            &cube,
            &[MeshModifier::Solidify {
                thickness: 0.05,
                enabled: true,
            }],
        );
        assert_eq!(solid.faces.len(), cube.faces.len() * 2);

        let ao = MeshTexture {
            width: 2,
            height: 2,
            rgba: vec![200; 16],
        };
        let orm = pack_orm_texture(Some(&ao), None, None, 0.8, 0.2).unwrap();
        assert_eq!(orm.rgba[0], 200);
        assert_eq!(orm.rgba[1], 204);
        assert_eq!(orm.rgba[2], 51);

        let mut rgba = vec![0u8; 4 * 4 * 4];
        // Opaque red pixel at (1, 2)
        let idx = (2 * 4 + 1) * 4;
        rgba[idx] = 240;
        rgba[idx + 1] = 16;
        rgba[idx + 2] = 16;
        rgba[idx + 3] = 255;
        let sil = extract_rgba_silhouette_and_palette(&rgba, 4, 4, 4).unwrap();
        assert_eq!(sil.opaque_pixels, 1);
        assert_eq!(sil.bbox_min, [1, 2]);
        assert_eq!(sil.bbox_max, [1, 2]);
        assert_eq!(sil.palette_hex.len(), 1);
    }

    #[test]
    fn preflight_budget_report_counts_instances_textures_draw_calls_and_top_heavy_nodes() {
        let mut scene = SceneState::new();
        crate::Command::CreatePrimitiveMesh {
            name: "HeavySphere".into(),
            kind: PrimitiveKind::Sphere,
            size: 1.0,
            material: PaletteIndex::new(1).unwrap(),
        }
        .apply(&mut scene)
        .unwrap();
        let sphere_id = scene.selected_node.unwrap();
        if let Some(mesh_arc) = scene.lowpoly_meshes.get_mut(&sphere_id) {
            let m = std::sync::Arc::make_mut(mesh_arc);
            m.texture = Some(MeshTexture {
                width: 64,
                height: 64,
                rgba: vec![128; 64 * 64 * 4],
            });
        }
        crate::Command::SetMeshInstances {
            node_id: sphere_id,
            transforms: vec![
                crate::Transform {
                    translation: Vec3::new(3.0, 0.0, 0.0),
                    ..Default::default()
                },
                crate::Transform {
                    translation: Vec3::new(6.0, 0.0, 0.0),
                    ..Default::default()
                },
            ],
        }
        .apply(&mut scene)
        .unwrap();

        crate::Command::CreatePrimitiveMesh {
            name: "LightCube".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: PaletteIndex::new(2).unwrap(),
        }
        .apply(&mut scene)
        .unwrap();

        let report = preflight_check_scene(&scene, 100_000);
        assert_eq!(report.budget.visible_node_count, 2);
        assert_eq!(report.budget.total_instance_count, 4); // 3 spheres + 1 cube
        assert_eq!(report.budget.unique_draw_calls, 2); // 1 instanced sphere draw + 1 palette cube slot
        assert_eq!(report.budget.unique_textures, 2); // 64x64 sphere albedo + 256x1 palette LUT
        assert_eq!(report.budget.texture_memory_bytes, 64 * 64 * 4 + 256 * 4);
        assert_eq!(report.budget.top_heavy_nodes.len(), 2);
        assert_eq!(report.budget.top_heavy_nodes[0].name, "HeavySphere");
        assert_eq!(report.budget.top_heavy_nodes[0].instance_count, 3);
        assert_eq!(
            report.budget.top_heavy_nodes[0].texture_memory_bytes,
            64 * 64 * 4
        );
    }

    #[test]
    fn ar4_1_preflight_warns_when_texture_memory_exceeds_vram_preset() {
        use crate::Command;
        let mut scene = SceneState::new();
        let mat = PaletteIndex::new(1).unwrap();
        Command::CreatePrimitiveMesh {
            name: "BigTexCube".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: mat,
        }
        .apply(&mut scene)
        .unwrap();
        let id = scene.selected_node.unwrap();
        Command::SetMeshTexture {
            node_id: id,
            texture: Some(MeshTexture::solid(256, 256, Rgba8::rgb(200, 180, 160))),
        }
        .apply(&mut scene)
        .unwrap();

        // 256x256x4 = 262_144 bytes -> exceeds 100_000 byte budget -> TEXTURE_VRAM_BUDGET warning.
        let over = preflight_check_scene_with_options(&scene, 100_000, 10, Some(100_000));
        assert_eq!(over.status, PreflightSeverity::Warn);
        assert_eq!(over.budget.vram_budget_bytes, Some(100_000));
        assert!(
            over.issues.iter().any(|i| i.code == "TEXTURE_VRAM_BUDGET"),
            "expected TEXTURE_VRAM_BUDGET issue, got {:?}",
            over.issues
        );

        // Within Godot preset (256 MiB) -> no VRAM warning.
        let ok = preflight_check_scene_with_options(
            &scene,
            100_000,
            10,
            Some(PreflightVramPreset::Godot.max_texture_vram_bytes()),
        );
        assert!(!ok.issues.iter().any(|i| i.code == "TEXTURE_VRAM_BUDGET"));
    }

    #[test]
    fn te06_half_mm_cube_survives_cleanup_and_1mm_midpoly_cylinder_preserves_auto_smooth() {
        let mat = PaletteIndex::new(1).unwrap();

        // 0.5 mm cube must keep 100% of faces through cleanup_mesh (cross^2 = 6.25e-14 > 1e-20).
        let mut tiny_cube = crate::mesh::ops::create_primitive(PrimitiveKind::Cube, 0.0005, mat);
        let original_faces = tiny_cube.faces.len();
        assert_eq!(original_faces, 6);
        let (_welded, dropped) = cleanup_mesh(&mut tiny_cube, 1e-5);
        assert_eq!(dropped, 0);
        assert_eq!(tiny_cube.faces.len(), original_faces);

        // 1 mm MidPoly cylinder must preserve auto-smooth blended side normals (not flat-shaded).
        let tiny_cyl = crate::mesh::ops::create_primitive_with_options(
            PrimitiveKind::Cylinder,
            0.001,
            mat,
            crate::scene::GroupTypeFile::MidPoly,
            crate::mesh::ops::PrimitiveOptions::default(),
        );
        assert!(tiny_cyl.smooth_shading);
        assert!(tiny_cyl.auto_smooth_angle_deg.is_some());
        let tri = tiny_cyl.to_triangulated_flat();
        assert!(!tri.vertices.is_empty());
        // Side quad vertices should have smoothly interpolated horizontal normals that differ
        // between the two endpoints of a side triangle (flat shading would make them identical).
        let mut found_smooth_side_tri = false;
        for chunk in tri.indices.as_chunks::<3>().0 {
            let n0 = glam::Vec3::from_array(tri.vertices[chunk[0] as usize].normal);
            let n1 = glam::Vec3::from_array(tri.vertices[chunk[1] as usize].normal);
            let n2 = glam::Vec3::from_array(tri.vertices[chunk[2] as usize].normal);
            if n0.y.abs() < 0.2
                && n1.y.abs() < 0.2
                && n2.y.abs() < 0.2
                && (n0.dot(n1) < 0.999 || n1.dot(n2) < 0.999 || n0.dot(n2) < 0.999)
            {
                found_smooth_side_tri = true;
                break;
            }
        }
        assert!(
            found_smooth_side_tri,
            "1 mm MidPoly cylinder lost auto-smooth normals"
        );
    }

    #[test]
    fn dt3_preflight_separates_per_tier_and_per_child_group_budgets_on_mixed_studio_scene() {
        use crate::scene::{GroupPath, GroupTypeFile};
        use crate::Command;

        let mut scene = SceneState::new();
        Command::SetStudioWorkspace(true).apply(&mut scene).unwrap();
        let groups = [
            ("group-scenes/world", "world", GroupTypeFile::LowPoly),
            (
                "group-scenes/world/low_props",
                "low_props",
                GroupTypeFile::LowPoly,
            ),
            (
                "group-scenes/world/mid_hero",
                "mid_hero",
                GroupTypeFile::MidPoly,
            ),
            ("group-scenes/world/voxels", "voxels", GroupTypeFile::Voxel),
            (
                "group-scenes/world/sprites",
                "sprites",
                GroupTypeFile::Pixel,
            ),
        ];
        for (path, name, tf) in groups {
            Command::CreateStudioGroup {
                group_path: GroupPath::new(path).unwrap(),
                name: name.into(),
                type_file: tf,
                transform: crate::scene::Transform::default(),
            }
            .apply(&mut scene)
            .unwrap();
        }

        Command::CreateInStudioChildGroup {
            child_group_path: GroupPath::new("group-scenes/world/low_props").unwrap(),
            parent_node: None,
            command: Box::new(Command::CreatePrimitiveMesh {
                kind: PrimitiveKind::Cube,
                name: "LowCrate".into(),
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            }),
        }
        .apply(&mut scene)
        .unwrap();

        Command::CreateInStudioChildGroup {
            child_group_path: GroupPath::new("group-scenes/world/mid_hero").unwrap(),
            parent_node: None,
            command: Box::new(Command::CreatePrimitiveMesh {
                kind: PrimitiveKind::Sphere,
                name: "MidSphere".into(),
                size: 1.0,
                material: PaletteIndex::new(2).unwrap(),
            }),
        }
        .apply(&mut scene)
        .unwrap();

        Command::CreateInStudioChildGroup {
            child_group_path: GroupPath::new("group-scenes/world/voxels").unwrap(),
            parent_node: None,
            command: Box::new(Command::CreateVoxelVolume {
                name: "VoxRock".into(),
            }),
        }
        .apply(&mut scene)
        .unwrap();
        let vox_id = scene.active_voxel_node().unwrap();
        Command::SetVoxels {
            node_id: vox_id,
            edits: vec![crate::voxel::VoxelEdit {
                coord: crate::voxel::VoxelCoord::new(0, 0, 0),
                color: Some(PaletteIndex::new(3).unwrap()),
            }],
        }
        .apply(&mut scene)
        .unwrap();

        Command::CreateInStudioChildGroup {
            child_group_path: GroupPath::new("group-scenes/world/sprites").unwrap(),
            parent_node: None,
            command: Box::new(Command::CreatePixelCanvas {
                name: "HudIcon".into(),
                width: 32,
                height: 16,
            }),
        }
        .apply(&mut scene)
        .unwrap();

        let report = preflight_check_scene(&scene, 100_000);
        assert_eq!(report.budget.tier_budgets.low_poly.triangles, 12);
        assert_eq!(report.budget.tier_budgets.low_poly.visible_nodes, 1);
        assert_eq!(report.budget.tier_budgets.low_mid_poly.triangles, 0);
        assert!(report.budget.tier_budgets.mid_poly.triangles > 12);
        assert_eq!(report.budget.tier_budgets.mid_poly.visible_nodes, 1);
        assert_eq!(report.budget.tier_budgets.mid_high_poly.triangles, 0);
        assert_eq!(report.budget.tier_budgets.voxel.triangles, 12);
        assert_eq!(report.budget.tier_budgets.voxel.visible_nodes, 1);
        assert_eq!(report.budget.tier_budgets.pixel.visible_nodes, 1);
        assert_eq!(report.budget.tier_budgets.pixel.canvas_pixels, 32 * 16);
        assert_eq!(
            report.budget.poly_triangles,
            report.budget.tier_budgets.low_poly.triangles
                + report.budget.tier_budgets.mid_poly.triangles
        );
        assert_eq!(report.budget.group_budgets.len(), 4);
        let low_gb = report
            .budget
            .group_budgets
            .iter()
            .find(|g| g.group_path == "group-scenes/world/low_props")
            .expect("low_props group budget");
        assert_eq!(low_gb.type_file, GroupTypeFile::LowPoly);
        assert_eq!(low_gb.triangles, 12);
        assert!(!low_gb.exceeds_tier_cap);
        let px_gb = report
            .budget
            .group_budgets
            .iter()
            .find(|g| g.group_path == "group-scenes/world/sprites")
            .expect("sprites group budget");
        assert_eq!(px_gb.type_file, GroupTypeFile::Pixel);
        assert_eq!(px_gb.canvas_pixels, 512);
    }
}
