use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use tessel_core::voxel::CHUNK_SIZE;
use tessel_core::{
    AppMode, GroupPath, GroupTypeFile, NodeId, NodeKind, Palette, PaletteEntry, PaletteIndex,
    Rgba8, SceneState, Transform,
};
use zip::ZipArchive;

use crate::error::IoError;
use crate::project::decode_tessel_project;
use crate::write_file_bytes_atomic;

use super::codec::{read_legacy_zip_archive_bytes, DEFAULT_ZSTD_LEVEL, MAX_THUMBNAIL_BYTES};
use super::{save_modular_bundle, BundleKind, BundleSaveReport, SaveBundleOptions};

const MAX_THUMBNAIL_DIM: u32 = 4096;
const MAX_BACKUP_SEQUENCE: u32 = 10_000;
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Configuration for converting legacy v1/v2 `.tessel` (ZIP+JSON) files into modular v3 bundles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyConversionOptions {
    /// Automatically create a `.bak` copy of the legacy file before conversion (default `true`).
    pub create_backup: bool,
    /// Zstd compression level (`1..=22`; default `3`).
    pub zstd_level: i32,
    /// Optional explicit `GroupTypeFile` override when converting a single-medium `.tessel` file.
    pub asset_type_file: Option<GroupTypeFile>,
    /// Repair dangling `PaletteIndex` references and prune unused palette slots (default `true`).
    pub cleanup_palette: bool,
    /// When `true` (default), replaces the legacy regular file at `source_path` with the converted
    /// v3 bundle when `output_path` is omitted or matches `source_path` (after `.bak` is synced).
    pub replace_in_place: bool,
}

impl Default for LegacyConversionOptions {
    fn default() -> Self {
        Self {
            create_backup: true,
            zstd_level: DEFAULT_ZSTD_LEVEL,
            asset_type_file: None,
            cleanup_palette: true,
            replace_in_place: true,
        }
    }
}

/// Summary returned after converting a legacy v1/v2 `.tessel` archive into a modular v3 bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyConversionReport {
    pub source_path: PathBuf,
    pub output_path: PathBuf,
    pub backup_path: Option<PathBuf>,
    pub source_schema_version: u32,
    pub target_kind: BundleKind,
    pub assigned_groups: Vec<(GroupPath, GroupTypeFile)>,
    pub pruned_palette_entries: usize,
    pub repaired_palette_entries: usize,
    pub save_report: BundleSaveReport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MediumBucket {
    Pixel,
    Voxel,
    Poly,
}

impl MediumBucket {
    const fn main_segment(self) -> &'static str {
        match self {
            Self::Pixel => "pixel_assets",
            Self::Voxel => "voxel_assets",
            Self::Poly => "poly_assets",
        }
    }

    const fn child_segment(self) -> &'static str {
        match self {
            Self::Pixel => "pixel_items",
            Self::Voxel => "voxel_items",
            Self::Poly => "poly_items",
        }
    }

    const fn default_type_file(self) -> GroupTypeFile {
        match self {
            Self::Pixel => GroupTypeFile::Pixel,
            Self::Voxel => GroupTypeFile::Voxel,
            Self::Poly => GroupTypeFile::LowPoly,
        }
    }
}

fn is_valid_png_thumbnail(bytes: &[u8]) -> bool {
    if bytes.len() < 24 || !bytes.starts_with(&PNG_SIGNATURE) {
        return false;
    }
    if &bytes[12..16] != b"IHDR" {
        return false;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (1..=MAX_THUMBNAIL_DIM).contains(&width) && (1..=MAX_THUMBNAIL_DIM).contains(&height)
}

fn extract_legacy_thumbnail(zip_bytes: &[u8]) -> Option<Vec<u8>> {
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes)).ok()?;
    let entry = archive.by_name("thumbnail.png").ok()?;
    if entry.size() > MAX_THUMBNAIL_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    entry
        .take(MAX_THUMBNAIL_BYTES.saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_THUMBNAIL_BYTES || !is_valid_png_thumbnail(&buf) {
        return None;
    }
    Some(buf)
}

