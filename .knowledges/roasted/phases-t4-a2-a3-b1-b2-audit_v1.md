# Audit: Phases T4, A2, A3, B1, B2 (2026-12-02)

- **Severity (Initial Highest):** `Critical` (3 Critical, 6 High, 4 Medium/Partial, 7 Low discovered during audit)
- **Severity (Post-Remediation):** `None` (All 20 findings fixed and verified with regression tests; 405/405 tests passing, 0 clippy warnings, 9/9 `verify_t3.py` checks passing)
- **Class:** `SECURITY` / `API_CONTRACT` / `DATA_INTEGRITY` / `PERF` / `ARCHITECTURE`

## 1. Scope

Inspected:
- **Phase A2 (4K Pixel Dirty-Rect & Tile-Diff Undo)**: `crates/tessel-core/src/pixel/{nano.rs, layer.rs, ops.rs, canvas.rs}`, `crates/tessel-core/src/command/bus/{mod.rs, pixel_cmd.rs, revert.rs, tests.rs}`, `crates/tessel-render/src/{pixel_pass.rs, viewport.rs}`, `crates/tessel-render/tests/gpu_smoke.rs`.
- **Phase A3 (3D Draft Mode, Per-Chunk/Per-Node Caching, Shadow & Inactive Viewport Caching)**: `crates/tessel-core/src/voxel/{volume.rs, mesher.rs}`, `crates/tessel-core/src/mesh/{lowpoly.rs, sculpt.rs, ops/primitives.rs, ops/topology.rs}`, `crates/tessel-core/src/scene/state.rs`, `crates/tessel-core/src/command/bus/{scene_cmd.rs, mesh_cmd.rs, character_cmd.rs}`, `crates/tessel-io/src/mesh_io.rs`, `crates/tessel-render/src/{mesh_pass.rs, viewport.rs}`, `crates/tessel-app/src/{app.rs, ui/top_bar.rs, ui/viewport.rs, ui/inspector.rs}`.
- **Phases B1 & B2 (MCP Ergonomics, Spatial/Batch/Checkpoints, Mode-Scoped Toolsets, Screenshot Alignment)**: `crates/tessel-ai/src/{lib.rs, headless.rs, mcp/mod.rs, tools/{mod.rs, mesh.rs, project.rs, scene.rs}, translator/{mod.rs, mesh.rs, scene.rs}}`, `crates/tessel-app/src/{app.rs, ui/mcp_dialog.rs}`.
- **Phase T4 (External Tester Audit Closure)**: Cross-crate regression gates (`cargo fmt`, `cargo clippy`, `cargo test`, `cargo tree`, `tester-kit/scripts/verify_t3.py`).
- **Audit Skills Applied**: `application-security-and-isolation`, `api-contracts-and-integrations`, `business-logic-and-input-validation`, `data-integrity-and-lifecycle`, `performance-and-resource-efficiency`, `architecture-and-config-hygiene`.

