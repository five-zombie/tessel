# Audit: Phase W — Sandboxed MCP Workspaces & Multi-Tab GUI (2026-12-02)

## 1. Scope

- **Inspected**:
  - `crates/tessel-io/src/{workspace.rs, lib.rs, project.rs, prefab.rs, vat.rs}`
  - `crates/tessel-ai/src/{chunk_store.rs, error.rs, observability.rs, headless.rs, direct/mod.rs, tools/mod.rs, tools/project.rs, mcp/http.rs, mcp/workspace.rs, mcp/mod.rs, translator/{mod.rs, project.rs, pixel.rs, voxel.rs, mesh.rs, character.rs, scene.rs}}`
  - `crates/tessel-app/src/{settings.rs, tabs.rs, app.rs, main.rs, project_files.rs, ui/{tab_bar.rs, settings_dialog.rs, inspector.rs, export_dialog.rs}}`
  - **Skills routed per `audit.md`**:
    1. `application-security-and-isolation`
    2. `api-contracts-and-integrations`
    3. `observability-and-audit-trail`
    4. `business-logic-and-input-validation`
    5. `data-integrity-and-lifecycle`
    6. `resilience-and-error-handling`
    7. `architecture-and-config-hygiene`
- **Out of scope**:
  - `tessel-core` geometry/voxel/rig math kernels (`OUT_OF_SCOPE` — untouched by Phase W; headless invariant still verified via `cargo tree -p tessel-core`).
  - `tessel-render` GPU shaders (`OUT_OF_SCOPE` — untouched by Phase W; existing GPU smoke tests still run).
  - Visual/web skills (`blender`, `browser-app-delivery`, `browser-game`, `game-3d-visuals`, `web3d`, `OUT_OF_SCOPE` — native Rust desktop studio).
  - Cargo CVE vulnerability scanner (`cargo audit`, `UNKNOWN` — offline sandbox environment without `cargo-audit` installed; no new dependencies were added in Phase W).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| All 5 new workspace tools registered (`206` total unique MCP tools; Direct AI filters out 5 MCP-only `workspace_*` tools to `201`) | `crates/tessel-ai/src/tools/project.rs`, `tools/mod.rs`, `direct/mod.rs`, `tests/direct_ai_e2e.rs` | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`direct_ai_e2e` + `mcp::workspace::tests`) |