/// Returns `true` if `path` exists as any filesystem entry — including a dangling symlink —
/// so symlinked destinations are never silently treated as absent.
fn path_is_occupied(path: &Path) -> bool {
    !matches!(
        fs::symlink_metadata(path),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound
    )
}

fn allocate_backup_path(source_path: &Path) -> Result<PathBuf, IoError> {
    let base_os = source_path.as_os_str();
    let mut candidate = PathBuf::from({
        let mut s = base_os.to_os_string();
        s.push(".bak");
        s
    });
    if !path_is_occupied(&candidate) {
        return Ok(candidate);
    }
    for seq in 1..=MAX_BACKUP_SEQUENCE {
        let mut s = base_os.to_os_string();
        s.push(format!(".bak.{seq}"));
        candidate = PathBuf::from(s);
        if !path_is_occupied(&candidate) {
            return Ok(candidate);
        }
    }
    Err(IoError::InvalidBundleLayout(format!(
        "exhausted backup slots for '{}'",
        source_path.display()
    )))
}

fn allocate_in_place_staging_path(source_path: &Path) -> Result<PathBuf, IoError> {
    let base_os = source_path.as_os_str();
    let pid = std::process::id();
    for seq in 0..=MAX_BACKUP_SEQUENCE {
        let mut s = base_os.to_os_string();
        s.push(format!(".tessel_conv_tmp.{pid}.{seq}"));
        let candidate = PathBuf::from(s);
        if !path_is_occupied(&candidate) {
            return Ok(candidate);
        }
    }
    Err(IoError::InvalidBundleLayout(format!(
        "exhausted staging slots for '{}'",
        source_path.display()
    )))
}

fn collect_used_palette_indices(scene: &SceneState) -> BTreeSet<PaletteIndex> {
    let mut used = BTreeSet::new();
    used.insert(scene.active_color);

    for volume in scene.voxel_volumes.values() {
        for chunk in volume.chunks().values() {
            for y in 0..CHUNK_SIZE {
                for z in 0..CHUNK_SIZE {
                    for x in 0..CHUNK_SIZE {
                        if let Some(idx) = chunk.get(x, y, z) {
                            used.insert(idx);
                        }
                    }
                }
            }
        }
    }

    for canvas in scene.pixel_canvases.values() {
        for frame in &canvas.frames {
            for layer in &frame.layers {
                for px in layer.pixels().iter().flatten() {
                    used.insert(*px);
                }
            }
        }
    }

    for mesh in scene.lowpoly_meshes.values() {
        for face in &mesh.faces {
            used.insert(face.material);
        }
    }

    used
}

/// Repairs dangling palette references and prunes unreferenced palette entries so migrated v3
/// bundles start with a clean, self-consistent palette.
pub fn cleanup_legacy_palette(scene: &mut SceneState) -> (usize, usize) {
    let used = collect_used_palette_indices(scene);
    let defaults = Palette::studio_default();

    let mut repaired = 0usize;
    for &idx in &used {
        if scene.palette.get(idx).is_none() {
            let entry = defaults.get(idx).cloned().unwrap_or_else(|| {
                PaletteEntry::matte(
                    format!("Recovered #{}", idx.get()),
                    Rgba8::rgb(200, 200, 200),
                )
            });
            scene.palette.set(idx, entry);
            repaired = repaired.saturating_add(1);
        }
    }

    let stale_keys: Vec<PaletteIndex> = scene
        .palette
        .iter()
        .map(|(&idx, _)| idx)
        .filter(|idx| !used.contains(idx))
        .collect();
    let pruned = stale_keys.len();
    for idx in stale_keys {
        scene.palette.remove(idx);
    }

    if scene.palette.is_empty() {
        scene.palette = defaults;
    }

    (pruned, repaired)
}

fn compose_transform(parent: Transform, child: Transform) -> Transform {
    Transform {
        translation: parent.translation + parent.rotation * (parent.scale * child.translation),
        rotation: tessel_core::safe_quat_normalize(parent.rotation * child.rotation),
        scale: parent.scale * child.scale,
    }
}

