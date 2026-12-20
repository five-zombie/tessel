use std::collections::BTreeSet;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::Serialize;
use zip::ZipArchive;

use crate::error::IoError;
use crate::project::{
    ProjectManifest, MAX_SCENE_DECODED_PIXELS, MAX_SCENE_MESH_TEX_BYTES, PROJECT_FORMAT_ID,
};

/// Current schema version for modular `.tessel` and `.tesselstudio` directory bundles.
pub const BUNDLE_SCHEMA_VERSION: u32 = 3;

/// Format identifier persisted in standalone `.tessel` `meta` files.
pub const ASSET_FORMAT_ID: &str = "tessel-asset-v3";

/// Format identifier persisted in modular `.tesselstudio` `studio/config` and `studio/ref` files.
pub const STUDIO_FORMAT_ID: &str = "tessel-studio-v3";

/// Default Zstd compression level for interactive saves.
pub const DEFAULT_ZSTD_LEVEL: i32 = 3;

/// Fast Zstd compression level for background autosaves.
pub const FAST_AUTOSAVE_ZSTD_LEVEL: i32 = 1;

/// Maximum decompressed size for metadata/index files (`meta`, `studio/config`, `studio/ref`).
pub const MAX_META_BYTES: u64 = 16 * 1024 * 1024;

/// Maximum decompressed size for an individual item, rig, or animation payload.
pub const MAX_ITEM_BYTES: u64 = 256 * 1024 * 1024;

/// Maximum byte size for a single `type_file` descriptor on disk.
pub const MAX_TYPE_FILE_BYTES: u64 = 256;

/// Maximum byte size for an optional bundle `thumbnail.png`.
pub const MAX_THUMBNAIL_BYTES: u64 = 16 * 1024 * 1024;

/// Maximum compressed file size read from disk for a single bundle payload file.
pub const MAX_COMPRESSED_FILE_BYTES: u64 = 128 * 1024 * 1024;

const MAX_LEGACY_PROBE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LEGACY_MANIFEST_BYTES: u64 = 64 * 1024;

const RESERVED_ENTRY_NAMES: [&str; 9] = [
    "type_file",
    "rig",
    "animations",
    "meta",
    "studio",
    "config",
    "ref",
    "group-scene",
    "group-scenes",
];

/// Encodes `value` using MessagePack **named fields** (`rmp_serde::to_vec_named`) so
/// `#[serde(default)]` and schema evolution remain resilient to field additions/reordering.
pub fn encode_msgpack_named<T: Serialize>(value: &T) -> Result<Vec<u8>, IoError> {
    Ok(rmp_serde::to_vec_named(value)?)
}

/// Compresses `raw` bytes using Zstd at `level` (clamped to `1..=22`; `<= 0` selects default `3`).
pub fn compress_zstd(raw: &[u8], level: i32) -> Result<Vec<u8>, IoError> {
    let effective_level = if level <= 0 {
        DEFAULT_ZSTD_LEVEL
    } else {
        level.clamp(1, 22)
    };
    let compressed = zstd::stream::encode_all(Cursor::new(raw), effective_level)?;
    Ok(compressed)
}

/// Encodes `value` with named MessagePack and compresses the payload with Zstd.
pub fn encode_msgpack_zstd<T: Serialize>(value: &T, level: i32) -> Result<Vec<u8>, IoError> {
    let raw = encode_msgpack_named(value)?;
    compress_zstd(&raw, level)
}

/// Decompresses a Zstd stream while strictly enforcing a `max_bytes` upper bound against
/// decompression bombs.
pub fn decompress_zstd_bounded(compressed: &[u8], max_bytes: u64) -> Result<Vec<u8>, IoError> {
    let decoder = zstd::stream::read::Decoder::new(Cursor::new(compressed))?;
    let mut out = Vec::new();
    let read_len = decoder
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut out)?;
    if read_len as u64 > max_bytes {
        return Err(IoError::PayloadTooLarge(format!(
            "decompressed Zstd payload exceeds limit of {max_bytes} bytes"
        )));
    }
    Ok(out)
}

/// Decompresses a Zstd payload under `max_bytes` and decodes named MessagePack into `T`.
pub fn decode_msgpack_zstd<T: DeserializeOwned>(
    compressed: &[u8],
    max_bytes: u64,
) -> Result<T, IoError> {
    let raw = decompress_zstd_bounded(compressed, max_bytes)?;
    Ok(rmp_serde::from_slice(&raw)?)
}

