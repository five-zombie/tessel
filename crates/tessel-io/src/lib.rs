pub mod bundle;
pub mod error;
pub mod gltf;
pub mod mesh_io;
pub mod prefab;
pub mod project;
pub mod rig_io;
pub mod sprite;
pub mod vat;
pub mod vox;
pub mod workspace;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::f32::consts::FRAC_PI_2;
use std::fs;
use std::path::{Component, Path, PathBuf};

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use tessel_core::{NodeId, SceneState};

pub use bundle::{
    build_studio_canonical_manifest, check_external_links_in_scene, cleanup_legacy_palette,
    compute_asset_bundle_fingerprint, convert_legacy_tessel, decode_studio_manifest_json,
    detect_legacy_zip_archive, diagnose_studio_bundle_on_disk, encode_studio_manifest_json,
    export_modular_group_bytes, export_modular_studio, import_module_into_scene,
    inspect_bundle_kind, link_module_into_scene, load_asset_bundle, load_modular_bundle,
    load_studio_bundle, load_studio_bundle_streaming, localize_linked_module_in_scene,
    prepare_module_import, reload_linked_modules_in_scene, repair_studio_bundle_on_disk,
    save_asset_bundle, save_modular_bundle, save_studio_bundle, save_studio_bundle_and_mark_clean,
    stream_reload_studio_group, BundleKind, BundleSaveReport, ContextualGroupPlacement,
    GodotGroupManifestEntry, GodotStudioManifest, GodotVisibilityRange, ImportedSourceKind,
    LegacyConversionOptions, LegacyConversionReport, LinkModuleOptions, LinkModuleReport,
    LoadedBundle, LocalizeModuleReport, ModularExportFormat, ModularExportOptions,
    ModularExportReport, ModuleImportOptions, ModuleImportReport, ModuleImportTarget,
    PreparedModuleImport, ReloadLinkedModulesReport, ReloadedLinkedGroupEntry, SaveBundleOptions,
    StudioCanonicalManifest, StudioManifestAnimEntry, StudioManifestGroupEntry,
    StudioManifestItemEntry, StudioManifestLinkedModule, ASSET_FORMAT_ID, BUNDLE_SCHEMA_VERSION,
    DEFAULT_GODOT_MANIFEST_FILENAME, DEFAULT_ZSTD_LEVEL, FAST_AUTOSAVE_ZSTD_LEVEL,
    GODOT_MODULAR_MANIFEST_FORMAT, GODOT_MODULAR_MANIFEST_SCHEMA_VERSION,
    MAX_MODULAR_POLY_TRIANGLES, STUDIO_FORMAT_ID, STUDIO_MANIFEST_FILENAME, STUDIO_MANIFEST_FORMAT,
    STUDIO_MANIFEST_SCHEMA_VERSION,
};
pub use error::IoError;
pub use gltf::{
    export_glb_bytes, export_glb_bytes_with_glb_options, export_glb_bytes_with_options,
    export_glb_with_metadata, AtlasMergeSummary, GlbExportMetadata, GlbExportOptions, GlbPngCache,
};
pub use mesh_io::{
    export_obj_string, export_obj_string_with_options, export_stl_bytes,
    export_stl_bytes_with_options, import_glb_bytes, import_glb_module_bytes, import_glb_rig_bytes,
    import_mesh_from_path, import_mesh_from_path_with_options, import_mesh_texture_from_path,
    import_obj_parts_str, import_obj_str, import_obj_str_with_options, import_stl_bytes,
    import_stl_bytes_with_options, ImportedGlbModule, ImportedGlbPart, MeshImportInfo,
};
pub use prefab::{
    decode_prefab_json, encode_prefab_json, extract_prefab_from_scene, list_prefabs_in_dir,
    load_prefab, save_prefab_atomic, PrefabFile, PREFAB_FILE_SUFFIX, PREFAB_SCHEMA_VERSION,
};
pub use project::{
    decode_tessel_project, encode_tessel_project, encode_tessel_project_with_thumbnail,
    load_tessel_project, save_tessel_project_atomic, save_tessel_project_with_thumbnail,
    CURRENT_SCHEMA_VERSION,
};
pub use rig_io::{
    export_rig_json_bytes, import_rig_from_path, import_rig_json_bytes, RigTemplateFile,
    RIG_TEMPLATE_SCHEMA_VERSION,
};
pub use sprite::{
    export_gif_bytes, export_gif_bytes_with_options, export_mesh_texture_png_bytes,
    export_png_bytes, export_sprite_sheet_bytes, export_sprite_sheet_bytes_with_options,
    GifExportOptions, SpriteSheetMetadata, SpriteSheetOptions,
};
pub use vat::{export_vat_bundle, export_vat_bundle_in_sandbox, VatExportReport};
pub use vox::{export_vox_bytes, import_vox_bytes, import_vox_from_path};
pub use workspace::{
    create_workspace_dir, list_workspace_files, move_workspace_file, resolve_sandbox_file_path,
    resolve_workspace_path, WorkspaceEntry, WorkspaceFileEntry, MAX_ACTIVE_WORKSPACES,
    MAX_WORKSPACE_LIST_ENTRIES,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Glb,
    Obj,
    Stl,
    Vox,
    Png,
    Gif,
}

impl ExportFormat {
    pub const ALL: [Self; 6] = [
        Self::Glb,
        Self::Obj,
        Self::Stl,
        Self::Vox,
        Self::Png,
        Self::Gif,
    ];

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Glb => "glb",
            Self::Obj => "obj",
            Self::Stl => "stl",
            Self::Vox => "vox",
            Self::Png => "png",
            Self::Gif => "gif",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportPreset {
    #[default]
    Godot4,
    Unity,
    Unreal,
    ThreeJs,
    Print3D,
}

impl ExportPreset {
    pub const ALL: [Self; 5] = [
        Self::Godot4,
        Self::Unity,
        Self::Unreal,
        Self::ThreeJs,
        Self::Print3D,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Godot4 => "Godot 4",
            Self::Unity => "Unity",
            Self::Unreal => "Unreal (cm)",
            Self::ThreeJs => "Web / Three.js",
            Self::Print3D => "3D Print (mm)",
        }
    }

