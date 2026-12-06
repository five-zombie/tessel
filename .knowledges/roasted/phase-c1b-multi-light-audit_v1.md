# Audit: Phase C1b — Multi-Light Nodes (`Point`, `Spot`, `Rim`) (2026-12-03)

- **Severity:** `P2` (Moderate — resolved; `0 P0, 0 P1, 0 P2, 0 P3` open)
- **Class:** `BUG` / `DEBT` (resolved)

---

## 1. Scope

- **Plan Reference**: [`roadmap/post-v5-9-ibl-hemisphere-and-multi-light-plan.md`](../roadmap/post-v5-9-ibl-hemisphere-and-multi-light-plan.md) — **Phase C1b (`DONE`)** (completes the entire `C1a + C1b` plan).
- **Inspected**:
  - `crates/tessel-core/src/scene/nano.rs` (`NodeKind::Light`)
  - `crates/tessel-core/src/scene/light.rs` (new SRP sub-unit: `SceneLightKind`, `SceneLight`, `MAX_ACTIVE_SCENE_LIGHTS = 16`, `MAX_SCENE_LIGHT_NODES = 64`, `light_direction_from_world_matrix`, `quat_from_light_direction`, `is_light_node_effectively_visible`, `light_node_world_matrix`, `select_active_scene_lights` zero-alloc common-path deterministic selector)
  - `crates/tessel-core/src/scene/state.rs`, `crates/tessel-core/src/scene/spatial.rs`, `crates/tessel-core/src/error.rs`, `crates/tessel-core/src/scene/mod.rs`, `crates/tessel-core/src/lib.rs` (`SceneState::scene_lights`, `PrefabSubtreeNode::scene_light`, `CoreError::LightNotFound`, `has_authored_content`)
  - `crates/tessel-core/src/command/bus/mod.rs`, `scene_cmd.rs`, `revert.rs`, `diff.rs`, `tests.rs` (`Command::AddLightNode`, `Command::UpdateLightNode`, `UndoDelta::RestoreLightNode`, `DeleteNode`/`DuplicateNode`/`CreateNode`/`InsertPrefabSubtree` light lifecycle & `SceneDiffSnapshot` signature)
  - `assets/shaders/common/multi_light.wgsl` (new SRP shared WGSL module: 64-byte `GpuSceneLight`, 1040-byte `SceneLightsUniform` at `@group(1) @binding(3)`, `eval_local_light_atten`, `eval_multi_lights`, `eval_multi_lights_glass`)
  - `assets/shaders/mesh_3d.wgsl`, `assets/shaders/glass_3d.wgsl` (PBR opaque & refractive glass multi-light integration)
  - `crates/tessel-render/src/shaders.rs` (WGSL composition, Naga validation across all 12 shaders, 64/1040-byte Rust-vs-WGSL ABI test `scene_lights_uniform_layout_matches_wgsl_size_and_alignment`)
  - `crates/tessel-render/src/vertex.rs`, `mesh_pass.rs`, `viewport.rs`, `overlay_pass.rs` (`SceneLightsUniform::from_scene`, `@group(1) @binding(3)` upload, `ViewportFrameCacheKey` light hash invalidation, edit-mode wireframe octahedron/cone indicators)
  - `crates/tessel-render/tests/gpu_smoke.rs` (`smoke_c1b_multi_light_point_spot_rim_3d` covering dark baseline, red Point near/far range attenuation & cache invalidation, green Spot aimed/away cone cutoff, blue Rim grazing edge highlight, and glass local light response)
  - `crates/tessel-io/src/project.rs`, `crates/tessel-io/src/prefab.rs` (`.tessel` backward-compat, roundtrip, tampered clamping, orphan rejection; `.tesselprefab.json` light roundtrip & mismatched non-light rejection)
  - `crates/tessel-ai/src/tools/scene.rs`, `crates/tessel-ai/src/tools/mod.rs`, `crates/tessel-ai/src/translator/scene.rs`, `crates/tessel-ai/src/translator/mod.rs`, `crates/tessel-ai/src/mcp/mod.rs` (`scene_add_light`, `scene_update_light`, `scene_list_lights`, `scene_inspect` light stats, 210 MCP tools / 205 Direct AI tools, `scene_batch` chaining & Undo/Redo)
  - `crates/tessel-app/src/ui/inspector.rs` (Outliner `+ Light` button & light kind label, selected `Light Properties` panel, `Lighting & Atmosphere` → `Scene Lights` quick-add/toggle/delete subsection, headless egui unit test)
  - **Skills used**: `api-contracts-and-integrations`, `business-logic-and-input-validation`, `data-integrity-and-lifecycle`, `architecture-and-config-hygiene`.
