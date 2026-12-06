# Audit: Phases X1 & X2 — MCP `node_name` Parity, Direct AI Gate & Non-Blocking UI/Render/Export (2026-12-02)

- **Severity (Initial Highest):** `P1` (`4 P1/High`, `6 P2/Medium`, `1 P3/Low` findings + `4 P3/Low` residual observations discovered during audit)
- **Severity (Post-Remediation):** `None` (All `11` findings `F-01`–`F-11` and `4` residual observations `N-01`–`N-04` fixed and re-verified `CLOSED` — `0 P0, 0 P1, 0 P2, 0 P3` open)
- **Class:** `API_CONTRACT` / `VULN` / `PERF` / `CONCURRENCY` / `DATA_INTEGRITY`

---

## 1. Scope

- **Inspected**:
  - **Phase X1 (`tessel-ai`)**: `crates/tessel-ai/src/translator/{mod.rs, project.rs, scene.rs}`, `crates/tessel-ai/src/direct/mod.rs`.
  - **Phase X2 (`tessel-app`, `tessel-ai`, `tessel-io`)**: `crates/tessel-app/src/{project_files.rs, mcp_render_worker.rs, app.rs, ui/export_dialog.rs}`, `crates/tessel-ai/src/headless.rs`, `crates/tessel-io/src/lib.rs`.
  - **Skills routed per `audit.md`**:
    1. `api-contracts-and-integrations`
    2. `application-security-and-isolation`
    3. `evidence-led-concurrency-and-delivery`
    4. `data-integrity-and-lifecycle`
    5. `performance-and-resource-efficiency`
    6. `resilience-and-error-handling`
- **Out of scope**:
  - **Phases `X3` (WGSL shadow parity/uniformity/deduplication), `X4` (Character timeline Command Bus), and `X5a–X6d` (per-crate minor bugs & deduplication)** — tracked as `PENDING` in [`roadmap/post-v5-9-audit-v5-remediation-plan.md`](../roadmap/post-v5-9-audit-v5-remediation-plan.md) (`OUT_OF_SCOPE`: not part of the `X1`/`X2` milestone).
  - **`tessel-core` geometry/voxel/rig kernels & `tessel-render` shaders** — untouched by `X1`/`X2` (`OUT_OF_SCOPE`; headless invariant and GPU smoke suite still verified).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `project_prefab_save` and `scene_set_node_tint` resolve `node_name` natively via `resolve_single_node_id` and are registered in `handles_node_name_natively` | `crates/tessel-ai/src/translator/project.rs:300`, `translator/scene.rs:258`, `translator/mod.rs:38-39` | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`tessel-ai`: 109 passed) |
