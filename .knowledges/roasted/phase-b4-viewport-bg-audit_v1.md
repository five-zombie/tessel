# Audit: Phase B4 — Viewport Background Options Parity & Regression Suite (2026-12-02)

- **Severity:** `P3` (Low — resolved; `0 P0, 0 P1, 0 P2, 0 P3` open)
- **Class:** `BUG` / `DEBT` (resolved)

---

## 1. Scope

- **Plan Reference**: [`roadmap/post-v5-9-viewport-background-options-plan.md`](../roadmap/post-v5-9-viewport-background-options-plan.md) — **Phase B4 (`DONE`)** (closes Viewport Background Options `B1–B4: DONE`).
- **Inspected**:
  - `crates/tessel-core/src/scene/state.rs` (`EnvironmentSettings`, `ViewportBackgroundMode`, `SkyPreset`, `environment_b4_serde_defaults_backward_compat`)
  - `crates/tessel-core/src/command/bus/tests.rs` (`b4_environment_background_modes_and_sky_presets_undo_redo`)
  - `crates/tessel-io/src/project.rs` (`decode_tessel_project`, `tessel_project_b4_environment_backward_compat_and_roundtrip`)
  - `crates/tessel-ai/src/tools/mod.rs` (`b4_viewport_background_mcp_schema_translator_and_undo_redo`)
  - `crates/tessel-ai/src/translator/scene.rs` (`apply_environment_background_args`)
  - `crates/tessel-app/src/ui/mod.rs` (`show_background_controls`)
  - `crates/tessel-render/tests/gpu_smoke.rs` (`smoke_b4_viewport_background_modes_3d_and_pixel_fallback`)
  - **Skills used**: `api-contracts-and-integrations`, `business-logic-and-input-validation`, `data-integrity-and-lifecycle`, `architecture-and-config-hygiene`.
- **Out of scope**:
  - `application-security-and-isolation` (`OUT_OF_SCOPE` — no new auth, network, filesystem, or secret boundaries introduced by B4).
  - `evidence-led-concurrency-and-delivery`, `observability-and-audit-trail`, `performance-and-resource-efficiency`, `resilience-and-error-handling` (`OUT_OF_SCOPE` — synchronous regression tests, pure state validation, and single-frame GPU smoke pass).
  - `blender`, `browser-app-delivery`, `browser-game`, `game-3d-visuals`, `web3d` (`OUT_OF_SCOPE` — Pure Rust desktop studio).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| Legacy `EnvironmentSettings` payloads omitting `background_mode`, `background_secondary_color`, `sky_preset`, and `sky_sun_glow` deserialize as `ViewportBackgroundMode::Solid` + `Dark Studio` while preserving legacy fields (`show_grid`) without adding any `tessel-core` dependencies | `crates/tessel-core/src/scene/state.rs:1528-1565` (`environment_b4_serde_defaults_backward_compat`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`135 passed`) + `cargo tree -p tessel-core --depth 1` |
