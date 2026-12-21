use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tessel_io::{
    create_workspace_dir, list_workspace_files, move_workspace_file, resolve_workspace_path,
    IoError, WorkspaceEntry, MAX_WORKSPACE_LIST_ENTRIES,
};

use crate::error::AiError;

/// Canonical HTTP header name for passing an opaque workspace ID on Live HTTP `/mcp`.
pub const WORKSPACE_ID_HEADER: &str = "X-Tessel-Workspace-Id";

const MAX_WORKSPACE_ID_LEN: usize = 128;

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn validate_workspace_id_token(raw: &str, source: &str) -> Result<String, AiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AiError::InvalidArguments(format!(
            "{source} must not be empty"
        )));
    }
    if trimmed.len() > MAX_WORKSPACE_ID_LEN || trimmed.chars().any(char::is_control) {
        return Err(AiError::InvalidArguments(format!(
            "{source} contains invalid characters or exceeds {MAX_WORKSPACE_ID_LEN} bytes"
        )));
    }
    Ok(trimmed.to_string())
}

fn parse_optional_ws_id_value(
    val: Option<&Value>,
    source: &str,
) -> Result<Option<String>, AiError> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => validate_workspace_id_token(s, source).map(Some),
        Some(_) => Err(AiError::InvalidArguments(format!(
            "{source} must be a string"
        ))),
    }
}

/// Extracts optional `workspace_id` from JSON-RPC `params.workspace_id` and/or
/// `params.arguments.workspace_id`. Rejects conflicting values with [`AiError::WorkspaceMismatch`].
pub fn extract_body_workspace_id(request: &Value) -> Result<Option<String>, AiError> {
    let params = request.get("params");
    let top_ws = parse_optional_ws_id_value(
        params.and_then(|p| p.get("workspace_id")),
        "'params.workspace_id'",
    )?;
    let arg_ws = parse_optional_ws_id_value(
        params
            .and_then(|p| p.get("arguments"))
            .and_then(|a| a.get("workspace_id")),
        "'workspace_id'",
    )?;
    match (top_ws, arg_ws) {
        (Some(a), Some(b)) => {
            if !constant_time_eq(a.as_bytes(), b.as_bytes()) {
                return Err(AiError::WorkspaceMismatch);
            }
            Ok(Some(a))
        }
        (Some(a), None) => Ok(Some(a)),
        (None, Some(b)) => Ok(Some(b)),
        (None, None) => Ok(None),
    }
}

/// Resolves the effective authorized [`WorkspaceEntry`] from optional HTTP header
/// `X-Tessel-Workspace-Id` and optional body `workspace_id`.
///
/// - Neither supplied -> `Ok(None)` (default mode; `allowed_export_dir` stays intact).
/// - Both supplied and mismatch -> `Err(AiError::WorkspaceMismatch)`.
/// - Unknown ID -> `Err(AiError::WorkspaceNotFound)`.
pub fn resolve_workspace<'a>(
    header_ws_id: Option<&str>,
    body_ws_id: Option<&str>,
    workspaces: &'a [WorkspaceEntry],
) -> Result<Option<&'a WorkspaceEntry>, AiError> {
    let header_norm = match header_ws_id {
        Some(raw) => Some(validate_workspace_id_token(raw, WORKSPACE_ID_HEADER)?),
        None => None,
    };
    let body_norm = match body_ws_id {
        Some(raw) => Some(validate_workspace_id_token(raw, "'workspace_id'")?),
        None => None,
    };

    let effective_id = match (header_norm, body_norm) {
        (Some(h), Some(b)) => {
            if !constant_time_eq(h.as_bytes(), b.as_bytes()) {
                return Err(AiError::WorkspaceMismatch);
            }
            Some(h)
        }
        (Some(h), None) => Some(h),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    let Some(id) = effective_id else {
        return Ok(None);
    };

    // Constant-time scan across all registered workspaces (Blind ID: never list or leak others).
    let mut matched: Option<&'a WorkspaceEntry> = None;
    for entry in workspaces {
        if constant_time_eq(entry.id.as_bytes(), id.as_bytes()) {
            matched = Some(entry);
        }
    }
    matched.ok_or(AiError::WorkspaceNotFound).map(Some)
}

