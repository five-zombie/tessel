# Audit: Phase X3 — WGSL Shadow Parity, Uniformity & Deduplication (2026-12-02)

- **Severity (Initial Highest):** `P1` (`3 P1/High`, `3 P2/Medium`, `5 P3/Low` — `11` findings `F-01`–`F-11` discovered via dual parallel adversarial + `audit.md` skill-routed audit)
- **Severity (Post-Remediation):** `None` (All `11` findings `F-01`–`F-11` fixed, regression-tested, and re-verified `CLOSED` — `0 P0, 0 P1, 0 P2, 0 P3` open)
- **Class:** `ARCH_HYGIENE` / `CORRECTNESS` / `PERF` / `RESILIENCE`

---

## 1. Scope

- **Inspected**:
  - **Shared WGSL partials**: `assets/shaders/common/{camera_uniform.wgsl, shadow_map_uniform.wgsl, mesh_bindings_and_shadow.wgsl}`.
  - **Body & full-directory shaders**: `assets/shaders/{mesh_3d.wgsl, glass_3d.wgsl, outline_hull.wgsl, shadow_depth.wgsl, ground_shadow.wgsl, grid.wgsl, overlay.wgsl, pixel_2d.wgsl}` (plus full 12-shader headless Naga validation including `background.wgsl`, `bloom_downsample.wgsl`, `bloom_upsample.wgsl`, and `post_composite.wgsl`).
  - **Rust render crate**: `crates/tessel-render/{Cargo.toml, src/{shaders.rs, lib.rs, mesh_pass.rs, shadow_pass.rs, grid_pass.rs, overlay_pass.rs, vertex.rs}, tests/gpu_smoke.rs}`.
  - **Skills routed per `audit.md`**:
    1. `architecture-and-config-hygiene`
    2. `business-logic-and-input-validation`
    3. `performance-and-resource-efficiency`
    4. `resilience-and-error-handling`