- **Out of scope**:
  - `application-security-and-isolation`, `evidence-led-concurrency-and-delivery`, `observability-and-audit-trail`, `performance-and-resource-efficiency` (covered inline via 16-light GPU cap, 64-node cap, zero-alloc stack uniform packing, and frame cache invalidation), `resilience-and-error-handling`, visual web/blender skills.

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `SceneLight` safely deserializes legacy/empty payloads with serde defaults, validates finite values, clamps bounds (`inner_cone_deg <= outer_cone_deg`), and roundtrips roll-free `-Z` aiming quaternions | `crates/tessel-core/src/scene/light.rs` (`scene_light_serde_defaults_and_validation`, `quat_from_light_direction_roundtrips_all_axes`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`142 passed`) |
| `select_active_scene_lights` deterministically caps active lights at 16 (intensity desc, `NodeId` asc) and honors `enabled`, `visible`, animated `node_visibility`, and `node_parent_overrides` | `crates/tessel-core/src/scene/light.rs` (`select_active_scene_lights_respects_visibility_priority_and_cap`, `select_active_scene_lights_respects_animated_visibility_and_parent_switch`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`142 passed`) |
| `Command::AddLightNode`, `UpdateLightNode`, `DuplicateNode`, `DeleteNode`, and `MAX_SCENE_LIGHT_NODES` (64) enforce atomic Undo/Redo and fail-closed validation | `crates/tessel-core/src/command/bus/tests.rs` (`c1b_scene_light_commands_lifecycle_undo_redo_and_limits`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`142 passed`) |
| WGSL shaders (`multi_light.wgsl`, `mesh_3d.wgsl`, `glass_3d.wgsl`) validate headlessly via Naga and match Rust `GpuSceneLight` (64 B) / `SceneLightsUniform` (1040 B) ABI layout | `crates/tessel-render/src/shaders.rs` (`all_workspace_wgsl_shaders_parse_and_validate_headlessly_with_naga`, `scene_lights_uniform_layout_matches_wgsl_size_and_alignment`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-render` (`36 passed`, `16` `gpu_smoke`) |
| GPU smoke test verifies Point range attenuation, ephemeral transform cache invalidation, Spot cone aiming/cutoff, Rim grazing edge highlight, and glass local light reflection with zero `wgpu` validation errors | `crates/tessel-render/tests/gpu_smoke.rs` (`smoke_c1b_multi_light_point_spot_rim_3d`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-render` (`36 passed`, `16` `gpu_smoke`) |
| `.tessel` archives and `.tesselprefab.json` prefabs preserve `scene_lights`, load legacy files cleanly, clamp tampered ranges, and reject orphan or mismatched non-light entries | `crates/tessel-io/src/project.rs`, `crates/tessel-io/src/prefab.rs` (`tessel_project_b4_environment_backward_compat_and_roundtrip`, `c1b_prefab_light_roundtrip_and_mismatched_light_rejection`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-io` (`59 passed`) |
| MCP tools (`210` total; `205` Direct AI) expose `scene_add_light`, `scene_update_light`, `scene_list_lights` with schema-handler parity, `scene_batch` chaining, and atomic Undo/Redo | `crates/tessel-ai/src/tools/mod.rs` (`tool_definitions_has_210_unique_tools`, `mcp_schema_to_handler_parity_for_all_tools`, `c1b_multi_light_mcp_schema_translator_aiming_and_undo_redo`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-ai` (`112 passed`) |
| GUI Outliner (`+ Light`), selected `Light Properties`, and `Lighting & Atmosphere` → `Scene Lights` controls execute through the Command Bus with Undo/Redo | `crates/tessel-app/src/ui/inspector.rs` (`c1b_scene_lights_outliner_and_inspector_controls`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-app` (`118 passed`) |
| `tessel-core` remains strictly headless (`glam`, `serde`, `thiserror` only) | `cargo tree -p tessel-core --depth 1` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core --depth 1` |

---

## 3. Findings

### `data-integrity-and-lifecycle`
- **F-01 (`PARTIAL` -> `CLOSED` | `Severity: P2 | Class: BUG`)**:
  - **Finding**: `Command::InsertPrefabSubtree` (`crates/tessel-core/src/command/bus/scene_cmd.rs`) and `decode_prefab_json` (`crates/tessel-io/src/prefab.rs`) accepted a `.tesselprefab.json` node carrying `scene_light: Some(...)` on a non-`Light` node (`kind != NodeKind::Light`) and did not validate `scene_light.validated()` or the `MAX_SCENE_LIGHT_NODES` bound during prefab decode, which could produce a scene that later fails `.tessel` reload validation.
  - **Fix**: Enforced `node.kind == NodeKind::Light` whenever `scene_light.is_some()`, validated/clamped `scene_light`, and enforced `MAX_SCENE_LIGHT_NODES` in both `decode_prefab_json` and `Command::InsertPrefabSubtree`. Added regression test `c1b_prefab_light_roundtrip_and_mismatched_light_rejection`.

### `business-logic-and-input-validation`
- **F-02 (`PARTIAL` -> `CLOSED` | `Severity: P2 | Class: BUG`)**:
  - **Finding**: `select_active_scene_lights` (`crates/tessel-core/src/scene/light.rs`), `scene_light_entry_json` (`crates/tessel-ai/src/translator/scene.rs`), and `OverlayPass::update_lines` (`crates/tessel-render/src/overlay_pass.rs`) checked static `SceneNode::visible` and `node_world_matrix` only, ignoring animated `character_rig.node_visibility` and `character_rig.node_parent_overrides`.
  - **Fix**: Added shared `is_light_node_effectively_visible` and `light_node_world_matrix` helpers in `tessel-core::scene::light` (with lazy rig-matrix computation in `select_active_scene_lights` to keep the common path zero-allocation) and wired them across `tessel-core`, `tessel-render`, and `tessel-ai`. Added unit test `select_active_scene_lights_respects_animated_visibility_and_parent_switch`.
- **F-03 (`PARTIAL` -> `CLOSED` | `Severity: P3 | Class: BUG`)**:
  - **Finding**: `Command::CreateNode` (`crates/tessel-core/src/command/bus/scene_cmd.rs`) did not call `validate_transform_finite` or normalize `rotation` before inserting a node (including `NodeKind::Light`), inconsistent with `Command::AddLightNode` and `Command::SetNodeTransform`.
  - **Fix**: Added `validate_transform_finite` and `safe_quat_normalize` to `Command::CreateNode`.
- **F-04 (`PARTIAL` -> `CLOSED` | `Severity: P3 | Class: BUG`)**:
  - **Finding**: In `crates/tessel-app/src/ui/inspector.rs`, early `return;` after toggling `Enabled` or changing `Kind` in `show_selected_light_properties_section` caused a 1-frame layout skip for sliders below, and Outliner `+ Light` vanished silently when at the 64-light cap instead of showing a disabled state with tooltip.
  - **Fix**: Removed the early returns so all light controls render on the same frame and wrapped Outliner `+ Light` in `ui.add_enabled_ui(!at_light_cap, ...)` with a descriptive tooltip.

### `api-contracts-and-integrations`
- **F-05 (`PARTIAL` -> `CLOSED` | `Severity: P3 | Class: DEBT`)**:
  - **Finding**: `SceneState::has_authored_content` did not count `scene.scene_lights`, and `scene_add_light`/`scene_update_light` returned `active_light_count` while `scene_list_lights` returned `active_in_shader_count`.
  - **Fix**: Included `!self.scene_lights.is_empty()` in `SceneState::has_authored_content`, unified the response key to `active_in_shader_count` across all three MCP light tools, and added `scene_batch` chaining (`"$0.node_id"`) coverage in `c1b_multi_light_mcp_schema_translator_aiming_and_undo_redo`.

---

## 4. Validation Performed

| Gate | Command | Result |
|---|---|---|
| Formatting | `cargo fmt --check` | Exit `0` (clean) |
| Static Analysis | `cargo clippy --workspace --all-targets -- -D warnings` | Exit `0` (`0` warnings) |
| Unit & Integration Tests | `cargo test --workspace` | Exit `0` — **467 passed, 0 failed, 0 ignored** (`tessel-core`: 142, `tessel-app`: 118, `tessel-ai`: 112, `tessel-io`: 59, `tessel-render`: 36 / `16` `gpu_smoke`) |
| Headless Invariant | `cargo tree -p tessel-core --depth 1` | Exit `0` — `glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21` only |
| Graph Sync | `knl-view sources sync` | Exit `0` |

---

## 5. Assumptions and Remaining Risks

- **Local light shadows**: Phase C1b implements physical distance/cone attenuation for up to 16 active `Point`/`Spot`/`Rim` lights without per-light shadow maps (directional key shadow map remains active). Local shadow maps are out of scope for C1b. Impact: low.
- **glTF `KHR_lights_punctual` export**: `NodeKind::Light` nodes are persisted in `.tessel` and `.tesselprefab.json` archives and rendered in Tessel's PBR/HDR viewport; glTF 2.0 `KHR_lights_punctual` export is not part of C1b scope. Impact: low.
- **Software/Headless GPU variance**: `smoke_c1b_multi_light_point_spot_rim_3d` passed on the local GPU adapter with zero `wgpu` validation errors; skips gracefully in headless CI environments without GPU adapters. Impact: low.

---

## 6. Tessel Pre-Merge Checklist

- [x] Blast radius inspected via `knl-view sources trace` before editing; source graph synced via `knl-view sources sync` after edits.
- [x] Zero `unwrap()`/`expect()` outside `#[cfg(test)]`; errors use `thiserror`.
- [x] `tessel-core` imports no `wgpu`/`winit`/`egui`/`tokio`/`reqwest`.
- [x] Scene mutations go through `Command` (`Command::AddLightNode`, `Command::UpdateLightNode`, `DeleteNode`, `DuplicateNode`, undoable & deterministic).
- [x] SRP + anchor layout kept (`nano.rs` -> `light.rs` -> `SceneState` -> `scene_cmd.rs` / `revert.rs` -> shared `multi_light.wgsl`).
- [x] Coordinate conventions kept (`+Y` up, Right-Handed, local `-Z` light emission per glTF 2.0 `KHR_lights_punctual`).
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`467/467`), and `cargo tree -p tessel-core --depth 1` all pass; all findings closed (`0` open).