    pub const fn scale_factor(self) -> f32 {
        match self {
            Self::Godot4 | Self::Unity | Self::ThreeJs => 1.0,
            Self::Unreal => 100.0,
            Self::Print3D => 1000.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportUpAxis {
    #[default]
    YUp,
    ZUp,
}

impl ExportUpAxis {
    pub const ALL: [Self; 2] = [Self::YUp, Self::ZUp];

    pub const fn label(self) -> &'static str {
        match self {
            Self::YUp => "Y-Up (glTF)",
            Self::ZUp => "Z-Up (Blender/CAD)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportPivot {
    #[default]
    Keep,
    BottomCenter,
    Center,
    MinCorner,
}

impl ExportPivot {
    pub const ALL: [Self; 4] = [
        Self::Keep,
        Self::BottomCenter,
        Self::Center,
        Self::MinCorner,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Keep => "Keep World Origin",
            Self::BottomCenter => "Bottom Center",
            Self::Center => "Bounds Center",
            Self::MinCorner => "Min Corner",
        }
    }
}

/// Configurable export pipeline options shared by GUI Export Dialog and MCP `project_export` (`S4`).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct ExportOptions {
    #[serde(default)]
    pub preset: ExportPreset,
    /// Optional custom scale factor overriding `preset.scale_factor()` (`0.001..=10000.0`).
    #[serde(default)]
    pub custom_scale: Option<f32>,
    #[serde(default)]
    pub up_axis: ExportUpAxis,
    #[serde(default)]
    pub pivot: ExportPivot,
    #[serde(default)]
    pub selected_only: bool,
    #[serde(default)]
    pub sprite_sheet: SpriteSheetOptions,
    #[serde(default)]
    pub gif: GifExportOptions,
}

impl ExportOptions {
    pub fn from_preset(preset: ExportPreset) -> Self {
        Self {
            preset,
            ..Default::default()
        }
    }

    pub fn effective_scale(&self) -> Result<f32, IoError> {
        match self.custom_scale {
            None => Ok(self.preset.scale_factor()),
            Some(s) if s.is_finite() && (0.001..=10_000.0).contains(&s) => Ok(s),
            Some(_) => Err(IoError::InvalidFormat(
                "custom_scale must be a finite number in 0.001..=10000.0".into(),
            )),
        }
    }
}

fn is_node_effectively_visible(scene: &SceneState, node_id: NodeId) -> bool {
    let mut curr = Some(node_id);
    let mut hops = 0usize;
    while let Some(id) = curr {
        if hops >= 16 {
            break;
        }
        let Some(node) = scene.nodes.get(&id) else {
            return true;
        };
        if !node.visible {
            return false;
        }
        curr = node.parent;
        hops += 1;
    }
    true
}

fn compute_visible_3d_bounds(scene: &SceneState) -> Option<(Vec3, Vec3)> {
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);
    let mut any = false;

    for (node_id, vol) in &scene.voxel_volumes {
        if vol.is_empty() || !is_node_effectively_visible(scene, *node_id) {
            continue;
        }
        let mat = scene.node_rest_world_matrix(*node_id);
        let mesh = tessel_core::voxel::greedy_mesh_volume(vol, scene.unit_scale);
        for v in &mesh.vertices {
            let wp = mat.transform_point3(Vec3::from_array(v.position));
            if wp.is_finite() {
                bmin = bmin.min(wp);
                bmax = bmax.max(wp);
                any = true;
            }
        }
    }
    for (node_id, mesh) in &scene.lowpoly_meshes {
        if mesh.faces.is_empty() || !is_node_effectively_visible(scene, *node_id) {
            continue;
        }
        let mat = scene.node_rest_world_matrix(*node_id);
        for &v in &mesh.vertices {
            let wp = mat.transform_point3(v);
            if wp.is_finite() {
                bmin = bmin.min(wp);
                bmax = bmax.max(wp);
                any = true;
            }
        }
        if let Some(instances) = scene.mesh_instances.get(node_id) {
            for tr in instances {
                let inst_mat = glam::Mat4::from_scale_rotation_translation(
                    tr.scale,
                    tessel_core::safe_quat_normalize(tr.rotation),
                    tr.translation,
                );
                let combined = mat * inst_mat;
                for &v in &mesh.vertices {
                    let wp = combined.transform_point3(v);
                    if wp.is_finite() {
                        bmin = bmin.min(wp);
                        bmax = bmax.max(wp);
                        any = true;
                    }
                }
            }
        }
    }

    (any && bmin.is_finite() && bmax.is_finite()).then_some((bmin, bmax))
}

pub(crate) struct PreparedExportScene<'a> {
    pub scene: Cow<'a, SceneState>,
    pub pivot_shift: Vec3,
    pub up_rot: Quat,
}

