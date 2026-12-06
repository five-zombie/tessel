# Audit: Sub-Phase MF1c — Modular Contracts, Cached World Matrix Table (A5), Persistent Two-Level BVH (O3), Two-Tier History & Delta-Journal Rollback (2026-12-06)

- **Severity:** `P2` (Moderate — resolved; `0 P0, 0 P1, 0 P2, 0 P3` open)
- **Class:** `ARCH` / `PERF` / `BUG` (resolved)

---

## 1. Scope

- **Plan Reference**: [`roadmap/post-v5-9-tesselstudio-modular-format-plan.md`](../roadmap/post-v5-9-tesselstudio-modular-format-plan.md) — **Sub-Phase `MF1c` (`DONE`)**, consolidating `A5`, `O3`, `A7`, and `B1`.
- **Inspected (`tessel-core`)**:
  - `crates/tessel-core/src/scene/studio.rs`: `GroupTypeFile` (6 values: `pixel`, `voxel`, `low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`; rejects `high-poly`, enforces `allows_node_kind`, 1-click `upgrade_target`), `GroupPath` (validated canonical path rejecting traversal/backslashes/control chars, serde `TryFrom<String>`), `StudioRenderConfig` (`structural_clay_only`, 3-ring view-range `15/45/100m`, V-Fog sync), `RenderRefEntry` (`OccluderRole`, `BatchingMode`, `CollisionProfile`, `zone_id`, `connected_zones`, `world_aabb`, `dirty`), `ViewRendererHelper` (`CameraWalkNoclip`, `SpawnCharacterHelper`), `ViewRendererState`.
  - `crates/tessel-core/src/scene/transform_cache.rs`: `WorldMatrixTable` (`A5`) keyed by `(scene_uid, transform_gen)` with single-pass memoized topological calculation and O(1) `sync()`.
  - `crates/tessel-core/src/scene/bvh.rs`, `crates/tessel-core/src/mesh/bvh.rs`, `crates/tessel-core/src/mesh/lowpoly.rs`, `crates/tessel-core/src/scene/spatial.rs`: `TwoLevelBvh` (`O3`) with flat TLAS AABB tree, persistent `Arc<MeshBvh>` BLAS cache keyed by `(NodeId, MeshVersion)`, `LowPolyMesh::bvh()` (`OnceLock`), front-to-back child traversal, `MeshBvh::raycast_max_t` & `query_aabb_triangles`, `BvhColliderCandidate`, upgraded `SceneRaycastCache` & TLAS-accelerated `check_scene_overlaps`.
  - `crates/tessel-core/src/command/memory.rs`: `DEFAULT_MAX_HISTORY_BYTES` (`128 MiB`) and heap byte estimators (`A7`).
  - `crates/tessel-core/src/command/journal.rs`: standalone zero-clone `DeltaJournal` (`B1`).
  - `crates/tessel-core/src/command/tessel_change.rs`: `ChangeId`, `LocalTurnRecord`, `SceneChangeLog`, `GlobalChangeNode::{StudioGlobal, SceneBurst}`, `TesselChangeHistory` (non-contiguous burst splitting, global Undo/Redo cursor traversal, mid-undo truncation updating `time_range_ms[1]`, FIFO byte-cap eviction), `TesselChangeBudget` (`max_targets`, `gpu_rebuild_budget`, `execution_deadline_ms`, `dry_run`), `TesselChangeTarget`, `TesselChangePageResult`, and atomic paginated `execute_paginated`.
  - `crates/tessel-core/src/command/history.rs`: `HistoryStack` upgraded with `128 MiB` byte-cap FIFO eviction (`A7`) and lossless zero-clone Delta-Journal rollback batch (`begin_rollback_batch` / `commit_rollback_batch` / `rollback_batch` / `run_atomic_batch`, `B1`).
  - `crates/tessel-core/src/error.rs`, `crates/tessel-core/src/scene/state.rs`, `crates/tessel-core/src/command/bus/{mod.rs, scene_cmd.rs, revert.rs, character_cmd.rs, mesh_cmd.rs, pixel_cmd.rs, voxel_cmd.rs}`: strict `ViewRendererReadOnly` lock across `Command::apply`, `UndoDelta::revert`, and `preview_node_transform`; modular commands (`SetViewRenderer`, `SetStudioRenderConfig`, `UpsertRenderRef`, `RemoveRenderRef`, `SetGroupTypeFile`); fine-grained `mark_command_revision()` preserving domain generation counter isolation.
  - **Skills used**: `architecture-and-config-hygiene`, `data-integrity-and-lifecycle`, `performance-and-resource-efficiency`, `business-logic-and-input-validation`.
