pub mod asset;
pub mod codec;
pub mod converter;
pub mod doctor;
pub mod export;
pub mod import;
pub mod link;
pub mod manifest;
pub mod schema;
pub mod studio;

#[cfg(test)]
mod tests;

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tessel_core::{GroupTypeFile, SceneState, SINGLE_ASSET_GROUP_PATH};

use crate::error::IoError;

pub use asset::{load_asset_bundle, save_asset_bundle};
pub use codec::{
    detect_legacy_zip_archive, ASSET_FORMAT_ID, BUNDLE_SCHEMA_VERSION, DEFAULT_ZSTD_LEVEL,
    FAST_AUTOSAVE_ZSTD_LEVEL, STUDIO_FORMAT_ID,
};
pub use converter::{
    cleanup_legacy_palette, convert_legacy_tessel, LegacyConversionOptions, LegacyConversionReport,
};
pub use doctor::{
    check_external_links_in_scene, diagnose_studio_bundle_on_disk, repair_studio_bundle_on_disk,
};
pub use export::{
    export_modular_group_bytes, export_modular_studio, GodotGroupManifestEntry,
    GodotStudioManifest, GodotVisibilityRange, ModularExportFormat, ModularExportOptions,
    ModularExportReport, DEFAULT_GODOT_MANIFEST_FILENAME, GODOT_MODULAR_MANIFEST_FORMAT,
    GODOT_MODULAR_MANIFEST_SCHEMA_VERSION,
};
pub use import::{
    import_module_into_scene, prepare_module_import, ContextualGroupPlacement, ImportedSourceKind,
    ModuleImportOptions, ModuleImportReport, ModuleImportTarget, PreparedModuleImport,
    MAX_MODULAR_POLY_TRIANGLES,
};
pub use link::{
    compute_asset_bundle_fingerprint, link_module_into_scene, localize_linked_module_in_scene,
    reload_linked_modules_in_scene, LinkModuleOptions, LinkModuleReport, LocalizeModuleReport,
    ReloadLinkedModulesReport, ReloadedLinkedGroupEntry,
};
pub use manifest::{
    build_studio_canonical_manifest, decode_studio_manifest_json, encode_studio_manifest_json,
    StudioCanonicalManifest, StudioManifestAnimEntry, StudioManifestGroupEntry,
    StudioManifestItemEntry, StudioManifestLinkedModule, STUDIO_MANIFEST_FILENAME,
    STUDIO_MANIFEST_FORMAT, STUDIO_MANIFEST_SCHEMA_VERSION,
};
pub use studio::{
    load_studio_bundle, load_studio_bundle_streaming, save_studio_bundle,
    save_studio_bundle_and_mark_clean, stream_reload_studio_group,
};

/// Distinguishes standalone `.tessel` asset bundles from modular `.tesselstudio` assemblies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BundleKind {
    /// Standalone `.tessel` directory bundle: 1 `group-scene/`, strictly no `child-group`.
    #[default]
    Asset,
    /// Modular `.tesselstudio` directory bundle: `studio/config`, `studio/ref`, `group-scenes/` + `child-group`.
    Studio,
}

/// Configuration options controlling modular bundle saves (`Zstd` level, dirty-flag fast path,
/// optional thumbnail, and explicit `.tessel` `type_file` override).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveBundleOptions {
    /// Zstd compression level (`1..=22`; default `3`, autosave `1`).
    pub zstd_level: i32,
    /// When `true`, `.tesselstudio` groups with `RenderRefEntry::dirty == false` and intact on-disk
    /// files skip item serialization completely (O(1) group skip). When `false`, unchanged items are
    /// still skipped from Zstd compression and disk writes via content-hash comparison.
    pub trust_dirty_flags: bool,
    /// Optional explicit `GroupTypeFile` override when saving a standalone `.tessel` asset bundle.
    pub asset_type_file: Option<GroupTypeFile>,
    /// Optional raw PNG bytes written to `<bundle>/thumbnail.png`.
    pub thumbnail_png: Option<Vec<u8>>,
}

impl Default for SaveBundleOptions {
    fn default() -> Self {
        Self {
            zstd_level: DEFAULT_ZSTD_LEVEL,
            trust_dirty_flags: false,
            asset_type_file: None,
            thumbnail_png: None,
        }
    }
}

