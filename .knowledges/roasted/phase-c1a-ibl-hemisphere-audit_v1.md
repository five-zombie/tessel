# Audit: Phase C1a — Sky/HDRI IBL & Hemisphere Light (2026-12-02)

- **Severity:** `P2` (Moderate — resolved; `0 P0, 0 P1, 0 P2, 0 P3` open)
- **Class:** `BUG` / `DEBT` (resolved)

---

## 1. Scope

- **Plan Reference**: [`roadmap/post-v5-9-ibl-hemisphere-and-multi-light-plan.md`](../roadmap/post-v5-9-ibl-hemisphere-and-multi-light-plan.md) — **Phase C1a (`DONE`)** (Phase C1b remains `PENDING`).
- **Inspected**:
  - `crates/tessel-core/src/scene/state.rs` (`EnvironmentSettings` extended with `#[serde(default)]` fields `ibl_enabled`, `ibl_intensity`, `ibl_rotation_deg`, `hemisphere_sky_color`, `hemisphere_ground_color`, `hemisphere_intensity`, validated/clamped in `validated()`, backward-compat test `environment_b4_serde_defaults_backward_compat`, C1a validation & preset test `environment_c1a_ibl_hemisphere_validation_clamping_and_presets`)
  - `crates/tessel-core/src/command/bus/tests.rs` (`c1a_ibl_and_hemisphere_environment_undo_redo`)
  - `assets/shaders/common/shadow_map_uniform.wgsl` (`hemi_sky`, `hemi_ground_ibl`, `ibl_params` -> 272-byte `ShadowMapUniform`)
  - `assets/shaders/common/ibl_and_hemisphere.wgsl` (new SRP shared WGSL module: `rotate_y_ibl`, `eval_hemisphere_light`, `sample_ibl_env`, `eval_pbr_ibl`)
  - `assets/shaders/mesh_3d.wgsl` (PBR hemisphere bounce + diffuse/specular IBL)
  - `assets/shaders/glass_3d.wgsl` (hemisphere opaque fallback + `amb_scale`-scaled IBL reflection)
  - `crates/tessel-render/src/shaders.rs` (composition, Naga validation of all 12 shaders, 272-byte ABI test `shadow_map_uniform_layout_matches_wgsl_size_and_alignment`)
  - `crates/tessel-render/src/vertex.rs` (`ShadowMapUniform` 272 bytes)
  - `crates/tessel-render/src/mesh_pass.rs` (upload linearized colors + precomputed `sin_cos` rotation)
  - `crates/tessel-render/src/viewport.rs` (`hash_render_settings` includes all 6 C1a fields)
  - `crates/tessel-render/tests/gpu_smoke.rs` (`smoke_c1a_ibl_and_hemisphere_lighting_3d` covering opaque hemisphere sky/ground bounce, metallic IBL on/off + 180° rotation + cache invalidation, and refractive glass IBL parity)
  - `crates/tessel-ai/src/tools/scene.rs` (extended `scene_set_environment` and `scene_set_lookdev` schemas with C1a parameters)
  - `crates/tessel-ai/src/translator/scene.rs` (shared helpers `apply_environment_ibl_and_hemisphere_args`, `parse_sky_preset_value`, `apply_sky_preset_and_colors`, studio preset reset parity, atomic Undo/Redo)
  - `crates/tessel-ai/src/mcp/mod.rs` (instructions updated)
  - `crates/tessel-ai/src/tools/mod.rs` (`c1a_ibl_and_hemisphere_mcp_schema_translator_and_undo_redo`)
  - `crates/tessel-app/src/ui/inspector.rs` (Environment panel sections `Sky / HDRI IBL` and `Hemisphere Light`, plus `SkyPreset::Custom` sync when editing sky horizon/zenith in non-Sky mode)
  - `crates/tessel-app/src/ui/mod.rs` (studio preset buttons reset `ibl_intensity` and `hemisphere_*`)
  - `crates/tessel-io/src/project.rs` (extended `tessel_project_b4_environment_backward_compat_and_roundtrip` with C1a legacy archive default backfill, roundtrip, and out-of-range tampered archive clamping)
  - **Skills used**: `api-contracts-and-integrations`, `business-logic-and-input-validation`, `data-integrity-and-lifecycle`, `architecture-and-config-hygiene`.
