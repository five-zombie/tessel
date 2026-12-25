use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use tessel_core::{
    BatchingMode, CollisionProfile, GroupPath, GroupTypeFile, NodeId, NodeKind, OccluderRole,
    RenderRefEntry, SceneState, StudioRenderConfig, Transform, STUDIO_GROUPS_PREFIX,
};

use crate::error::IoError;
use crate::gltf::{export_glb_bytes_with_glb_options, GlbExportOptions, GlbPngCache};
use crate::mesh_io::export_obj_string_with_options;
use crate::{resolve_safe_export_path, write_sandbox_bytes_atomic};

/// Format identifier written into the Godot 4 modular export manifest (`MF3`, `§6.3`).
pub const GODOT_MODULAR_MANIFEST_FORMAT: &str = "tessel-godot4-modular-manifest-v1";

/// Schema version for [`GodotStudioManifest`].
pub const GODOT_MODULAR_MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Default filename for the Godot 4 modular studio manifest inside the export output directory.
pub const DEFAULT_GODOT_MANIFEST_FILENAME: &str = "studio_manifest.godot.json";

/// Target 3D format for modular per-group exports (`MF3`, `§6.3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModularExportFormat {
    #[default]
    Glb,
    Obj,
}

impl ModularExportFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Glb => "glb",
            Self::Obj => "obj",
        }
    }
}

/// Configuration options for modular per-group export and Godot 4 manifest generation (`MF3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModularExportOptions {
    #[serde(default)]
    pub format: ModularExportFormat,
    #[serde(default)]
    pub glb_options: GlbExportOptions,
    /// Optional subset of `GroupPath`s to export (incremental single-group re-export).
    /// When `None`, every registered group in `scene.render_refs` with 3D geometry is exported.
    #[serde(default)]
    pub groups: Option<Vec<GroupPath>>,
    /// Writes `studio_manifest.godot.json` alongside exported `.glb`/`.obj` files (default `true`).
    #[serde(default = "default_true")]
    pub write_godot_manifest: bool,
    /// Relative filename of the manifest written inside `output_dir`.
    #[serde(default = "default_manifest_filename")]
    pub manifest_file_name: String,
}

use tessel_core::math::default_true;

fn default_manifest_filename() -> String {
    DEFAULT_GODOT_MANIFEST_FILENAME.to_string()
}

impl Default for ModularExportOptions {
    fn default() -> Self {
        Self {
            format: ModularExportFormat::Glb,
            glb_options: GlbExportOptions::default(),
            groups: None,
            write_godot_manifest: true,
            manifest_file_name: default_manifest_filename(),
        }
    }
}

/// Godot 4 `GeometryInstance3D` visibility-range metadata derived from `RenderRefEntry` and
/// `StudioRenderConfig` (`§5.2`, `§6.3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GodotVisibilityRange {
    pub begin: f32,
    pub end: f32,
    pub begin_margin: f32,
    pub end_margin: f32,
    pub fade_mode: String,
    pub near_max_m: f32,
    pub mid_max_m: f32,
    pub far_max_m: f32,
    pub cull_beyond_m: f32,
}

/// Per-group manifest entry enabling 1-click deterministic scene assembly in Godot 4 (`MF3`, `§6.3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GodotGroupManifestEntry {
    pub group_path: GroupPath,
    #[serde(default)]
    pub parent_group: Option<GroupPath>,
    pub type_file: GroupTypeFile,
    pub asset_file: String,
    pub format: ModularExportFormat,
    pub triangles: usize,
    pub file_size_bytes: usize,
    pub node_count: usize,
    pub has_rig: bool,
    #[serde(default)]
    pub animation_names: Vec<String>,
    pub transform: Transform,
    pub world_aabb: [[f32; 3]; 2],
    #[serde(default)]
    pub zone_id: String,
    #[serde(default)]
    pub connected_zones: Vec<String>,
    pub macro_landmark: bool,
    pub occluder_role: OccluderRole,
    pub visibility_range: GodotVisibilityRange,
    pub cast_shadow: bool,
    pub receive_shadow: bool,
    pub shadow_cull_distance_m: f32,
    pub batching_mode: BatchingMode,
    pub godot_node_hint: String,
    pub collision_profile: CollisionProfile,
    pub godot_collision_hint: String,
}

