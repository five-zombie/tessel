# Audit: Sub-Phases MF1a & MF1b — CoW State, Cached Bounds, Generation Counters & Binary Greedy Meshing (2026-12-04)

- **Severity:** `P2` (Moderate — resolved; `0 P0, 0 P1, 0 P2, 0 P3` open)
- **Class:** `BUG` / `PERF` (resolved)

---

## 1. Scope

- **Plan Reference**: [`roadmap/post-v5-9-tesselstudio-modular-format-plan.md`](../roadmap/post-v5-9-tesselstudio-modular-format-plan.md) — **Sub-Phases `MF1a` & `MF1b` (`DONE`)**, consolidating `A1`, `A2`, `A3`, `A4`, `O4`, and `B6`.
- **Inspected**:
  - `crates/tessel-core/src/voxel/chunk.rs` (`VoxelChunk::raw_cells` internal slice accessor)
  - `crates/tessel-core/src/voxel/volume.rs` (`VoxelVolume::chunks` `BTreeMap<ChunkCoord, Arc<VoxelChunk>>` Copy-on-Write via `Arc::make_mut`, `share_chunk`, `VoxelChunkVersions` preservation across `Clone`, `CachedVoxelBounds` `OnceLock` with incremental insert/boundary-remove updates)
  - `crates/tessel-core/src/voxel/mesher.rs` (`PaddedChunkStaging` `18x18x18` stack staging buffer, `emit_binary_merged_mask_16` `u16` bitmask greedy merger, `emit_greedy_quad`, `greedy_mesh_chunk_split` zero-heap-per-slice pipeline, and `mf1b_binary_chunk_mesher_matches_full_volume_across_all_26_neighbors_and_glass` parity test)
  - `crates/tessel-core/src/mesh/lowpoly.rs`, `crates/tessel-core/src/mesh/texture.rs`, `crates/tessel-core/src/mesh/ops/edit.rs`, `crates/tessel-core/src/mesh/ops/topology.rs` (`MeshVersion` preservation across `Clone`, `CachedMeshBounds` `OnceLock` reset on `Clone` & invalidated on `mark_dirty`/`invalidate_bounds`/`normalize_imported_mesh`/`weld_vertices`, `LowPolyMesh::share`/`cow_mut`, `MeshTexture::share`/`cow_mut`)
  - `crates/tessel-core/src/scene/state.rs`, `crates/tessel-core/src/scene/spatial.rs` (`SceneGenerationCounters` monotonic `u64` `render_settings_gen`/`geometry_gen`/`transform_gen`/`lighting_gen`, `replace_preserving_uid` monotonic advance, preview & playback mutators, and $O(1)$ `mesh.bounds()` / `vol.bounds()` usage in `node_world_bounds_inner` & `subtree_world_bounds_under`)
  - `crates/tessel-core/src/command/bus/mod.rs`, `scene_cmd.rs`, `voxel_cmd.rs`, `pixel_cmd.rs`, `mesh_cmd.rs`, `character_cmd.rs`, `revert.rs`, `tests.rs` (`Arc<LowPolyMesh>` / `Arc<MeshTexture>` / `Arc<VoxelVolume>` snapshots in `UndoDelta`, `bump_generation_counters_for_delta`, and `mf1a_*` regression tests)
  - `crates/tessel-core/benches/perf_budget.rs` (`greedy_mesh_chunk_16x16x16` benchmark verifying `< 0.5 ms` budget)
  - **Skills used**: `performance-and-resource-efficiency`, `business-logic-and-input-validation`, `data-integrity-and-lifecycle`, `architecture-and-config-hygiene`.
