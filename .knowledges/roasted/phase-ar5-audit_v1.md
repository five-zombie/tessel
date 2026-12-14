# Audit: Fase AR5 — Scalable `tessel_change` Session Token, Per-Group `TesselChangeHistory` MCP, Lossy WebP & SSE Export Progress (`au-013`, `au-019`)

- **Audit Date**: `2026-12-14`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-audit-remaining-closure-and-enhancements-plan.md` (`AR5`)
- **Severity**: `P3` (zero open P0/P1/P2 findings; all AR5 scope deliverables verified across 705/705 workspace tests including 35/35 `gpu_smoke`; minor operational notes: `webp` crate static `libwebp` binding is isolated inside `tessel-render` only so `tessel-core` remains strictly headless `glam`/`serde`/`thiserror`, and `knl-view sources sync` was deferred because local AnchorDB `127.0.0.1:7448` was offline `ECONNREFUSED` during the run)
- **Class**: `PERF` | `ARCH` | `QUALITY`
- **Contract Change**: `true` (strictly additive: new MCP tool `tessel_change_history` bringing total to **233 MCP tools** / **228 Direct AI**, optional `session_token` & `persist_session` fields on `tessel_change`, `TesselChangeHistory` embedded in `HistoryStack`, lossy VP8 WebP encoding for `quality 1..=99` in `encode_rgba_image`, and optional SSE `notifications/progress` streaming on `project_export` / `project_convert_legacy`; zero breaking changes to existing serialized `.tessel`/`.tesselstudio` scenes)

---

## 1. Scope

- **AR5.1 — Scalable `tessel_change` Session Token & Per-Group `TesselChangeHistory` MCP (`au-013`, `tessel-core`, `tessel-ai`, `tessel-app`)**:
  - **Bounded Workspace-Isolated `TesselChangeSessionStore`**: `crates/tessel-ai/src/change_session_store.rs` introduces `TesselChangeSessionStore` with `CHANGE_SESSION_TTL = 300s`, `MAX_TESSEL_CHANGE_SESSION_TARGETS = 16_384`, `MAX_CHANGE_SESSIONS = 16`, `MAX_CHANGE_SESSIONS_PER_OWNER = 4`, `MAX_SINGLE_CHANGE_SESSION_BYTES = 8 MiB`, `MAX_TOTAL_CHANGE_SESSION_BYTES = 32 MiB`, `getrandom`-backed opaque token `tchg_<seq>_<16hex>`, and workspace owner isolation via `constant_time_eq` returning an identical not-found error across mismatched workspaces.
  - **`tessel_change` Session Resume & Wiring**: `crates/tessel-ai/src/translator/tessel_change.rs` & `crates/tessel-ai/src/tools/scene.rs` add `session_token` (zero-clone `Arc<Vec<Value>>` resume without re-sending `targets`, auto-tracking `next_cursor`, and auto-retiring on completion) and `persist_session`, wired through `McpServer::change_sessions`, `McpDispatchOptions::change_sessions`, and `TabSession::mcp_change_sessions` (`crates/tessel-app/src/{tabs.rs, app.rs}`).
  - **Per-Group `TesselChangeHistory` in `tessel-core`**: `crates/tessel-core/src/command/{tessel_change.rs, history.rs, mod.rs}` & `lib.rs` add `TurnSummary`, `GroupChangeSummary`, and `TesselChangeHistory::{clear, record_committed_turn, inspect_groups, undo_group, redo_group}`, update global `undo()` to skip empty per-group-undone `SceneBurst` blocks, and embed `tessel_change_history` in `HistoryStack` (`tessel_change_history()`, `tessel_change_history_mut()`, `record_undo_range_to_tessel_change()`).
  - **MCP `tessel_change_history` Tool & Guards**: `crates/tessel-ai/src/translator/{tessel_change.rs, guards.rs, mod.rs}` & `crates/tessel-ai/src/tools/scene.rs` expose `tessel_change_history` (`action: inspect|undo|redo`, optional `group_path`, `steps: 1..=50`, `limit: 1..=200`), updating `tool_definitions_has_233_unique_tools` (**233 MCP tools** / **228 Direct AI**). `inspect` is allowed in `View Renderer`, while `undo` and `redo` are blocked with `VIEW_RENDERER_READ_ONLY`.
- **AR5.2 — Lossy WebP & Optional SSE Export Progress Streaming (`au-019`, `tessel-render`, `tessel-ai`, `tessel-app`)**:
  - **Lossy VP8 / Lossless VP8L WebP Encoding**: `Cargo.toml`, `crates/tessel-render/Cargo.toml`, `crates/tessel-render/src/image_encode.rs`, and `crates/tessel-ai/src/tools/project.rs` add `webp = { version = "0.3", default-features = false }` strictly in `tessel-render` (`tessel-core` remains strictly headless `glam`/`serde`/`thiserror`); `encode_rgba_image` encodes true lossy VP8 WebP for `quality 1..=99` and lossless VP8L for `quality == 100`.
  - **Optional SSE Export Progress Streaming**: `crates/tessel-ai/src/translator/{project.rs, mod.rs}`, `crates/tessel-ai/src/mcp/mod.rs`, and `crates/tessel-app/src/app.rs` propagate `McpDispatchOptions::progress_tx` (`Option<&mpsc::SyncSender<McpProgressUpdate>>`) into `TranslatorRuntime` and `project::execute`, emitting monotonic SSE `notifications/progress` milestones for `project_export` (`0..=3`) and `project_convert_legacy` (`0..=3`, or `0..=4` with `open_after`).
- **Verification Tests Added (6 new tests, `699 -> 705`)**:
  - `tessel-core` (`244 -> 245`): `ar5_per_group_undo_redo_and_inspect_isolate_groups_cleanly`
  - `tessel-render` (`93 -> 94`, `58 -> 59` lib, `35/35 gpu_smoke`): `ar5_lossy_webp_respects_quality_and_compresses_smaller_than_lossless`
  - `tessel-ai` (`132 -> 136`, `128 -> 132` lib):
    - `ar5_change_session_store_creates_resumes_advances_retires_and_isolates_owners`
    - `ar5_tessel_change_session_token_paginates_without_resending_targets_and_isolates_workspaces`
    - `ar5_tessel_change_history_mcp_inspect_undo_redo_per_group_and_view_renderer_guard`
    - `ar5_project_export_and_convert_legacy_stream_sse_progress_notifications`
- **Post-v5.9 Audit Remaining Closure Status**: Completes **`AR5`** and closes the full **`AR1–AR5: DONE`** closure plan (`0` pending phases remaining).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| Bounded, TTL-expiring, workspace-isolated `TesselChangeSessionStore` & zero-clone `session_token` pagination | `crates/tessel-ai/src/change_session_store.rs`, `translator/tessel_change.rs`, `tools/scene.rs`, `mcp/mod.rs`, `crates/tessel-app/src/{tabs.rs, app.rs}` | `VERIFIED_IN_SCOPE` | `ar5_change_session_store_creates_resumes_advances_retires_and_isolates_owners`, `ar5_tessel_change_session_token_paginates_without_resending_targets_and_isolates_workspaces` |
| Per-group `TesselChangeHistory` embedded in `HistoryStack` & empty-burst global `undo()` skip | `crates/tessel-core/src/command/{tessel_change.rs, history.rs, mod.rs}`, `crates/tessel-core/src/lib.rs` | `VERIFIED_IN_SCOPE` | `ar5_per_group_undo_redo_and_inspect_isolate_groups_cleanly` |
| MCP `tessel_change_history` (`inspect`/`undo`/`redo`), **233 MCP tools** / **228 Direct AI**, & `View Renderer` guard parity | `crates/tessel-ai/src/translator/{tessel_change.rs, guards.rs, mod.rs}`, `tools/scene.rs`, `tool_definitions_has_233_unique_tools` | `VERIFIED_IN_SCOPE` | `ar5_tessel_change_history_mcp_inspect_undo_redo_per_group_and_view_renderer_guard` + `tool_definitions_has_233_unique_tools` |
| True lossy VP8 (`quality 1..=99`) & lossless VP8L (`quality == 100`) WebP encoding isolated to `tessel-render` | `Cargo.toml`, `crates/tessel-render/Cargo.toml`, `crates/tessel-render/src/image_encode.rs`, `crates/tessel-ai/src/tools/project.rs` | `VERIFIED_IN_SCOPE` | `ar5_lossy_webp_respects_quality_and_compresses_smaller_than_lossless`, `cargo tree -p tessel-core --depth 1` |
| Monotonic SSE `notifications/progress` streaming for `project_export` (`0..=3`) & `project_convert_legacy` (`0..=3` / `0..=4`) | `crates/tessel-ai/src/translator/{project.rs, mod.rs}`, `crates/tessel-ai/src/mcp/mod.rs`, `crates/tessel-app/src/app.rs` | `VERIFIED_IN_SCOPE` | `ar5_project_export_and_convert_legacy_stream_sse_progress_notifications` |
| Zero `unwrap()`/`expect()` in production code & full workspace gate parity | Static scan across all 17 modified/added `.rs` files (0 violations outside `#[cfg(test)]`) & `705/705` tests | `VERIFIED_IN_SCOPE` | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -- --test-threads=1`, `cargo check -p tessel-core --no-default-features --all-targets` |