| Blind-ID model enforced (zero workspace enumeration tool, constant-time ID comparison, raw ID never echoed) | `crates/tessel-ai/src/mcp/workspace.rs`, `crates/tessel-app/src/app.rs` | `VERIFIED_IN_SCOPE` | `audit_regressions_schema_path_scrubbing_batch_and_stdio_isolation`, `w4_gui_tab_isolation_and_workspace_load_e2e` |
| Every file read/write/export tool uses canonical sandbox resolution + symlink-safe atomic writes (`create_new(true)` + random suffix) | `crates/tessel-io/src/{workspace.rs, lib.rs, project.rs, prefab.rs, vat.rs}`, `crates/tessel-ai/src/{headless.rs, translator/*}` | `VERIFIED_IN_SCOPE` | `move_and_sandbox_audit_regressions`, `organize_ops_block_symlinks_and_dangling_escapes` |
| Per-workspace chunk-store isolation + per-owner eviction quota + revoke purge | `crates/tessel-ai/src/chunk_store.rs`, `crates/tessel-app/src/{tabs.rs, app.rs}` | `VERIFIED_IN_SCOPE` | `chunk_store_enforces_workspace_owner_isolation_and_per_owner_quota` |
| HTTP parser rejects `obs-fold`, duplicate `Authorization`/`Host`/`Origin`/`X-Tessel-Workspace-Id`, invalid HTTP version, missing HTTP/1.1 `Host` | `crates/tessel-ai/src/mcp/http.rs` | `VERIFIED_IN_SCOPE` | `http_extracts_workspace_id_header_and_rejects_duplicate_headers` |
| Revoked workspace tabs transition to `TabMcpScope::DetachedLocal` (unreachable by default `None` MCP callers) | `crates/tessel-app/src/tabs.rs` | `VERIFIED_IN_SCOPE` | `detached_local_never_matches_default_mcp_and_dirty_open_does_not_clobber` |
| Stateless MCP calls (`initialize`, `tools/list`, `workspace_verify`, `notifications/*`) never spawn phantom tabs | `crates/tessel-app/src/app.rs` | `VERIFIED_IN_SCOPE` | `w4_gui_tab_isolation_and_workspace_load_e2e` |
| Stdio `McpServer` isolates `(SceneState, HistoryStack)` per workspace and supports live settings reload via `with_workspace_loader` | `crates/tessel-ai/src/mcp/mod.rs`, `crates/tessel-app/src/main.rs` | `VERIFIED_IN_SCOPE` | `audit_regressions_schema_path_scrubbing_batch_and_stdio_isolation` |
| `tessel-core` remains strictly headless (zero `wgpu`, `winit`, `egui`, `tokio`, `reqwest`) | `cargo tree -p tessel-core` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core` |
| `knl-view sources sync` executed after final edit | AnchorDB `127.0.0.1:7448` returned `ECONNREFUSED` in this environment | `PARTIAL` | Run `knl-view sources sync` once local AnchorDB service is started |

---

## 3. Findings & Resolution Summary (All Resolved)

Two independent adversarial audit passes reviewed every Phase W change across 7 skills, surfacing **30 findings** (`12` Security, `3` API Contracts, `1` Observability, `14` Logic/Lifecycle/Resilience/Architecture). Every finding was fixed and verified with regression tests.

### 3.1 `application-security-and-isolation`
- **`SEC-01` [CRITICAL — FIXED]**: Shared `ScreenshotChunkStore` allowed cross-workspace `viewport_screenshot_read_chunk` IDOR and cross-tenant eviction.
  - *Fix*: Added `owner_workspace_id`, constant-time owner matching, `MAX_CHUNK_JOBS_PER_OWNER = 4`, `purge_owner`, and moved GUI chunk storage per-tab (`TabSession.mcp_chunk_store`, cleared on `detach_workspace`).
- **`SEC-02` [CRITICAL — FIXED]**: Non-atomic writes (`std::fs::write`) and predictable `.tmp.<pid>` names across exporters, project saves, prefabs, VAT, and rig export enabled symlink-clobber / TOCTOU overwrites.
  - *Fix*: Added `write_sandbox_bytes_atomic` (pre-mkdir ancestor validation, canonical parent re-verification, symlink/dir destination rejection, `OpenOptions::create_new(true)` with random suffix) and hardened `save_tessel_project_with_thumbnail` and `save_prefab_atomic`.
- **`SEC-03` [HIGH — FIXED]**: `list_prefabs_in_dir` followed symlinked `prefabs/` directories and symlink entries.
  - *Fix*: Rejected symlinked `prefabs_dir` via `symlink_metadata`, skipped symlink entries, and resolved `prefabs` via `resolve_workspace_path` in workspace mode.
- **`SEC-04` [HIGH — FIXED]**: Raw opaque `workspace_id` was echoed in `workspace_verify` / `workspace_load_to_gui` responses, and `settings.json` was written with default umask.
  - *Fix*: Removed raw `workspace_id` from responses and wrote `settings.json` atomically with `0o600` permissions on Unix.
- **`SEC-05` [MEDIUM — FIXED]**: Full host filesystem paths (`ws.root_dir`) were returned in `initialize`, `scene_inspect`, `project_save`, `project_open`, `project_export`, `workspace_list_files`, `workspace_load_to_gui`, `project_prefab_save`, `pixel_export_sprite_sheet`, `mesh_bake_maps`, `mesh_bake_vat`, `character_export_rig`, `viewport_render_bookmarks`, and `viewport_render_turntable_gif`.
  - *Fix*: Scrubbed all workspace-mode paths to workspace-relative paths via `rel_display` (and `"."` for `export_dir`).
- **`SEC-06` [HIGH — FIXED]**: Revoking a workspace set `tab.workspace_id = None`, exposing that formerly private tab to unauthenticated/default (`workspace_id = None`) MCP clients; `OpenRecent`/`open_project` inherited `active().workspace_id`.
  - *Fix*: Introduced `TabMcpScope::{Default, Workspace(String), DetachedLocal}` (`detach_workspace` sets `DetachedLocal`, never matched by MCP) and derived file tab ownership strictly from `workspace_for_path` canonical containment.
- **`SEC-07` [HIGH — FIXED]**: Secondary file tools (`mesh_import`, `mesh_load_texture`, `mesh_load_normal_map`, `mesh_set_npr_slot`, `mesh_bake_maps`, `mesh_bake_vat`, `voxel_import`, `pixel_export_sprite_sheet`, `character_export_rig`, `character_import_rig`, `project_prefab_*`, `viewport_render_bookmarks`, `viewport_render_turntable_gif`) bypassed workspace error mapping (`ExportPathDenied` vs `WorkspaceAccessDenied`) or used raw `resolve_safe_export_path`.
  - *Fix*: Routed all file tools through `resolve_sandbox_file_path` + `write_sandbox_bytes_atomic` with `active_workspace` propagated across all 6 translators and `headless.rs`.
- **`SEC-08` [HIGH — FIXED]**: `resolve_workspace_path` only inspected existing deepest ancestor, allowing dangling or intermediate symlinks to escape, and `move_workspace_file` created destination parent directories before validating source/destination constraints.
  - *Fix*: Added incremental component-by-component symlink checking (`symlink_metadata`) blocking every intermediate/dangling/external symlink, and moved all pre-checks ahead of `create_dir_all`.
- **`SEC-09` [MEDIUM — FIXED]**: HTTP parser accepted `obs-fold` continuation lines, duplicate `Authorization`/`Host`/`Origin`, arbitrary HTTP versions, and HTTP/1.1 requests missing `Host`.
  - *Fix*: Rejected all malformed framing/version/header combinations in `crates/tessel-ai/src/mcp/http.rs` with `400 Bad Request` (preserving `401` on invalid/missing bearer token).
- **`SEC-10` [MEDIUM — FIXED]**: `scene_batch` `dry_run` skipped workspace auth and path validation on disk-write sub-calls, compared sub-call `workspace_id` in non-constant time, allowed `workspace_load_to_gui`, and flattened structured `AiError` codes into `InvalidArguments`.
  - *Fix*: Enforced `constant_time_eq`, validated workspace auth and sandbox paths for all disk-write tools during `dry_run`, rejected `workspace_load_to_gui` inside `scene_batch`, and preserved structured workspace/security `AiError` variants.
- **`SEC-11` [MEDIUM — FIXED]**: `AppSettings::load` accepted unvalidated/non-directory/duplicate/excess `workspaces` from tampered `settings.json`, and `add_workspace` did not verify `canon_dir.is_dir()`.
  - *Fix*: Enforced `canon_dir.is_dir()` in `add_workspace` and added `sanitize_loaded_workspaces` enforcing valid IDs, existing canonical directories, deduplication by ID and canonical root, and `MAX_ACTIVE_WORKSPACES`.
- **`SEC-12` [HIGH — FIXED]**: Stdio `McpServer` shared a single `(SceneState, HistoryStack)` across all workspaces, and GUI tabs shared one `autosave.tessel` recovery file.
  - *Fix*: Isolated stdio `McpServer` sessions in `workspace_sessions: BTreeMap<String, (SceneState, HistoryStack)>` and assigned each additional GUI tab its own `tab_<id>.tessel` recovery path (cleared on close).

### 3.2 `api-contracts-and-integrations`
- **`API-01` [MEDIUM — FIXED]**: `workspace_id` optional parameter was missing from `inputSchema.properties` of existing MCP tools.
  - *Fix*: Added `enrich_workspace_id_schemas` across all `206` tools in `tools/mod.rs`.
- **`API-02` [MEDIUM — FIXED]**: Non-`tools/call` MCP errors (e.g. `MAX_OPEN_TABS` on `resources/read`) returned `tools/call` `result.isError` envelopes instead of JSON-RPC `error` objects, and `notifications/*` fell through tab resolution.
  - *Fix*: Short-circuited `notifications/*` immediately, handled stateless methods before tab allocation, and returned proper JSON-RPC `error` envelopes for non-`tools/call` failures.
- **`API-03` [LOW — FIXED]**: Control characters (`\n`, `\r`, etc.) were permitted in workspace/export filenames, `WorkspaceMismatch` message leaked header-vs-body wording, `tools/call` validation order varied across paths, and `tessel://viewport/preview` on background workspace tabs returned a misleading "GUI not running" error.
  - *Fix*: Rejected all `char::is_control` in path resolvers, generalized `WorkspaceMismatch`, unified `tools/call` validation order (workspace auth -> mode check -> arguments object), and added `McpDispatchOptions.is_background_tab` with accurate guidance.

### 3.3 `observability-and-audit-trail`
- **`OBS-01` [MEDIUM — FIXED]**: Raw `"workspace_id"` JSON values could appear in structured error payloads or logs, untrusted `tool_name`/path strings were logged unsanitized, and workspace add/remove/mkdir/move/load/auth-denial events lacked audit logs.
  - *Fix*: Applied `redact_sensitive_text` (including JSON `"workspace_id"` and `"x-tessel-workspace-id"` scrubbing) inside `AiError::to_structured_json()`, added `sanitize_log_label` / `sanitize_log_path`, added rate-limited `log_workspace_auth_failure`, and emitted structured `tracing::info!` audit events (never logging raw tokens).

### 3.4 `business-logic-and-input-validation`, `data-integrity-and-lifecycle`, `resilience-and-error-handling`, `architecture-and-config-hygiene`
- **`F-01` [HIGH — FIXED]**: Opening a file already open & dirty clobbered unsaved edits; `OpenRecent`/`open_project` inherited active tab's `workspace_id` and did not canonicalize paths.
  - *Fix*: Canonicalized paths in `open_file_in_tab`, `load_workspace_file_to_gui`, and `record_recent_project`; focused dirty open tabs without clobbering; derived workspace strictly via `workspace_for_path`.
- **`F-02` [HIGH — FIXED]**: Stateless MCP calls spawned phantom workspace tabs; background tab creation / dirty transitions did not trigger tab-bar redraws.
  - *Fix*: Routed stateless methods before tab allocation, returned `(tab, is_active, created)` from `resolve_mcp_target_tab_mut`, and requested GUI redraw on tab creation or dirty transitions.
- **`F-03` [HIGH — FIXED]**: Switching/closing tabs abandoned in-progress gizmo/gadget drags and debounced edits without cancelling/flushing, and closing a background tab reset active tab UI state.
  - *Fix*: Added `StudioState::finalize_active_tab_interactions` and `close_tab_cleanly` (resetting transient state only when active tab changes).
- **`F-04` [HIGH — FIXED]**: Autosave only ticked the active tab and shared one recovery file across all tabs.
  - *Fix*: Ticked autosave and computed earliest `next_autosave_wakeup` across all open tabs with per-tab recovery files (`tab_<id>.tessel`), cleaned up on close.
- **`F-05` [MEDIUM — FIXED]**: `Save & Quit` with multiple dirty tabs failed with a stacked error modal after saving only the first tab.
  - *Fix*: Listed all dirty tab titles in `confirm_exit` and chained `pending_save_and_quit` automatically across dirty tabs until `!tabs.any_dirty()`.
- **`F-06` [HIGH — FIXED]**: Direct AI async responses/confirmations could mutate a newly switched tab, and MCP/Direct AI `project_save` / `project_open` left tab `file_path`/`dirty` out of sync.
  - *Fix*: Bound `DirectAiUiState` to `origin_tab_id` (cancelling on tab close, gating polling & approval on originating tab) and synchronized `finish_save`/`finish_open` on both MCP and Direct AI paths.
- **`F-07` [MEDIUM — FIXED]**: `move_workspace_file` allowed moving a directory into itself or replacing mismatched file/dir types after creating destination parent dirs.
  - *Fix*: Blocked dir-into-self, dir-over-file, and dir-over-dir before `create_dir_all`.
- **`F-08` [MEDIUM — FIXED]**: `AppSettings::save` used non-atomic `fs::write` and `load` did not re-validate `workspaces`.
  - *Fix*: Switched `AppSettings::save` to atomic `create_new` + `sync_all` + `rename` (`0o600` on Unix) and validated on load.
- **`F-09` [MEDIUM — FIXED]**: Global `StudioState.mcp_chunk_store` was wiped whenever switching tabs, breaking concurrent background workspace chunk transfers; background `tessel://viewport/preview` gave misleading errors.
  - *Fix*: Moved `mcp_chunk_store` into `TabSession` and added `is_background_tab` preview messaging.
- **`F-10` [MEDIUM — FIXED]**: Async `import_mesh`, `import_vox`, `import_rig` completions mutated `active_mut()` even if the user switched tabs while the file dialog was open.
  - *Fix*: Captured `(origin_tab_id, origin_generation)` when spawning and applied completions only if the originating tab still exists at the same generation.
- **`F-11` [LOW — FIXED]**: `workspace_list_files` returned host-prefixed paths on non-root listings and secondary file tools diverged in sandbox path resolution.
  - *Fix*: Returned workspace-relative paths via `rel_display` and unified sandbox path resolution via `resolve_sandbox_file_path`.
- **`F-12` [MEDIUM — FIXED]**: Stdio `tessel mcp` loaded `settings.json` once at startup and ignored live workspace additions/revocations.
  - *Fix*: Added `McpServer::with_workspace_loader` wired in `crates/tessel-app/src/main.rs` to refresh workspaces per request and purge revoked workspace sessions/chunks.
- **`F-13` [LOW — FIXED]**: Settings dialog did not roll back in-memory workspace add/remove when `settings.save()` failed, used `ctx().copy_text` instead of `copy_text_reliable`, and opening a file from Quick Start or `workspace_load_to_gui` did not dismiss the Quick Start overlay.
  - *Fix*: Added rollback on save failure, switched to `copy_text_reliable`, and dismissed `quick_start.open = false` on file load.
- **`F-14` [LOW — FIXED]**: `TabSession` duplicated `file_path`/`dirty` fields alongside `ProjectFileManager`, `translator/{project.rs, scene.rs}` had `#![allow(unused_imports, unused_variables)]`, and Direct AI exposed MCP-only `workspace_*` tools while missing write-confirmation entries.
  - *Fix*: Removed redundant `TabSession` fields, removed module-wide `#![allow(...)]` in `project.rs`/`scene.rs`, filtered `workspace_*` out of Direct AI, and added `project_prefab_save`, `workspace_mkdir`, `workspace_move_file`, `viewport_render_bookmarks` to confirmation guards.

---

## 4. Validation Performed

All 4 Rust verification gates passed with zero errors and zero warnings:

1. `cargo fmt --check` -> **PASS** (exit `0`)
2. `cargo clippy --workspace --all-targets -- -D warnings` -> **PASS** (exit `0`, 0 warnings)
3. `cargo test --workspace` -> **PASS** (exit `0`, **428 passed; 0 failed; 0 ignored**)
   - `tessel-core`: `130 passed`
   - `tessel-render`: `27 passed` (`15` unit + `12` GPU smoke)
   - `tessel-io`: `56 passed` (`55` unit + `1` parser fuzz smoke)
   - `tessel-ai`: `108 passed` (`104` unit + `3` Direct AI E2E + `1` HTTP fuzz smoke)
   - `tessel-app`: `107 passed`
4. `cargo tree -p tessel-core` -> **PASS** (exit `0`; only `glam`, `serde`, `thiserror` — zero `wgpu`, `winit`, `egui`, `tokio`, `reqwest`)
5. `knl-view sources sync` -> **OFFLINE** (AnchorDB at `127.0.0.1:7448` returned `ECONNREFUSED`; sync when local AnchorDB daemon is running)

---

## 5. Assumptions & Remaining Risks

- **Local AnchorDB service offline**: `knl-view sources sync` could not reach `127.0.0.1:7448` during this run. *Impact*: `.knowledges/.knl-data` source graph snapshots reflect the pre-audit state until AnchorDB is started and `knl-view sources sync` is re-run.
- **Filesystem TOCTOU on non-`openat2` OS APIs**: Rust's portable `std::fs` lacks Linux-specific `openat2(RESOLVE_NO_SYMLINKS)`. *Mitigation*: Every write re-verifies canonical parent containment after `create_dir_all`, rejects symlink/dir targets via `symlink_metadata`, and uses `OpenOptions::create_new(true)` with random temp suffixes before atomic `rename`.
- **Interactive GUI visual regression**: Multi-tab bar rendering, Quick Start dismissal, and Save & Quit chaining were verified via headless unit/E2E tests (`107` tests in `tessel-app`), not live window-system pointer click capture.