/// Applies `selected_only`, `pivot`, and `up_axis` transforms deterministically without mutating the source scene.
/// Returns `Cow::Borrowed(scene)` when all transforms are identity defaults.
pub(crate) fn prepare_scene_for_export<'a>(
    scene: &'a SceneState,
    opts: &ExportOptions,
) -> Result<PreparedExportScene<'a>, IoError> {
    if !opts.selected_only && opts.pivot == ExportPivot::Keep && opts.up_axis == ExportUpAxis::YUp {
        return Ok(PreparedExportScene {
            scene: Cow::Borrowed(scene),
            pivot_shift: Vec3::ZERO,
            up_rot: Quat::IDENTITY,
        });
    }

    let mut cloned = scene.clone();
    let mut pivot_shift = Vec3::ZERO;
    let mut up_rot = Quat::IDENTITY;

    if opts.selected_only {
        let Some(selected) = cloned.selected_node else {
            return Err(IoError::EmptyCanvas);
        };
        if !cloned.nodes.contains_key(&selected) {
            return Err(IoError::EmptyCanvas);
        }
        // Collect selected node + all descendants
        let mut subtree = BTreeSet::new();
        subtree.insert(selected);
        loop {
            let mut added = false;
            for (&nid, node) in &cloned.nodes {
                if !subtree.contains(&nid) && node.parent.is_some_and(|p| subtree.contains(&p)) {
                    subtree.insert(nid);
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
        // Keep ancestor nodes so world transform hierarchy stays intact, but strip non-subtree geometry.
        let mut keep_nodes = subtree.clone();
        let mut curr = cloned.nodes.get(&selected).and_then(|n| n.parent);
        let mut hops = 0usize;
        while let Some(anc) = curr {
            if hops >= 16 || !keep_nodes.insert(anc) {
                break;
            }
            curr = cloned.nodes.get(&anc).and_then(|n| n.parent);
            hops += 1;
        }
        // Treat explicitly selected node and its ancestor chain as visible in the cloned export scene.
        for (&nid, node) in &mut cloned.nodes {
            if keep_nodes.contains(&nid) && (nid == selected || !subtree.contains(&nid)) {
                node.visible = true;
            }
        }
        cloned.voxel_volumes.retain(|id, _| subtree.contains(id));
        cloned.voxel_flipbooks.retain(|id, _| subtree.contains(id));
        cloned.lowpoly_meshes.retain(|id, _| subtree.contains(id));
        cloned.nodes.retain(|id, _| keep_nodes.contains(id));
        cloned.node_extras.retain(|id, _| keep_nodes.contains(id));
        cloned
            .collision_hulls
            .retain(|id, _| keep_nodes.contains(id));
        cloned.mesh_instances.retain(|id, _| subtree.contains(id));
        if let Some(rig) = cloned.character_rig.as_mut() {
            rig.bindings.retain(|b| subtree.contains(&b.node_id));
            rig.unrigged_nodes.retain(|id| subtree.contains(id));
            rig.smooth_skinned_voxel_nodes
                .retain(|id| subtree.contains(id));
            if let Some(scope) = rig.skin_scope.as_mut() {
                scope
                    .explicit_skinned_nodes
                    .retain(|id| subtree.contains(id));
            }
            rig.node_bone_masks.retain(|id, _| subtree.contains(id));
            rig.node_visibility.retain(|id, _| keep_nodes.contains(id));
            rig.node_transform_overrides
                .retain(|id, _| keep_nodes.contains(id));
            rig.node_parent_overrides
                .retain(|id, _| keep_nodes.contains(id));
            rig.morph_weights.retain(|(id, _), _| subtree.contains(id));
            for clip in &mut rig.animations {
                clip.visibility_tracks
                    .retain(|t| keep_nodes.contains(&t.node));
                clip.parent_switch_tracks
                    .retain(|t| keep_nodes.contains(&t.node));
                clip.node_transform_tracks
                    .retain(|t| keep_nodes.contains(&t.node));
                clip.morph_tracks.retain(|t| subtree.contains(&t.node));
            }
        }
        // Strip unused skeleton & bone clips when exporting an unrigged prop with selected_only,
        // unless retained parent-switch tracks/overrides reference skeleton bones.
        let strip_unused_rig = cloned.character_rig.as_ref().map(|rig| {
            let any_skinned_geom = cloned
                .voxel_volumes
                .keys()
                .chain(cloned.lowpoly_meshes.keys())
                .any(|&id| rig.should_skin_node_in_scene(&cloned, id));
            let any_bone_parent_switch = rig
                .node_parent_overrides
                .values()
                .any(|k| k.bone_id.is_some())
                || rig.animations.iter().any(|c| {
                    c.parent_switch_tracks
                        .iter()
                        .any(|t| t.keys.iter().any(|k| k.bone_id.is_some()))
                });
            let any_node_anim = rig.animations.iter().any(|c| {
                !c.visibility_tracks.is_empty()
                    || !c.parent_switch_tracks.is_empty()
                    || !c.node_transform_tracks.is_empty()
                    || !c.morph_tracks.is_empty()
            });
            (
                !any_skinned_geom && rig.bindings.is_empty() && !any_bone_parent_switch,
                !any_node_anim && rig.morph_weights.is_empty(),
            )
        });
        if let Some((true, drop_all)) = strip_unused_rig {
            if drop_all {
                cloned.character_rig = None;
            } else if let Some(rig) = cloned.character_rig.as_mut() {
                // Keep node-level/morph tracks only, without leaking unused skeleton bones or bone clips.
                rig.bones.clear();
                for clip in &mut rig.animations {
                    clip.channels.clear();
                }
            }
        }
    }

    if opts.pivot != ExportPivot::Keep {
        if let Some((bmin, bmax)) = compute_visible_3d_bounds(&cloned) {
            let center = (bmin + bmax) * 0.5;
            let shift = match opts.pivot {
                ExportPivot::Keep => Vec3::ZERO,
                ExportPivot::BottomCenter => Vec3::new(-center.x, -bmin.y, -center.z),
                ExportPivot::Center => -center,
                ExportPivot::MinCorner => -bmin,
            };
            if shift.length_squared() > 1e-12 {
                pivot_shift = shift;
                for node in cloned.nodes.values_mut() {
                    if node.parent.is_none() {
                        node.transform.translation += shift;
                    }
                }
                let shift_rig = |rig: &mut tessel_core::CharacterRig| {
                    for bone in &mut rig.bones {
                        if bone.parent.is_none() {
                            bone.rest_local.translation += shift;
                            bone.pose_local.translation += shift;
                        }
                    }
                    for ov in rig.node_parent_overrides.values_mut() {
                        if ov.bone_id.is_none() {
                            ov.position += shift;
                        }
                    }
                    for clip in &mut rig.animations {
                        for track in &mut clip.parent_switch_tracks {
                            for key in &mut track.keys {
                                if key.bone_id.is_none() {
                                    key.position += shift;
                                }
                            }
                        }
                    }
                    for constraint in &mut rig.constraints {
                        match constraint {
                            tessel_core::BoneConstraint::IkFkBlend { target, .. }
                            | tessel_core::BoneConstraint::LookAt { target, .. } => {
                                *target += shift;
                            }
                            tessel_core::BoneConstraint::CopyTransform { .. } => {}
                        }
                    }
                };
                if let Some(rig) = cloned.character_rig.as_mut() {
                    shift_rig(rig);
                }
                for scoped in cloned.scoped_rigs.values_mut() {
                    shift_rig(&mut scoped.rig);
                }
            }
        }
    }

    if opts.up_axis == ExportUpAxis::ZUp {
        // Right-handed +Y up -> right-handed +Z up: rotate +90 deg around +X: (x, y, z) -> (x, -z, y).
        let rot = Quat::from_rotation_x(FRAC_PI_2);
        up_rot = rot;
        let root_nodes: BTreeSet<NodeId> = cloned
            .nodes
            .iter()
            .filter_map(|(&id, n)| n.parent.is_none().then_some(id))
            .collect();
        for node in cloned.nodes.values_mut() {
            if node.parent.is_none() {
                node.transform.translation = rot * node.transform.translation;
                node.transform.rotation = (rot * node.transform.rotation).normalize();
            }
        }
        let rotate_rig = |rig: &mut tessel_core::CharacterRig| {
            let root_bones: BTreeSet<_> = rig
                .bones
                .iter()
                .filter_map(|b| b.parent.is_none().then_some(b.id))
                .collect();
            for bone in &mut rig.bones {
                if bone.parent.is_none() {
                    bone.rest_local.translation = rot * bone.rest_local.translation;
                    bone.rest_local.rotation = (rot * bone.rest_local.rotation).normalize();
                    bone.pose_local.translation = rot * bone.pose_local.translation;
                    bone.pose_local.rotation = (rot * bone.pose_local.rotation).normalize();
                }
            }
            for clip in &mut rig.animations {
                // Keyframe rotations are right-multiplied local deltas onto rest/base rotation
                // (`(rot * rest_r) * kf_r == rot * (rest_r * kf_r)`), so ONLY root translations
                // are rotated here; rotating `kf.rotation` would double-rotate by +180 deg!
                for ch in &mut clip.channels {
                    if root_bones.contains(&ch.bone_id) {
                        for kf in &mut ch.keyframes {
                            kf.translation = rot * kf.translation;
                        }
                    }
                }
                for track in &mut clip.node_transform_tracks {
                    if root_nodes.contains(&track.node) {
                        for kf in &mut track.keyframes {
                            kf.translation = rot * kf.translation;
                        }
                    }
                }
                for track in &mut clip.parent_switch_tracks {
                    for key in &mut track.keys {
                        if key.bone_id.is_none() {
                            key.position = rot * key.position;
                            key.rotation = tessel_core::safe_quat_normalize(rot * key.rotation);
                        }
                    }
                }
            }
            for ov in rig.node_parent_overrides.values_mut() {
                if ov.bone_id.is_none() {
                    ov.position = rot * ov.position;
                    ov.rotation = tessel_core::safe_quat_normalize(rot * ov.rotation);
                }
            }
            for pole in rig.chain_poles.values_mut() {
                *pole = rot * *pole;
            }
            for constraint in &mut rig.constraints {
                match constraint {
                    tessel_core::BoneConstraint::IkFkBlend { target, pole, .. } => {
                        *target = rot * *target;
                        if let Some(p) = pole {
                            *p = rot * *p;
                        }
                    }
                    tessel_core::BoneConstraint::LookAt { target, up, .. } => {
                        *target = rot * *target;
                        *up = rot * *up;
                    }
                    tessel_core::BoneConstraint::CopyTransform { .. } => {}
                }
            }
        };
        if let Some(rig) = cloned.character_rig.as_mut() {
            rotate_rig(rig);
        }
        for scoped in cloned.scoped_rigs.values_mut() {
            rotate_rig(&mut scoped.rig);
        }
    }

    Ok(PreparedExportScene {
        scene: Cow::Owned(cloned),
        pivot_shift,
        up_rot,
    })
}

/// Per-LOD exported file summary returned when `generate_lods` is enabled on `.glb` export (`D3b`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LodExportEntry {
    pub level: usize,
    pub ratio: f32,
    pub output_path: String,
    pub file_size_bytes: usize,
    pub triangles: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportReport {
    pub output_path: String,
    pub file_size_bytes: usize,
    pub triangles: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lod_outputs: Vec<LodExportEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub atlas_merged_textures: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub atlas_dimensions: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instanced_nodes_exported: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_mesh_count: Option<usize>,
}

/// Validates that `filename` is a safe relative path without parent traversal (`..`),
/// control characters, or symlink escapes outside `allowed_dir`, preventing arbitrary OS file writes.
pub fn resolve_safe_export_path(allowed_dir: &Path, filename: &str) -> Result<PathBuf, IoError> {
    let trimmed = filename.trim();
    if trimmed.is_empty() {
        return Err(IoError::ExportPathDenied("empty filename".into()));
    }
    if filename.chars().any(char::is_control) || filename.contains('\\') {
        return Err(IoError::ExportPathDenied(
            "filename contains forbidden control or separator character".into(),
        ));
    }
    if trimmed.ends_with('/') {
        return Err(IoError::ExportPathDenied(
            "export target must be a file path, not a directory".into(),
        ));
    }
    let candidate = Path::new(trimmed);
    let joined = if candidate.is_absolute() {
        for comp in candidate.components() {
            if matches!(comp, Component::ParentDir) {
                return Err(IoError::ExportPathDenied(
                    "directory traversal is forbidden".into(),
                ));
            }
        }
        let canon_allowed = std::fs::canonicalize(allowed_dir).ok();
        let rel = candidate.strip_prefix(allowed_dir).ok().or_else(|| {
            canon_allowed
                .as_deref()
                .and_then(|ca| candidate.strip_prefix(ca).ok())
        });
        let Some(rel_inside) = rel else {
            return Err(IoError::ExportPathDenied(
                "absolute paths outside allowed export directory are not allowed".into(),
            ));
        };
        allowed_dir.join(rel_inside)
    } else {
        for comp in candidate.components() {
            if matches!(
                comp,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            ) {
                return Err(IoError::ExportPathDenied(
                    "directory traversal is forbidden".into(),
                ));
            }
        }
        allowed_dir.join(candidate)
    };
    let has_normal_filename = matches!(joined.components().next_back(), Some(Component::Normal(_)));
    if !has_normal_filename || joined == allowed_dir {
        return Err(IoError::ExportPathDenied(
            "export target must be a file path inside allowed directory".into(),
        ));
    }
    if let Ok(canon_allowed) = std::fs::canonicalize(allowed_dir) {
        // Walk up to the deepest existing path component (target itself if it exists/is a symlink)
        // and verify its canonical location stays strictly inside `canon_allowed`.
        let mut probe = joined.as_path();
        loop {
            if probe.exists() || probe.symlink_metadata().is_ok() {
                let canon_probe = std::fs::canonicalize(probe).map_err(|_| {
                    IoError::ExportPathDenied("symlink target outside allowed directory".into())
                })?;
                if !canon_probe.starts_with(&canon_allowed) {
                    let safe_name = workspace::sanitize_log_path(trimmed);
                    tracing::warn!(
                        filename = %safe_name,
                        "Blocked export path escaping allowed directory via symlink"
                    );
                    return Err(IoError::ExportPathDenied(
                        "symlink escapes allowed directory".into(),
                    ));
                }
                break;
            }
            let Some(parent) = probe.parent() else {
                break;
            };
            if parent == allowed_dir || parent.as_os_str().is_empty() {
                break;
            }
            probe = parent;
        }
    } else {
        // `allowed_dir` does not exist yet (or is a dangling symlink): still reject any symlink
        // on `allowed_dir` itself or any existing component up to `joined` (`D13-02`).
        let mut probe = joined.as_path();
        loop {
            if let Ok(meta) = std::fs::symlink_metadata(probe) {
                if meta.file_type().is_symlink() {
                    let safe_name = workspace::sanitize_log_path(trimmed);
                    tracing::warn!(
                        filename = %safe_name,
                        "Blocked export path traversing a symlink before allowed directory creation"
                    );
                    return Err(IoError::ExportPathDenied(
                        "symlink escapes allowed directory".into(),
                    ));
                }
            }
            if probe == allowed_dir {
                break;
            }
            let Some(parent) = probe.parent() else {
                break;
            };
            if parent.as_os_str().is_empty() {
                break;
            }
            probe = parent;
        }
    }
    Ok(joined)
}

/// Reads a regular, non-symlink file from disk with a strict streaming byte cap (`D13-01`).
/// Rejects symlinks, non-regular files (directories/FIFOs), and files exceeding `max_bytes`
/// without TOCTOU unbounded `fs::read`.
pub(crate) fn read_regular_file_bounded_checked(
    path: &Path,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, IoError> {
    use std::io::Read as _;
    let pre_meta = fs::symlink_metadata(path)?;
    if pre_meta.file_type().is_symlink() {
        return Err(IoError::ExportPathDenied(format!(
            "cannot read {label} through a symlink"
        )));
    }
    if !pre_meta.is_file() {
        return Err(IoError::InvalidFormat(format!(
            "{label} path is not a regular file"
        )));
    }
    if pre_meta.len() > max_bytes {
        return Err(IoError::PayloadTooLarge(format!(
            "{label} exceeds {} byte safety limit",
            max_bytes
        )));
    }
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(IoError::InvalidFormat(format!(
            "{label} path is not a regular file"
        )));
    }
    let mut bytes = Vec::with_capacity(meta.len().min(max_bytes) as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(IoError::PayloadTooLarge(format!(
            "{label} exceeds {} byte safety limit",
            max_bytes
        )));
    }
    Ok(bytes)
}

pub(crate) fn unique_temp_suffix() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut h = RandomState::new().build_hasher();
    h.write_u64(seq);
    h.write_u32(pid);
    h.write_u128(nanos);
    format!("{pid}.{seq}.{:016x}", h.finish())
}

/// Atomically writes `bytes` to `target` inside `allowed_dir`, creating parent directories and
/// re-verifying canonical parent containment after directory creation to defeat symlink TOCTOU.
pub fn write_export_bytes_atomic(
    allowed_dir: &Path,
    target: &Path,
    bytes: &[u8],
) -> Result<(), IoError> {
    write_sandbox_bytes_atomic(allowed_dir, target, bytes, false)
}

/// Atomically writes `bytes` to `target` strictly inside `root_dir`, rejecting symlink ancestors,
/// symlink/directory targets, and temp-file symlink clobbering (`create_new(true)` + random suffix).
pub fn write_sandbox_bytes_atomic(
    root_dir: &Path,
    target: &Path,
    bytes: &[u8],
    is_workspace: bool,
) -> Result<(), IoError> {
    let deny = |msg: &str| {
        if is_workspace {
            IoError::WorkspaceAccessDenied(msg.into())
        } else {
            IoError::ExportPathDenied(msg.into())
        }
    };

    // Pre-verify existing ancestors before creating directories so `create_dir_all` cannot
    // traverse through a symlink placed inside `root_dir`.
    if let Ok(canon_root) = fs::canonicalize(root_dir) {
        let mut probe = target;
        loop {
            if probe.exists() || probe.symlink_metadata().is_ok() {
                if let Ok(meta) = fs::symlink_metadata(probe) {
                    if meta.file_type().is_symlink() {
                        return Err(deny("symlink target or ancestor is not allowed"));
                    }
                }
                let canon_probe = fs::canonicalize(probe)
                    .map_err(|_| deny("target ancestor cannot be canonicalized"))?;
                if !canon_probe.starts_with(&canon_root) {
                    return Err(deny("target path escapes root directory"));
                }
                break;
            }
            let Some(parent) = probe.parent() else {
                break;
            };
            if parent == root_dir || parent == canon_root || parent.as_os_str().is_empty() {
                break;
            }
            probe = parent;
        }
    }

    let parent = target
        .parent()
        .ok_or_else(|| deny("target path has no parent directory"))?;
    fs::create_dir_all(parent)?;
    let canon_root = fs::canonicalize(root_dir)
        .map_err(|_| deny("allowed root directory cannot be canonicalized"))?;
    let canon_parent = fs::canonicalize(parent)
        .map_err(|_| deny("target parent directory cannot be canonicalized"))?;
    if !canon_parent.starts_with(&canon_root) {
        return Err(deny("target directory escapes allowed root"));
    }

    let file_name = target
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| deny("target path has invalid filename"))?;
    write_bytes_to_canonical_dir(&canon_parent, file_name, bytes)
}