/// Top-level Godot 4 modular studio manifest (`studio_manifest.godot.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GodotStudioManifest {
    pub format: String,
    pub schema_version: u32,
    pub app_version: String,
    pub coordinate_system: String,
    pub unit_scale: f32,
    pub export_scale: f32,
    pub quantized: bool,
    pub studio_render_config: StudioRenderConfig,
    pub groups: Vec<GodotGroupManifestEntry>,
    #[serde(default)]
    pub skipped_non_3d_groups: Vec<GroupPath>,
}

/// Summary returned by [`export_modular_studio`].
#[derive(Debug, Clone, PartialEq)]
pub struct ModularExportReport {
    pub output_dir: PathBuf,
    pub manifest_path: Option<PathBuf>,
    pub manifest: GodotStudioManifest,
    pub png_cache_hits: usize,
    pub png_cache_misses: usize,
}

struct ExtractedGroupScene {
    scene: SceneState,
    manifest_transform: Transform,
    node_count: usize,
    has_rig: bool,
    animation_names: Vec<String>,
}

fn decompose_positive_world_trs(mat: Mat4) -> Option<Transform> {
    if !mat.to_cols_array().iter().all(|v| v.is_finite()) {
        return None;
    }
    let sx = mat.x_axis.truncate().length();
    let sy = mat.y_axis.truncate().length();
    let sz = mat.z_axis.truncate().length();
    let det = mat.determinant();
    if !det.is_finite() || det <= 0.0 || sx <= 1e-6 || sy <= 1e-6 || sz <= 1e-6 {
        return None;
    }
    let (s, r, t) = mat.to_scale_rotation_translation();
    if !s.is_finite() || !r.is_finite() || !t.is_finite() || r.length_squared() <= 1e-8 {
        return None;
    }
    Some(Transform {
        translation: t,
        rotation: r.normalize(),
        scale: s,
    })
}

fn group_owns_character_rig(
    scene: &SceneState,
    group_path: &GroupPath,
    owned_nodes: &BTreeSet<NodeId>,
) -> bool {
    let Some(rig) = &scene.character_rig else {
        return false;
    };
    let mut has_explicit_rig_root = false;
    for (&nid, node) in &scene.nodes {
        if node.kind == NodeKind::RigRoot {
            has_explicit_rig_root = true;
            if owned_nodes.contains(&nid) {
                return true;
            }
        }
    }
    if has_explicit_rig_root {
        return false;
    }
    if !rig.bindings.is_empty() {
        return rig
            .bindings
            .iter()
            .any(|b| owned_nodes.contains(&b.node_id));
    }
    let has_skinned_geom = owned_nodes.iter().any(|&nid| {
        (scene.lowpoly_meshes.contains_key(&nid) || scene.voxel_volumes.contains_key(&nid))
            && rig.should_skin_node_in_scene(scene, nid)
    });
    if !has_skinned_geom {
        return false;
    }
    // If multiple groups have un-bound meshes, assign rig only when this group's type_file permits it
    // and no earlier group claimed it via RigRoot/bindings.
    scene
        .render_refs
        .get(group_path)
        .is_some_and(|e| e.type_file.allows_node_kind(NodeKind::RigRoot))
}