/// Resolves and validates a `.tessel` file path strictly inside `ws.root_dir` for `workspace_load_to_gui`.
pub fn validate_workspace_load_path(
    ws: &WorkspaceEntry,
    raw_path: &str,
) -> Result<PathBuf, AiError> {
    let resolved = resolve_workspace_path(&ws.root_dir, raw_path)?;
    let canon_root = std::fs::canonicalize(&ws.root_dir).map_err(|_| {
        IoError::WorkspaceAccessDenied("workspace root directory cannot be canonicalized".into())
    })?;
    if resolved == canon_root {
        return Err(IoError::WorkspaceAccessDenied(
            "path must reference a .tessel file inside the workspace".into(),
        )
        .into());
    }
    let ext_ok = resolved
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("tessel"));
    if !ext_ok {
        return Err(AiError::InvalidArguments(
            "'path' must be a .tessel project file inside the workspace".into(),
        ));
    }
    let meta = std::fs::symlink_metadata(&resolved).map_err(|_| {
        AiError::InvalidArguments(format!("project file '{raw_path}' not found in workspace"))
    })?;
    if meta.file_type().is_symlink() {
        return Err(IoError::WorkspaceAccessDenied(
            "loading .tessel files through symlinks is not allowed".into(),
        )
        .into());
    }
    if !meta.is_file() {
        return Err(AiError::InvalidArguments(format!(
            "path '{raw_path}' is not a regular file"
        )));
    }
    let canon_file = std::fs::canonicalize(&resolved).map_err(|_| {
        IoError::WorkspaceAccessDenied("target .tessel file cannot be canonicalized".into())
    })?;
    if !canon_file.starts_with(&canon_root) {
        return Err(IoError::WorkspaceAccessDenied(
            "target .tessel file escapes workspace directory".into(),
        )
        .into());
    }
    Ok(canon_file)
}

/// Returns a clean workspace-relative slash path (`"."` when pointing at workspace root),
/// avoiding host filesystem path disclosure (`SEC-05`).
pub fn rel_display(root_dir: &Path, target: &Path) -> String {
    let canon_root = std::fs::canonicalize(root_dir).unwrap_or_else(|_| root_dir.to_path_buf());
    let canon_target = std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    let rel = canon_target
        .strip_prefix(&canon_root)
        .or_else(|_| target.strip_prefix(root_dir))
        .unwrap_or(target);
    let joined = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    if joined.is_empty() {
        ".".into()
    } else {
        joined
    }
}