- **Out of scope**:
  - `application-security-and-isolation`, `evidence-led-concurrency-and-delivery`, `observability-and-audit-trail`, `performance-and-resource-efficiency` (covered inline via 272-byte uniform / CPU `sin_cos` / frame cache), `resilience-and-error-handling`, visual web/blender skills.

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `EnvironmentSettings` safely deserializes legacy payloads omitting C1a fields with correct serde defaults, and clamps out-of-range values in `validated()` | `crates/tessel-core/src/scene/state.rs` (`environment_b4_serde_defaults_backward_compat`, `environment_c1a_ibl_hemisphere_validation_clamping_and_presets`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`137 passed`) |
| `Command::SetEnvironmentSettings` supports atomic Undo/Redo for all IBL and hemisphere light settings | `crates/tessel-core/src/command/bus/tests.rs` (`c1a_ibl_and_hemisphere_environment_undo_redo`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`137 passed`) |
| WGSL shaders (`ibl_and_hemisphere.wgsl`, `mesh_3d.wgsl`, `glass_3d.wgsl`, `shadow_map_uniform.wgsl`) compile cleanly, validate via Naga, and match Rust `ShadowMapUniform` 272-byte ABI layout | `crates/tessel-render/src/shaders.rs` (`shadow_map_uniform_layout_matches_wgsl_size_and_alignment`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-render` (`34 passed`, `15` `gpu_smoke`) |
| GPU smoke test covers opaque hemisphere sky/ground bounce, metallic IBL toggle, 180° rotation cache invalidation, and glass IBL parity with zero validation errors | `crates/tessel-render/tests/gpu_smoke.rs` (`smoke_c1a_ibl_and_hemisphere_lighting_3d`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-render` (`34 passed`, `15` `gpu_smoke`) |
| MCP tools (207 total) and Direct AI tools (202 total) correctly translate and update environment IBL/hemisphere parameters with Undo/Redo | `crates/tessel-ai/src/tools/mod.rs` (`c1a_ibl_and_hemisphere_mcp_schema_translator_and_undo_redo`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-ai` (`111 passed`) |
| UI inspector exposes Sky/HDRI IBL and Hemisphere Light sections, syncing `SkyPreset::Custom` when editing colors | `crates/tessel-app/src/ui/inspector.rs` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-app` (`117 passed`) |
| `.tessel` archives with legacy/missing C1a fields decode successfully, roundtrip correctly, and clamp tampered out-of-range values | `crates/tessel-io/src/project.rs` (`tessel_project_b4_environment_backward_compat_and_roundtrip`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-io` (`58 passed`) |
| `tessel-core` remains strictly headless (`glam`, `serde`, `thiserror` only) | `cargo tree -p tessel-core --depth 1` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core --depth 1` |

---

## 3. Findings

### `business-logic-and-input-validation`
- **F-01 (`PARTIAL` -> `CLOSED` | `Severity: P3 | Class: BUG`)**:
  - **Finding**: `viewport_set_background({ "reset": true })` in `crates/tessel-ai/src/translator/scene.rs` did not reset `ibl_intensity`, `hemisphere_sky_color`, `hemisphere_ground_color`, `hemisphere_intensity` after a `SkyPreset::Sunset` change.
  - **Fix**: Updated helper to reset all C1a environment properties. Regression test added.
- **F-02 (`PARTIAL` -> `CLOSED` | `Severity: P2 | Class: BUG`)**:
  - **Finding**: `assets/shaders/glass_3d.wgsl` scaled `sample_ibl_env(...)` by `key_tint` instead of `amb_scale`, breaking PBR IBL parity with `mesh_3d.wgsl`.
  - **Fix**: Fixed scaling factor to `amb_scale` and added GPU smoke test verification.
- **F-03 (`PARTIAL` -> `CLOSED` | `Severity: P3 | Class: BUG`)**:
  - **Finding**: `assets/shaders/common/ibl_and_hemisphere.wgsl` used `max(dot(...), 0.0)` without upper clamp `1.0` for `sun_dot`/`rim_dot` before high-exponent `pow(..., 96.0)`.
  - **Fix**: Wrapped dot products in `clamp(..., 0.0, 1.0)`.
- **F-04 (`PARTIAL` -> `CLOSED` | `Severity: P3 | Class: BUG`)**:
  - **Finding**: Editing `sky_horizon_color`/`sky_zenith_color` in non-Sky mode in `crates/tessel-app/src/ui/inspector.rs` did not set `env.sky_preset = SkyPreset::Custom`, risking clobber when switching to `Sky` mode.
  - **Fix**: Automatically set `sky_preset = SkyPreset::Custom` upon manual color adjustments in the inspector.

### `api-contracts-and-integrations`
- **F-05 (`PARTIAL` -> `CLOSED` | `Severity: P3 | Class: DEBT`)**:
  - **Finding**: `ShadowMapUniform` grew to 272 bytes without a Rust-vs-WGSL ABI layout size/alignment test.
  - **Fix**: Added `shadow_map_uniform_layout_matches_wgsl_size_and_alignment` test in `crates/tessel-render/src/shaders.rs`.

---

## 4. Validation Performed

| Gate | Command | Result |
|---|---|---|
| Formatting | `cargo fmt --check` | Exit `0` (clean) |
| Static Analysis | `cargo clippy --workspace --all-targets -- -D warnings` | Exit `0` (`0` warnings) |
| Unit & Integration Tests | `cargo test --workspace` | Exit `0` — **457 passed, 0 failed, 0 ignored** (`tessel-core`: 137, `tessel-app`: 117, `tessel-ai`: 111, `tessel-io`: 58, `tessel-render`: 34) |
| Headless Invariant | `cargo tree -p tessel-core --depth 1` | Exit `0` — `glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21` only |
| Graph Sync | `knl-view sources sync` | Exit `0` |

---

## 5. Assumptions and Remaining Risks

- **Software/Headless GPU variance**: `smoke_c1a_ibl_and_hemisphere_lighting_3d` ran successfully on the test adapter with zero `wgpu` validation errors; skips gracefully in headless CI environments without GPU adapters. Impact: low.

---

## 6. Tessel Pre-Merge Checklist

- [x] Blast radius inspected via `knl-view sources trace` before editing; source graph synced via `knl-view sources sync` after edits.
- [x] Zero `unwrap()`/`expect()` outside `#[cfg(test)]`; errors use `thiserror`.
- [x] `tessel-core` imports no `wgpu`/`winit`/`egui`/`tokio`/`reqwest`.
- [x] Scene mutations go through `Command` (`Command::SetEnvironmentSettings`, undoable & deterministic).
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`457/457`), and `cargo tree -p tessel-core --depth 1` all pass; findings closed (`0` open).