| Direct AI confirmation gate covers all destructive/file tools, conditional `mesh_set_npr_slot(filename)`, and fail-closed `project_checkpoint` (including inside `scene_batch`) | `crates/tessel-ai/src/direct/mod.rs:104-160` (`is_destructive_or_file_write_tool`, `tool_call_is_conditionally_gated`, `tool_call_requires_confirmation`) | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`tessel-ai`: 109 passed) |
| `ProjectFileManager::tick_autosave` offloads ZIP/Deflate/`sync_all` to `AsyncJobSlot` with `autosave_gen` + `recovery_io_lock`, symlink-ancestor rejection, random temp suffix, locked `load_recovery_snapshot`, and `Drop` invalidation | `crates/tessel-app/src/project_files.rs:24-369` (`reject_symlink_parent`, `write_recovery_bytes_atomic_guarded`, `load_recovery_snapshot`, `Drop`) | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`tessel-app`: 115 passed) |
| Live HTTP MCP GPU renders, `tessel://viewport/preview`, and contended `viewport_screenshot_read_chunk` run on bounded single-thread `McpRenderWorker` (cap `8`, `ViewportRenderer` reuse, `-32001 TIMEOUT` preservation, 500ms `Drop` join) | `crates/tessel-app/src/mcp_render_worker.rs:11-250`, `crates/tessel-ai/src/headless.rs` | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`tessel-app`: 115, `tessel-ai`: 109) |
| `ExportDialog` offloads `create_dir_all` & export I/O off the UI thread, writes via `tessel_io::write_sandbox_bytes_atomic`, hardens `write_bytes_atomic`, and marks `ui_dirty_post_ui = true` | `crates/tessel-app/src/ui/export_dialog.rs`, `crates/tessel-app/src/app.rs`, `crates/tessel-io/src/lib.rs:652-710` | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`tessel-io`: 56, `tessel-app`: 115) |
| `tessel-core` remains strictly headless (`glam`, `serde`, `thiserror` only) | `cargo tree -p tessel-core --depth 1` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core --depth 1` |

---

## 3. Findings & Remediation Closure (`11` Findings + `4` Residual Observations — ALL CLOSED)

Adversarial audit of Phases `X1` and `X2` surfaced **11 findings (`F-01`–`F-11`: `4 P1/High`, `6 P2/Medium`, `1 P3/Low`)** and **4 residual `P3/Low` observations (`N-01`–`N-04`)**. All 15 items were fixed, regression-tested, and re-verified **`CLOSED`** (`0 P0, 0 P1, 0 P2, 0 P3` open).

### 3.1 Phase X1 — MCP `node_name` Parity & Direct AI Confirmation Gate (`tessel-ai`)
- **`node_name` parity (`api-contracts-and-integrations`) — CLOSED**:
  - Updated `project_prefab_save` (`crates/tessel-ai/src/translator/project.rs`) and `scene_set_node_tint` (`crates/tessel-ai/src/translator/scene.rs`) to resolve target nodes via `resolve_single_node_id(args, "node_id", "node_name", scene, true)` and registered both tools in `handles_node_name_natively` (`crates/tessel-ai/src/translator/mod.rs`).
- **Direct AI confirmation gate (`application-security-and-isolation`) — CLOSED**:
  - Hardened `is_destructive_or_file_write_tool` (`crates/tessel-ai/src/direct/mod.rs`) to cover `project_restore`, `project_prefab_load`, `project_prefab_list`, `voxel_import`, `mesh_import`, `mesh_load_texture`, `mesh_load_normal_map`, and `workspace_load_to_gui`.
  - Added `tool_call_is_conditionally_gated` to require confirmation for `mesh_set_npr_slot` when `filename` is present/non-empty and to fail closed on `project_checkpoint` for `delete` or any action other than `save` / `list` (propagated recursively inside `scene_batch` via `tool_call_requires_confirmation`).

### 3.2 Phase X2 — Non-Blocking UI/Render Loop & Atomic Export (`tessel-app`, `tessel-ai`, `tessel-io`)
- **Non-blocking crash-recovery autosave (`performance-and-resource-efficiency`, `data-integrity-and-lifecycle`, `application-security-and-isolation`) — CLOSED**:
  - Moved ZIP/Deflate encoding and `sync_all` in `ProjectFileManager::tick_autosave` (`crates/tessel-app/src/project_files.rs`) onto a background `AsyncJobSlot`.
  - Guarded against stale-snapshot resurrection and concurrent file races with `autosave_gen` (`AtomicU64`) + `recovery_io_lock` (`Mutex<()>`), locked `load_recovery_snapshot`, `Drop` invalidation, random temp suffixes (`unique_recovery_temp_suffix`), and ancestor symlink rejection (`reject_symlink_parent`, closing `F-07` & `N-01`).
- **Bounded offscreen Live HTTP MCP render worker (`evidence-led-concurrency-and-delivery`, `resilience-and-error-handling`) — CLOSED**:
  - Offloaded Live HTTP MCP GPU renders (`viewport_screenshot`, `viewport_screenshot_grid`, `viewport_render_bookmarks`, `viewport_render_turntable_gif`), `tessel://viewport/preview`, and contended `viewport_screenshot_read_chunk` to dedicated bounded single-thread `McpRenderWorker` (`crates/tessel-app/src/mcp_render_worker.rs`, queue cap `8`, `ViewportRenderer` reuse, `AiError::RendererUnavailable` handling, bounded `500ms` `Drop` join).
  - Preserved structured JSON-RPC `-32001 TIMEOUT` replies (`reply_deadline_timeout`) on queue deadline expiry instead of dropping channels into HTTP 503, and kept `chunk_store` Mutex locking microsecond-only via cancellable locked-store helpers in `crates/tessel-ai/src/headless.rs`.
- **Non-blocking `ExportDialog` & atomic sandbox writes (`performance-and-resource-efficiency`, `application-security-and-isolation`) — CLOSED**:
  - Moved `StandardExport`, `ViewportScreenshot`, `SpriteSheet`, and `TurntableGif` directory creation (`create_dir_all`) and export writes off the UI thread (`crates/tessel-app/src/ui/export_dialog.rs` + `app.rs`), routed writes through `tessel_io::write_sandbox_bytes_atomic`, hardened `write_bytes_atomic` (`crates/tessel-io/src/lib.rs`), and set `ui_dirty_post_ui = true` on export actions.

---

## 4. Validation Performed

All 4 Rust workspace quality gates passed after final remediation edits with zero errors and zero warnings:

1. `cargo fmt --check` -> **PASS** (exit `0`)
2. `cargo clippy --workspace --all-targets -- -D warnings` -> **PASS** (exit `0`, `0` warnings)
3. `cargo test --workspace` -> **PASS** (**437 passed, 0 failed, 0 ignored**):
   - `tessel-core`: `130 passed`
   - `tessel-render`: `27 passed`
   - `tessel-io`: `56 passed`
   - `tessel-ai`: `109 passed`
   - `tessel-app`: `115 passed`
4. `cargo tree -p tessel-core --depth 1` -> **PASS** (`glam`, `serde`, `thiserror` only — headless invariant preserved)

---

## 5. Assumptions and Remaining Risks

- **Remaining `post-v5-9-audit-v5-remediation-plan.md` tracks**: `X3` (WGSL shadow parity/uniformity/deduplication), `X4` (Character timeline Command Bus), and `X5a–X6d` (per-crate minor bug fixes & internal deduplication) remain `PENDING` and out of scope for this closure.
- **Interactive desktop GPU/window-system capture**: `McpRenderWorker`, `tick_autosave`, and `ExportDialog` off-thread behaviors are verified by automated workspace tests (`tessel-app`: 115, `tessel-render`: 27); interactive multi-window pointer/frame-pacing observation remains covered during studio release QA.

---

## 6. Tessel Pre-Merge Checklist

- [x] Zero `unwrap()`/`expect()` outside `#[cfg(test)]`; errors use `thiserror`.
- [x] `tessel-core` imports no `wgpu`/`winit`/`egui`/`tokio`/`reqwest`.
- [x] All scene mutations go through `Command` (undoable, deterministic).
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`437/437`) all pass; findings closed (`0` open).