Out of scope:
- **Phases B3 (remaining UX enhancements beyond committed baseline), C1–C3, D1–D3** — tracked in `.knowledges/roadmap/post-v5-9-external-feedback-plan.md` (`OUT_OF_SCOPE`: not requested in this milestone).
- **Windows / macOS / Blender / Three.js clean-machine smoke runs** — host is Linux Wayland/Vulkan with Godot 4.7.2 (`OUT_OF_SCOPE`: clean-machine sign-off remains documented in `.knowledges/docs/release-engineering.md`).

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| Zero `unwrap()` / `expect()` added in production code | `git diff` scan across all modified non-test Rust files: `0` production `unwrap()`/`expect()` | `VERIFIED_IN_SCOPE` | `git diff` inspection + `cargo clippy --workspace --all-targets -- -D warnings` |
| `tessel-core` remains strictly headless | `cargo tree -p tessel-core --depth 1` -> `glam`, `serde`, `thiserror` only | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core --depth 1` |
| All 193 MCP tools keep schema-to-handler parity and accept `node_name` where `node_id` exists | `crates/tessel-ai/src/tools/mod.rs` (`tool_definitions_has_193_unique_tools`, `mcp_schema_to_handler_parity_for_all_tools`) | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`tessel-ai` 97/97) |
| Mode-scoped toolsets enforced on `tools/list`, `tools/call`, Live HTTP MCP, and nested `scene_batch` | `crates/tessel-ai/src/mcp/mod.rs:39-59, 170-185, 217-225`, `translator/scene.rs:407-420`, `mcp::tests::b2_mode_scoped_toolsets_enforce_tools_call_and_filter_tools_list` | `VERIFIED_IN_SCOPE` | Unit tests covering `scene_batch`, `tools/list` intersection, and `UNKNOWN_TOOL` |
| 4K Pixel dirty-rect partial upload matches full render bit-identically and invalidates across `ReplaceSceneState` | `crates/tessel-render/tests/gpu_smoke.rs:940-1075` (`smoke_a2_pixel_dirty_rect_partial_upload_matches_full_render`) | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`gpu_smoke` 11/11) |
| 3D Draft Mode, per-chunk voxel rebuild, per-node low-poly cache, shadow cache, and inactive viewport cache work without stale frames | `crates/tessel-render/tests/gpu_smoke.rs:1077-1317` (`smoke_a3_draft_mode_chunk_rebuild_shadow_and_viewport_caching`) | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`gpu_smoke` 11/11) |
| T3/T4 MCP & headless CLI verification script passes all checks | `python3 tester-kit/scripts/verify_t3.py ./target/release/tessel` -> 9/9 `[PASS]` | `VERIFIED_IN_SCOPE` | Release build + `verify_t3.py` |

## 3. Findings & Verified Remediations

### 3.1 `application-security-and-isolation`
- **`[C1 — Critical]` `CONTRADICTED_IN_SCOPE` -> FIXED**: `scene_batch` bypassed active `tool_modes` filtering because sub-calls invoked `execute_tool_call` directly without checking `check_tool_mode_allowed`.
  - **Fix**: Added `execute_tool_call_with_modes` in `crates/tessel-ai/src/translator/mod.rs`, propagated `tool_modes` into `translator/scene.rs`, and enforced `check_tool_mode_allowed(sub_name, tool_modes)` on every `scene_batch` sub-call before `dry_run` or execution. Verified by `mcp::tests::b2_mode_scoped_toolsets_enforce_tools_call_and_filter_tools_list`.
- **`[H1 — High]` `CONTRADICTED_IN_SCOPE` -> FIXED**: `tools/list` with client-supplied `params.modes` / `params.toolsets` ignored server `options.tool_modes` and widened the returned toolset.
  - **Fix**: Intersected requested `modes` with `options.tool_modes` in `crates/tessel-ai/src/mcp/mod.rs`, returning an empty `tools` array when the intersection is empty (never falling back to all tools). Verified by unit test.

### 3.2 `api-contracts-and-integrations`
- **`[H3 — High]` `PARTIAL` -> FIXED**: `viewport_screenshot`, `viewport_screenshot_grid`, and `viewport_render_bookmarks` defaulted `draft_mode` to `false` instead of inheriting `scene.draft_mode`, and live framebuffer readback eligibility did not verify `effective_draft_mode == scene.draft_mode`.
  - **Fix**: Added `draft_mode_explicit: Option<bool>`, `effective_draft_mode(&SceneState)`, and `prefers_live_framebuffer_for_scene(&SceneState)` in `crates/tessel-ai/src/headless.rs`; defaulted grid/bookmarks `draft_mode` to `scene.draft_mode`; updated `live_fb_eligible` in `crates/tessel-app/src/app.rs`. Verified by unit test.
- **`[M1 — Partial]` `PARTIAL` -> FIXED**: `enrich_node_name_schemas` left empty `"required": []` arrays after removing `"node_id"`, and `viewport_set_shading_mode` / `mesh_join` descriptions did not state required parameter alternatives explicitly.
  - **Fix**: Removed empty `"required"` keys in `crates/tessel-ai/src/tools/mod.rs` and clarified descriptions in `tools/project.rs` and `tools/mesh.rs`.
- **`[L2 — Low]` `PARTIAL` -> FIXED**: `check_tool_mode_allowed` returned a misleading disabled-mode error for unknown tool names under active `tool_modes`, and `initialize` advertised `"listChanged": true` without pushing change notifications.
  - **Fix**: Added cached `is_known_tool_name` check returning `AiError::UnknownTool` (`UNKNOWN_TOOL`) first, and set `"listChanged": false` in `crates/tessel-ai/src/mcp/mod.rs`. Verified by unit test.

### 3.3 `business-logic-and-input-validation`
- **`[H2 — High]` `CONTRADICTED_IN_SCOPE` -> FIXED**: Potential `u32` overflow in `PixelRect::split_into_tiles`, `PixelPass::upload_canvas_region` row stride (`width * 4`), and `PixelLayer::restore_tile_rle` pixel count validation.
  - **Fix**: Performed `split_into_tiles` arithmetic in `u64` (`crates/tessel-core/src/pixel/nano.rs`), used `width.checked_mul(4)` in `crates/tessel-render/src/pixel_pass.rs`, and added `validate_tile_rle` + `checked_add` length checks in `crates/tessel-core/src/pixel/layer.rs`.
- **`[H4 — High]` `CONTRADICTED_IN_SCOPE` -> FIXED**: `join_meshes` lacked vertex/face caps against DoS via large glob joins, and `mesh_join` counted `target_node_id` in `joined_sources` when passed in `source_node_ids`.
  - **Fix**: Added `MAX_JOIN_VERTICES = 262_144` / `MAX_JOIN_FACES = 262_144` bounds in `crates/tessel-core/src/mesh/ops/topology.rs` and filtered `nid != target_node_id` in `crates/tessel-ai/src/translator/mesh.rs`. Verified by unit tests.
- **`[F7.4 — Low]` `PARTIAL` -> FIXED**: `emit_merged_mask` in `crates/tessel-core/src/voxel/mesher.rs` used wrapping `+=` instead of `saturating_add` on quad run lengths.
- **`[L4 — Low]` `PARTIAL` -> FIXED**: `Command::SetNodeParent` checked ancestor depth only, allowing a tall child subtree to exceed `MAX_NODE_HIERARCHY_DEPTH`.
  - **Fix**: Computed descendant subtree height in `crates/tessel-core/src/command/bus/scene_cmd.rs` and verified with unit test.

### 3.4 `data-integrity-and-lifecycle`
- **`[F1 — Critical]` `CONTRADICTED_IN_SCOPE` -> FIXED**: `PixelDirtyTracker` lacked a unique identity across `Clone`/`Deserialize`/`ReplaceSceneState`, allowing stale GPU pixel textures when two canvases shared `node_id` and `generation == 0`.
  - **Fix**: Added `AtomicU64`-backed `tracker_uid` on `PixelDirtyTracker` (`crates/tessel-core/src/pixel/canvas.rs`) and tracked `tracker_uid` inside `PixelUploadState` (`crates/tessel-render/src/viewport.rs`). Verified by `tessel-core` and `gpu_smoke` regression tests.
- **`[F2 — Critical]` `CONTRADICTED_IN_SCOPE` -> FIXED**: Direct vertex/skin-weight mutations in `apply_sculpt_stroke`, `character_cmd.rs` (`ReparentBone`/`RemoveBone`), and interactive sculpt restore (`ui/viewport.rs`) did not bump `LowPolyMesh::version()`, risking stale 3D GPU meshes.
  - **Fix**: Added `mesh.mark_dirty()` in `sculpt.rs` and `ui/viewport.rs`, and called `bump_mesh_versions_for_delta` in `character_cmd.rs`. Verified by unit tests.
- **`[F3 — High]` `CONTRADICTED_IN_SCOPE` -> FIXED**: Per-node 3D mesh cache fingerprints omitted rig skinning bindings (`bindings`, `node_bone_masks`, `unrigged_nodes`, `bind_pose_hash`).
  - **Fix**: Added `hash_rig_skin_config` and `hash_node_skin_binding` into `base_fp`/`node_fp` in `crates/tessel-render/src/viewport.rs`. Verified in `gpu_smoke`.
- **`[F4 — High]` `CONTRADICTED_IN_SCOPE` -> FIXED**: `upload_custom_meshes` skipped setting `any_changed = true` when a cached mesh became empty (`vertices.is_empty()`), leaving stale shadow-map state.
  - **Fix**: Marked `any_changed = true` on fingerprint mismatch before the empty check in `crates/tessel-render/src/mesh_pass.rs`.
- **`[F5 — High]` `CONTRADICTED_IN_SCOPE` -> FIXED**: Deleting the last pixel canvas or encountering a partial upload error could hit a stale `ViewportFrameCacheKey`.
  - **Fix**: Added `has_active_pixel_canvas` to `ViewportFrameCacheKey` and bumped `geometry_sync_generation` on pixel upload error in `crates/tessel-render/src/viewport.rs`.
- **`[F6 — Medium]` `PARTIAL` -> FIXED**: `composite_*_rect_into` returned `()` instead of the clamped `PixelRect`, risking dimension mismatch if caller passed unclamped bounds.
  - **Fix**: Returned `Option<PixelRect>` from `composite_frame_rgba_rect_into` and `composite_viewport_rgba_rect_with_scratches` (`crates/tessel-core/src/pixel/canvas.rs`).
- **`[F7.3 — Medium]` `PARTIAL` -> FIXED**: `hash_camera_3d` omitted `cam.near` and `cam.far`.
  - **Fix**: Hashed `cam.near` and `cam.far` in `crates/tessel-render/src/viewport.rs`.
- **`[L3 — Low]` `PARTIAL` -> FIXED**: `UndoDelta::RestorePixelTiles` mutated tiles sequentially without pre-validation.
  - **Fix**: Pre-validated all tile snapshots via `validate_tile_rle` before mutating any pixel in `crates/tessel-core/src/command/bus/revert.rs`. Verified by unit test.

### 3.5 `performance-and-resource-efficiency`
- **`[F8 — High]` `CONTRADICTED_IN_SCOPE` -> FIXED**: In `AppMode::Pixel`, `sync_scene_with_draft` still incremented `overlay_generation` and reconfigured 3D MSAA sample count, defeating `ViewportFrameCacheKey` in Pixel mode.
  - **Fix**: Gated `set_sample_count` and `overlay_pass` sync on `!is_pixel_mode` (`overlay_generation = 0` in Pixel mode) in `crates/tessel-render/src/viewport.rs`. Verified in `gpu_smoke` (`viewport_render_count() == 1` on repeated Pixel frame).
- **`[F9 — Medium]` `PARTIAL` -> FIXED**: Non-geometry edits (e.g. `SelectNode`) rebuilt and re-uploaded the batched opaque mesh and default 1×1 textures/palette every sync, invalidating the shadow map cache.
  - **Fix**: Added `last_batched_opaque_fp` caching in `viewport.rs`, single-init 1×1 default textures + stack arrays + `last_palette_hash` gating in `mesh_pass.rs`, and `dirty_viewport = true` on `stick_gizmo` changes in `ui/inspector.rs`. Verified in `gpu_smoke`.
- **`[F10.1 / F10.3 / F10.4 — Low]` `PARTIAL` -> FIXED**: Pixel scratch buffers retained peak memory after deleting canvases, `VoxelChunkVersions::per_chunk` retained removed empty chunk keys, and `hash_morph_weights` cloned strings unnecessarily when empty.
  - **Fix**: Shrank all 3 pixel scratch buffers when no canvas is active (`viewport.rs`), bounded/pruned `chunk_versions.per_chunk` on chunk removal (`volume.rs`), and skipped sorting/cloning when `rig.morph_weights.is_empty()` (`viewport.rs`).

### 3.6 `architecture-and-config-hygiene`
- **`[M2a — Medium]` `PARTIAL` -> FIXED**: `LowPolyMesh::version` field and `MeshVersion` were exposed publicly across crate boundaries.
  - **Fix**: Made `MeshVersion` and `LowPolyMesh::version` `pub(crate)`, added `LowPolyMesh::from_geometry(...)` for `tessel-io/src/mesh_io.rs`.
- **`[F10.2 / L1 — Low]` `PARTIAL` -> FIXED**: Dead legacy helpers (`flood_fill_layer_in_place`, `UndoDelta::RestorePixelLayerRle`) remained unused after migrating to tile-diff RLE undo.
  - **Fix**: Removed both dead symbols across `tessel-core`.

## 4. Validation Performed

All 5 workspace verification gates executed after the final audit fix & regression tests:
1. `cargo fmt --check` -> **PASS** (exit `0`)
2. `cargo clippy --workspace --all-targets -- -D warnings` -> **PASS** (exit `0`, 0 warnings)
3. `cargo test --workspace` -> **PASS** (exit `0`, **405 passed / 0 failed / 0 ignored**):
   - `tessel-ai`: 97 unit + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke` = 101 passed
   - `tessel-app`: 101 passed
   - `tessel-core`: 129 passed
   - `tessel-io`: 48 unit + 1 `parser_fuzz_smoke` = 49 passed
   - `tessel-render`: 14 unit + 11 `gpu_smoke` = 25 passed
