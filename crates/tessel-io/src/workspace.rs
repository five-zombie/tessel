use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::IoError;

/// Maximum number of active MCP workspaces permitted in GUI settings (`W3a`).
pub const MAX_ACTIVE_WORKSPACES: usize = 3;

/// User-authorized folder entry persisted in `settings.json` for sandboxed MCP workspaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceEntry {
    pub id: String,
    pub name: String,
    pub root_dir: PathBuf,
}

/// Metadata for a single file or directory returned by `list_workspace_files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceFileEntry {
    pub path: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

/// Hard upper bound on entries returned by `list_workspace_files` to keep responses bounded.
pub const MAX_WORKSPACE_LIST_ENTRIES: usize = 1000;
const MAX_WORKSPACE_LIST_DEPTH: usize = 8;

pub(crate) fn sanitize_log_path(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).take(128).collect()
}

/// Validates and resolves `target_path` inside `root_dir`, canonicalizing `root_dir` and checking
/// every existing path component via `symlink_metadata` to block `..` traversal, control characters,
/// and all symlink escapes (including external, dangling, and intermediate symlinks).
///
/// Supports both directory paths (including `"."` for workspace root) and file paths for
/// creating subdirectories, saving/exporting files, and moving files inside `root_dir`.
pub fn resolve_workspace_path(root_dir: &Path, target_path: &str) -> Result<PathBuf, IoError> {
    let trimmed = target_path.trim();
    if trimmed.is_empty() {
        return Err(IoError::WorkspaceAccessDenied(
            "empty workspace path".into(),
        ));
    }
    if target_path.chars().any(char::is_control) || target_path.contains('\\') {
        return Err(IoError::WorkspaceAccessDenied(
            "workspace path contains forbidden control or separator character".into(),
        ));
    }

    let canon_root = fs::canonicalize(root_dir).map_err(|_| {
        IoError::WorkspaceAccessDenied("workspace root directory cannot be canonicalized".into())
    })?;

    if trimmed == "." {
        return Ok(canon_root);
    }

    let candidate = Path::new(trimmed);
    let raw_rel = if candidate.is_absolute() {
        for comp in candidate.components() {
            if matches!(comp, Component::ParentDir) {
                return Err(IoError::WorkspaceAccessDenied(
                    "directory traversal is forbidden".into(),
                ));
            }
        }
        let rel = candidate
            .strip_prefix(root_dir)
            .ok()
            .or_else(|| candidate.strip_prefix(&canon_root).ok());
        let Some(rel_inside) = rel else {
            return Err(IoError::WorkspaceAccessDenied(
                "absolute paths outside workspace root are not allowed".into(),
            ));
        };
        rel_inside.to_path_buf()
    } else {
        for comp in candidate.components() {
            if matches!(
                comp,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            ) {
                return Err(IoError::WorkspaceAccessDenied(
                    "directory traversal is forbidden".into(),
                ));
            }
        }
        candidate.to_path_buf()
    };

    // Normalize relative components (stripping `.`) so joined paths compare cleanly to `canon_root`.
    let mut normalized_rel = PathBuf::new();
    for comp in raw_rel.components() {
        match comp {
            Component::Normal(seg) => normalized_rel.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(IoError::WorkspaceAccessDenied(
                    "directory traversal is forbidden".into(),
                ));
            }
        }
    }

    if normalized_rel.as_os_str().is_empty() {
        return Ok(canon_root);
    }

    // Incrementally walk every component from `canon_root` and block any symlink component
    // (external, dangling, or intermediate) as well as any canonical target escaping `canon_root`.
    let mut cursor = canon_root.clone();
    for comp in normalized_rel.components() {
        if let Component::Normal(seg) = comp {
            cursor.push(seg);
            if let Ok(meta) = fs::symlink_metadata(&cursor) {
                if meta.file_type().is_symlink() {
                    let safe_path = sanitize_log_path(target_path);
                    tracing::warn!(
                        target_path = %safe_path,
                        "Blocked workspace path traversing a symlink"
                    );
                    return Err(IoError::WorkspaceAccessDenied(
                        "symlink traversal inside workspace is not allowed".into(),
                    ));
                }
                let canon_step = fs::canonicalize(&cursor).map_err(|_| {
                    IoError::WorkspaceAccessDenied(
                        "workspace path component cannot be canonicalized".into(),
                    )
                })?;
                if !canon_step.starts_with(&canon_root) {
                    let safe_path = sanitize_log_path(target_path);
                    tracing::warn!(
                        target_path = %safe_path,
                        "Blocked workspace path escaping root directory"
                    );
                    return Err(IoError::WorkspaceAccessDenied(
                        "path escapes workspace directory".into(),
                    ));
                }
            }
        }
    }

    Ok(cursor)
}

