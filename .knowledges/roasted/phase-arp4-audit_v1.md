# Audit: Fase ARP4 — Native `Command::MoveMeshModifier` & Single-Delta `UndoDelta` (`au-034`)

- **Audit Date**: `2026-12-14`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-audit-remaining-phase2-plan.md` (`ARP4`)
- **Implementation Commit**: `99c294f`
- **Severity**: `P3` (zero open P0/P1/P2 findings; all `ARP4` deliverables and both Audit 2 defect fixes verified across **735/735** workspace tests including **35/35** `gpu_smoke`; seluruh `ARP1–ARP4: DONE`)
- **Class**: `ARCH` | `DATA` | `QUALITY`
- **Contract Change**: `true` (strictly additive enum variants `Command::MoveMeshModifier { node_id, from_index, to_index }` and `UndoDelta::MoveMeshModifier { node_id, from_index, to_index }` in `crates/tessel-core`, backward-compatible with all existing serialized `Command` payloads)

---

## 1. Scope

- **Crates & Files Inspected / Modified (2 crates)**:
  - `crates/tessel-core/src/command/bus/{mod.rs, mesh_cmd.rs, revert.rs, tests.rs}`
  - `crates/tessel-core/src/command/diff.rs`
  - `crates/tessel-app/src/ui/{inspector_s4.rs, inspector.rs}`
- **ARP4 Deliverables Covered**:
  1. **Native `Command::MoveMeshModifier` & `UndoDelta::MoveMeshModifier` (`au-034`)**:
     - Added `Command::MoveMeshModifier { node_id: NodeId, from_index: usize, to_index: usize }` and `UndoDelta::MoveMeshModifier { node_id: NodeId, from_index: usize, to_index: usize }` in `crates/tessel-core/src/command/bus/mod.rs`.
     - Implemented bounded index validation (`LowPolyMeshNotFound`, `OutOfBounds`), arbitrary index move (`remove(from_index)` + `insert(to_index)`), exact inverse single-delta undo in `mesh_cmd.rs` and `revert.rs`, `ViewRendererReadOnly` lock enforcement, zero-heap-allocation `estimate_undo_delta_bytes` (`size_of::<UndoDelta>()`), and single-step `LowPolyMesh::version()` + `geometry_gen()` invalidation.
     - Updated `compute_mesh_material_sig` in `crates/tessel-core/src/command/diff.rs` to hash modifier stack order & fields (bounded `O(M)`, `M <= 16`) so `scene_diff` detects modifier reorders.
  2. **Inspector Modifier Stack Reorder Wiring (`inspector_s4.rs`)**:
     - Replaced `Command::Transaction` (`2 * N` `RemoveMeshModifier` + `AddMeshModifier`) on `↑`/`↓` buttons in `crates/tessel-app/src/ui/inspector_s4.rs` with native `Command::MoveMeshModifier { node_id, from_index, to_index }`.
     - Deferred row modifier commands (`×`, `↓`, `↑`, `Apply All Modifiers`) via `pending_mod_cmd` so at most one stack mutation executes per frame against exact snapshot indices.
- **Out of Scope**: Non-modifier commands and unrelated inspector sections (`ARP1–ARP3` already `DONE`).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `Command::MoveMeshModifier` executes atomically with single `UndoDelta::MoveMeshModifier` (no `Transaction`, zero mesh clone in delta) | `crates/tessel-core/src/command/bus/{mod.rs, mesh_cmd.rs, revert.rs}` | `VERIFIED_IN_SCOPE` | `arp4_move_mesh_modifier_single_delta_undo_redo_diff_and_bounds` (`estimate_undo_delta_bytes == size_of::<UndoDelta>()`) |
| Bounds, empty stack, missing node, `ViewRendererReadOnly`, and serde roundtrip are enforced | `crates/tessel-core/src/command/bus/{mesh_cmd.rs, revert.rs}`, `crates/tessel-app/src/ui/inspector.rs` | `VERIFIED_IN_SCOPE` | `arp4_move_mesh_modifier_single_delta_undo_redo_diff_and_bounds`, `ux4_parity_controls_toolbar_modifiers_boolean_bridge_unwrap_and_polyguard` |
| No-op `from_index == to_index` avoids `Arc<LowPolyMesh>` clone and keeps `version()` / `geometry_gen()` steady; real move increments each by exactly 1 | `crates/tessel-core/src/command/bus/{mod.rs, mesh_cmd.rs, revert.rs}` | `VERIFIED_IN_SCOPE` | `arp4_move_mesh_modifier_single_delta_undo_redo_diff_and_bounds` (`Arc::ptr_eq`, `ver_before + 1`, `geom_before + 1`) |
| `scene_diff` detects modifier stack reordering (`material_or_mesh`) | `crates/tessel-core/src/command/diff.rs` (`compute_mesh_material_sig`) | `VERIFIED_IN_SCOPE` | `arp4_move_mesh_modifier_single_delta_undo_redo_diff_and_bounds` |
| Inspector `↑`/`↓` buttons dispatch native `Command::MoveMeshModifier` with deferred single-command-per-frame safety | `crates/tessel-app/src/ui/inspector_s4.rs` (`pending_mod_cmd`), `crates/tessel-app/src/ui/inspector.rs` | `VERIFIED_IN_SCOPE` | `ux4_parity_controls_toolbar_modifiers_boolean_bridge_unwrap_and_polyguard` |
| Zero `.unwrap(` / `.expect(` in production across all 5 modified production files | Static scan of `bus/{mod.rs, mesh_cmd.rs, revert.rs}`, `diff.rs`, `inspector_s4.rs` | `VERIFIED_IN_SCOPE` | 0 matches outside `#[cfg(test)]` |
| All 5 verification gates PASS (`fmt`, `clippy -D warnings`, `test`, headless `tessel-core`, `knl-view sources sync`) | Workspace CI gates | `VERIFIED_IN_SCOPE` | **735/735** tests PASS (**35/35** `gpu_smoke`), 0 warnings |

---

## 3. Audit 1 & Audit 2 Findings

### Audit 1 (`rules <root>/audit.md` + `knl-view`)
1. **`data-integrity-and-lifecycle` (`NOT_FOUND_IN_SCOPE` -> `FIXED`)**: Missing native `Command::MoveMeshModifier` & `UndoDelta::MoveMeshModifier`; UI reorder in `inspector_s4.rs` wrapped `2 * N` `RemoveMeshModifier`/`AddMeshModifier` commands inside `Command::Transaction`, cloning full `LowPolyMesh` payloads `2 * N` times per move.
2. **`api-contracts-and-integrations` (`PARTIAL` -> `FIXED`)**: `compute_mesh_material_sig` in `crates/tessel-core/src/command/diff.rs` only hashed `mesh.modifiers.len()`, so reordering modifiers produced an invisible diff in `scene_diff`. Fixed by hashing ordered modifier discriminants and parameters.
3. **`business-logic-and-input-validation` & `architecture-and-config-hygiene` (`PARTIAL` -> `FIXED`)**: Wired `MoveMeshModifier` bounds checks, `ViewRendererReadOnly` guard, `inspector_s4.rs` `↑`/`↓` buttons, and unit/UI regression tests while preserving headless `tessel-core` (`glam`, `serde`, `thiserror` only).

### Audit 2 (Raw Independent Audit without `audit.md` and without `knl-view`)
1. **`A2-1` (P2 BUG — Stale snapshot index risk during modifier list UI loop in `inspector_s4.rs`, `FIXED`)**:
   - Executing `RemoveMeshModifier` / `MoveMeshModifier` directly inside `for (idx, m) in modifiers_snapshot.iter().enumerate()` could mutate `scene.lowpoly_meshes[node_id].modifiers` mid-loop if multiple controls triggered in one frame, leaving remaining `idx` values stale.
   - **Fix**: Deferred row actions (`×`, `↓`, `↑`, `Apply All Modifiers`) into `let mut pending_mod_cmd: Option<Command> = None;` and executed once after the loop.
2. **`A2-2` (P2 BUG — Double `mark_dirty()` version bump and no-op `Arc<LowPolyMesh>` clone on `from_index == to_index`, `FIXED`)**:
   - Both `mesh_cmd.rs`/`revert.rs` and `bump_mesh_versions_for_delta` called `mark_dirty()`, bumping `LowPolyMesh::version()` by `+2` per move; worse, `bump_mesh_versions_for_delta` unconditionally called `LowPolyMesh::cow_mut(mesh).mark_dirty()` even when `from_index == to_index`, cloning shared `Arc<LowPolyMesh>` and triggering unnecessary GPU buffer rebuilds on no-op moves.
   - **Fix**: Removed duplicate `mark_dirty()` in `mesh_cmd.rs` and `revert.rs`, and guarded `UndoDelta::MoveMeshModifier` in both `bump_mesh_versions_for_delta` and `bump_generation_counters_for_delta` with `if from_index != to_index`, backed by `Arc::ptr_eq`, `ver_before + 1`, and `geom_before + 1` regression assertions.

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit `0`)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit `0`, 0 warnings, 0 errors)
- `cargo test --workspace -- --test-threads=1`: **PASS** (exit `0`, **735/735** passed — `tessel-ai`: `134` lib + `3` `direct_ai_e2e` + `1` `mcp_http_fuzz_smoke` = `138`; `tessel-app`: `159`; `tessel-core`: `260`; `tessel-io`: `80` lib + `1` `parser_fuzz_smoke` = `81`; `tessel-render`: `62` lib + `35/35` `gpu_smoke` = `97`)
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
- Production `.unwrap(` / `.expect(` scan across all 5 modified production files: **PASS** (0 violations)
- `knl-view sources sync`: **PASS** (`81681 files, 5131 symbols, 13258 edges, +10 linked, 2670 records saved, 2644 tombstoned, 7 labels written`)

---

## 5. Assumptions and Remaining Risks

- **Phase 2 Closure (`ARP1–ARP4: DONE`)**: All phases in `.knowledges/roadmap/post-v5-9-audit-remaining-phase2-plan.md` are now closed and verified.
- **Workspace Test Threading**: `cargo test --workspace -- --test-threads=1` remains recommended to avoid pre-existing concurrent software-Vulkan/wgpu `SIGSEGV` interference noted in `au-034`.