fn detect_scene_mediums(scene: &SceneState) -> (bool, bool, bool) {
    let has_pixel = !scene.pixel_canvases.is_empty()
        || scene
            .nodes
            .values()
            .any(|n| n.kind == NodeKind::PixelCanvas);
    let has_voxel = !scene.voxel_volumes.is_empty()
        || scene
            .nodes
            .values()
            .any(|n| n.kind == NodeKind::VoxelVolume);
    let has_mesh = !scene.lowpoly_meshes.is_empty()
        || scene
            .nodes
            .values()
            .any(|n| n.kind == NodeKind::LowPolyMesh);
    (has_pixel, has_voxel, has_mesh)
}

fn resolve_single_asset_type(
    scene: &SceneState,
    has_pixel: bool,
    has_voxel: bool,
    has_mesh: bool,
    override_type: Option<GroupTypeFile>,
) -> GroupTypeFile {
    if let Some(tf) = override_type {
        return tf;
    }
    if has_pixel {
        return GroupTypeFile::Pixel;
    }
    if has_voxel {
        return GroupTypeFile::Voxel;
    }
    if has_mesh {
        return GroupTypeFile::LowPoly;
    }
    match scene.active_mode {
        AppMode::Pixel => GroupTypeFile::Pixel,
        AppMode::Voxel => GroupTypeFile::Voxel,
        AppMode::LowPoly | AppMode::Character => GroupTypeFile::LowPoly,
    }
}

fn node_hierarchy_depth(scene: &SceneState, start: NodeId) -> usize {
    let mut depth = 0usize;
    let mut cur = scene.nodes.get(&start).and_then(|n| n.parent);
    let mut visited = BTreeSet::from([start]);
    while let Some(pid) = cur {
        if !visited.insert(pid) {
            break;
        }
        depth = depth.saturating_add(1);
        cur = scene.nodes.get(&pid).and_then(|n| n.parent);
    }
    depth
}

fn compute_node_world_transform(scene: &SceneState, start: NodeId) -> Transform {
    let mut chain = Vec::new();
    let mut cur = Some(start);
    let mut visited = BTreeSet::new();
    while let Some(nid) = cur {
        if !visited.insert(nid) {
            break;
        }
        if let Some(node) = scene.nodes.get(&nid) {
            chain.push(node.transform);
            cur = node.parent;
        } else {
            break;
        }
    }
    let mut acc = Transform::default();
    for local in chain.into_iter().rev() {
        acc = compose_transform(acc, local);
    }
    acc
}

