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

/// Validates and resolves `target_path` inside `root_dir`, canonicalizing `root_dir` and the
/// deepest existing ancestor to block `..` directory traversal and symlink escapes.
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
    if target_path.contains('\0') || target_path.contains('\\') {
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
    let rel_path = if candidate.is_absolute() {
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

    let joined = canon_root.join(&rel_path);

    // Walk up to the deepest existing path component (or symlink itself) and verify its
    // canonical target remains strictly inside `canon_root`.
    let mut probe = joined.as_path();
    loop {
        if probe.exists() || probe.symlink_metadata().is_ok() {
            let canon_probe = fs::canonicalize(probe).map_err(|_| {
                IoError::WorkspaceAccessDenied("symlink target outside workspace directory".into())
            })?;
            if !canon_probe.starts_with(&canon_root) {
                tracing::warn!(
                    target_path,
                    "Blocked workspace path escaping root directory via symlink"
                );
                return Err(IoError::WorkspaceAccessDenied(
                    "symlink escapes workspace directory".into(),
                ));
            }
            break;
        }
        let Some(parent) = probe.parent() else {
            break;
        };
        if parent == canon_root || parent.as_os_str().is_empty() {
            break;
        }
        probe = parent;
    }

    Ok(joined)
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
}