---

## 3. Findings

- **AR5 Backlog Closure (`au-013`, `au-019`)**:
  1. **`au-013` (`tessel_change` Session Token & Per-Group `TesselChangeHistory` MCP — `FIXED`)**: Added `TesselChangeSessionStore` (`CHANGE_SESSION_TTL = 300s`, `MAX_TESSEL_CHANGE_SESSION_TARGETS = 16_384`, `MAX_CHANGE_SESSIONS = 16`, `MAX_CHANGE_SESSIONS_PER_OWNER = 4`, `MAX_SINGLE_CHANGE_SESSION_BYTES = 8 MiB`, `MAX_TOTAL_CHANGE_SESSION_BYTES = 32 MiB`, `getrandom` token `tchg_<seq>_<16hex>`, `constant_time_eq` workspace isolation with identical not-found error), `session_token` (zero-clone `Arc<Vec<Value>>` resume + auto-tracking `next_cursor` + auto-retire on completion) and `persist_session` on `tessel_change`, `TesselChangeHistory` embedded in `HistoryStack` with empty-burst skipping in global `undo()`, and `tessel_change_history` MCP tool (`inspect` allowed in `View Renderer`, `undo`/`redo` blocked with `VIEW_RENDERER_READ_ONLY`, bringing surface to **233 MCP tools** / **228 Direct AI**).
  2. **`au-019` (Lossy WebP & Optional SSE Export Progress Streaming — `FIXED`)**: Added `webp = { version = "0.3", default-features = false }` in `tessel-render`, updated `encode_rgba_image` to emit lossy VP8 WebP for `quality 1..=99` and lossless VP8L for `quality == 100`, and propagated `McpDispatchOptions::progress_tx` into `TranslatorRuntime` and `project::execute` to stream monotonic SSE `notifications/progress` milestones for `project_export` (`0..=3`) and `project_convert_legacy` (`0..=3` or `0..=4` with `open_after`).