fn extract_group_export_scene(
    scene: &SceneState,
    group_path: &GroupPath,
    scale: f32,
) -> Result<ExtractedGroupScene, IoError> {
    let entry = scene.render_refs.get(group_path).ok_or_else(|| {
        IoError::InvalidBundleLayout(format!(
            "group '{}' is not registered in scene.render_refs",
            group_path.as_str()
        ))
    })?;

    // Collect every node whose most specific owning group equals `group_path` (excluding deeper child-groups).
    let mut owned_nodes: BTreeSet<NodeId> = BTreeSet::new();
    for &nid in scene.nodes.keys() {
        if scene.group_path_for_node(nid) == Some(group_path) {
            owned_nodes.insert(nid);
        }
    }
    if let Some(rid) = entry.root_node_id {
        if scene.nodes.contains_key(&rid) {
            owned_nodes.insert(rid);
        }
    }
    for &mid in &entry.member_node_ids {
        if scene.nodes.contains_key(&mid) && scene.group_path_for_node(mid) == Some(group_path) {
            owned_nodes.insert(mid);
        }
    }

    let owns_rig = group_owns_character_rig(scene, group_path, &owned_nodes);

    // Determine whether we can factor out `root_node_id`'s world transform cleanly into the
    // Godot 4 manifest (so `.glb` vertices sit in group-local space with zero double-transform).
    let mut factored_root: Option<NodeId> = None;
    let mut manifest_transform = Transform::default();
    if !owns_rig {
        if let Some(rid) = entry.root_node_id {
            let all_under_root = owned_nodes.iter().all(|&nid| {
                if nid == rid {
                    return true;
                }
                let mut cur = scene.nodes.get(&nid).and_then(|n| n.parent);
                let mut hops = 0usize;
                while let Some(pid) = cur {
                    if pid == rid {
                        return true;
                    }
                    if hops >= tessel_core::MAX_NODE_HIERARCHY_DEPTH {
                        break;
                    }
                    cur = scene.nodes.get(&pid).and_then(|n| n.parent);
                    hops += 1;
                }
                false
            });
            if all_under_root {
                let world_mat = scene.node_rest_world_matrix(rid);
                if let Some(mut tr) = decompose_positive_world_trs(world_mat) {
                    tr.translation *= scale;
                    manifest_transform = tr;
                    factored_root = Some(rid);
                }
            }
        }
    }

    let mut sub = SceneState::new();
    sub.active_mode = scene.active_mode;
    sub.unit_scale = scene.unit_scale;
    sub.palette = scene.palette_for_group(group_path).clone();
    sub.active_color = scene.active_color;
    sub.studio_render_config = scene.studio_render_config;
    sub.studio_render_config.structural_clay_only = false;

    for &nid in &owned_nodes {
        let Some(orig_node) = scene.nodes.get(&nid) else {
            continue;
        };
        let mut node = orig_node.clone();
        if Some(nid) == factored_root {
            node.parent = None;
            node.transform = Transform::default();
        } else if let Some(pid) = node.parent {
            if !owned_nodes.contains(&pid) {
                // Parent lives in an outer group: bake world transform into this root node so
                // world coordinates remain exact when exported standalone.
                let world_mat = scene.node_rest_world_matrix(nid);
                if let Some(tr) = decompose_positive_world_trs(world_mat) {
                    node.transform = tr;
                }
                node.parent = None;
            }
        }
        sub.nodes.insert(nid, node);
        if let Some(mesh) = scene.lowpoly_meshes.get(&nid) {
            sub.lowpoly_meshes.insert(nid, mesh.clone());
        }
        if let Some(vol) = scene.voxel_volumes.get(&nid) {
            sub.voxel_volumes.insert(nid, vol.clone());
        }
        if let Some(fb) = scene.voxel_flipbooks.get(&nid) {
            sub.voxel_flipbooks.insert(nid, fb.clone());
        }
        if let Some(canvas) = scene.pixel_canvases.get(&nid) {
            sub.pixel_canvases.insert(nid, canvas.clone());
        }
        if let Some(light) = scene.scene_lights.get(&nid) {
            sub.scene_lights.insert(nid, *light);
        }
        if let Some(decal) = scene.decals.get(&nid) {
            sub.decals.insert(nid, decal.clone());
        }
        if let Some(ext) = scene.node_extras.get(&nid) {
            sub.node_extras.insert(nid, ext.clone());
        }
        if let Some(hull) = scene.collision_hulls.get(&nid) {
            sub.collision_hulls.insert(nid, hull.clone());
        }
        if let Some(inst) = scene.mesh_instances.get(&nid) {
            sub.mesh_instances.insert(nid, inst.clone());
        }
        if let Some(ov) = scene.node_material_overrides.get(&nid) {
            sub.node_material_overrides.insert(nid, *ov);
        }
    }

    let mut animation_names = Vec::new();
    if owns_rig {
        if let Some(orig_rig) = &scene.character_rig {
            let mut rig = orig_rig.clone();
            rig.bindings.retain(|b| owned_nodes.contains(&b.node_id));
            rig.unrigged_nodes.retain(|id| owned_nodes.contains(id));
            rig.smooth_skinned_voxel_nodes
                .retain(|id| owned_nodes.contains(id));
            // Materialize scene-aware skinning decisions onto the standalone group scene so
            // `sub.render_refs` being empty never drops group-scoped skinning (`#17`).
            for &nid in &owned_nodes {
                if scene.lowpoly_meshes.contains_key(&nid) {
                    if orig_rig.should_skin_node_in_scene(scene, nid) {
                        rig.unrigged_nodes.remove(&nid);
                    } else {
                        rig.unrigged_nodes.insert(nid);
                    }
                } else if scene.voxel_volumes.contains_key(&nid) {
                    if orig_rig.should_skin_node_in_scene(scene, nid) {
                        rig.unrigged_nodes.remove(&nid);
                        if !orig_rig.is_node_rigidly_bound(nid) {
                            rig.smooth_skinned_voxel_nodes.insert(nid);
                        }
                    } else {
                        rig.smooth_skinned_voxel_nodes.remove(&nid);
                        rig.unrigged_nodes.insert(nid);
                    }
                }
            }
            rig.skin_scope = None;
            rig.node_bone_masks.retain(|id, _| owned_nodes.contains(id));
            rig.node_visibility.retain(|id, _| owned_nodes.contains(id));
            rig.node_transform_overrides
                .retain(|id, _| owned_nodes.contains(id));
            rig.node_parent_overrides
                .retain(|id, _| owned_nodes.contains(id));
            rig.morph_weights
                .retain(|(id, _), _| owned_nodes.contains(id));
            for clip in &mut rig.animations {
                clip.visibility_tracks
                    .retain(|t| owned_nodes.contains(&t.node));
                clip.parent_switch_tracks
                    .retain(|t| owned_nodes.contains(&t.node));
                clip.node_transform_tracks
                    .retain(|t| owned_nodes.contains(&t.node));
                clip.morph_tracks.retain(|t| owned_nodes.contains(&t.node));
                animation_names.push(clip.name.clone());
            }
            sub.character_rig = Some(rig);
        }
    }
    sub.sync_next_node_id(scene.next_node_id());

    Ok(ExtractedGroupScene {
        node_count: sub.nodes.len(),
        has_rig: sub.character_rig.is_some(),
        animation_names,
        scene: sub,
        manifest_transform,
    })
}