/// Executes workspace-scoped MCP tools (`workspace_verify`, `workspace_mkdir`,
/// `workspace_move_file`, `workspace_list_files`, and headless validation for `workspace_load_to_gui`).
///
/// **Blind ID invariant**: there is intentionally NO `workspace_list` tool, and raw
/// `workspace_id` capability tokens are never echoed back in responses (`SEC-04`).
pub fn execute_workspace_tool(
    name: &str,
    args: &Value,
    active_workspace: Option<&WorkspaceEntry>,
) -> Result<Value, AiError> {
    if !matches!(
        name,
        "workspace_verify"
            | "workspace_mkdir"
            | "workspace_move_file"
            | "workspace_list_files"
            | "workspace_load_to_gui"
    ) {
        return Err(AiError::UnknownTool(name.to_string()));
    }
    let ws = active_workspace.ok_or(AiError::WorkspaceRequired)?;

    match name {
        "workspace_verify" => Ok(json!({
            "ok": true,
            "valid": true,
            "name": ws.name
        })),
        "workspace_mkdir" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing string 'path'".into()))?;
            let created = create_workspace_dir(&ws.root_dir, path)?;
            let rel = rel_display(&ws.root_dir, &created);
            tracing::info!(
                action = "workspace_mkdir",
                workspace_name = %ws.name,
                rel_path = %rel,
                outcome = "ok",
                "MCP workspace directory created"
            );
            Ok(json!({
                "ok": true,
                "workspace_name": ws.name,
                "path": rel
            }))
        }
        "workspace_move_file" => {
            let from = args
                .get("from")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing string 'from'".into()))?;
            let to = args
                .get("to")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing string 'to'".into()))?;
            let overwrite = match args.get("overwrite") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'overwrite' must be a boolean".into(),
                    ));
                }
            };
            let (src, dst) = move_workspace_file(&ws.root_dir, from, to, overwrite)?;
            let rel_from = rel_display(&ws.root_dir, &src);
            let rel_to = rel_display(&ws.root_dir, &dst);
            tracing::info!(
                action = "workspace_move_file",
                workspace_name = %ws.name,
                from = %rel_from,
                to = %rel_to,
                outcome = "ok",
                "MCP workspace file moved"
            );
            Ok(json!({
                "ok": true,
                "workspace_name": ws.name,
                "from": rel_from,
                "to": rel_to
            }))
        }
        "workspace_list_files" => {
            let path = match args.get("path") {
                None | Some(Value::Null) => ".",
                Some(Value::String(s)) => s.as_str(),
                Some(_) => {
                    return Err(AiError::InvalidArguments("'path' must be a string".into()));
                }
            };
            let recursive = match args.get("recursive") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'recursive' must be a boolean".into(),
                    ));
                }
            };
            let max_entries = match args.get("max_entries") {
                None | Some(Value::Null) => MAX_WORKSPACE_LIST_ENTRIES,
                Some(v) => {
                    let n = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'max_entries' must be an integer 1..={MAX_WORKSPACE_LIST_ENTRIES}"
                        ))
                    })?;
                    if n == 0 || n > MAX_WORKSPACE_LIST_ENTRIES as u64 {
                        return Err(AiError::InvalidArguments(format!(
                            "'max_entries' must be in 1..={MAX_WORKSPACE_LIST_ENTRIES}"
                        )));
                    }
                    n as usize
                }
            };
            let resolved_dir = resolve_workspace_path(&ws.root_dir, path)?;
            let (entries, truncated) =
                list_workspace_files(&ws.root_dir, path, recursive, max_entries)?;
            Ok(json!({
                "ok": true,
                "workspace_name": ws.name,
                "path": rel_display(&ws.root_dir, &resolved_dir),
                "count": entries.len(),
                "truncated": truncated,
                "entries": entries
            }))
        }
        "workspace_load_to_gui" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing string 'path'".into()))?;
            let _ = validate_workspace_load_path(ws, path)?;
            Err(AiError::InvalidArguments(
                "workspace_load_to_gui requires the live GUI (HTTP bridge); this headless session has no GUI tabs".into(),
            ))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use serde_json::json;
    use tessel_core::{HistoryStack, SceneState};
    use tessel_io::WorkspaceEntry;

    use crate::mcp::{dispatch_mcp_message_with_options, McpDispatchOptions};

    fn make_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tessel_w4_ai_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn parse_tool_payload(resp: &serde_json::Value) -> (bool, serde_json::Value) {
        let is_err = resp["result"]["isError"].as_bool().unwrap();
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        let val: serde_json::Value = serde_json::from_str(text).unwrap();
        (is_err, val)
    }

    #[test]
    fn w4_undefined_workspace_keeps_default_export_and_blocks_workspace_tools() {
        let default_dir = make_temp_dir("undef_default");
        let ws_dir = make_temp_dir("undef_ws");
        let workspaces = vec![WorkspaceEntry {
            id: "ws_alpha".into(),
            name: "alpha".into(),
            root_dir: ws_dir.clone(),
        }];
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        // Build a cube so project_export has geometry
        let _ = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "mesh_create_primitive", "arguments": { "name": "Box", "kind": "cube" } }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                ..Default::default()
            },
        )
        .unwrap();

        // 1. Default mode project_export succeeds into allowed_export_dir (NOT ws_dir)
        let exp = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "project_export",
                    "arguments": { "filename": "default_box.glb", "format": "glb" }
                }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                ..Default::default()
            },
        )
        .unwrap();
        let (is_err, _) = parse_tool_payload(&exp);
        assert!(!is_err, "default export must succeed: {exp}");
        assert!(default_dir.join("default_box.glb").exists());
        assert!(!ws_dir.join("default_box.glb").exists());

        // 2. All workspace organize/load/verify tools are rejected with WORKSPACE_REQUIRED
        for (tool, args) in [
            ("workspace_verify", json!({})),
            ("workspace_mkdir", json!({ "path": "props" })),
            (
                "workspace_move_file",
                json!({ "from": "a.glb", "to": "b.glb" }),
            ),
            ("workspace_list_files", json!({})),
            ("workspace_load_to_gui", json!({ "path": "hero.tessel" })),
        ] {
            let resp = dispatch_mcp_message_with_options(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": { "name": tool, "arguments": args }
                }),
                &mut scene,
                &mut history,
                &default_dir,
                McpDispatchOptions {
                    workspaces: &workspaces,
                    ..Default::default()
                },
            )
            .unwrap();
            let (is_err, val) = parse_tool_payload(&resp);
            assert!(is_err, "{tool} must fail without workspace_id");
            assert_eq!(
                val["code"], "WORKSPACE_REQUIRED",
                "{tool} expected WORKSPACE_REQUIRED, got: {val}"
            );
        }

        // 3. Blind ID: workspace_list does not exist
        let list_attempt = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "workspace_list", "arguments": {} }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                ..Default::default()
            },
        )
        .unwrap();
        let (is_err, val) = parse_tool_payload(&list_attempt);
        assert!(is_err);
        assert_eq!(val["code"], "UNKNOWN_TOOL");

        let _ = fs::remove_dir_all(&default_dir);
        let _ = fs::remove_dir_all(&ws_dir);
    }

    #[test]
    fn w4_header_vs_body_mismatch_unknown_and_scoped_organize_roundtrip() {
        let default_dir = make_temp_dir("res_default");
        let ws_a_dir = make_temp_dir("res_ws_a");
        let ws_b_dir = make_temp_dir("res_ws_b");
        let workspaces = vec![
            WorkspaceEntry {
                id: "ws_alpha_001".into(),
                name: "alpha".into(),
                root_dir: ws_a_dir.clone(),
            },
            WorkspaceEntry {
                id: "ws_beta_002".into(),
                name: "beta".into(),
                root_dir: ws_b_dir.clone(),
            },
        ];
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        // 1. Header-only workspace_verify succeeds without body workspace_id
        let v_hdr = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "workspace_verify", "arguments": {} }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                header_workspace_id: Some("ws_alpha_001"),
                ..Default::default()
            },
        )
        .unwrap();
        let (is_err, val) = parse_tool_payload(&v_hdr);
        assert!(!is_err);
        assert_eq!(val["valid"], true);
        assert_eq!(val["name"], "alpha");

        // 2. Body-only workspace_verify succeeds (stdio mode)
        let v_body = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "workspace_verify", "arguments": { "workspace_id": "ws_beta_002" } }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                ..Default::default()
            },
        )
        .unwrap();
        let (is_err, val) = parse_tool_payload(&v_body);
        assert!(!is_err);
        assert_eq!(val["name"], "beta");

        // 3. Matching header + body succeeds
        let v_match = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "workspace_verify", "arguments": { "workspace_id": "ws_alpha_001" } }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                header_workspace_id: Some("ws_alpha_001"),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!parse_tool_payload(&v_match).0);

        // 4. Mismatched header vs body is rejected with WORKSPACE_MISMATCH
        let v_mismatch = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "workspace_verify", "arguments": { "workspace_id": "ws_beta_002" } }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                header_workspace_id: Some("ws_alpha_001"),
                ..Default::default()
            },
        )
        .unwrap();
        let (is_err, val) = parse_tool_payload(&v_mismatch);
        assert!(is_err);
        assert_eq!(val["code"], "WORKSPACE_MISMATCH");

        // 5. Unknown workspace_id is rejected with WORKSPACE_NOT_FOUND
        let v_unknown = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "workspace_verify", "arguments": {} }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                header_workspace_id: Some("ws_nonexistent_999"),
                ..Default::default()
            },
        )
        .unwrap();
        let (is_err, val) = parse_tool_payload(&v_unknown);
        assert!(is_err);
        assert_eq!(val["code"], "WORKSPACE_NOT_FOUND");

        // 6. Export, save, mkdir, move, list inside ws_alpha stay strictly inside ws_a_dir
        let _ = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": { "name": "mesh_create_primitive", "arguments": { "name": "Crate", "kind": "cube" } }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                header_workspace_id: Some("ws_alpha_001"),
                ..Default::default()
            },
        )
        .unwrap();

        for req in [
            json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": { "name": "workspace_mkdir", "arguments": { "path": "props/crates" } }
            }),
            json!({
                "jsonrpc": "2.0", "id": 8, "method": "tools/call",
                "params": { "name": "project_export", "arguments": { "filename": "crate.glb", "format": "glb" } }
            }),
            json!({
                "jsonrpc": "2.0", "id": 9, "method": "tools/call",
                "params": { "name": "project_save", "arguments": { "filename": "props/crates/crate.tessel" } }
            }),
            json!({
                "jsonrpc": "2.0", "id": 10, "method": "tools/call",
                "params": { "name": "workspace_move_file", "arguments": { "from": "crate.glb", "to": "props/crates/crate.glb" } }
            }),
        ] {
            let resp = dispatch_mcp_message_with_options(
                &req,
                &mut scene,
                &mut history,
                &default_dir,
                McpDispatchOptions {
                    workspaces: &workspaces,
                    header_workspace_id: Some("ws_alpha_001"),
                    ..Default::default()
                },
            )
            .unwrap();
            let (is_err, val) = parse_tool_payload(&resp);
            assert!(!is_err, "expected ok for {req}, got {val}");
        }
        assert!(ws_a_dir.join("props/crates/crate.glb").exists());
        assert!(ws_a_dir.join("props/crates/crate.tessel").exists());
        assert!(!default_dir.join("crate.glb").exists());
        assert!(!ws_b_dir.join("props").exists());

        let listed = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0", "id": 11, "method": "tools/call",
                "params": { "name": "workspace_list_files", "arguments": { "recursive": true } }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                header_workspace_id: Some("ws_alpha_001"),
                ..Default::default()
            },
        )
        .unwrap();
        let (is_err, val) = parse_tool_payload(&listed);
        assert!(!is_err);
        assert!(ws_a_dir.join("props/crates/crate.tessel").is_dir());
        assert_eq!(val["count"], 8);

        // 7. scene_batch propagates active workspace and rejects conflicting sub-call workspace_id
        let bad_batch = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0", "id": 12, "method": "tools/call",
                "params": {
                    "name": "scene_batch",
                    "arguments": {
                        "calls": [
                            { "name": "workspace_mkdir", "arguments": { "path": "x", "workspace_id": "ws_beta_002" } }
                        ]
                    }
                }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                header_workspace_id: Some("ws_alpha_001"),
                ..Default::default()
            },
        )
        .unwrap();
        let (is_err, val) = parse_tool_payload(&bad_batch);
        assert!(is_err);
        assert!(val["message"]
            .as_str()
            .unwrap()
            .contains("WORKSPACE_MISMATCH"));

        let _ = fs::remove_dir_all(&default_dir);
        let _ = fs::remove_dir_all(&ws_a_dir);
        let _ = fs::remove_dir_all(&ws_b_dir);
    }

    #[test]
    fn w4_path_traversal_and_symlink_escape_return_workspace_access_denied() {
        let default_dir = make_temp_dir("sec_default");
        let ws_dir = make_temp_dir("sec_ws");
        let outside_dir = make_temp_dir("sec_outside");
        fs::write(outside_dir.join("evil.tessel"), b"outside").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside_dir, ws_dir.join("escape_link")).unwrap();

        let workspaces = vec![WorkspaceEntry {
            id: "ws_sec".into(),
            name: "sec".into(),
            root_dir: ws_dir.clone(),
        }];
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let _ = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "mesh_create_primitive", "arguments": { "name": "B", "kind": "cube" } }
            }),
            &mut scene,
            &mut history,
            &default_dir,
            McpDispatchOptions {
                workspaces: &workspaces,
                header_workspace_id: Some("ws_sec"),
                ..Default::default()
            },
        )
        .unwrap();

        let mut attack_calls = vec![
            ("workspace_mkdir", json!({ "path": "../escape" })),
            (
                "workspace_move_file",
                json!({ "from": "../secret", "to": "ok.glb" }),
            ),
            ("workspace_list_files", json!({ "path": ".." })),
            ("workspace_load_to_gui", json!({ "path": "../evil.tessel" })),
            (
                "project_export",
                json!({ "filename": "../out.glb", "format": "glb" }),
            ),
            ("project_save", json!({ "filename": "../out.tessel" })),
        ];
        #[cfg(unix)]
        {
            attack_calls.push(("workspace_mkdir", json!({ "path": "escape_link/sub" })));
            attack_calls.push(("workspace_list_files", json!({ "path": "escape_link" })));
            attack_calls.push((
                "workspace_load_to_gui",
                json!({ "path": "escape_link/evil.tessel" }),
            ));
            attack_calls.push((
                "project_export",
                json!({ "filename": "escape_link/out.glb", "format": "glb" }),
            ));
            attack_calls.push((
                "project_save",
                json!({ "filename": "escape_link/out.tessel" }),
            ));
        }

        for (tool, args) in attack_calls {
            let resp = dispatch_mcp_message_with_options(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": tool, "arguments": args }
                }),
                &mut scene,
                &mut history,
                &default_dir,
                McpDispatchOptions {
                    workspaces: &workspaces,
                    header_workspace_id: Some("ws_sec"),
                    ..Default::default()
                },
            )
            .unwrap();
            let (is_err, val) = parse_tool_payload(&resp);
            assert!(is_err, "{tool} with {args} must be denied");
            assert_eq!(
                val["code"], "WORKSPACE_ACCESS_DENIED",
                "{tool} with {args} expected WORKSPACE_ACCESS_DENIED, got: {val}"
            );
        }

        let _ = fs::remove_dir_all(&default_dir);
        let _ = fs::remove_dir_all(&ws_dir);
        let _ = fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn audit_regressions_schema_path_scrubbing_batch_and_stdio_isolation() {
        // API-01: Every registered MCP tool advertises optional workspace_id in inputSchema
        for tool in crate::tools::tool_definitions() {
            let props = tool["inputSchema"]["properties"].as_object().unwrap();
            assert!(
                props.contains_key("workspace_id"),
                "tool '{}' missing workspace_id schema property",
                tool["name"]
            );
        }

        let default_dir = make_temp_dir("audit_ai_default");
        let ws_a_dir = make_temp_dir("audit_ai_ws_a");
        let ws_b_dir = make_temp_dir("audit_ai_ws_b");
        let workspaces = vec![
            WorkspaceEntry {
                id: "ws_audit_a".into(),
                name: "alpha".into(),
                root_dir: ws_a_dir.clone(),
            },
            WorkspaceEntry {
                id: "ws_audit_b".into(),
                name: "beta".into(),
                root_dir: ws_b_dir.clone(),
            },
        ];

        let mut server = crate::mcp::McpServer::with_tool_modes_and_workspaces(
            default_dir.clone(),
            Vec::new(),
            workspaces.clone(),
        );

        // SEC-04: workspace_verify does not echo raw workspace_id
        let verify = server
            .handle_message(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "workspace_verify", "arguments": { "workspace_id": "ws_audit_a" } }
            }))
            .unwrap();
        let (is_err, v_val) = parse_tool_payload(&verify);
        assert!(!is_err);
        assert!(v_val.get("workspace_id").is_none());

        // SEC-05: initialize & scene_inspect scrub full host workspace path
        let init = server
            .handle_message(&json!({
                "jsonrpc": "2.0", "id": 2, "method": "initialize",
                "params": { "workspace_id": "ws_audit_a" }
            }))
            .unwrap();
        assert_eq!(init["result"]["export_dir"], ".");
        assert_eq!(init["result"]["workspace_name"], "alpha");

        let insp = server
            .handle_message(&json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "scene_inspect", "arguments": { "workspace_id": "ws_audit_a" } }
            }))
            .unwrap();
        let (_, insp_val) = parse_tool_payload(&insp);
        assert_eq!(insp_val["export_dir"], ".");

        // SEC-12: stdio McpServer isolates in-memory scenes per workspace
        let add_a = server
            .handle_message(&json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": { "name": "mesh_create_primitive", "arguments": { "workspace_id": "ws_audit_a", "name": "OnlyA", "kind": "cube" } }
            }))
            .unwrap();
        assert!(!parse_tool_payload(&add_a).0);

        let insp_b = server
            .handle_message(&json!({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": { "name": "scene_inspect", "arguments": { "workspace_id": "ws_audit_b" } }
            }))
            .unwrap();
        let (_, insp_b_val) = parse_tool_payload(&insp_b);
        assert!(
            !insp_b_val.to_string().contains("OnlyA"),
            "ws_audit_b must not see ws_audit_a scene nodes"
        );

        // SEC-07: mesh_import & project_prefab_save return WORKSPACE_ACCESS_DENIED on escape
        let esc_mesh = server
            .handle_message(&json!({
                "jsonrpc": "2.0", "id": 6, "method": "tools/call",
                "params": { "name": "mesh_import", "arguments": { "workspace_id": "ws_audit_a", "filename": "../secret.glb" } }
            }))
            .unwrap();
        assert_eq!(
            parse_tool_payload(&esc_mesh).1["code"],
            "WORKSPACE_ACCESS_DENIED"
        );

        // SEC-10: scene_batch dry_run still enforces WORKSPACE_REQUIRED & path traversal with structured codes
        let dry_no_ws = server
            .handle_message(&json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {
                    "name": "scene_batch",
                    "arguments": {
                        "dry_run": true,
                        "calls": [{ "name": "workspace_mkdir", "arguments": { "path": "sub" } }]
                    }
                }
            }))
            .unwrap();
        assert_eq!(
            parse_tool_payload(&dry_no_ws).1["code"],
            "WORKSPACE_REQUIRED"
        );

        let dry_esc = server
            .handle_message(&json!({
                "jsonrpc": "2.0", "id": 8, "method": "tools/call",
                "params": {
                    "name": "scene_batch",
                    "arguments": {
                        "workspace_id": "ws_audit_a",
                        "dry_run": true,
                        "calls": [{ "name": "project_save", "arguments": { "filename": "../escape.tessel" } }]
                    }
                }
            }))
            .unwrap();
        assert_eq!(
            parse_tool_payload(&dry_esc).1["code"],
            "WORKSPACE_ACCESS_DENIED"
        );

        // F-12: with_workspace_loader refreshes workspaces live on each request
        let dynamic = std::sync::Arc::new(std::sync::Mutex::new(workspaces));
        let dynamic_clone = std::sync::Arc::clone(&dynamic);
        let mut live_srv = crate::mcp::McpServer::new(default_dir.clone())
            .with_workspace_loader(move || dynamic_clone.lock().unwrap().clone());
        let ok_before = live_srv
            .handle_message(&json!({
                "jsonrpc": "2.0", "id": 9, "method": "tools/call",
                "params": { "name": "workspace_verify", "arguments": { "workspace_id": "ws_audit_a" } }
            }))
            .unwrap();
        assert!(!parse_tool_payload(&ok_before).0);
        dynamic.lock().unwrap().retain(|w| w.id != "ws_audit_a");
        let denied_after = live_srv
            .handle_message(&json!({
                "jsonrpc": "2.0", "id": 10, "method": "tools/call",
                "params": { "name": "workspace_verify", "arguments": { "workspace_id": "ws_audit_a" } }
            }))
            .unwrap();
        assert_eq!(
            parse_tool_payload(&denied_after).1["code"],
            "WORKSPACE_NOT_FOUND"
        );

        let _ = fs::remove_dir_all(&default_dir);
        let _ = fs::remove_dir_all(&ws_a_dir);
        let _ = fs::remove_dir_all(&ws_b_dir);
    }
}