- **Out of scope**:
  - `api-contracts-and-integrations` (`tessel-io` bundel `.tessel`/`.tesselstudio` serializers in `MF2a`), rendering pipeline shaders (`MF4b`), UI views (`MF5c`/`MF5d`), MCP handlers (`MF6`).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `GroupTypeFile` enforces 6 valid tiers (`pixel`, `voxel`, `low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`), rejects `high-poly`, validates `allows_node_kind()`, and provides 1-click `upgrade_target()` | `crates/tessel-core/src/scene/studio.rs:18-114` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`155 passed`) |
| `GroupPath` validates canonical relative paths rejecting backslashes, directory traversal (`..`), absolute paths, and control characters via serde `TryFrom<String>` | `crates/tessel-core/src/scene/studio.rs:120-195` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`155 passed`) |
| `WorldMatrixTable` (`A5`) caches scene transform hierarchies keyed by `(scene_uid, transform_gen)` with topological memoization and $O(1)$ `sync()` | `crates/tessel-core/src/scene/transform_cache.rs:1-180` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`155 passed`) |
| `TwoLevelBvh` (`O3`) combines a flat TLAS AABB tree with persistent `Arc<MeshBvh>` BLAS cache (`OnceLock` on `LowPolyMesh`), front-to-back traversal, and TLAS raycast/overlap acceleration | `crates/tessel-core/src/scene/bvh.rs`, `crates/tessel-core/src/mesh/bvh.rs` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`155 passed`) |
| `HistoryStack` and `TesselChangeHistory` enforce a `128 MiB` memory heap byte cap (`A7`) via FIFO eviction | `crates/tessel-core/src/command/memory.rs`, `crates/tessel-core/src/command/history.rs`, `crates/tessel-core/src/command/tessel_change.rs` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`155 passed`) |
| `DeltaJournal` (`B1`) provides lossless zero-clone journaled rollback batches (`begin_rollback_batch`/`commit_rollback_batch`/`rollback_batch`) | `crates/tessel-core/src/command/journal.rs`, `crates/tessel-core/src/command/history.rs` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`155 passed`) |
| Two-tier history (`tessel_change` <-> `scene_change`) supports non-contiguous burst splitting, global Undo/Redo cursor traversal, mid-undo truncation updating `time_range_ms[1]`, and paginated `execute_paginated` with budgets | `crates/tessel-core/src/command/tessel_change.rs:1-680` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`155 passed`) |
| Strict `ViewRendererReadOnly` mode locks out all non-view commands across `Command::apply`, `UndoDelta::revert`, and `preview_node_transform` | `crates/tessel-core/src/command/bus/mod.rs, crates/tessel-core/src/command/bus/revert.rs, crates/tessel-core/src/scene/state.rs` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`155 passed`) |
| `tessel-core` remains strictly headless (`glam`, `serde`, `thiserror` only) | `cargo tree -p tessel-core --depth 1` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core --depth 1` |

---

## 3. Findings & Self-Audit Closure

### `architecture-and-config-hygiene`
- **F-01 (`CLOSED` | `Severity: P2 | Class: ARCH`)**:
  - **Finding**: `GlobalChangeNode::StudioGlobal` (`crates/tessel-core/src/command/tessel_change.rs`) stored `Command` and `UndoDelta` inline (`>= 792 bytes`) next to the lightweight `SceneBurst` variant (`>= 72 bytes`), triggering `clippy::large_enum_variant` and inflating every `GlobalChangeNode` slot in `tessel_change`.
  - **Fix**: Boxed `command: Box<Command>` and `delta: Box<UndoDelta>` inside `GlobalChangeNode::StudioGlobal`, shrinking `GlobalChangeNode` layout and resolving `clippy::large_enum_variant`.
- **F-02 (`CLOSED` | `Severity: P2 | Class: BUG`)**:
  - **Finding**: `SceneState::mark_modified()` bumped all 4 domain generation counters (`render_settings_gen`, `geometry_gen`, `transform_gen`, `lighting_gen`) on every Command Bus `apply`/`revert` right after `bump_generation_counters_for_delta`, defeating fine-grained generation isolation (e.g. `SetLightDirection` inadvertently bumped `geometry_gen`/`transform_gen` and `SetVoxels` inadvertently bumped `render_settings_gen`).
  - **Fix**: Added `SceneState::mark_command_revision()` (advancing only `revision` and `dirty_viewport`) and wired all 6 Command Bus dispatchers (`scene_cmd.rs`, `voxel_cmd.rs`, `pixel_cmd.rs`, `mesh_cmd.rs`, `character_cmd.rs`, `revert.rs`) to call it after `bump_generation_counters_for_delta`, while keeping `mark_modified()` bumping all 4 counters for raw-mutation callers.

---

## 4. Validation Performed

| Gate | Command | Result |
|---|---|---|
| Formatting | `cargo fmt --check` | Exit `0` (clean) |
| Static Analysis | `cargo clippy --workspace --all-targets -- -D warnings` | Exit `0` (`0` warnings) |
| `tessel-core` Unit Tests | `cargo test -p tessel-core` | Exit `0` — **155 passed, 0 failed, 0 ignored** |
| Workspace Regression Suite | `cargo test --workspace` | Exit `0` — **483 passed, 0 failed, 0 ignored** (`tessel-core`: 155, `tessel-app`: 118, `tessel-ai`: 112, `tessel-io`: 59, `tessel-render`: 39 including 16 `gpu_smoke`) |
| Performance Budget Bench | `cargo bench -p tessel-core` | Exit `0` — `greedy_mesh_chunk_16x16x16: 144.712µs` (`< 0.5 ms` target) |
| Headless Invariant | `cargo tree -p tessel-core --depth 1` | Exit `0` — `glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21` only |
| Graph Sync | `knl-view sources sync` | Exit `0` |

---

## 5. Assumptions and Remaining Risks

- **Consumer Wiring (`MF2a`, `MF4b`, `MF5c`, `MF6`)**: `GroupTypeFile`, `StudioRenderConfig`, `TwoLevelBvh`, and `TesselChangeHistory` are fully implemented and tested in `tessel-core`; wiring them into `tessel-io` serialization (`MF2a`), `tessel-render` structural clay shader (`MF4b`), `tessel-app` View Renderer UI (`MF5c`), and `tessel-ai` MCP guards (`MF6`) is scheduled in Waves 2–4. Impact: low.

---

## 6. Tessel Pre-Merge Checklist

- [x] Blast radius inspected via `knl-view sources trace` before editing; source graph synced via `knl-view sources sync` after edits.
- [x] Zero `unwrap()`/`expect()` outside `#[cfg(test)]`; errors use `thiserror`.
- [x] `tessel-core` imports no `wgpu`/`winit`/`egui`/`tokio`/`reqwest`.
- [x] Scene mutations go through `Command` (undoable & deterministic).
- [x] SRP + anchor layout kept (`studio.rs`, `transform_cache.rs`, `bvh.rs`, `memory.rs`, `journal.rs`, `tessel_change.rs`).
- [x] Coordinate conventions kept (`+Y` up, `+Z` front, CCW winding, `1 voxel = 0.1 m`).
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`483/483`), `cargo bench -p tessel-core`, and `cargo tree -p tessel-core --depth 1` all pass; all findings closed (`0` open).