/// Resolves a file target path strictly inside `root_dir`, rejecting empty strings, control chars,
/// trailing slashes, root-directory targets, and symlink escapes.
///
/// Maps containment denials to `IoError::WorkspaceAccessDenied` when `is_workspace` is `true`,
/// and `IoError::ExportPathDenied` when `is_workspace` is `false`.
pub fn resolve_sandbox_file_path(
    root_dir: &Path,
    filename: &str,
    is_workspace: bool,
) -> Result<PathBuf, IoError> {
    let trimmed = filename.trim();
    if trimmed.ends_with('/') {
        let msg = "target file path must not end with '/'".to_string();
        return Err(if is_workspace {
            IoError::WorkspaceAccessDenied(msg)
        } else {
            IoError::ExportPathDenied(msg)
        });
    }
    if is_workspace {
        let resolved = resolve_workspace_path(root_dir, trimmed)?;
        let canon_root = fs::canonicalize(root_dir).map_err(|_| {
            IoError::WorkspaceAccessDenied(
                "workspace root directory cannot be canonicalized".into(),
            )
        })?;
        if resolved == canon_root {
            return Err(IoError::WorkspaceAccessDenied(
                "target path must be a file inside the workspace directory".into(),
            ));
        }
        Ok(resolved)
    } else {
        crate::resolve_safe_export_path(root_dir, trimmed)
    }
}

/// Creates a subdirectory inside `root_dir`, enforcing canonical containment before and after creation.
pub fn create_workspace_dir(root_dir: &Path, target_path: &str) -> Result<PathBuf, IoError> {
    let canon_root = fs::canonicalize(root_dir).map_err(|_| {
        IoError::WorkspaceAccessDenied("workspace root directory cannot be canonicalized".into())
    })?;
    let resolved = resolve_workspace_path(&canon_root, target_path)?;
    if resolved == canon_root {
        return Err(IoError::WorkspaceAccessDenied(
            "cannot create directory at workspace root itself; provide a subdirectory path".into(),
        ));
    }
    if let Ok(meta) = fs::symlink_metadata(&resolved) {
        if meta.file_type().is_symlink() {
            return Err(IoError::WorkspaceAccessDenied(
                "cannot create directory over a symlink".into(),
            ));
        }
        if !meta.is_dir() {
            return Err(IoError::InvalidFormat(
                "target path already exists and is not a directory".into(),
            ));
        }
    }
    fs::create_dir_all(&resolved)?;
    let canon_created = fs::canonicalize(&resolved).map_err(|_| {
        IoError::WorkspaceAccessDenied("created directory cannot be canonicalized".into())
    })?;
    if !canon_created.starts_with(&canon_root) {
        return Err(IoError::WorkspaceAccessDenied(
            "created directory escapes workspace root".into(),
        ));
    }
    Ok(canon_created)
}