- **Out of scope**:
  - `api-contracts-and-integrations` (external wire/file schemas unchanged; `contract_change: false`), `application-security-and-isolation`, `evidence-led-concurrency-and-delivery`, `observability-and-audit-trail`, `resilience-and-error-handling`, visual web/blender skills.

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `VoxelVolume::clone()` shares `Arc<VoxelChunk>` pointers and preserves `VoxelChunkVersions`, detaching only mutated chunks via `Arc::make_mut` while no-op `set()` calls do not trigger copies | `crates/tessel-core/src/voxel/volume.rs:165-192`, `crates/tessel-core/src/command/bus/tests.rs` (`mf1a_cow_sharing_and_version_preservation_across_clone`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`145 passed`) |
| `LowPolyMesh` and `MeshTexture` preserve `MeshVersion` across `Clone`, support `Arc` CoW via `share()`/`cow_mut()`, and store `Arc` snapshots in `UndoDelta` | `crates/tessel-core/src/mesh/lowpoly.rs:12-27, 236-245`, `crates/tessel-core/src/mesh/texture.rs:357-366`, `crates/tessel-core/src/command/bus/mod.rs:802-960` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`145 passed`) |
| `CachedMeshBounds` and `CachedVoxelBounds` compute local AABBs lazily via `OnceLock`, reset cleanly on `Clone` / `mark_dirty()` / `invalidate_bounds()` / boundary voxel removal, and accelerate `node_world_bounds` | `crates/tessel-core/src/mesh/lowpoly.rs:33-46, 260-310`, `crates/tessel-core/src/voxel/volume.rs:53-72, 211-249`, `crates/tessel-core/src/scene/state.rs:1410-1428` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`145 passed`) |
| Monotonic `u64` generation counters (`render_settings_gen`, `geometry_gen`, `transform_gen`, `lighting_gen`) advance across `Command::apply`, `UndoDelta::revert`, `replace_preserving_uid`, and live previews | `crates/tessel-core/src/scene/state.rs:941-1148`, `crates/tessel-core/src/command/bus/mod.rs:1340-1455`, `crates/tessel-core/src/command/bus/tests.rs` (`mf1a_cached_local_bounds_and_generation_counters`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`145 passed`) |
| `greedy_mesh_chunk_split` stages `16x16x16` + 26 neighbor halos into a `5,832 B` stack array and merges slices via `u16` bitmasks with zero per-slice heap allocations, matching full-volume split meshing surface area and cross-chunk AO | `crates/tessel-core/src/voxel/mesher.rs:412-765, 1059-1166` (`mf1b_binary_chunk_mesher_matches_full_volume_across_all_26_neighbors_and_glass`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`145 passed`) |
| Single-chunk Binary Greedy Meshing completes in `100.511 us` (`< 0.5 ms` budget in `docs/testing-strategy.md` §3) | `crates/tessel-core/benches/perf_budget.rs:19-38` (`greedy_mesh_chunk_16x16x16: 100.511µs`) | `VERIFIED_IN_SCOPE` | `cargo bench -p tessel-core` |
| `tessel-core` remains strictly headless (`glam`, `serde`, `thiserror` only) | `cargo tree -p tessel-core --depth 1` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core --depth 1` |

---

## 3. Findings

### `data-integrity-and-lifecycle`
- **F-01 (`PARTIAL` -> `CLOSED` | `Severity: P2 | Class: BUG`)**:
  - **Finding**: In `crates/tessel-core/src/command/bus/mod.rs` (`bump_generation_counters_for_delta`) and `crates/tessel-core/src/scene/state.rs` (`preview_node_transform`, `advance_animation_playback`), `RestoreNodeVisibility`, `RestoreNodeTransform`, `RestoreNodeParent`, and `RestoreAnimationPlayback` advanced `geometry_gen` / `transform_gen` without advancing `lighting_gen` and `render_settings_gen`. Because `select_active_scene_lights` (`crates/tessel-core/src/scene/light.rs`) evaluates `NodeKind::Light` effective visibility (including parent `Group` visibility and animated `VisibilityTrack`) and world position/direction (including parent transforms and `ParentSwitchTrack`), an $O(1)$ `render_settings_gen` check in `MF4a` would miss light visibility/transform updates.
  - **Fix**: Updated `bump_generation_counters_for_delta` (`RestoreNodeVisibility`, `RestoreNodeTransform`, `RestoreNodeParent`, `RestoreAnimationPlayback`), `preview_node_transform`, and `advance_animation_playback` to also advance `lighting_gen` and `render_settings_gen`, and added assertions in `mf1a_cached_local_bounds_and_generation_counters`.

### `business-logic-and-input-validation`
- **F-02 (`PARTIAL` -> `CLOSED` | `Severity: P2 | Class: BUG`)**:
  - **Finding**: `PaddedChunkStaging::get_local` (`crates/tessel-core/src/voxel/mesher.rs:506`) cast `(lx + 1) as usize` directly without checking for `lx < -1` or upper bounds `>= PADDED_CHUNK_DIM`, which could wrap negative values to `usize::MAX` and panic on multiplication in debug builds if ever called with out-of-range local coordinates.
  - **Fix**: Replaced unchecked casts with `usize::try_from(lx.checked_add(1)?).ok()?` and explicit `< PADDED_CHUNK_DIM` bounds checks so `get_local` fails closed with `None` on any out-of-bounds input.
- **F-03 (`PARTIAL` -> `CLOSED` | `Severity: P3 | Class: BUG`)**:
  - **Finding**: `CachedMeshBounds` initially derived `Clone` by cloning `OnceLock`, which would preserve stale bounds if a cloned `LowPolyMesh` had its `vertices` mutated before `mark_dirty()`, and `normalize_imported_mesh` (`edit.rs`) / `weld_vertices` (`topology.rs`) mutated `vertices` in place without invalidating cached bounds between intermediate steps.
  - **Fix**: Implemented `Clone` for `CachedMeshBounds` to return `Self::default()` (uninitialized `OnceLock`) and added explicit `invalidate_bounds()` calls in `normalize_imported_mesh` and `weld_vertices`.

---

## 4. Validation Performed

| Gate | Command | Result |
|---|---|---|
| Formatting | `cargo fmt --check` | Exit `0` (clean) |
| Static Analysis | `cargo clippy --workspace --all-targets -- -D warnings` | Exit `0` (`0` warnings) |
| `tessel-core` Unit Tests | `cargo test -p tessel-core` | Exit `0` — **145 passed, 0 failed, 0 ignored** |
| Workspace Regression Suite | `cargo test -j 2 -p tessel-io && cargo test -j 2 -p tessel-render && cargo test -j 2 -p tessel-ai && cargo test -j 2 -p tessel-app` | Exit `0` — **470 passed, 0 failed, 0 ignored** (`tessel-core`: 145, `tessel-app`: 118, `tessel-ai`: 112, `tessel-io`: 59, `tessel-render`: 36 / `16` `gpu_smoke`) |
| Performance Budget Bench | `cargo bench -p tessel-core` | Exit `0` — `greedy_mesh_chunk_16x16x16: 100.511µs` (`< 0.5 ms` target) |
| Headless Invariant | `cargo tree -p tessel-core --depth 1` | Exit `0` — `glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21` only |
| Graph Sync | `knl-view sources sync` | Exit `0` |

---

## 5. Assumptions and Remaining Risks

- **Consumer Wiring (`MF4a`)**: `SceneState::render_settings_gen()`, `geometry_gen()`, `transform_gen()`, and `lighting_gen()` are implemented and tested in `tessel-core`; replacing per-frame `hash_render_settings` in `tessel-render` is scheduled in `MF4a`. Impact: low.
- **Top-Level Map Sharing (`MF1c` / `MF2a`)**: `LowPolyMesh::share()`/`cow_mut()` and `MeshTexture::share()`/`cow_mut()` are wired into `UndoDelta` snapshots while keeping `SceneState::lowpoly_meshes` signature unchanged (`contract_change: false`); full scene-level `Arc` asset deduplication across modular `.tessel` / `.tesselstudio` bundles is covered in `MF1c` and `MF2a`. Impact: low.

---

## 6. Tessel Pre-Merge Checklist

- [x] Blast radius inspected via `knl-view sources trace` before editing; source graph synced via `knl-view sources sync` after edits.
- [x] Zero `unwrap()`/`expect()` outside `#[cfg(test)]`; errors use `thiserror`.
- [x] `tessel-core` imports no `wgpu`/`winit`/`egui`/`tokio`/`reqwest`.
- [x] Scene mutations go through `Command` (undoable & deterministic).
- [x] SRP + anchor layout kept (`chunk.rs` -> `volume.rs` -> `mesher.rs`; `lowpoly.rs` / `texture.rs` -> `state.rs` -> `command/bus/`).
- [x] Coordinate conventions kept (`+Y` up, `+Z` front, CCW winding, `1 voxel = 0.1 m`).
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test` (`470/470`), `cargo bench -p tessel-core`, and `cargo tree -p tessel-core --depth 1` all pass; all findings closed (`0` open).