fn asset_filename_for_group(
    gp: &GroupPath,
    format: ModularExportFormat,
    used: &mut BTreeSet<String>,
) -> String {
    let trimmed = gp
        .as_str()
        .strip_prefix(&format!("{STUDIO_GROUPS_PREFIX}/"))
        .unwrap_or(gp.as_str());
    let mut base = String::with_capacity(trimmed.len() + 8);
    let mut prev_sep = false;
    for ch in trimmed.chars() {
        if ch == '/' {
            if !base.is_empty() && !prev_sep {
                base.push_str("__");
                prev_sep = true;
            }
        } else if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            base.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !base.is_empty() && !prev_sep {
            base.push('_');
            prev_sep = true;
        }
        if base.len() >= 96 {
            break;
        }
    }
    while base.ends_with('_') || base.ends_with('-') {
        base.pop();
    }
    if base.is_empty() {
        base = "group".to_string();
    }
    let ext = format.extension();
    let first = format!("{base}.{ext}");
    if used.insert(first.clone()) {
        return first;
    }
    for idx in 2u32..10_000 {
        let candidate = format!("{base}_{idx}.{ext}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    format!("{base}_overflow.{ext}")
}

fn build_godot_visibility_range(
    entry: &RenderRefEntry,
    studio_cfg: &StudioRenderConfig,
    scale: f32,
) -> GodotVisibilityRange {
    let [near_m, mid_m, far_m] = entry.effective_view_ranges(studio_cfg);
    let cull_m = studio_cfg.cull_beyond_m.max(far_m);
    if entry.macro_landmark {
        GodotVisibilityRange {
            begin: 0.0,
            end: 0.0,
            begin_margin: 0.0,
            end_margin: 0.0,
            fade_mode: "disabled".to_string(),
            near_max_m: near_m * scale,
            mid_max_m: mid_m * scale,
            far_max_m: far_m * scale,
            cull_beyond_m: cull_m * scale,
        }
    } else {
        let end_margin = (far_m - mid_m).max(1.0) * scale;
        GodotVisibilityRange {
            begin: 0.0,
            end: far_m * scale,
            begin_margin: 0.0,
            end_margin,
            fade_mode: "self".to_string(),
            near_max_m: near_m * scale,
            mid_max_m: mid_m * scale,
            far_max_m: far_m * scale,
            cull_beyond_m: cull_m * scale,
        }
    }
}

fn godot_node_hint(entry: &RenderRefEntry) -> &'static str {
    if entry.batching_mode == BatchingMode::Instanced {
        "MultiMeshInstance3D"
    } else if entry.occluder_role == OccluderRole::Occluder {
        "OccluderInstance3D"
    } else {
        "Node3D"
    }
}

fn godot_collision_hint(profile: CollisionProfile) -> &'static str {
    match profile {
        CollisionProfile::None => "none",
        CollisionProfile::StaticTrimesh => "trimesh_static_body",
        CollisionProfile::ConvexOrBox => "convex_static_body",
    }
}