impl SaveBundleOptions {
    /// Fast autosave preset (`Zstd` level 1, incremental dirty-group fast path enabled).
    pub fn autosave() -> Self {
        Self {
            zstd_level: FAST_AUTOSAVE_ZSTD_LEVEL,
            trust_dirty_flags: true,
            ..Self::default()
        }
    }

    /// Incremental save preset that trusts `RenderRefEntry::dirty` flags for O(1) clean-group skips.
    pub fn incremental_dirty_only() -> Self {
        Self {
            trust_dirty_flags: true,
            ..Self::default()
        }
    }

    pub fn with_asset_type_file(mut self, type_file: GroupTypeFile) -> Self {
        self.asset_type_file = Some(type_file);
        self
    }

    pub fn with_thumbnail(mut self, png: Vec<u8>) -> Self {
        self.thumbnail_png = Some(png);
        self
    }
}

/// Deterministic I/O telemetry returned after committing a modular bundle save.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BundleSaveReport {
    pub kind: BundleKind,
    pub written_groups: usize,
    pub skipped_groups: usize,
    pub written_items: usize,
    pub skipped_items: usize,
    pub written_animations: usize,
    pub skipped_animations: usize,
    pub removed_files: usize,
    pub total_bytes_written: usize,
    pub commit_seq: u64,
    pub manifest_written: bool,
}

/// Result returned by the primary modular v3 bundle loader (`load_modular_bundle`).
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedBundle {
    pub kind: BundleKind,
    pub scene: SceneState,
    pub thumbnail_png: Option<Vec<u8>>,
    pub commit_seq: u64,
}

/// Inspects `path` to classify whether it is a v3 `.tessel` (`Asset`) or `.tesselstudio` (`Studio`)
/// bundle directory.
///
/// Explicitly rejects legacy v1/v2 `.tessel` ZIP+JSON archives with
/// [`IoError::LegacyFormatRequiresConverter`] so callers route them through the Converter.
pub fn inspect_bundle_kind(path: &Path) -> Result<BundleKind, IoError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(IoError::InvalidBundleLayout(
            "symlinks cannot be opened as modular bundles".into(),
        ));
    }
    if meta.is_file() {
        if let Some(schema_version) = detect_legacy_zip_archive(path)? {
            return Err(IoError::LegacyFormatRequiresConverter { schema_version });
        }
        return Err(IoError::InvalidBundleLayout(format!(
            "'{}' is a regular file, not a modular .tessel or .tesselstudio bundle directory",
            path.display()
        )));
    }
    if !meta.is_dir() {
        return Err(IoError::InvalidBundleLayout(format!(
            "'{}' is not a directory",
            path.display()
        )));
    }

    let has_studio =
        path.join("studio").join("ref").exists() || path.join("studio").join("config").exists();
    let has_asset = path.join("meta").exists() || path.join(SINGLE_ASSET_GROUP_PATH).exists();

    match (has_asset, has_studio) {
        (true, false) => Ok(BundleKind::Asset),
        (false, true) => Ok(BundleKind::Studio),
        (true, true) => Err(IoError::InvalidBundleLayout(
            "directory mixes standalone .tessel ('meta'/'group-scene') and .tesselstudio ('studio/') layouts".into(),
        )),
        (false, false) => Err(IoError::InvalidBundleLayout(format!(
            "directory '{}' is neither a .tessel nor a .tesselstudio v3 bundle",
            path.display()
        ))),
    }
}

/// Primary modular v3 bundle loader supporting both standalone `.tessel` and modular `.tesselstudio`
/// directory bundles with parallel Zstd + named MessagePack decoding.
///
/// Rejects legacy v1/v2 ZIP+JSON `.tessel` files with [`IoError::LegacyFormatRequiresConverter`].
pub fn load_modular_bundle(path: &Path) -> Result<LoadedBundle, IoError> {
    match inspect_bundle_kind(path)? {
        BundleKind::Asset => load_asset_bundle(path),
        BundleKind::Studio => load_studio_bundle(path),
    }
}

/// Primary modular v3 bundle saver dispatching to `.tessel` (`Asset`) or `.tesselstudio` (`Studio`).
pub fn save_modular_bundle(
    path: &Path,
    kind: BundleKind,
    scene: &SceneState,
    options: &SaveBundleOptions,
) -> Result<BundleSaveReport, IoError> {
    match kind {
        BundleKind::Asset => save_asset_bundle(path, scene, options),
        BundleKind::Studio => save_studio_bundle(path, scene, options),
    }
}