- **Out of scope**:
  - **Phases `X4` (Character timeline Command Bus) and `X5a–X6d` (per-crate minor bugs & internal deduplication)** — tracked as `PENDING` in [`roadmap/post-v5-9-audit-v5-remediation-plan.md`](../roadmap/post-v5-9-audit-v5-remediation-plan.md) (`OUT_OF_SCOPE`: not part of the `X3` milestone).
  - **Non-applicable skills** (`api-contracts-and-integrations`, `application-security-and-isolation`, `data-integrity-and-lifecycle`, `evidence-led-concurrency-and-delivery`, `observability-and-audit-trail`) — no MCP/IPC/network, auth, storage persistence, async worker queue, or telemetry surfaces touched in `X3`.

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| Shared WGSL partials deduplicate `CameraUniform` + `@group(0) @binding(0)`, `ShadowMapUniform`, `MaterialUniform`, and `sample_shadow_pcf` via `compose_wgsl` | `crates/tessel-render/src/shaders.rs:7-80`, `assets/shaders/common/{camera_uniform.wgsl:1-9, shadow_map_uniform.wgsl:1-23, mesh_bindings_and_shadow.wgsl:1-119}` | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`tessel-render`: `31` passed — `18` unit + `13` `gpu_smoke`) |
| `sample_shadow_pcf` uses 16-tap rotated Poisson `var poisson = POISSON_DISK;`, `textureSampleCompareLevel`, fail-closed NaN & `valid_w` guards, early frustum out-of-bounds return, and clamped `shadow_strength` / `softness` | `assets/shaders/common/mesh_bindings_and_shadow.wgsl:52-119` | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`tessel-render`: `31` passed) |
| Headless Naga WGSL parser + full validator verifies all 12 workspace shaders alongside uniformity/deduplication regression guards | `crates/tessel-render/Cargo.toml:16-18`, `crates/tessel-render/src/shaders.rs:82-241` (`all_workspace_wgsl_shaders_parse_and_validate_headlessly_with_naga`, `composed_shaders_deduplicate_uniforms_and_use_uniformity_safe_sampling`, `body_shaders_do_not_redeclare_shared_uniform_structs_bindings_or_shadow_pcf`) | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`tessel-render`: `31` passed) |
| Glass shadow softness parity & composed shader GPU smoke test isolates shadowed vs unshadowed, hard vs soft, and NPR outputs | `crates/tessel-render/tests/gpu_smoke.rs` (`x3_glass_shadow_softness_parity_and_composed_shaders_gpu_smoke`), `crates/tessel-render/src/vertex.rs` (`ShadowMapUniform::default().sky_zenith[3] == 1.0`) | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`tessel-render`: `13` `gpu_smoke` passed) |
| `tessel-core` remains strictly headless (`glam`, `serde`, `thiserror` only) | `cargo tree -p tessel-core --depth 1` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core --depth 1` |

---

## 3. Findings & Remediation Closure (`11` Findings — ALL CLOSED)

Dual parallel adversarial + `audit.md` skill-routed audit of Phase `X3` surfaced **11 findings (`F-01`–`F-11`: `3 P1/High`, `3 P2/Medium`, `5 P3/Low`)**. All 11 findings were fixed, regression-tested, and re-verified **`CLOSED`** (`0 P0, 0 P1, 0 P2, 0 P3` open).

| ID | Severity | Component / File | Finding & Remediation Summary | Status |
|---|---|---|---|---|
| `F-01` | `P1/High` | `crates/tessel-render/tests/gpu_smoke.rs` | De-confounded `x3_glass_shadow_softness_parity_and_composed_shaders_gpu_smoke`: added `ShadowCaster` (`receive_shadow: false`), negative-control `unshadowed_hard == unshadowed_soft`, and positive isolation assertions (`hard_rgba != unshadowed_hard`, `soft_rgba != unshadowed_soft`, `hard_rgba != soft_rgba`, plus `soft_rgba != npr_rgba`). | `CLOSED` |
| `F-02` | `P1/High` | `assets/shaders/pixel_2d.wgsl` | Fixed WGSL 1.0 uniformity violation by replacing `textureSample` after non-uniform border `return` with explicit mip-0 `textureSampleLevel(..., 0.0)` using clamped `tex_uv`. | `CLOSED` |
| `F-03` | `P1/High` | `assets/shaders/grid.wgsl` | Fixed WGSL 1.0 `fwidth` uniformity violation and horizon zero-division quad contamination: guarded `unproject` with `safe_w`, introduced `valid_hit` mask, kept uniform control flow through all `grid_line` / `fwidth` calls, and consolidated into a single deferred `discard`. | `CLOSED` |
| `F-04` | `P2/Medium` | `assets/shaders/common/mesh_bindings_and_shadow.wgsl` | Fixed W3C WGSL dynamic array indexing violation on `const` arrays by defining `const POISSON_DISK` and copying to `var poisson = POISSON_DISK;` before loop indexing. | `CLOSED` |
| `F-05` | `P2/Medium` | `assets/shaders/common/mesh_bindings_and_shadow.wgsl` | Hardened `sample_shadow_pcf`: added `valid_w = ls.w > 1e-6`, `inv_w = 1.0 / select(1.0, ls.w, valid_w)` to avoid eager div-by-zero, fail-closed NaN guard, single `clamped_ndl`, early `if (!in_bounds) { return 1.0; }` skipping 16 taps outside the shadow frustum, and clamped `shadow_strength` / `softness`. | `CLOSED` |
| `F-06` | `P2/Medium` | `crates/tessel-render/Cargo.toml`, `crates/tessel-render/src/shaders.rs` | Added `naga` dev-dependency (`version = "24", features = ["wgsl-in"]`, reusing locked `Cargo.lock` crate) and `all_workspace_wgsl_shaders_parse_and_validate_headlessly_with_naga` validating all 12 WGSL shaders headlessly plus `!contains("textureSample(")` regression guards. | `CLOSED` |
| `F-07` | `P3/Low` | `assets/shaders/common/camera_uniform.wgsl` & body shaders | Moved `@group(0) @binding(0) var<uniform> camera: CameraUniform;` into `camera_uniform.wgsl`, removing 5 duplicate binding declarations across body shaders. | `CLOSED` |
| `F-08` | `P3/Low` | `crates/tessel-render/src/vertex.rs` | Aligned `ShadowMapUniform::default().sky_zenith[3]` to `1.0` to match `EnvironmentSettings::default().shadow_softness`. | `CLOSED` |
| `F-09` | `P3/Low` | `crates/tessel-render/src/shaders.rs` | Eliminated extra blank lines and over-allocation in `compose_wgsl` via exact two-pass capacity calculation and trailing-newline checks. | `CLOSED` |
| `F-10` | `P3/Low` | `assets/shaders/ground_shadow.wgsl` | Added `safe_w` guard in `unproject` and guarded `safe_ray_len` / `safe_ray_y` divisors against zero-division. | `CLOSED` |
| `F-11` | `P3/Low` | `assets/shaders/{mesh_3d.wgsl, glass_3d.wgsl}` | Guarded non-short-circuiting `select` denominators (`max(raw_n_len, 1e-5)`, `max(h_len, 1e-5)`) to prevent IEEE-754 division-by-zero / `NaN` propagation. | `CLOSED` |

---

## 4. Validation Performed

All workspace quality gates and knowledge-graph synchronization passed after final remediation edits with zero errors and zero warnings:

1. `cargo fmt --check` -> **PASS** (exit `0`)
2. `cargo clippy --workspace --all-targets -- -D warnings` -> **PASS** (exit `0`, `0` warnings)
3. `cargo test --workspace` -> **PASS** (**441 passed, 0 failed, 0 ignored**):
   - `tessel-core`: `130 passed`
   - `tessel-render`: `31 passed` (`18` unit + `13` `gpu_smoke`)
   - `tessel-io`: `56 passed`
   - `tessel-ai`: `109 passed`
   - `tessel-app`: `115 passed`
4. `cargo tree -p tessel-core --depth 1` -> **PASS** (`glam`, `serde`, `thiserror` only — headless invariant preserved)
5. `knl-view sources sync` -> **PASS** (exit `0`)

---

## 5. Assumptions and Remaining Risks

- **Remaining `post-v5-9-audit-v5-remediation-plan.md` tracks**: `X4` (Character timeline Command Bus) and `X5a–X6d` (per-crate minor bug fixes & internal deduplication) remain `PENDING` and out of scope for this closure.
- **Shader coverage scope**: All 12 workspace WGSL shaders pass headless Naga WGSL parsing and `ValidationFlags::all()` validation plus `tessel-render` GPU smoke tests (`13/13`); backend-specific driver nuances outside the headless test adapter remain verified through standard studio release QA.

---

## 6. Tessel Pre-Merge Checklist

- [x] Zero `unwrap()`/`expect()` outside `#[cfg(test)]`; errors use `thiserror`.
- [x] `tessel-core` imports no `wgpu`/`winit`/`egui`/`tokio`/`reqwest`.
- [x] All scene mutations go through `Command` (undoable, deterministic).
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`441/441`), `cargo tree -p tessel-core --depth 1`, and `knl-view sources sync` all pass; findings closed (`0` open).