fn partition_mixed_scene_into_studio_groups(
    scene: &mut SceneState,
    has_voxel: bool,
    has_mesh: bool,
) -> Result<Vec<(GroupPath, GroupTypeFile)>, IoError> {
    // 1. Determine target medium bucket for every non-Group node.
    let rig_or_light_bucket = if has_mesh {
        MediumBucket::Poly
    } else if has_voxel {
        MediumBucket::Voxel
    } else {
        MediumBucket::Poly
    };

    let mut node_buckets: BTreeMap<NodeId, MediumBucket> = BTreeMap::new();
    for (&nid, node) in &scene.nodes {
        let bucket = match node.kind {
            NodeKind::PixelCanvas => Some(MediumBucket::Pixel),
            NodeKind::VoxelVolume => Some(MediumBucket::Voxel),
            NodeKind::LowPolyMesh => Some(MediumBucket::Poly),
            NodeKind::RigRoot | NodeKind::Light | NodeKind::Decal => Some(rig_or_light_bucket),
            NodeKind::Group => None,
        };
        if let Some(b) = bucket {
            node_buckets.insert(nid, b);
        }
    }

    // 2. Flatten Group nodes bottom-up (deepest descendants first) so nested Groups inherit
    //    their children's resolved medium buckets accurately regardless of NodeId ordering.
    let mut group_ids: Vec<(usize, NodeId)> = scene
        .nodes
        .iter()
        .filter(|&(_, n)| n.kind == NodeKind::Group)
        .map(|(&nid, _)| (node_hierarchy_depth(scene, nid), nid))
        .collect();
    group_ids.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    for (_, gid) in group_ids {
        let group_transform = scene.nodes.get(&gid).map(|n| n.transform);
        let group_parent = scene.nodes.get(&gid).and_then(|n| n.parent);

        let direct_children: Vec<NodeId> = scene
            .nodes
            .iter()
            .filter_map(|(&cid, c)| (c.parent == Some(gid)).then_some(cid))
            .collect();

        let child_buckets: BTreeSet<MediumBucket> = direct_children
            .iter()
            .filter_map(|cid| node_buckets.get(cid).copied())
            .collect();

        if child_buckets.len() == 1 {
            if let Some(&only_bucket) = child_buckets.iter().next() {
                node_buckets.insert(gid, only_bucket);
                continue;
            }
        }

        // Mixed or empty Group: bake its local transform into direct children and detach it.
        if let Some(gt) = group_transform {
            for cid in direct_children {
                if let Some(child) = scene.nodes.get_mut(&cid) {
                    child.transform = compose_transform(gt, child.transform);
                    child.parent = group_parent;
                }
            }
        }
        if child_buckets.is_empty() {
            node_buckets.insert(gid, rig_or_light_bucket);
        } else {
            scene.nodes.remove(&gid);
        }
    }

    // Ensure no remaining parent link crosses bucket boundaries. Precompute full world transforms
    // before detaching so multi-level chains (A -> B -> C) preserve ancestor transforms regardless
    // of NodeId ordering.
    let mut detachments: Vec<(NodeId, Transform)> = Vec::new();
    for (&nid, node) in &scene.nodes {
        let Some(pid) = node.parent else {
            continue;
        };
        let my_bucket = node_buckets.get(&nid).copied();
        let parent_bucket = node_buckets.get(&pid).copied();
        let parent_missing = !scene.nodes.contains_key(&pid);
        if parent_missing || my_bucket != parent_bucket {
            detachments.push((nid, compute_node_world_transform(scene, nid)));
        }
    }
    for (nid, world_t) in detachments {
        if let Some(node) = scene.nodes.get_mut(&nid) {
            node.transform = world_t;
            node.parent = None;
        }
    }

    // 3. Wrap each active medium bucket into strict 3-level `MainGroup -> ChildGroup -> Object`
    //    (`group-scenes/<medium>/<medium>_items`) using the core studio hierarchy helper.
    let mut members_by_bucket: BTreeMap<MediumBucket, BTreeSet<NodeId>> = BTreeMap::new();
    for (nid, bucket) in node_buckets {
        members_by_bucket.entry(bucket).or_default().insert(nid);
    }

    scene.render_refs.clear();
    let mut assigned = Vec::with_capacity(members_by_bucket.len());

    for (bucket, members) in members_by_bucket {
        let tf = bucket.default_type_file();
        let (_main_gp, child_gp, _main_id, _child_id) =
            tessel_core::wrap_nodes_into_studio_main_child(
                scene,
                bucket.main_segment(),
                bucket.main_segment(),
                bucket.child_segment(),
                bucket.child_segment(),
                tf,
                &members,
            )?;
        assigned.push((child_gp, tf));
    }

    Ok(assigned)
}

fn derive_mixed_studio_output_path(source_path: &Path) -> PathBuf {
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("converted");
    match source_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            parent.join(format!("{stem}.tesselstudio"))
        }
        _ => PathBuf::from(format!("{stem}.tesselstudio")),
    }
}