/// Decompresses and decodes an item payload while enforcing `tessel-core`'s pixel and mesh-texture
/// decode budgets on the active worker thread.
pub fn decode_msgpack_zstd_with_budgets<T: DeserializeOwned>(
    compressed: &[u8],
    max_bytes: u64,
) -> Result<T, IoError> {
    let raw = decompress_zstd_bounded(compressed, max_bytes)?;
    let decoded = tessel_core::pixel::with_pixel_decode_budget(MAX_SCENE_DECODED_PIXELS, || {
        tessel_core::with_mesh_tex_decode_budget(MAX_SCENE_MESH_TEX_BYTES, || {
            rmp_serde::from_slice(&raw)
        })
    })?;
    Ok(decoded)
}

/// Deterministic 64-bit FNV-1a hash used for write-only-dirty change detection on serialized payloads.
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Reads a regular, non-symlink file from disk with a strict byte size upper bound.
pub fn read_regular_file_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, IoError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(IoError::InvalidBundleLayout(format!(
            "symlinks are forbidden inside modular bundles: '{}'",
            path.display()
        )));
    }
    if !meta.is_file() {
        return Err(IoError::InvalidBundleLayout(format!(
            "expected a regular file inside modular bundle: '{}'",
            path.display()
        )));
    }
    if meta.len() > max_bytes {
        return Err(IoError::PayloadTooLarge(format!(
            "file '{}' ({} bytes) exceeds limit of {max_bytes} bytes",
            path.display(),
            meta.len()
        )));
    }
    let file = fs::File::open(path)?;
    let opened_meta = file.metadata()?;
    if !opened_meta.is_file() {
        return Err(IoError::InvalidBundleLayout(format!(
            "expected a regular file inside modular bundle: '{}'",
            path.display()
        )));
    }
    let mut out = Vec::with_capacity(opened_meta.len().min(max_bytes) as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut out)?;
    if out.len() as u64 > max_bytes {
        return Err(IoError::PayloadTooLarge(format!(
            "file '{}' exceeds limit of {max_bytes} bytes",
            path.display()
        )));
    }
    Ok(out)
}

/// Verifies `path` is an existing regular non-symlink file on disk.
pub fn is_regular_non_symlink_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| !m.file_type().is_symlink() && m.is_file())
        .unwrap_or(false)
}