fn compute_group_world_aabb(
    scene: &SceneState,
    entry: &RenderRefEntry,
    scale: f32,
) -> [[f32; 3]; 2] {
    let table = scene.build_world_matrix_table(false);
    let mut wmin = Vec3::splat(f32::INFINITY);
    let mut wmax = Vec3::splat(f32::NEG_INFINITY);
    let mut any = false;
    let mut visit = |nid: NodeId| {
        if let Some((nmin, nmax)) = scene.node_world_bounds_with_table(nid, &table) {
            wmin = wmin.min(nmin);
            wmax = wmax.max(nmax);
            any = true;
        }
    };
    if let Some(rid) = entry.root_node_id {
        visit(rid);
    }
    for &mid in &entry.member_node_ids {
        visit(mid);
    }
    if any && wmin.is_finite() && wmax.is_finite() {
        [(wmin * scale).to_array(), (wmax * scale).to_array()]
    } else {
        [
            [
                entry.world_aabb[0][0] * scale,
                entry.world_aabb[0][1] * scale,
                entry.world_aabb[0][2] * scale,
            ],
            [
                entry.world_aabb[1][0] * scale,
                entry.world_aabb[1][1] * scale,
                entry.world_aabb[1][2] * scale,
            ],
        ]
    }
}

/// Exports a single modular `group-scene` or `child-group` from `scene` to `.glb` or `.obj` bytes,
/// preserving its full PBR materials, textures, glass, normals, rig, and animations (`MF3`, `§6.3`).
pub fn export_modular_group_bytes(
    scene: &SceneState,
    group_path: &GroupPath,
    format: ModularExportFormat,
    glb_opts: GlbExportOptions,
    png_cache: Option<&mut GlbPngCache>,
) -> Result<(Vec<u8>, usize), IoError> {
    let scale = glb_opts.base.effective_scale()?;
    let extracted = extract_group_export_scene(scene, group_path, scale)?;
    let mut per_group_opts = glb_opts;
    per_group_opts.base.selected_only = false;
    match format {
        ModularExportFormat::Glb => {
            export_glb_bytes_with_glb_options(&extracted.scene, per_group_opts, png_cache)
        }
        ModularExportFormat::Obj => {
            let (obj_str, tris) =
                export_obj_string_with_options(&extracted.scene, per_group_opts.base)?;
            Ok((obj_str.into_bytes(), tris))
        }
    }
}