/// Moves/renames a file or directory strictly within `root_dir`, blocking symlink escapes and root moves.
pub fn move_workspace_file(
    root_dir: &Path,
    from_path: &str,
    to_path: &str,
    overwrite: bool,
) -> Result<(PathBuf, PathBuf), IoError> {
    let canon_root = fs::canonicalize(root_dir).map_err(|_| {
        IoError::WorkspaceAccessDenied("workspace root directory cannot be canonicalized".into())
    })?;
    let src = resolve_workspace_path(&canon_root, from_path)?;
    let dst = resolve_workspace_path(&canon_root, to_path)?;

    if src == canon_root || dst == canon_root {
        return Err(IoError::WorkspaceAccessDenied(
            "cannot move workspace root directory".into(),
        ));
    }
    if src == dst {
        return Err(IoError::InvalidFormat(
            "source and destination paths are identical".into(),
        ));
    }
    let src_meta = fs::symlink_metadata(&src)
        .map_err(|_| IoError::InvalidFormat(format!("source path '{from_path}' does not exist")))?;
    if src_meta.file_type().is_symlink() {
        return Err(IoError::WorkspaceAccessDenied(
            "moving symlinks inside workspace is not allowed".into(),
        ));
    }
    let canon_src = fs::canonicalize(&src).map_err(|_| {
        IoError::WorkspaceAccessDenied("source path cannot be canonicalized".into())
    })?;
    if !canon_src.starts_with(&canon_root) {
        return Err(IoError::WorkspaceAccessDenied(
            "source path escapes workspace root".into(),
        ));
    }

    if src_meta.is_dir() && dst.starts_with(&canon_src) {
        return Err(IoError::InvalidFormat(
            "cannot move a directory into itself".into(),
        ));
    }

    if let Ok(dst_meta) = fs::symlink_metadata(&dst) {
        if dst_meta.file_type().is_symlink() {
            return Err(IoError::WorkspaceAccessDenied(
                "cannot overwrite symlink target".into(),
            ));
        }
        if !overwrite {
            return Err(IoError::InvalidFormat(format!(
                "destination path '{to_path}' already exists (pass overwrite=true to replace)"
            )));
        }
        if dst_meta.is_dir() {
            return Err(IoError::InvalidFormat(
                "cannot overwrite an existing directory".into(),
            ));
        }
        if src_meta.is_dir() && !dst_meta.is_dir() {
            return Err(IoError::InvalidFormat(
                "cannot overwrite a file with a directory".into(),
            ));
        }
    }

    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
        let canon_parent = fs::canonicalize(parent).map_err(|_| {
            IoError::WorkspaceAccessDenied("destination parent cannot be canonicalized".into())
        })?;
        if !canon_parent.starts_with(&canon_root) {
            return Err(IoError::WorkspaceAccessDenied(
                "destination directory escapes workspace root".into(),
            ));
        }
    }

    fs::rename(&canon_src, &dst)?;
    let canon_dst = fs::canonicalize(&dst).unwrap_or(dst);
    Ok((canon_src, canon_dst))
}

/// Lists files and subdirectories inside `root_dir/target_path` deterministically without following symlinks.
pub fn list_workspace_files(
    root_dir: &Path,
    target_path: &str,
    recursive: bool,
    max_entries: usize,
) -> Result<(Vec<WorkspaceFileEntry>, bool), IoError> {
    let canon_root = fs::canonicalize(root_dir).map_err(|_| {
        IoError::WorkspaceAccessDenied("workspace root directory cannot be canonicalized".into())
    })?;
    let dir = resolve_workspace_path(&canon_root, target_path)?;
    let meta = fs::symlink_metadata(&dir)
        .map_err(|_| IoError::InvalidFormat(format!("directory '{target_path}' does not exist")))?;
    if meta.file_type().is_symlink() {
        return Err(IoError::WorkspaceAccessDenied(
            "cannot list through a symlink".into(),
        ));
    }
    if !meta.is_dir() {
        return Err(IoError::InvalidFormat(format!(
            "path '{target_path}' is not a directory"
        )));
    }
    let canon_dir = fs::canonicalize(&dir).map_err(|_| {
        IoError::WorkspaceAccessDenied("target directory cannot be canonicalized".into())
    })?;
    if !canon_dir.starts_with(&canon_root) {
        return Err(IoError::WorkspaceAccessDenied(
            "directory escapes workspace root".into(),
        ));
    }

    let limit = max_entries.clamp(1, MAX_WORKSPACE_LIST_ENTRIES);
    let mut entries = Vec::new();
    let mut truncated = false;
    collect_workspace_entries(
        &canon_root,
        &canon_dir,
        recursive,
        0,
        limit,
        &mut entries,
        &mut truncated,
    )?;
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((entries, truncated))
}