| Legacy `.tessel` ZIP archives lacking B1 fields (or the entire `environment` block) decode as `Solid` + `Dark Studio`, modern `Gradient`/`Checkerboard`/`Sky` (`Sunset`, `Custom`) archives roundtrip identically, and tampered out-of-range `sky_sun_glow` values clamp to `2.0` on load | `crates/tessel-io/src/project.rs:739-842` (`tessel_project_b4_environment_backward_compat_and_roundtrip`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-io` (`58 passed`) |
| `Command::SetEnvironmentSettings` validates finite inputs, clamps out-of-range values, and supports deterministic step-by-step Undo/Redo across `Solid`, `Gradient`, `Checkerboard`, and all 6 `SkyPreset`s | `crates/tessel-core/src/command/bus/tests.rs:1650-1763` (`b4_environment_background_modes_and_sky_presets_undo_redo`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` (`135 passed`) |
| MCP schemas and translators for `viewport_set_background` and `scene_set_environment` match all enum/property contracts, reject invalid RGB/enum payloads, preserve legacy caller behavior, reset stale `sky_sun_glow` on studio presets, and support Undo/Redo | `crates/tessel-ai/src/tools/mod.rs:2306-2510` (`b4_viewport_background_mcp_schema_translator_and_undo_redo`), `crates/tessel-ai/src/translator/scene.rs:2129-2136` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-ai` (`110 passed`) |
| 3D HDR (`1x` and `4x MSAA`) renders distinct `Solid`, `Gradient`, `Checkerboard`, and `Sky` (`Sunset`, `Night`, `Custom`) frames, and `AppMode::Pixel` renders `Solid`, `Gradient`, `Checkerboard` while falling back bit-identically from `Sky` to `Solid` with zero `wgpu` validation errors | `crates/tessel-render/tests/gpu_smoke.rs:1674-1838` (`smoke_b4_viewport_background_modes_3d_and_pixel_fallback`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-render` (`32 passed`, `14` `gpu_smoke`) |
| `tessel-core` remains strictly headless (`glam`, `serde`, `thiserror` only) | `cargo tree -p tessel-core --depth 1` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core --depth 1` |

---

## 3. Findings

### `business-logic-and-input-validation`
- **F-01 (`PARTIAL` -> `CLOSED` | `Severity: P3 | Class: BUG`)**:
  - **Finding**: Applying a studio preset (`dark_studio`, `slate`, `neutral_gray`, `washi_paper`) after `SkyPreset::Sunset` / `Custom` reset `sky_horizon_color` and `sky_zenith_color`, but omitted `sky_sun_glow` in `crates/tessel-ai/src/translator/scene.rs:2129-2135` and omitted both `sky_preset` and `sky_sun_glow` in `crates/tessel-app/src/ui/mod.rs:257-265`, leaving stale sky glow state behind.
  - **Fix**: Reset `env.sky_sun_glow = preset_env.sky_sun_glow` in `crates/tessel-ai/src/translator/scene.rs` and `next.sky_preset = preset.sky_preset; next.sky_sun_glow = preset.sky_sun_glow;` in `crates/tessel-app/src/ui/mod.rs`. Added regression assertion in `b4_viewport_background_mcp_schema_translator_and_undo_redo`.

### `data-integrity-and-lifecycle`
- **F-02 (`PARTIAL` -> `CLOSED` | `Severity: P3 | Class: DEBT`)**:
  - **Finding**: Initial `.tessel` archive test verified valid roundtrip and missing-field backward-compatibility, but did not exercise `EnvironmentSettings::validated()` clamping on tampered out-of-range archive payloads.
  - **Fix**: Added tampered `.tessel` archive check (`sky_sun_glow: 99.0` -> clamped to `2.0`) in `crates/tessel-io/src/project.rs::tessel_project_b4_environment_backward_compat_and_roundtrip`.

---

## 4. Validation Performed

| Gate | Command | Result |
|---|---|---|
| Formatting | `cargo fmt --check` | Exit `0` (clean) |
| Static Analysis | `cargo clippy --workspace --all-targets -- -D warnings` | Exit `0` (`0` warnings) |
| Unit & Integration Tests | `cargo test --workspace` | Exit `0` — **452 passed, 0 failed, 0 ignored** (`tessel-core`: 135, `tessel-app`: 117, `tessel-ai`: 110, `tessel-io`: 58, `tessel-render`: 32) |
| Headless Invariant | `cargo tree -p tessel-core --depth 1` | Exit `0` — `glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21` only |

---

## 5. Assumptions and Remaining Risks

- **Software/Headless GPU variance**: `smoke_b4_viewport_background_modes_3d_and_pixel_fallback` ran on the local GPU/adapter with zero `wgpu` validation errors; in CI environments without a GPU or software adapter, the test skips gracefully via `request_test_device()`. Impact: low.

---

## 6. Tessel Pre-Merge Checklist

- [x] Blast radius inspected via `knl-view sources trace` before editing; source graph synced via `knl-view sources sync` after edits.
- [x] Zero `unwrap()`/`expect()` outside `#[cfg(test)]`; errors use `thiserror`.
- [x] `tessel-core` imports no `wgpu`/`winit`/`egui`/`tokio`/`reqwest`.
- [x] Scene mutations go through `Command` (`Command::SetEnvironmentSettings`, undoable & deterministic).
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`452/452`), and `cargo tree -p tessel-core --depth 1` all pass; findings closed (`0` open).