- **Operational Notes (`P3` / `ARCH` / `QUALITY`)**:
  - **`webp` Static `libwebp` Scope Isolation**: `webp = { version = "0.3", default-features = false }` (which compiles static `libwebp` C bindings) is strictly scoped to `crates/tessel-render/Cargo.toml`. `tessel-core` preserves its 3-dependency headless invariant (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`).
  - **`knl-view sources sync` Deferred**: Local AnchorDB (`127.0.0.1:7448`) was offline (`ECONNREFUSED`) during the AR5 verification run, so `knl-view sources sync` must be executed once AnchorDB is back online.

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit `0`)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit `0`, 0 warnings)
- `cargo test --workspace -- --test-threads=1`: **PASS** (**705/705** passed, 0 failed, 0 ignored — `tessel-core`: 245, `tessel-render`: 94 [59 lib + **35/35 `gpu_smoke`**], `tessel-app`: 149, `tessel-ai`: 136 [132 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`], `tessel-io`: 81 [80 lib + 1 `parser_fuzz_smoke`])
- `cargo check -p tessel-core --no-default-features --all-targets`: **PASS** (exit `0`)
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
- Production `.unwrap()` / `.expect(` scan across all 17 modified/added `.rs` files: **PASS** (0 violations outside `#[cfg(test)]`)
- `knl-view sources sync`: **DEFERRED** (AnchorDB `127.0.0.1:7448` offline `ECONNREFUSED` during run)

---

## 5. Assumptions and Remaining Risks

- `TesselChangeSessionStore` enforces bounded memory (`8 MiB` single session / `32 MiB` global), session count (`16` global / `4` per owner), target cap (`16_384`), and `300s` TTL; expired or evicted sessions require the caller to restart pagination with the full `targets` array.
- `webp` (`0.3`, `default-features = false`) introduces static `libwebp` compilation strictly within `tessel-render` (`image_encode.rs`); cross-compilation toolchains must keep C compiler availability for `tessel-render` builds.
- `knl-view sources sync` remains pending until the local AnchorDB daemon (`127.0.0.1:7448`) is running so source graph symbols/edges reflect the AR5 files.