/// Exports all (or selected) modular `group-scene` / `child-group` assets from `scene` into
/// `output_dir` as separate `.glb` or `.obj` files sharing a single [`GlbPngCache`], plus an
/// atomic Godot 4 assembly manifest (`studio_manifest.godot.json`) carrying transforms,
/// `visibility_range`, `occluder_role`, `batching_mode`, and `collision_profile` (`MF3`, `§6.3`).
pub fn export_modular_studio(
    scene: &SceneState,
    output_dir: &Path,
    options: &ModularExportOptions,
) -> Result<ModularExportReport, IoError> {
    if let Ok(meta) = fs::symlink_metadata(output_dir) {
        if meta.file_type().is_symlink() {
            return Err(IoError::ExportPathDenied(
                "modular export output directory cannot be a symlink".into(),
            ));
        }
        if !meta.is_dir() {
            return Err(IoError::ExportPathDenied(
                "modular export output path exists and is not a directory".into(),
            ));
        }
    } else {
        fs::create_dir_all(output_dir)?;
    }

    let scale = options.glb_options.base.effective_scale()?;
    let target_paths: Vec<GroupPath> = match &options.groups {
        Some(list) => {
            let mut deduped = BTreeSet::new();
            for gp in list {
                if !scene.render_refs.contains_key(gp) {
                    return Err(IoError::InvalidBundleLayout(format!(
                        "requested export group '{}' does not exist in scene.render_refs",
                        gp.as_str()
                    )));
                }
                deduped.insert(gp.clone());
            }
            deduped.into_iter().collect()
        }
        None => scene.render_refs.keys().cloned().collect(),
    };

    if target_paths.is_empty() {
        return Err(IoError::EmptyCanvas);
    }

    let mut png_cache = GlbPngCache::default();
    let mut used_filenames = BTreeSet::new();
    let mut manifest_groups = Vec::new();
    let mut skipped_non_3d_groups = Vec::new();

    for gp in &target_paths {
        let Some(entry) = scene.render_refs.get(gp) else {
            continue;
        };
        if entry.type_file == GroupTypeFile::Pixel {
            skipped_non_3d_groups.push(gp.clone());
            continue;
        }
        let extracted = extract_group_export_scene(scene, gp, scale)?;
        let mut per_group_opts = options.glb_options.clone();
        per_group_opts.base.selected_only = false;

        let export_res = match options.format {
            ModularExportFormat::Glb => export_glb_bytes_with_glb_options(
                &extracted.scene,
                per_group_opts,
                Some(&mut png_cache),
            ),
            ModularExportFormat::Obj => {
                export_obj_string_with_options(&extracted.scene, per_group_opts.base)
                    .map(|(s, tris)| (s.into_bytes(), tris))
            }
        };

        let (bytes, triangles) = match export_res {
            Ok(pair) => pair,
            Err(IoError::EmptyCanvas) => {
                skipped_non_3d_groups.push(gp.clone());
                continue;
            }
            Err(err) => return Err(err),
        };

        let asset_file = asset_filename_for_group(gp, options.format, &mut used_filenames);
        let target_path = resolve_safe_export_path(output_dir, &asset_file)?;
        write_sandbox_bytes_atomic(output_dir, &target_path, &bytes, false)?;

        let parent_group = gp
            .parent()
            .filter(|p| p.as_str().starts_with(STUDIO_GROUPS_PREFIX) && p.depth() >= 2);

        manifest_groups.push(GodotGroupManifestEntry {
            group_path: gp.clone(),
            parent_group,
            type_file: entry.type_file,
            asset_file,
            format: options.format,
            triangles,
            file_size_bytes: bytes.len(),
            node_count: extracted.node_count,
            has_rig: extracted.has_rig,
            animation_names: extracted.animation_names,
            transform: extracted.manifest_transform,
            world_aabb: compute_group_world_aabb(scene, entry, scale),
            zone_id: entry.zone_id.clone(),
            connected_zones: entry.connected_zones.iter().cloned().collect(),
            macro_landmark: entry.macro_landmark,
            occluder_role: entry.occluder_role,
            visibility_range: build_godot_visibility_range(
                entry,
                &scene.studio_render_config,
                scale,
            ),
            cast_shadow: entry.cast_shadow,
            receive_shadow: entry.receive_shadow,
            shadow_cull_distance_m: entry.shadow_cull_distance_m * scale,
            batching_mode: entry.batching_mode,
            godot_node_hint: godot_node_hint(entry).to_string(),
            collision_profile: entry.collision_profile,
            godot_collision_hint: godot_collision_hint(entry.collision_profile).to_string(),
        });
    }

    if manifest_groups.is_empty() {
        return Err(IoError::EmptyCanvas);
    }

    let manifest = GodotStudioManifest {
        format: GODOT_MODULAR_MANIFEST_FORMAT.to_string(),
        schema_version: GODOT_MODULAR_MANIFEST_SCHEMA_VERSION,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        coordinate_system: "gltf2_right_handed_y_up_z_front".to_string(),
        unit_scale: scene.unit_scale,
        export_scale: scale,
        quantized: options.format == ModularExportFormat::Glb && options.glb_options.quantize_mesh,
        studio_render_config: scene.studio_render_config,
        groups: manifest_groups,
        skipped_non_3d_groups,
    };

    let manifest_path = if options.write_godot_manifest {
        let m_path = resolve_safe_export_path(output_dir, &options.manifest_file_name)?;
        let json_bytes = serde_json::to_vec_pretty(&manifest)?;
        write_sandbox_bytes_atomic(output_dir, &m_path, &json_bytes, false)?;
        Some(m_path)
    } else {
        None
    };

    Ok(ModularExportReport {
        output_dir: output_dir.to_path_buf(),
        manifest_path,
        manifest,
        png_cache_hits: png_cache.hits(),
        png_cache_misses: png_cache.misses(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_core::{Command, GroupTypeFile, PaletteIndex, PrimitiveKind, Transform};

    #[test]
    fn issue17_extract_group_export_scene_preserves_group_scoped_rig_skinning() {
        let mut scene = SceneState::new();
        Command::SetStudioWorkspace(true).apply(&mut scene).unwrap();

        for (gp, name) in [
            ("group-scenes/highway", "Highway"),
            ("group-scenes/highway/circuit", "Circuit"),
            ("group-scenes/hero", "Hero"),
            ("group-scenes/hero/body", "Body"),
        ] {
            Command::CreateStudioGroup {
                group_path: GroupPath::new(gp).unwrap(),
                name: name.into(),
                type_file: GroupTypeFile::LowPoly,
                transform: Transform::default(),
            }
            .apply(&mut scene)
            .unwrap();
        }

        let circuit_gp = GroupPath::new("group-scenes/highway/circuit").unwrap();
        scene
            .render_refs
            .get_mut(&circuit_gp)
            .unwrap()
            .collision_profile = CollisionProfile::StaticTrimesh;
        Command::CreateInStudioChildGroup {
            child_group_path: circuit_gp.clone(),
            parent_node: None,
            command: Box::new(Command::CreatePrimitiveMesh {
                name: "StaticRoad".into(),
                kind: PrimitiveKind::Cube,
                size: 10.0,
                material: PaletteIndex::new(1).unwrap(),
            }),
        }
        .apply(&mut scene)
        .unwrap();

        let hero_gp = GroupPath::new("group-scenes/hero/body").unwrap();
        Command::CreateInStudioChildGroup {
            child_group_path: hero_gp.clone(),
            parent_node: None,
            command: Box::new(Command::CreatePrimitiveMesh {
                name: "HeroBody".into(),
                kind: PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(2).unwrap(),
            }),
        }
        .apply(&mut scene)
        .unwrap();
        let hero_id = scene.selected_node.unwrap();

        Command::ApplyHumanoidRig.apply(&mut scene).unwrap();

        let circuit_extracted = extract_group_export_scene(&scene, &circuit_gp, 1.0).unwrap();
        assert!(
            !circuit_extracted.has_rig,
            "StaticTrimesh road group must not claim the character rig"
        );

        let hero_extracted = extract_group_export_scene(&scene, &hero_gp, 1.0).unwrap();
        assert!(
            hero_extracted.has_rig,
            "scoped character group must retain the character rig"
        );
        let exported_rig = hero_extracted
            .scene
            .character_rig
            .as_ref()
            .expect("extracted hero rig");
        assert!(
            exported_rig.should_skin_node_in_scene(&hero_extracted.scene, hero_id),
            "materialized group export rig must keep HeroBody skinned even when sub.render_refs is empty"
        );
    }
}