/// Atomically writes `bytes` to `path` using a unique sibling temp file (`create_new`), `sync_all`,
/// and `rename`, rejecting symlink destinations and directories.
pub fn write_file_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), IoError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let canon_parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => fs::canonicalize(p)?,
        _ => fs::canonicalize(".")?,
    };
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| IoError::InvalidFormat("target path has invalid filename".into()))?;
    write_bytes_to_canonical_dir(&canon_parent, file_name, bytes)
}

pub(crate) fn write_bytes_to_canonical_dir(
    canon_parent: &Path,
    file_name: &str,
    bytes: &[u8],
) -> Result<(), IoError> {
    let final_target = canon_parent.join(file_name);
    if let Ok(meta) = fs::symlink_metadata(&final_target) {
        if meta.file_type().is_symlink() {
            return Err(IoError::ExportPathDenied(
                "cannot overwrite symlink destination".into(),
            ));
        }
        if meta.is_dir() {
            return Err(IoError::InvalidFormat(
                "target path is a directory, expected a file".into(),
            ));
        }
    }

    let tmp_path = canon_parent.join(format!(".{file_name}.tmp.{}", unique_temp_suffix()));
    let write_res: Result<(), IoError> = (|| {
        use std::io::Write as _;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, &final_target)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    #[cfg(unix)]
    if let Ok(dir) = fs::File::open(canon_parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Exports the current scene in `format` into `allowed_dir/filename` safely.
pub fn export_scene_to_dir(
    scene: &SceneState,
    allowed_dir: &Path,
    filename: &str,
    format: ExportFormat,
    preset: ExportPreset,
) -> Result<ExportReport, IoError> {
    export_scene_to_dir_with_options(
        scene,
        allowed_dir,
        filename,
        format,
        ExportOptions::from_preset(preset),
    )
}

/// Exports the current scene in `format` into `allowed_dir/filename` honoring `ExportOptions` (`S4`).
pub fn export_scene_to_dir_with_options(
    scene: &SceneState,
    allowed_dir: &Path,
    filename: &str,
    format: ExportFormat,
    opts: ExportOptions,
) -> Result<ExportReport, IoError> {
    export_scene_to_dir_in_sandbox(scene, allowed_dir, filename, format, opts, false)
}

/// Exports the current scene in `format` inside `root_dir` using sandboxed atomic writes.
/// Maps path containment errors to `IoError::WorkspaceAccessDenied` when `is_workspace` is `true`.
pub fn export_scene_to_dir_in_sandbox(
    scene: &SceneState,
    root_dir: &Path,
    filename: &str,
    format: ExportFormat,
    opts: ExportOptions,
    is_workspace: bool,
) -> Result<ExportReport, IoError> {
    export_scene_to_dir_in_sandbox_with_glb_options(
        scene,
        root_dir,
        filename,
        format,
        GlbExportOptions::from_export_options(opts),
        is_workspace,
    )
}

fn lod_sibling_filename(filename: &str, level: usize) -> String {
    if let Some(stem) = filename.strip_suffix(".glb") {
        format!("{stem}_lod{level}.glb")
    } else if let Some(stem) = filename.strip_suffix(".GLB") {
        format!("{stem}_lod{level}.glb")
    } else {
        format!("{filename}_lod{level}.glb")
    }
}

/// Exports the current scene in `format` inside `root_dir` honoring extended [`GlbExportOptions`]
/// (`generate_lods`, `merge_texture_atlas`, `preserve_instances`, `split_palette_materials`,
/// `deduplicate_vertices`, `quantize_mesh`, `D3b`).
pub fn export_scene_to_dir_in_sandbox_with_glb_options(
    scene: &SceneState,
    root_dir: &Path,
    filename: &str,
    format: ExportFormat,
    glb_opts: GlbExportOptions,
    is_workspace: bool,
) -> Result<ExportReport, IoError> {
    let opts = glb_opts.base;
    let target = resolve_sandbox_file_path(root_dir, filename, is_workspace)?;

    let mut glb_meta: Option<GlbExportMetadata> = None;
    let mut lod_outputs: Vec<LodExportEntry> = Vec::new();
    let (bytes, triangles) = match format {
        ExportFormat::Glb => {
            let mut png_cache = GlbPngCache::default();
            let normalized_lods = if glb_opts.generate_lods.is_empty() {
                Vec::new()
            } else {
                tessel_core::normalize_lod_ratios(&glb_opts.generate_lods).map_err(|_| {
                    IoError::InvalidFormat(
                        "generate_lods must contain 1..=6 finite ratios in 0.05..=1.0".into(),
                    )
                })?
            };
            let (primary_bytes, meta) =
                export_glb_with_metadata(scene, glb_opts.clone(), Some(&mut png_cache))?;
            let primary_tris = meta.triangles;
            let primary_size = primary_bytes.len();
            glb_meta = Some(meta);

            if normalized_lods.len() > 1 {
                lod_outputs.push(LodExportEntry {
                    level: 0,
                    ratio: normalized_lods[0],
                    output_path: target.display().to_string(),
                    file_size_bytes: primary_size,
                    triangles: primary_tris,
                });
                for (level, &ratio) in normalized_lods.iter().enumerate().skip(1) {
                    let sib_name = lod_sibling_filename(filename, level);
                    let sib_target = resolve_sandbox_file_path(root_dir, &sib_name, is_workspace)?;
                    let mut single_opts = glb_opts.clone();
                    single_opts.generate_lods = vec![ratio];
                    let (lod_bytes, lod_meta) =
                        export_glb_with_metadata(scene, single_opts, Some(&mut png_cache))?;
                    write_sandbox_bytes_atomic(root_dir, &sib_target, &lod_bytes, is_workspace)?;
                    lod_outputs.push(LodExportEntry {
                        level,
                        ratio,
                        output_path: sib_target.display().to_string(),
                        file_size_bytes: lod_bytes.len(),
                        triangles: lod_meta.triangles,
                    });
                }
            }

            (primary_bytes, primary_tris)
        }
        ExportFormat::Obj => {
            let (s, tris) = export_obj_string_with_options(scene, opts)?;
            (s.into_bytes(), tris)
        }
        ExportFormat::Stl => export_stl_bytes_with_options(scene, opts)?,
        ExportFormat::Vox => {
            let node_id = if opts.selected_only {
                scene
                    .selected_node
                    .filter(|id| scene.voxel_volumes.contains_key(id))
                    .ok_or(IoError::EmptyCanvas)?
            } else {
                scene.active_voxel_node().ok_or(IoError::EmptyCanvas)?
            };
            let vol = scene
                .voxel_volumes
                .get(&node_id)
                .ok_or(IoError::EmptyCanvas)?;
            (export_vox_bytes(vol, &scene.palette)?, 0)
        }
        ExportFormat::Png => {
            let node_id = if opts.selected_only {
                scene
                    .selected_node
                    .filter(|id| scene.pixel_canvases.contains_key(id))
                    .ok_or(IoError::EmptyCanvas)?
            } else {
                scene.active_pixel_node().ok_or(IoError::EmptyCanvas)?
            };
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or(IoError::EmptyCanvas)?;
            (
                export_png_bytes(canvas, canvas.active_frame, &scene.palette)?,
                0,
            )
        }
        ExportFormat::Gif => {
            let node_id = if opts.selected_only {
                scene
                    .selected_node
                    .filter(|id| scene.pixel_canvases.contains_key(id))
                    .ok_or(IoError::EmptyCanvas)?
            } else {
                scene.active_pixel_node().ok_or(IoError::EmptyCanvas)?
            };
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or(IoError::EmptyCanvas)?;
            (
                export_gif_bytes_with_options(canvas, &scene.palette, opts.gif)?,
                0,
            )
        }
    };

    write_sandbox_bytes_atomic(root_dir, &target, &bytes, is_workspace)?;
    let size = bytes.len();
    tracing::info!(
        format = ?format,
        preset = ?opts.preset,
        custom_scale = ?opts.custom_scale,
        up_axis = ?opts.up_axis,
        pivot = ?opts.pivot,
        selected_only = opts.selected_only,
        file_size_bytes = size,
        triangles,
        lod_count = lod_outputs.len(),
        output_path = %target.display(),
        "Exported scene"
    );
    Ok(ExportReport {
        output_path: target.display().to_string(),
        file_size_bytes: size,
        triangles,
        lod_outputs,
        atlas_merged_textures: glb_meta
            .filter(|m| m.atlas_merged_textures > 0)
            .map(|m| m.atlas_merged_textures),
        atlas_dimensions: glb_meta.and_then(|m| m.atlas_dimensions),
        instanced_nodes_exported: glb_meta
            .filter(|m| m.instanced_node_count > 0)
            .map(|m| m.instanced_node_count),
        material_count: glb_meta.map(|m| m.material_count),
        unique_mesh_count: glb_meta.map(|m| m.unique_mesh_count),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_traversal_is_blocked() {
        let base = Path::new("/tmp/tessel_exports");
        assert!(resolve_safe_export_path(base, "../evil.glb").is_err());
        assert!(resolve_safe_export_path(base, "/etc/passwd").is_err());
        assert!(resolve_safe_export_path(base, "hero.glb").is_ok());
        assert!(resolve_safe_export_path(base, "/tmp/tessel_exports/sub/hero.glb").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_blocked() {
        let dir = std::env::temp_dir().join("tessel_symlink_escape_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let link = dir.join("escape");
        std::os::unix::fs::symlink("/tmp", &link).unwrap();
        assert!(resolve_safe_export_path(&dir, "escape/outside.glb").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn s4_export_options_scale_zup_pivot_and_selected_only() {
        let mut scene = SceneState::new();
        tessel_core::Command::CreatePrimitiveMesh {
            name: "CubeA".into(),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 1.0,
            material: tessel_core::PaletteIndex::new(2).unwrap(),
        }
        .apply(&mut scene)
        .unwrap();
        let id_a = scene.selected_node.unwrap();
        tessel_core::Command::SetNodeTransform {
            node_id: id_a,
            transform: tessel_core::Transform {
                translation: Vec3::new(4.0, 2.0, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        }
        .apply(&mut scene)
        .unwrap();

        tessel_core::Command::CreatePrimitiveMesh {
            name: "CubeB".into(),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 1.0,
            material: tessel_core::PaletteIndex::new(3).unwrap(),
        }
        .apply(&mut scene)
        .unwrap();
        let id_b = scene.selected_node.unwrap();

        // Full scene has 2 cubes = 24 triangles; selected_only exports only 1 cube = 12 triangles.
        let (_, all_tris) = export_obj_string(&scene, ExportPreset::Godot4).unwrap();
        assert_eq!(all_tris, 24);

        scene.selected_node = Some(id_a);
        let opts_sel = ExportOptions {
            custom_scale: Some(2.0),
            pivot: ExportPivot::BottomCenter,
            up_axis: ExportUpAxis::ZUp,
            selected_only: true,
            ..Default::default()
        };
        let (obj_text, sel_tris) = export_obj_string_with_options(&scene, opts_sel).unwrap();
        assert_eq!(sel_tris, 12);
        // After BottomCenter pivot (min_y = 0, centered on X/Z) + ZUp rotation (y -> z) + scale 2.0:
        // cube size 1.0 scaled by 2.0 has Z in [0.0, 2.0] and X/Y in [-1.0, 1.0].
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        for line in obj_text.lines().filter(|l| l.starts_with("v ")) {
            let parts: Vec<f32> = line
                .split_whitespace()
                .skip(1)
                .map(|s| s.parse().unwrap())
                .collect();
            min_z = min_z.min(parts[2]);
            max_z = max_z.max(parts[2]);
        }
        assert!(min_z.abs() < 1e-4, "expected min_z ~ 0.0, got {min_z}");
        assert!(
            (max_z - 2.0).abs() < 1e-4,
            "expected max_z ~ 2.0, got {max_z}"
        );

        // GLB with custom options also exports cleanly & rejects invalid custom_scale.
        let (glb, glb_tris) = export_glb_bytes_with_options(&scene, opts_sel).unwrap();
        assert_eq!(glb_tris, 12);
        assert!(glb.starts_with(b"glTF"));

        let bad_opts = ExportOptions {
            custom_scale: Some(-1.0),
            ..Default::default()
        };
        assert!(export_glb_bytes_with_options(&scene, bad_opts).is_err());
        let _ = id_b;
    }

    #[test]
    fn zup_animation_morph_skinning_and_selected_only_regressions() {
        use std::f32::consts::FRAC_PI_2;
        use tessel_core::{
            AnimationClip, AutoSkinSolver, BoneChannel, CharacterRig, Command, Keyframe,
            PaletteIndex, PrimitiveKind, Transform,
        };

        let mut scene = SceneState::new();
        // 1. Create morphed character mesh + unrigged prop
        Command::CreatePrimitiveMesh {
            name: "Hero".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: PaletteIndex::new(3).unwrap(),
        }
        .apply(&mut scene)
        .unwrap();
        let hero_id = scene.selected_node.unwrap();
        let mut morph_deltas = std::collections::BTreeMap::new();
        morph_deltas.insert(0usize, Vec3::new(0.0, 1.0, 0.0));
        tessel_core::PolyMesh::cow_mut(scene.lowpoly_meshes.get_mut(&hero_id).unwrap())
            .morphs
            .push(tessel_core::MorphTarget {
                name: "LiftY".into(),
                deltas: morph_deltas,
                normal_deltas: std::collections::BTreeMap::new(),
                default_weight: 0.0,
            });

        Command::CreatePrimitiveMesh {
            name: "Prop".into(),
            kind: PrimitiveKind::Cube,
            size: 0.5,
            material: PaletteIndex::new(4).unwrap(),
        }
        .apply(&mut scene)
        .unwrap();
        let prop_id = scene.selected_node.unwrap();

        // 2. Apply biped rig, mark prop as unrigged, and add a root bone animation with identity delta rotation.
        let mut rig = CharacterRig::biped_template();
        rig.unrigged_nodes.insert(prop_id);
        rig.animations.clear();
        let root_bone_id = rig.bones[0].id;
        rig.animations.push(AnimationClip {
            name: "Idle".into(),
            duration_secs: 1.0,
            channels: vec![BoneChannel {
                bone_id: root_bone_id,
                keyframes: vec![
                    Keyframe {
                        time_secs: 0.0,
                        translation: Vec3::ZERO,
                        rotation: Quat::IDENTITY,
                        scale: Vec3::ONE,
                        interpolation: Default::default(),
                    },
                    Keyframe {
                        time_secs: 1.0,
                        translation: Vec3::new(0.0, 0.5, 0.0),
                        rotation: Quat::IDENTITY,
                        scale: Vec3::ONE,
                        interpolation: Default::default(),
                    },
                ],
            }],
            morph_tracks: Vec::new(),
            visibility_tracks: Vec::new(),
            parent_switch_tracks: Vec::new(),
            node_transform_tracks: Vec::new(),
            stepped_fps: None,
            events: Vec::new(),
        });
        scene.character_rig = Some(rig);

        // Parse GLB JSON + BIN helper
        let parse_glb = |glb: &[u8]| -> (serde_json::Value, Vec<u8>) {
            let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
            let json_val: serde_json::Value =
                serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
            let bin_off = 20 + json_len;
            let bin_len =
                u32::from_le_bytes(glb[bin_off..bin_off + 4].try_into().unwrap()) as usize;
            let bin = glb[bin_off + 8..bin_off + 8 + bin_len].to_vec();
            (json_val, bin)
        };

        // Regression C2 + C3: Export ZUp with root bone animation & morphed mesh
        let zup_opts = ExportOptions {
            up_axis: ExportUpAxis::ZUp,
            ..Default::default()
        };
        let (glb, _) = export_glb_bytes_with_options(&scene, zup_opts).unwrap();
        let (doc, bin) = parse_glb(&glb);

        // Verify root bone rotation channel writes +90 deg X (NOT double-rotated +180 deg X!).
        let expected_q = Quat::from_rotation_x(FRAC_PI_2);
        let anims = doc["animations"].as_array().unwrap();
        let mut checked_rot = false;
        for ch in anims[0]["channels"].as_array().unwrap() {
            if ch["target"]["path"] == "rotation" {
                let sampler_idx = ch["sampler"].as_u64().unwrap() as usize;
                let out_acc = anims[0]["samplers"][sampler_idx]["output"]
                    .as_u64()
                    .unwrap() as usize;
                let bv_idx = doc["accessors"][out_acc]["bufferView"].as_u64().unwrap() as usize;
                let off = doc["bufferViews"][bv_idx]["byteOffset"].as_u64().unwrap() as usize;
                let q = Quat::from_xyzw(
                    f32::from_le_bytes(bin[off..off + 4].try_into().unwrap()),
                    f32::from_le_bytes(bin[off + 4..off + 8].try_into().unwrap()),
                    f32::from_le_bytes(bin[off + 8..off + 12].try_into().unwrap()),
                    f32::from_le_bytes(bin[off + 12..off + 16].try_into().unwrap()),
                );
                assert!(
                    q.dot(expected_q).abs() > 0.999,
                    "ZUp root bone keyframe rotation must be +90 deg X ({expected_q:?}), got {q:?}"
                );
                checked_rot = true;
                break;
            }
        }
        assert!(checked_rot, "expected root bone rotation animation channel");

        // Verify morph target POSITION delta (0, +1, 0) rotated into ZUp as (0, 0, +1).
        let mut checked_morph = false;
        for mesh in doc["meshes"].as_array().unwrap() {
            for prim in mesh["primitives"].as_array().unwrap() {
                if let Some(targets) = prim.get("targets").and_then(|v| v.as_array()) {
                    let pos_acc = targets[0]["POSITION"].as_u64().unwrap() as usize;
                    let bv_idx = doc["accessors"][pos_acc]["bufferView"].as_u64().unwrap() as usize;
                    let off = doc["bufferViews"][bv_idx]["byteOffset"].as_u64().unwrap() as usize;
                    let count = doc["accessors"][pos_acc]["count"].as_u64().unwrap() as usize;
                    for i in 0..count {
                        let o = off + i * 12;
                        let dx = f32::from_le_bytes(bin[o..o + 4].try_into().unwrap());
                        let dy = f32::from_le_bytes(bin[o + 4..o + 8].try_into().unwrap());
                        let dz = f32::from_le_bytes(bin[o + 8..o + 12].try_into().unwrap());
                        if dx.abs() + dy.abs() + dz.abs() > 0.5 {
                            assert!(
                                dx.abs() < 1e-4 && dy.abs() < 1e-4 && (dz - 1.0).abs() < 1e-4,
                                "ZUp morph delta must point along +Z (0,0,1), got ({dx},{dy},{dz})"
                            );
                            checked_morph = true;
                        }
                    }
                }
            }
        }
        assert!(checked_morph, "expected ZUp morph target delta check");

        // Regression C4: AutoSkinSolver weights under ZUp + MinCorner match original YUp + Keep weights
        let orig_rig = scene.character_rig.as_ref().unwrap();
        let orig_solver = AutoSkinSolver::from_rig(orig_rig, 1.0).unwrap();
        let combo_opts = ExportOptions {
            pivot: ExportPivot::MinCorner,
            up_axis: ExportUpAxis::ZUp,
            ..Default::default()
        };
        let prep = prepare_scene_for_export(&scene, &combo_opts).unwrap();
        let inv_xform = glam::Mat4::from_translation(-prep.pivot_shift)
            * glam::Mat4::from_quat(prep.up_rot.inverse());
        let exp_solver = AutoSkinSolver::from_rig_with_export_space(
            orig_rig,
            prep.scene.character_rig.as_ref().unwrap(),
            1.0,
            inv_xform,
        )
        .unwrap();
        let test_pt_orig = Vec3::new(0.25, 0.35, 0.0);
        let test_pt_exp = prep.up_rot * (test_pt_orig + prep.pivot_shift);
        let w_orig = orig_solver.weights_for_vertex(Some(hero_id), test_pt_orig);
        let w_exp = exp_solver.weights_for_vertex(Some(hero_id), test_pt_exp);
        assert_eq!(w_orig.joints, w_exp.joints);
        for k in 0..4 {
            assert!((w_orig.weights[k] - w_exp.weights[k]).abs() < 1e-5);
        }

        // Regression H5: selected_only on unrigged prop exports ZERO bone nodes & ZERO animations
        scene.selected_node = Some(prop_id);
        let prop_opts = ExportOptions {
            selected_only: true,
            ..Default::default()
        };
        let (prop_glb, _) = export_glb_bytes_with_options(&scene, prop_opts).unwrap();
        let (prop_doc, _) = parse_glb(&prop_glb);
        assert!(
            prop_doc.get("skins").is_none(),
            "unrigged prop selected_only must not emit skins"
        );
        assert!(
            prop_doc.get("animations").is_none(),
            "unrigged prop selected_only must not leak bone animations"
        );
        assert_eq!(
            prop_doc["nodes"].as_array().unwrap().len(),
            1,
            "unrigged prop selected_only must not leak skeleton bone nodes"
        );

        // Regression H5 (Png/Gif selected_only) + MEDIUM-8 (no dir created on invalid export)
        let tmp_dir = std::env::temp_dir().join(format!("tessel_io_reg_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        assert!(export_scene_to_dir_with_options(
            &scene,
            &tmp_dir,
            "never_created/out.glb",
            ExportFormat::Glb,
            ExportOptions {
                custom_scale: Some(-2.0),
                ..Default::default()
            }
        )
        .is_err());
        assert!(
            !tmp_dir.join("never_created").exists(),
            "failed export must not create empty parent directory"
        );
        // Png selected_only fails when non-pixel node is selected
        assert!(export_scene_to_dir_with_options(
            &scene,
            &tmp_dir,
            "fail.png",
            ExportFormat::Png,
            ExportOptions {
                selected_only: true,
                ..Default::default()
            }
        )
        .is_err());
        // Regression HIGH-3 (re-audit): Untextured mesh with normal_map exports TEXCOORD_1
        // and sets normalTexture.texCoord = 1 so 2D normal map isn't sampled with 1D palette UVs.
        let mut norm_scene = SceneState::new();
        Command::CreatePrimitiveMesh {
            name: "UntexNorm".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: PaletteIndex::new(3).unwrap(),
        }
        .apply(&mut norm_scene)
        .unwrap();
        let norm_id = norm_scene.selected_node.unwrap();
        Command::SetMeshNormalMap {
            node_id: norm_id,
            normal_map: Some(tessel_core::MeshTexture::solid(
                16,
                16,
                tessel_core::Rgba8::rgba(128, 128, 255, 255),
            )),
        }
        .apply(&mut norm_scene)
        .unwrap();
        let (norm_glb, _) = export_glb_bytes(&norm_scene, ExportPreset::Godot4).unwrap();
        let (norm_doc, _) = parse_glb(&norm_glb);
        let prim_attrs = &norm_doc["meshes"][0]["primitives"][0]["attributes"];
        assert!(
            prim_attrs.get("TEXCOORD_1").is_some(),
            "untextured mesh with normal_map must export TEXCOORD_1"
        );
        let norm_mat = norm_doc["materials"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m.get("normalTexture").is_some())
            .expect("normalTexture material");
        assert_eq!(
            norm_mat["normalTexture"]["texCoord"],
            serde_json::json!(1),
            "untextured mesh normalTexture must reference texCoord 1"
        );

        // Regression MEDIUM-2 (re-audit): selected_only unrigged prop with bone parent_switch_track
        // preserves skeleton bones needed to evaluate parent-switch world poses.
        if let Some(rig) = scene.character_rig.as_mut() {
            let bone_id = rig.bones[0].id;
            rig.animations[0]
                .parent_switch_tracks
                .push(tessel_core::ParentSwitchTrack {
                    node: prop_id,
                    keys: vec![tessel_core::ParentSwitchKey {
                        time_secs: 0.0,
                        bone_id: Some(bone_id),
                        position: Vec3::ZERO,
                        rotation: Quat::IDENTITY,
                    }],
                });
        }
        let prep_ps = prepare_scene_for_export(&scene, &prop_opts).unwrap();
        assert!(
            prep_ps
                .scene
                .character_rig
                .as_ref()
                .is_some_and(|r| !r.bones.is_empty()),
            "selected_only unrigged prop with bone parent_switch_track must preserve skeleton bones"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
        let _ = Transform::default();
    }

    #[test]
    fn audit_gltf_extras_unified_channels_export_space_and_dot_path_guard() {
        use tessel_core::{Command, PaletteIndex, PrimitiveKind, Transform};

        let parse_glb_json = |glb: &[u8]| -> serde_json::Value {
            let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
            serde_json::from_slice(&glb[20..20 + json_len]).unwrap()
        };

        // 1. resolve_safe_export_path must reject "."
        let tmp = std::env::temp_dir().join("tessel_audit_dot_path_test");
        let _ = std::fs::create_dir_all(&tmp);
        assert!(resolve_safe_export_path(&tmp, ".").is_err());
        let _ = std::fs::remove_dir_all(&tmp);

        // 2. glTF export writes bone physics_collider & sockets extras, animation event extras,
        //    and deduplicates (node, path) channels when visibility + parent-switch + node-transform combine.
        let mut scene = SceneState::new();
        Command::ApplyHumanoidRig.apply(&mut scene).unwrap();
        Command::CreatePrimitiveMesh {
            name: "Prop".into(),
            kind: PrimitiveKind::Cube,
            size: 0.4,
            material: PaletteIndex::new(2).unwrap(),
        }
        .apply(&mut scene)
        .unwrap();
        let prop_id = scene.selected_node.unwrap();
        Command::SetNodeRigSkinned {
            node_id: prop_id,
            skinned: false,
        }
        .apply(&mut scene)
        .unwrap();
        Command::SetBoneProperties {
            bone_id: tessel_core::BoneId(1),
            rotation_limits_deg: tessel_core::PropertyPatch::Unchanged,
            inherit_rotation: None,
            inherit_scale: None,
            connected: None,
            deform: None,
            spring_stiffness: None,
            spring_damping: None,
            lod_level: None,
            physics_collider: tessel_core::PropertyPatch::Set(
                tessel_core::BoneColliderMeta::Capsule {
                    radius: 0.15,
                    height: 0.4,
                },
            ),
        }
        .apply(&mut scene)
        .unwrap();
        Command::UpsertRigSocket {
            socket: tessel_core::RigSocket {
                name: "HandGrip".into(),
                bone_id: tessel_core::BoneId(1),
                local_offset: Transform::default(),
            },
        }
        .apply(&mut scene)
        .unwrap();
        Command::AddAnimationEvent {
            clip_index: 0,
            event: tessel_core::AnimationEventKey {
                time_secs: 0.25,
                name: "StepSFX".into(),
                payload: "stone".into(),
            },
        }
        .apply(&mut scene)
        .unwrap();
        // Combine all 3 node-level tracks on prop_id
        Command::SetVisibilityKeyframe {
            clip_index: 0,
            node_id: prop_id,
            time_secs: 0.5,
            visible: false,
        }
        .apply(&mut scene)
        .unwrap();
        Command::SetParentSwitchKeyframe {
            clip_index: 0,
            node_id: prop_id,
            key: tessel_core::ParentSwitchKey {
                time_secs: 0.0,
                bone_id: None,
                position: Vec3::new(0.0, 2.0, 0.0),
                rotation: Quat::IDENTITY,
            },
        }
        .apply(&mut scene)
        .unwrap();
        Command::SetNodeTransformKeyframe {
            clip_index: 0,
            node_id: prop_id,
            keyframe: tessel_core::Keyframe {
                time_secs: 0.2,
                translation: Vec3::new(0.0, 0.5, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::splat(1.2),
                interpolation: tessel_core::KeyframeInterpolation::Linear,
            },
        }
        .apply(&mut scene)
        .unwrap();

        let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
        let doc = parse_glb_json(&glb);

        // Verify bone extras contain physics_collider and sockets
        let nodes = doc["nodes"].as_array().unwrap();
        let has_collider_and_socket = nodes.iter().any(|n| {
            n.get("extras")
                .is_some_and(|e| e.get("physics_collider").is_some() && e.get("sockets").is_some())
        });
        assert!(
            has_collider_and_socket,
            "bone node extras must include physics_collider and sockets"
        );

        // Verify animation 0 extras contain events AND no duplicate (node, path) channels exist
        let anim0 = &doc["animations"][0];
        assert_eq!(anim0["extras"]["events"].as_array().map(Vec::len), Some(1));
        let mut seen_targets = std::collections::BTreeSet::new();
        for ch in anim0["channels"].as_array().unwrap() {
            let key = (
                ch["target"]["node"].as_u64().unwrap(),
                ch["target"]["path"].as_str().unwrap().to_string(),
            );
            assert!(
                seen_targets.insert(key.clone()),
                "glTF 2.0 violation: duplicate animation channel target {key:?}"
            );
        }

        // 3. prepare_scene_for_export transforms detached parent_switch_tracks under ZUp
        let zup_opts = ExportOptions {
            up_axis: ExportUpAxis::ZUp,
            ..ExportOptions::default()
        };
        let prep = prepare_scene_for_export(&scene, &zup_opts).unwrap();
        let ps_key = prep.scene.character_rig.as_ref().unwrap().animations[0].parent_switch_tracks
            [0]
        .keys[0];
        // +Y (0, 2, 0) rotated +90 deg around X -> (0, 0, +2)
        assert!(
            (ps_key.position - Vec3::new(0.0, 0.0, 2.0)).length() < 1e-4,
            "detached parent_switch position must rotate to Z-Up, got {:?}",
            ps_key.position
        );
    }

    #[test]
    fn resolve_safe_export_path_rejects_null_and_backslash_and_writes_atomically() {
        let root = std::env::temp_dir().join(format!("tessel_io_atomic_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        assert!(matches!(
            resolve_safe_export_path(&root, "bad\0name.png"),
            Err(IoError::ExportPathDenied(_))
        ));
        assert!(matches!(
            resolve_safe_export_path(&root, "sub\\evil.png"),
            Err(IoError::ExportPathDenied(_))
        ));

        let safe = resolve_safe_export_path(&root, "nested/shot.png").unwrap();
        write_export_bytes_atomic(&root, &safe, b"hello-atomic").unwrap();
        assert_eq!(fs::read(&safe).unwrap(), b"hello-atomic");

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn d13_01_02_loaders_and_nonexistent_export_root_reject_symlinks() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!("tessel_io_d13_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let real_obj = root.join("real.obj");
        fs::write(&real_obj, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let link_obj = root.join("link.obj");
        symlink(&real_obj, &link_obj).unwrap();

        // D13-01: Disk loaders must refuse symlinks.
        assert!(matches!(
            import_mesh_from_path(&link_obj, tessel_core::PaletteIndex::DEFAULT_ACTIVE),
            Err(IoError::ExportPathDenied(_))
        ));
        assert!(matches!(
            import_mesh_texture_from_path(&link_obj),
            Err(IoError::ExportPathDenied(_))
        ));
        assert!(matches!(
            load_tessel_project(&link_obj),
            Err(IoError::ExportPathDenied(_))
        ));
        assert!(matches!(
            load_prefab(&link_obj),
            Err(IoError::ExportPathDenied(_))
        ));
        // D21-01: VOX disk loader also refuses symlinks.
        assert!(matches!(
            import_vox_from_path(&link_obj),
            Err(IoError::ExportPathDenied(_))
        ));

        // D13-02: resolve_safe_export_path rejects dangling symlink allowed_dir before creation.
        let dangling_dir = root.join("dangling_allowed");
        symlink(root.join("missing_target"), &dangling_dir).unwrap();
        assert!(matches!(
            resolve_safe_export_path(&dangling_dir, "out.png"),
            Err(IoError::ExportPathDenied(_))
        ));

        let _ = fs::remove_dir_all(&root);
    }
}