/// Verifies `dir` is a real directory (not a symlink) and rejects any symlink ancestors
/// between `bundle_root` and `dir`.
pub fn ensure_real_dir_inside_bundle(bundle_root: &Path, dir: &Path) -> Result<(), IoError> {
    let rel = dir.strip_prefix(bundle_root).map_err(|_| {
        IoError::InvalidBundleLayout(format!(
            "directory '{}' escapes bundle root '{}'",
            dir.display(),
            bundle_root.display()
        ))
    })?;
    let mut current = bundle_root.to_path_buf();
    if let Ok(meta) = fs::symlink_metadata(&current) {
        if meta.file_type().is_symlink() {
            return Err(IoError::InvalidBundleLayout(
                "bundle root cannot be a symlink".into(),
            ));
        }
        if !meta.is_dir() {
            return Err(IoError::InvalidBundleLayout(
                "bundle root path already exists as a non-directory file".into(),
            ));
        }
    } else {
        fs::create_dir_all(&current)?;
    }

    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                current.push(seg);
                if let Ok(meta) = fs::symlink_metadata(&current) {
                    if meta.file_type().is_symlink() {
                        return Err(IoError::InvalidBundleLayout(format!(
                            "symlink directory forbidden inside bundle: '{}'",
                            current.display()
                        )));
                    }
                    if !meta.is_dir() {
                        return Err(IoError::InvalidBundleLayout(format!(
                            "expected directory at '{}', found non-directory",
                            current.display()
                        )));
                    }
                } else {
                    fs::create_dir(&current)?;
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(IoError::InvalidBundleLayout(
                    "invalid path traversal component inside bundle".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Validates a single relative filename segment (no separators, traversal, control chars, or
/// reserved bundle directory/file names) and returns `parent_dir.join(file_name)`.
pub fn validate_single_entry_file(
    parent_dir: &Path,
    file_name: &str,
    allow_reserved: bool,
) -> Result<PathBuf, IoError> {
    if file_name.is_empty()
        || file_name == "."
        || file_name == ".."
        || file_name.trim() != file_name
        || file_name.starts_with('.')
        || file_name.len() > 128
        || file_name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
    {
        return Err(IoError::InvalidBundleLayout(format!(
            "invalid bundle entry filename '{file_name}'"
        )));
    }
    if !allow_reserved && RESERVED_ENTRY_NAMES.contains(&file_name) {
        return Err(IoError::InvalidBundleLayout(format!(
            "bundle item filename '{file_name}' collides with reserved bundle name"
        )));
    }
    let joined = parent_dir.join(file_name);
    if let Ok(meta) = fs::symlink_metadata(&joined) {
        if meta.file_type().is_symlink() {
            return Err(IoError::InvalidBundleLayout(format!(
                "symlink entry forbidden inside bundle: '{file_name}'"
            )));
        }
    }
    Ok(joined)
}

/// Converts an arbitrary user-facing node or clip name into a deterministic, portable POSIX
/// entry filename, avoiding reserved bundle names and deduplicating against `used`.
pub fn allocate_entry_filename(
    raw_name: &str,
    fallback_prefix: &str,
    unique_id: u64,
    used: &mut BTreeSet<String>,
) -> String {
    let mut slug = String::with_capacity(raw_name.len().min(64));
    let mut last_underscore = false;
    for ch in raw_name.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' {
            slug.push(ch.to_ascii_lowercase());
            last_underscore = false;
        } else if !last_underscore && !slug.is_empty() {
            slug.push('_');
            last_underscore = true;
        }
        if slug.len() >= 64 {
            break;
        }
    }
    while slug.ends_with('_') || slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty()
        || slug == "."
        || slug == ".."
        || RESERVED_ENTRY_NAMES.contains(&slug.as_str())
        || slug == "thumbnail.png"
    {
        slug = format!("{fallback_prefix}_{unique_id}");
    }
    if used.insert(slug.clone()) {
        return slug;
    }
    let mut candidate = format!("{slug}_{unique_id}");
    let mut suffix = 2u64;
    while !used.insert(candidate.clone()) {
        candidate = format!("{slug}_{unique_id}_{suffix}");
        suffix = suffix.saturating_add(1);
    }
    candidate
}

/// Reads and inspects a regular file once to determine whether it is a legacy v1/v2 `.tessel`
/// ZIP+JSON archive, returning both the detected schema version and the bounded file bytes to
/// avoid TOCTOU re-reads in callers such as `convert_legacy_tessel`.
pub(crate) fn read_legacy_zip_archive_bytes(
    path: &Path,
) -> Result<Option<(u32, Vec<u8>)>, IoError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(None);
    }
    if meta.len() < 4 || meta.len() > MAX_LEGACY_PROBE_BYTES {
        return Ok(None);
    }

    let mut bytes = Vec::with_capacity(meta.len() as usize);
    {
        let f = fs::File::open(path)?;
        f.take(MAX_LEGACY_PROBE_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)?;
    }
    if bytes.len() < 4 || bytes.len() as u64 > MAX_LEGACY_PROBE_BYTES {
        return Ok(None);
    }
    let header = &bytes[..4];
    let is_zip_magic =
        header == b"PK\x03\x04" || header == b"PK\x05\x06" || header == b"PK\x07\x08";
    if !is_zip_magic {
        return Ok(None);
    }

    let Ok(mut archive) = ZipArchive::new(Cursor::new(&bytes)) else {
        return Ok(None);
    };
    let Ok(manifest_entry) = archive.by_name("manifest.json") else {
        return Ok(None);
    };
    let mut manifest_buf = String::new();
    let Ok(read_len) = manifest_entry
        .take(MAX_LEGACY_MANIFEST_BYTES.saturating_add(1))
        .read_to_string(&mut manifest_buf)
    else {
        return Ok(None);
    };
    if read_len as u64 > MAX_LEGACY_MANIFEST_BYTES {
        return Ok(None);
    }
    let Ok(manifest) = serde_json::from_str::<ProjectManifest>(&manifest_buf) else {
        return Ok(None);
    };
    if manifest.format == PROJECT_FORMAT_ID && (1..=2).contains(&manifest.schema_version) {
        return Ok(Some((manifest.schema_version, bytes)));
    }
    Ok(None)
}

/// Inspects a regular file to determine whether it is a legacy v1/v2 `.tessel` ZIP+JSON archive.
/// Returns `Ok(Some(schema_version))` when a legacy `tessel-project` ZIP archive is detected.
pub fn detect_legacy_zip_archive(path: &Path) -> Result<Option<u32>, IoError> {
    Ok(read_legacy_zip_archive_bytes(path)?.map(|(version, _)| version))
}