/// Converts a legacy v1/v2 `.tessel` (ZIP+JSON) archive into a modular v3 `.tessel` asset bundle
/// or splits mixed-medium legacy scenes into a `.tesselstudio` `group-scenes/` bundle.
///
/// Automatically creates a `.bak` backup before modifying or replacing the legacy file, repairs
/// dangling palette references, and prunes unused palette entries.
pub fn convert_legacy_tessel(
    source_path: &Path,
    output_path: Option<&Path>,
    options: &LegacyConversionOptions,
) -> Result<LegacyConversionReport, IoError> {
    let Some((source_schema_version, legacy_bytes)) = read_legacy_zip_archive_bytes(source_path)?
    else {
        return Err(IoError::InvalidFormat(format!(
            "'{}' is not a legacy v1/v2 .tessel (ZIP+JSON) archive",
            source_path.display()
        )));
    };

    let mut scene = decode_tessel_project(&legacy_bytes)?;
    let thumbnail_png = extract_legacy_thumbnail(&legacy_bytes);

    let (pruned_palette_entries, repaired_palette_entries) = if options.cleanup_palette {
        cleanup_legacy_palette(&mut scene)
    } else {
        (0, 0)
    };

    let (has_pixel, has_voxel, has_mesh) = detect_scene_mediums(&scene);
    let medium_count = usize::from(has_pixel) + usize::from(has_voxel) + usize::from(has_mesh);

    let (target_kind, effective_output, assigned_groups, asset_type_override) = if medium_count <= 1
    {
        let tf = resolve_single_asset_type(
            &scene,
            has_pixel,
            has_voxel,
            has_mesh,
            options.asset_type_file,
        );
        scene.render_refs.clear();
        let root_gp = GroupPath::single_asset_root();
        let out = output_path
            .map(PathBuf::from)
            .unwrap_or_else(|| source_path.to_path_buf());
        (BundleKind::Asset, out, vec![(root_gp, tf)], Some(tf))
    } else {
        let assigned = partition_mixed_scene_into_studio_groups(&mut scene, has_voxel, has_mesh)?;
        let out = output_path
            .map(PathBuf::from)
            .unwrap_or_else(|| derive_mixed_studio_output_path(source_path));
        (BundleKind::Studio, out, assigned, None)
    };

    // Guard against clobbering any existing filesystem entry (including dangling symlinks)
    // unless replacing the legacy source file itself.
    if effective_output != source_path && path_is_occupied(&effective_output) {
        return Err(IoError::InvalidBundleLayout(format!(
            "converter output path '{}' already exists",
            effective_output.display()
        )));
    }

    let backup_path = if options.create_backup {
        let bak = allocate_backup_path(source_path)?;
        write_file_bytes_atomic(&bak, &legacy_bytes)?;
        Some(bak)
    } else {
        None
    };

    let mut save_opts = SaveBundleOptions {
        zstd_level: options.zstd_level,
        trust_dirty_flags: false,
        asset_type_file: asset_type_override,
        thumbnail_png,
    };
    if target_kind == BundleKind::Studio {
        save_opts.asset_type_file = None;
    }

    let same_path = effective_output == source_path;
    let auto_split_in_place = target_kind == BundleKind::Studio && output_path.is_none();

    let save_report = if options.replace_in_place && same_path {
        // Stage the new directory bundle alongside `source_path` and only remove the legacy
        // regular file after the v3 bundle commit has succeeded completely.
        let staging_dir = allocate_in_place_staging_path(source_path)?;
        let report = match save_modular_bundle(&staging_dir, target_kind, &scene, &save_opts) {
            Ok(report) => report,
            Err(err) => {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(err);
            }
        };
        if let Err(err) = fs::remove_file(source_path) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(err.into());
        }
        if let Err(err) = fs::rename(&staging_dir, &effective_output) {
            let _ = write_file_bytes_atomic(source_path, &legacy_bytes);
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(err.into());
        }
        report
    } else {
        let report = save_modular_bundle(&effective_output, target_kind, &scene, &save_opts)?;
        if options.replace_in_place && auto_split_in_place && source_path.is_file() {
            fs::remove_file(source_path)?;
        }
        report
    };

    Ok(LegacyConversionReport {
        source_path: source_path.to_path_buf(),
        output_path: effective_output,
        backup_path,
        source_schema_version,
        target_kind,
        assigned_groups,
        pruned_palette_entries,
        repaired_palette_entries,
        save_report,
    })
}