4. `cargo tree -p tessel-core --depth 1` -> **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
5. `cargo build --release && python3 tester-kit/scripts/verify_t3.py ./target/release/tessel` -> **PASS** (9/9 checks passing)
6. `knl-view sources sync` -> **PASS** (source graph synchronized after final edits)

## 5. Assumptions and Remaining Risks

- **Cross-platform / external engine sign-off**: Linux Wayland/Vulkan, Godot 4.7.2, headless CLI, and Live/Stdio MCP are verified locally; Windows DX12/Vulkan, macOS Metal, Blender 4.x, and Three.js clean-machine smoke runs remain explicitly tracked in `.knowledges/docs/release-engineering.md`.
- **4K interactive profiling on integrated GPUs**: Partial tile dirty-rect upload, Draft Mode MSAA/shadow/glass bypass, and inactive viewport caching are proven via GPU smoke counters and bit-identical readback tests; frame-time micro-profiling on low-power iGPU hardware under sustained 4K brush strokes can be captured during release QA.

## 6. Tessel Pre-Merge Checklist

- [x] Blast radius inspected before editing; source graph synced after the last edit (`knl-view sources sync`).
- [x] Zero `unwrap()`/`expect()` outside `#[cfg(test)]`; errors use `thiserror`.
- [x] `tessel-core` imports no `wgpu`/`winit`/`egui`/`tokio`/`reqwest`.
- [x] All scene mutations go through `Command` (undoable, deterministic).
- [x] SRP + anchor layout kept (`nano.rs`, sub-unit, unit, `ops.rs`, `commands.rs`).
- [x] Coordinate/export rules kept (`+Y` up, `+Z` front, CCW, `1 voxel = 0.1m`).
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` all pass; findings carry evidence statuses.