fn collect_workspace_entries(
    canon_root: &Path,
    dir: &Path,
    recursive: bool,
    depth: usize,
    limit: usize,
    out: &mut Vec<WorkspaceFileEntry>,
    truncated: &mut bool,
) -> Result<(), IoError> {
    let mut child_paths: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        child_paths.push(entry.path());
    }
    child_paths.sort();

    for path in child_paths {
        if out.len() >= limit {
            *truncated = true;
            return Ok(());
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        // Never follow or expose symlinks during directory listing.
        if meta.file_type().is_symlink() {
            continue;
        }
        let Ok(rel) = path.strip_prefix(canon_root) else {
            continue;
        };
        let rel_str = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => s.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if rel_str.is_empty() {
            continue;
        }
        if meta.is_dir() {
            out.push(WorkspaceFileEntry {
                path: rel_str,
                kind: "dir".into(),
                size_bytes: None,
            });
            if recursive && depth < MAX_WORKSPACE_LIST_DEPTH {
                collect_workspace_entries(
                    canon_root,
                    &path,
                    recursive,
                    depth + 1,
                    limit,
                    out,
                    truncated,
                )?;
            }
        } else if meta.is_file() {
            out.push(WorkspaceFileEntry {
                path: rel_str,
                kind: "file".into(),
                size_bytes: Some(meta.len()),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tessel_ws_test_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn workspace_entry_serde_roundtrip() {
        let entry = WorkspaceEntry {
            id: "ws_abc123".into(),
            name: "assets".into(),
            root_dir: PathBuf::from("/tmp/assets"),
        };
        let json = serde_json::to_string(&entry).unwrap();
        let decoded: WorkspaceEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(entry, decoded);
    }

    #[test]
    fn resolves_valid_relative_and_nested_paths() {
        let root = temp_dir("valid");
        let canon_root = fs::canonicalize(&root).unwrap();

        let root_dot = resolve_workspace_path(&root, ".").unwrap();
        assert_eq!(root_dot, canon_root);

        let sub_dir = resolve_workspace_path(&root, "props/crates").unwrap();
        assert_eq!(sub_dir, canon_root.join("props/crates"));

        // Simulate mkdir + file move inside workspace
        fs::create_dir_all(&sub_dir).unwrap();
        let src = resolve_workspace_path(&root, "crate.glb").unwrap();
        fs::write(&src, b"glb").unwrap();
        let dst = resolve_workspace_path(&root, "props/crates/crate.glb").unwrap();
        fs::rename(&src, &dst).unwrap();
        assert!(dst.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_traversal_and_outside_paths() {
        let root = temp_dir("traversal");
        assert!(matches!(
            resolve_workspace_path(&root, "../secret.txt"),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            resolve_workspace_path(&root, "a/../../secret.txt"),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            resolve_workspace_path(&root, "/etc/passwd"),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            resolve_workspace_path(&root, "sub\\file.glb"),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            resolve_workspace_path(&root, ""),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape() {
        let root = temp_dir("symlink_root");
        let outside = temp_dir("symlink_outside");
        let link = root.join("escape");
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        assert!(matches!(
            resolve_workspace_path(&root, "escape/payload.glb"),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            resolve_workspace_path(&root, "escape"),
            Err(IoError::WorkspaceAccessDenied(_))
        ));

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn organize_ops_mkdir_move_list_and_root_guards() {
        let root = temp_dir("organize");
        let created = create_workspace_dir(&root, "props/crates").unwrap();
        assert!(created.is_dir());

        // Root itself cannot be recreated or moved (including normalized `./.`)
        assert!(matches!(
            create_workspace_dir(&root, "."),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            create_workspace_dir(&root, "./."),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            create_workspace_dir(&root, "../escape_dir"),
            Err(IoError::WorkspaceAccessDenied(_))
        ));

        let file_a = resolve_workspace_path(&root, "barrel.glb").unwrap();
        fs::write(&file_a, b"barrel-bytes").unwrap();
        let file_b = resolve_workspace_path(&root, "props/crates/existing.glb").unwrap();
        fs::write(&file_b, b"existing").unwrap();

        // Non-overwrite move into existing target must fail
        assert!(
            move_workspace_file(&root, "barrel.glb", "props/crates/existing.glb", false).is_err()
        );

        // Move into nested dir succeeds
        let (_, dst) =
            move_workspace_file(&root, "barrel.glb", "props/crates/barrel.glb", false).unwrap();
        assert!(dst.exists());
        assert!(!file_a.exists());

        // Moving workspace root or escaping root must be denied
        assert!(matches!(
            move_workspace_file(&root, ".", "sub", false),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            move_workspace_file(&root, "props/crates/barrel.glb", "../stolen.glb", false),
            Err(IoError::WorkspaceAccessDenied(_))
        ));

        // Deterministic sorted listing (flat + recursive)
        let (flat, trunc_flat) = list_workspace_files(&root, ".", false, 100).unwrap();
        assert!(!trunc_flat);
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].path, "props");
        assert_eq!(flat[0].kind, "dir");

        let (rec, trunc_rec) = list_workspace_files(&root, ".", true, 100).unwrap();
        assert!(!trunc_rec);
        let paths: Vec<&str> = rec.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "props",
                "props/crates",
                "props/crates/barrel.glb",
                "props/crates/existing.glb"
            ]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn organize_ops_block_symlinks_and_dangling_escapes() {
        let root = temp_dir("org_symlink_root");
        let outside = temp_dir("org_symlink_outside");
        fs::write(outside.join("secret.txt"), b"secret").unwrap();

        std::os::unix::fs::symlink(&outside, root.join("link_dir")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link_file")).unwrap();
        std::os::unix::fs::symlink(outside.join("missing.glb"), root.join("dangling")).unwrap();

        assert!(matches!(
            create_workspace_dir(&root, "link_dir/sub"),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            move_workspace_file(&root, "link_file", "copied.txt", false),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            resolve_workspace_path(&root, "dangling"),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            list_workspace_files(&root, "link_dir", true, 100),
            Err(IoError::WorkspaceAccessDenied(_))
        ));

        // Root listing skips symlinks completely so outside targets are never exposed
        let (entries, _) = list_workspace_files(&root, ".", true, 100).unwrap();
        assert!(entries.is_empty());

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn move_and_sandbox_audit_regressions() {
        let root = temp_dir("audit_reg");
        create_workspace_dir(&root, "dir_a/sub").unwrap();
        create_workspace_dir(&root, "dir_b").unwrap();
        fs::write(root.join("dir_a/item.txt"), b"hello").unwrap();
        fs::write(root.join("plain.txt"), b"plain").unwrap();

        // F-07: cannot move directory into itself or overwrite file/directory
        assert!(move_workspace_file(&root, "dir_a", "dir_a/sub/nested", true).is_err());
        assert!(move_workspace_file(&root, "dir_a", "plain.txt", true).is_err());
        assert!(move_workspace_file(&root, "dir_a", "dir_b", true).is_err());
        assert!(root.join("dir_a/item.txt").exists());

        // API-03: control characters rejected in workspace & sandbox paths
        assert!(matches!(
            resolve_workspace_path(&root, "bad\nname.glb"),
            Err(IoError::WorkspaceAccessDenied(_))
        ));
        assert!(matches!(
            resolve_sandbox_file_path(&root, "bad\rname.glb", true),
            Err(IoError::WorkspaceAccessDenied(_))
        ));

        // SEC-02 & SEC-03: symlink dest rejected on atomic write; symlinked prefabs dir rejected
        #[cfg(unix)]
        {
            let outside = temp_dir("audit_reg_outside");
            fs::write(outside.join("victim.txt"), b"keep").unwrap();
            let link = root.join("victim_link.txt");
            std::os::unix::fs::symlink(outside.join("victim.txt"), &link).unwrap();
            assert!(crate::write_sandbox_bytes_atomic(&root, &link, b"pwned", true).is_err());
            assert_eq!(fs::read(outside.join("victim.txt")).unwrap(), b"keep");

            let prefabs_link = root.join("prefabs_link");
            std::os::unix::fs::symlink(&outside, &prefabs_link).unwrap();
            assert!(crate::list_prefabs_in_dir(&prefabs_link).is_err());

            let _ = fs::remove_dir_all(&outside);
        }

        let _ = fs::remove_dir_all(&root);
    }
}
